use std::error::Error;
use std::fmt;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

const ELF_HEADER_LEN: usize = 20;
const ELF_MAGIC: &[u8; 4] = b"\x7fELF";
const ELF_CLASS_64: u8 = 2;
const ELF_LITTLE_ENDIAN: u8 = 1;
const ELF_MACHINE_X86_64: u16 = 0x3e;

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
    prepare_output(output)?;
    bootloader::UefiBoot::new(kernel)
        .create_disk_image(output)
        .map_err(|error| ImageError::Builder(error.to_string()))?;
    Ok(output.to_path_buf())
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
        let mut header = [0_u8; ELF_HEADER_LEN];
        header[0..4].copy_from_slice(ELF_MAGIC);
        header[4] = ELF_CLASS_64;
        header[5] = ELF_LITTLE_ENDIAN;
        header[18..20].copy_from_slice(&machine.to_le_bytes());
        File::create(path).unwrap().write_all(&header).unwrap();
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
