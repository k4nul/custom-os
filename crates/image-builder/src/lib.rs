use std::error::Error;
use std::fmt;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use uuid::Uuid;

const ELF_HEADER_LEN: usize = 20;
const ELF_MAGIC: &[u8; 4] = b"\x7fELF";
const ELF_CLASS_64: u8 = 2;
const ELF_LITTLE_ENDIAN: u8 = 1;
const ELF_MACHINE_X86_64: u16 = 0x3e;
const GPT_GUID_DOMAIN: &[u8] = b"custom-os UEFI GPT identifier v1";
const GPT_DISK_GUID_ROLE: u8 = 0;
const GPT_PARTITION_GUID_ROLE: u8 = 1;

#[derive(Debug)]
pub enum ImageError {
    InvalidKernel(String),
    UnsafeOutput(String),
    Io(std::io::Error),
    Builder(String),
}

impl fmt::Display for ImageError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidKernel(message) => write!(formatter, "invalid kernel ELF: {message}"),
            Self::UnsafeOutput(message) => write!(formatter, "unsafe image output: {message}"),
            Self::Io(error) => write!(formatter, "image I/O failed: {error}"),
            Self::Builder(message) => write!(formatter, "boot image creation failed: {message}"),
        }
    }
}

impl Error for ImageError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<std::io::Error> for ImageError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

/// Checks that a file is a little-endian `x86_64` ELF executable.
///
/// # Errors
///
/// Returns an error if the file cannot be read or its ELF identification does
/// not match the kernel target.
pub fn validate_kernel_elf(path: &Path) -> Result<(), ImageError> {
    let metadata = fs::symlink_metadata(path).map_err(|error| {
        ImageError::InvalidKernel(format!("{} is not readable: {error}", path.display()))
    })?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(ImageError::InvalidKernel(format!(
            "{} must be a regular, non-symlink file",
            path.display()
        )));
    }

    let mut header = [0_u8; ELF_HEADER_LEN];
    File::open(path)?.read_exact(&mut header).map_err(|error| {
        ImageError::InvalidKernel(format!(
            "{} has no complete ELF header: {error}",
            path.display()
        ))
    })?;

    if &header[0..4] != ELF_MAGIC {
        return Err(ImageError::InvalidKernel("ELF magic is missing".into()));
    }
    if header[4] != ELF_CLASS_64 {
        return Err(ImageError::InvalidKernel("kernel is not ELF64".into()));
    }
    if header[5] != ELF_LITTLE_ENDIAN {
        return Err(ImageError::InvalidKernel(
            "kernel is not little-endian".into(),
        ));
    }
    let machine = u16::from_le_bytes([header[18], header[19]]);
    if machine != ELF_MACHINE_X86_64 {
        return Err(ImageError::InvalidKernel(format!(
            "expected x86_64 machine 0x{ELF_MACHINE_X86_64:02x}, found 0x{machine:02x}"
        )));
    }

    Ok(())
}

/// Creates a UEFI GPT disk image containing the supplied kernel ELF.
///
/// # Errors
///
/// Returns an error for invalid kernel input, unsafe output paths, file-system
/// failures, or a bootloader image-builder failure.
pub fn create_uefi_image(kernel: &Path, output: &Path) -> Result<PathBuf, ImageError> {
    validate_kernel_elf(kernel)?;
    let kernel_digest = hash_file(kernel)?;
    prepare_output(output)?;
    bootloader::UefiBoot::new(kernel)
        .create_disk_image(output)
        .map_err(|error| ImageError::Builder(error.to_string()))?;
    make_gpt_identifiers_deterministic(output, &kernel_digest)?;
    Ok(output.to_path_buf())
}

fn hash_file(path: &Path) -> Result<[u8; 32], ImageError> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 16 * 1024];
    loop {
        let bytes_read = file.read(&mut buffer)?;
        if bytes_read == 0 {
            break;
        }
        hasher.update(&buffer[..bytes_read]);
    }
    Ok(hasher.finalize().into())
}

fn make_gpt_identifiers_deterministic(
    image: &Path,
    kernel_digest: &[u8; 32],
) -> Result<(), ImageError> {
    let mut disk = gpt::GptConfig::new().writable(true).open(image)?;
    disk.update_guid(Some(deterministic_guid(
        kernel_digest,
        GPT_DISK_GUID_ROLE,
        0,
    )))?;

    let mut partitions = disk.partitions().clone();
    for (number, partition) in &mut partitions {
        partition.part_guid = deterministic_guid(kernel_digest, GPT_PARTITION_GUID_ROLE, *number);
    }
    disk.update_partitions(partitions)?;
    disk.write()?;
    Ok(())
}

fn deterministic_guid(kernel_digest: &[u8; 32], role: u8, number: u32) -> Uuid {
    let mut hasher = Sha256::new();
    hasher.update(GPT_GUID_DOMAIN);
    hasher.update(kernel_digest);
    hasher.update([role]);
    hasher.update(number.to_le_bytes());

    let digest = hasher.finalize();
    let mut bytes = [0_u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    // Mark the content-derived identifier as UUIDv8 with the RFC 4122 variant.
    bytes[6] = (bytes[6] & 0x0f) | 0x80;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Uuid::from_bytes(bytes)
}

fn prepare_output(output: &Path) -> Result<(), ImageError> {
    if output.as_os_str().is_empty() {
        return Err(ImageError::UnsafeOutput("path is empty".into()));
    }
    if let Ok(metadata) = fs::symlink_metadata(output)
        && (metadata.file_type().is_symlink() || !metadata.is_file())
    {
        return Err(ImageError::UnsafeOutput(format!(
            "{} is not a regular, non-symlink file",
            output.display()
        )));
    }
    let parent = output
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if let Ok(metadata) = fs::symlink_metadata(parent)
        && metadata.file_type().is_symlink()
    {
        return Err(ImageError::UnsafeOutput(format!(
            "parent {} must not be a symlink",
            parent.display()
        )));
    }
    fs::create_dir_all(parent)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn write_test_elf(path: &Path, machine: u16) {
        write_test_elf_with_payload(path, machine, &[]);
    }

    fn write_test_elf_with_payload(path: &Path, machine: u16, payload: &[u8]) {
        let mut header = [0_u8; ELF_HEADER_LEN];
        header[0..4].copy_from_slice(ELF_MAGIC);
        header[4] = ELF_CLASS_64;
        header[5] = ELF_LITTLE_ENDIAN;
        header[18..20].copy_from_slice(&machine.to_le_bytes());
        let mut file = File::create(path).unwrap();
        file.write_all(&header).unwrap();
        file.write_all(payload).unwrap();
    }

    fn read_gpt_identifiers(path: &Path) -> (Uuid, Vec<(u32, Uuid)>) {
        let disk = gpt::GptConfig::new().open(path).unwrap();
        let partitions = disk
            .partitions()
            .iter()
            .map(|(number, partition)| (*number, partition.part_guid))
            .collect();
        (*disk.guid(), partitions)
    }

    #[test]
    fn validates_x86_64_elf_identification() {
        let temp = tempfile::tempdir().unwrap();
        let kernel = temp.path().join("kernel");
        write_test_elf(&kernel, ELF_MACHINE_X86_64);
        assert!(validate_kernel_elf(&kernel).is_ok());
    }

    #[test]
    fn rejects_wrong_architecture_and_non_elf_input() {
        let temp = tempfile::tempdir().unwrap();
        let wrong_arch = temp.path().join("wrong-arch");
        write_test_elf(&wrong_arch, 0xb7);
        assert!(
            validate_kernel_elf(&wrong_arch)
                .unwrap_err()
                .to_string()
                .contains("expected x86_64")
        );

        let text = temp.path().join("text");
        File::create(&text)
            .unwrap()
            .write_all(b"not an elf")
            .unwrap();
        assert!(validate_kernel_elf(&text).is_err());
    }

    #[test]
    fn identical_kernel_content_creates_byte_identical_images() {
        let temp = tempfile::tempdir().unwrap();
        let first_root = temp.path().join("first");
        let second_root = temp.path().join("second");
        fs::create_dir_all(&first_root).unwrap();
        fs::create_dir_all(&second_root).unwrap();
        let first_kernel = first_root.join("kernel");
        let second_kernel = second_root.join("kernel");
        let first_image = first_root.join("image.img");
        let second_image = second_root.join("image.img");
        write_test_elf_with_payload(&first_kernel, ELF_MACHINE_X86_64, b"same payload");
        write_test_elf_with_payload(&second_kernel, ELF_MACHINE_X86_64, b"same payload");
        let kernel_digest = hash_file(&first_kernel).unwrap();

        create_uefi_image(&first_kernel, &first_image).unwrap();
        create_uefi_image(&second_kernel, &second_image).unwrap();

        assert_eq!(
            fs::read(&first_image).unwrap(),
            fs::read(&second_image).unwrap()
        );
        let (disk_guid, partitions) = read_gpt_identifiers(&first_image);
        assert_eq!(
            disk_guid,
            deterministic_guid(&kernel_digest, GPT_DISK_GUID_ROLE, 0)
        );
        assert_eq!(partitions.len(), 1);
        assert_eq!(
            partitions[0].1,
            deterministic_guid(&kernel_digest, GPT_PARTITION_GUID_ROLE, partitions[0].0)
        );
    }

    #[test]
    fn changed_kernel_content_changes_image_and_gpt_identifiers() {
        let temp = tempfile::tempdir().unwrap();
        let kernel = temp.path().join("kernel");
        let first_image = temp.path().join("first.img");
        let second_image = temp.path().join("second.img");

        write_test_elf_with_payload(&kernel, ELF_MACHINE_X86_64, b"payload one");
        create_uefi_image(&kernel, &first_image).unwrap();
        let first_identifiers = read_gpt_identifiers(&first_image);

        write_test_elf_with_payload(&kernel, ELF_MACHINE_X86_64, b"payload two");
        create_uefi_image(&kernel, &second_image).unwrap();
        let second_identifiers = read_gpt_identifiers(&second_image);

        assert_ne!(
            fs::read(&first_image).unwrap(),
            fs::read(&second_image).unwrap()
        );
        assert_ne!(first_identifiers.0, second_identifiers.0);
        assert_eq!(first_identifiers.1.len(), second_identifiers.1.len());
        for (first, second) in first_identifiers.1.iter().zip(&second_identifiers.1) {
            assert_eq!(first.0, second.0);
            assert_ne!(first.1, second.1);
        }
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlinked_kernel_and_output() {
        use std::os::unix::fs::symlink;

        let temp = tempfile::tempdir().unwrap();
        let kernel = temp.path().join("kernel");
        write_test_elf(&kernel, ELF_MACHINE_X86_64);
        let kernel_link = temp.path().join("kernel-link");
        symlink(&kernel, &kernel_link).unwrap();
        assert!(validate_kernel_elf(&kernel_link).is_err());

        let output = temp.path().join("image");
        File::create(&output).unwrap();
        let output_link = temp.path().join("image-link");
        symlink(&output, &output_link).unwrap();
        assert!(prepare_output(&output_link).is_err());
    }
}
