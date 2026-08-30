use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::SourcePolicy;

const TREE_HASH_DOMAIN: &[u8] = b"custom-os-module-tree-v2\0";
const MAX_GIT_LFS_POINTER_BYTES: u64 = 1_024;
const GIT_LFS_VERSION_LINE: &str = "version https://git-lfs.github.com/spec/v1";

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TreeDigest {
    pub sha256: String,
    pub files: usize,
    pub bytes: u64,
}

struct CollectedFile {
    relative: String,
    path: PathBuf,
    metadata: fs::Metadata,
}

/// Hashes one regular non-symlink file with SHA-256.
///
/// # Errors
///
/// Returns an error when the path is not a regular file or cannot be read.
pub fn hash_file(path: &Path) -> Result<String, String> {
    let expected = inspect_regular_file(path, "source file")?;
    let (mut file, before) = open_verified_file(path, &expected, "source file")?;
    let mut hasher = Sha256::new();
    let mut file_bytes = 0_u64;
    let mut buffer = [0_u8; 16 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
        if read == 0 {
            break;
        }
        let read_bytes = u64::try_from(read)
            .map_err(|_| "source file read size does not fit in u64".to_owned())?;
        file_bytes = file_bytes
            .checked_add(read_bytes)
            .ok_or_else(|| "source file byte count overflowed".to_owned())?;
        hasher.update(&buffer[..read]);
    }
    verify_file_unchanged(path, &file, &before, file_bytes, "source file")?;
    Ok(format!("{:x}", hasher.finalize()))
}

/// Produces a deterministic digest of an external module source tree.
///
/// The version-2 format hashes the domain separator followed by each relative
/// UTF-8 path, content length, and raw file content in lexical path order. File
/// permissions, including the non-portable executable bit, and timestamps are
/// deliberately excluded. Only the root Git administration entry is excluded;
/// nested entries named `.git` and directories named `target` or `.custom-os`
/// remain build inputs unless package inspection rejects them. Symlinks and Git
/// LFS pointer files are rejected instead of followed or mistaken for content.
///
/// # Errors
///
/// Returns an error for unsafe filesystem entries, invalid names, I/O failures,
/// or policy limit exhaustion.
pub fn hash_tree(root: &Path, policy: &SourcePolicy) -> Result<TreeDigest, String> {
    policy.validate()?;
    let metadata = fs::symlink_metadata(root)
        .map_err(|error| format!("cannot inspect module source {}: {error}", root.display()))?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(format!(
            "module source {} must be a non-symlink directory",
            root.display()
        ));
    }

    let mut files = Vec::new();
    collect_files(root, root, 0, policy, &mut files)?;
    files.sort_by(|left, right| left.relative.cmp(&right.relative));

    let mut hasher = Sha256::new();
    hasher.update(TREE_HASH_DOMAIN);
    let mut total_bytes = 0_u64;
    for entry in &files {
        let (mut file, before) =
            open_verified_file(&entry.path, &entry.metadata, "module source file")?;
        let size = before.len();
        hasher.update((entry.relative.len() as u64).to_be_bytes());
        hasher.update(entry.relative.as_bytes());
        hasher.update(size.to_be_bytes());

        let mut file_bytes = 0_u64;
        let mut possible_lfs_pointer = (size <= MAX_GIT_LFS_POINTER_BYTES).then(Vec::new);
        let mut buffer = [0_u8; 16 * 1024];
        loop {
            let read = file
                .read(&mut buffer)
                .map_err(|error| format!("cannot read {}: {error}", entry.path.display()))?;
            if read == 0 {
                break;
            }
            let read_bytes = u64::try_from(read)
                .map_err(|_| "module source read size does not fit in u64".to_owned())?;
            file_bytes = file_bytes
                .checked_add(read_bytes)
                .ok_or_else(|| "module source file byte count overflowed".to_owned())?;
            total_bytes = total_bytes
                .checked_add(read_bytes)
                .ok_or_else(|| "module source byte count overflowed".to_owned())?;
            if total_bytes > policy.max_source_bytes {
                return Err(format!(
                    "module source exceeds the configured {} byte limit",
                    policy.max_source_bytes
                ));
            }
            hasher.update(&buffer[..read]);
            if let Some(contents) = &mut possible_lfs_pointer {
                contents.extend_from_slice(&buffer[..read]);
            }
        }
        verify_file_unchanged(
            &entry.path,
            &file,
            &before,
            file_bytes,
            "module source file",
        )?;
        if possible_lfs_pointer
            .as_deref()
            .is_some_and(is_git_lfs_pointer)
        {
            return Err(format!(
                "module source contains Git LFS pointer file {}; materialize the Git LFS object before using this source",
                entry.path.display()
            ));
        }
    }

    Ok(TreeDigest {
        sha256: format!("{:x}", hasher.finalize()),
        files: files.len(),
        bytes: total_bytes,
    })
}

fn inspect_regular_file(path: &Path, label: &str) -> Result<fs::Metadata, String> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| format!("cannot inspect {}: {error}", path.display()))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(format!(
            "{label} {} must be a regular non-symlink file",
            path.display()
        ));
    }
    Ok(metadata)
}

fn open_verified_file(
    path: &Path,
    expected: &fs::Metadata,
    label: &str,
) -> Result<(fs::File, fs::Metadata), String> {
    let file =
        fs::File::open(path).map_err(|error| format!("cannot open {}: {error}", path.display()))?;
    let opened = file
        .metadata()
        .map_err(|error| format!("cannot inspect {}: {error}", path.display()))?;
    if !opened.is_file()
        || !same_file_identity(expected, &opened)
        || !same_file_state(expected, &opened)
    {
        return Err(file_changed_error(path, label));
    }
    verify_path_matches(path, &opened, label)?;
    Ok((file, opened))
}

fn verify_file_unchanged(
    path: &Path,
    file: &fs::File,
    before: &fs::Metadata,
    bytes_read: u64,
    label: &str,
) -> Result<(), String> {
    let after = file
        .metadata()
        .map_err(|error| format!("cannot reinspect {}: {error}", path.display()))?;
    if !after.is_file()
        || !same_file_identity(before, &after)
        || !same_file_state(before, &after)
        || bytes_read != before.len()
    {
        return Err(file_changed_error(path, label));
    }
    verify_path_matches(path, before, label)
}

fn verify_path_matches(path: &Path, opened: &fs::Metadata, label: &str) -> Result<(), String> {
    let current = fs::symlink_metadata(path)
        .map_err(|error| format!("cannot reinspect {}: {error}", path.display()))?;
    if current.file_type().is_symlink()
        || !current.is_file()
        || !same_file_identity(opened, &current)
        || !same_file_state(opened, &current)
    {
        return Err(file_changed_error(path, label));
    }
    Ok(())
}

fn file_changed_error(path: &Path, label: &str) -> String {
    format!("{label} {} changed while it was hashed", path.display())
}

#[cfg(unix)]
fn same_file_identity(left: &fs::Metadata, right: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt as _;

    left.dev() == right.dev() && left.ino() == right.ino()
}

#[cfg(not(unix))]
fn same_file_identity(_left: &fs::Metadata, _right: &fs::Metadata) -> bool {
    true
}

#[cfg(unix)]
fn same_file_state(left: &fs::Metadata, right: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt as _;

    left.len() == right.len()
        && left.mode() == right.mode()
        && left.mtime() == right.mtime()
        && left.mtime_nsec() == right.mtime_nsec()
        && left.ctime() == right.ctime()
        && left.ctime_nsec() == right.ctime_nsec()
}

#[cfg(not(unix))]
fn same_file_state(left: &fs::Metadata, right: &fs::Metadata) -> bool {
    left.len() == right.len()
        && left.permissions().readonly() == right.permissions().readonly()
        && left.modified().ok() == right.modified().ok()
}

fn is_git_lfs_pointer(contents: &[u8]) -> bool {
    let Ok(source) = std::str::from_utf8(contents) else {
        return false;
    };
    let mut lines = source
        .lines()
        .map(|line| line.strip_suffix('\r').unwrap_or(line));
    if lines.next() != Some(GIT_LFS_VERSION_LINE) {
        return false;
    }
    let mut has_oid = false;
    let mut has_size = false;
    for line in lines {
        if let Some(oid) = line.strip_prefix("oid sha256:") {
            has_oid = oid.len() == 64 && oid.bytes().all(|byte| byte.is_ascii_hexdigit());
        } else if let Some(size) = line.strip_prefix("size ") {
            has_size = !size.is_empty() && size.bytes().all(|byte| byte.is_ascii_digit());
        }
    }
    has_oid && has_size
}

fn collect_files(
    root: &Path,
    directory: &Path,
    depth: usize,
    policy: &SourcePolicy,
    output: &mut Vec<CollectedFile>,
) -> Result<(), String> {
    if depth > 32 {
        return Err("module source exceeds the maximum directory depth of 32".into());
    }
    let entries = fs::read_dir(directory)
        .map_err(|error| format!("cannot read {}: {error}", directory.display()))?;
    let mut paths = entries
        .map(|entry| {
            entry
                .map(|value| value.path())
                .map_err(|error| format!("cannot read {}: {error}", directory.display()))
        })
        .collect::<Result<Vec<_>, _>>()?;
    paths.sort();

    for path in paths {
        let metadata = fs::symlink_metadata(&path)
            .map_err(|error| format!("cannot inspect {}: {error}", path.display()))?;
        if metadata.file_type().is_symlink() {
            return Err(format!(
                "module source contains disallowed symlink {}",
                path.display()
            ));
        }
        let is_root_git_entry = depth == 0
            && path.file_name() == Some(std::ffi::OsStr::new(".git"))
            && (metadata.is_file() || metadata.is_dir());
        if is_root_git_entry {
            continue;
        }
        if metadata.is_dir() {
            path.file_name()
                .and_then(|value| value.to_str())
                .ok_or_else(|| format!("module source path {} is not UTF-8", path.display()))?;
            collect_files(root, &path, depth + 1, policy, output)?;
        } else if metadata.is_file() {
            if output.len() >= policy.max_source_files {
                return Err(format!(
                    "module source exceeds the configured {} file limit",
                    policy.max_source_files
                ));
            }
            let relative = path
                .strip_prefix(root)
                .map_err(|_| format!("module source entry {} escaped its root", path.display()))?;
            let relative = relative
                .to_str()
                .ok_or_else(|| format!("module source path {} is not UTF-8", path.display()))?
                .replace(std::path::MAIN_SEPARATOR, "/");
            output.push(CollectedFile {
                relative,
                path,
                metadata,
            });
        } else {
            return Err(format!(
                "module source entry {} is not a regular file or directory",
                path.display()
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    #[test]
    fn tree_digest_uses_the_v2_path_and_content_only_format() {
        let temp = tempfile::tempdir().unwrap();
        fs::write(temp.path().join("input"), "contents").unwrap();

        let digest = hash_tree(temp.path(), &SourcePolicy::default()).unwrap();

        assert_eq!(digest.files, 1);
        assert_eq!(digest.bytes, 8);
        assert_eq!(
            digest.sha256,
            "5d497b3d3775283f42d88a7ee2bdbb935a8013e3baf51552f790847f04f8051a"
        );
    }

    #[test]
    fn tree_digest_is_ordered_and_sensitive_to_every_non_git_file() {
        let temp = tempfile::tempdir().unwrap();
        fs::create_dir(temp.path().join("src")).unwrap();
        fs::write(temp.path().join("src/lib.rs"), "pub fn a() {}\n").unwrap();
        fs::write(temp.path().join("Cargo.toml"), "[package]\nname='a'\n").unwrap();
        fs::create_dir(temp.path().join(".git")).unwrap();
        fs::write(temp.path().join(".git/noise"), "ignored").unwrap();
        fs::create_dir(temp.path().join("target")).unwrap();
        fs::write(temp.path().join("target/input"), "tracked").unwrap();

        let first = hash_tree(temp.path(), &SourcePolicy::default()).unwrap();
        fs::write(temp.path().join(".git/noise"), "changed").unwrap();
        let second = hash_tree(temp.path(), &SourcePolicy::default()).unwrap();
        assert_eq!(first, second);

        fs::write(temp.path().join("target/input"), "changed").unwrap();
        let build_input_changed = hash_tree(temp.path(), &SourcePolicy::default()).unwrap();
        assert_ne!(first.sha256, build_input_changed.sha256);

        fs::OpenOptions::new()
            .append(true)
            .open(temp.path().join("src/lib.rs"))
            .unwrap()
            .write_all(b"pub fn b() {}\n")
            .unwrap();
        let source_changed = hash_tree(temp.path(), &SourcePolicy::default()).unwrap();
        assert_ne!(build_input_changed.sha256, source_changed.sha256);
    }

    #[test]
    fn ignores_a_root_git_file() {
        let temp = tempfile::tempdir().unwrap();
        fs::write(temp.path().join("input"), "tracked").unwrap();
        fs::write(temp.path().join(".git"), "gitdir: elsewhere").unwrap();

        let first = hash_tree(temp.path(), &SourcePolicy::default()).unwrap();
        fs::write(temp.path().join(".git"), "gitdir: changed").unwrap();
        let second = hash_tree(temp.path(), &SourcePolicy::default()).unwrap();

        assert_eq!(first, second);
        assert_eq!(first.files, 1);
    }

    #[test]
    fn hashes_a_nested_git_directory() {
        let temp = tempfile::tempdir().unwrap();
        fs::create_dir_all(temp.path().join("nested/.git")).unwrap();
        fs::write(temp.path().join("nested/.git/config"), "one").unwrap();

        let first = hash_tree(temp.path(), &SourcePolicy::default()).unwrap();
        fs::write(temp.path().join("nested/.git/config"), "two").unwrap();
        let second = hash_tree(temp.path(), &SourcePolicy::default()).unwrap();

        assert_ne!(first.sha256, second.sha256);
        assert_eq!(first.files, 1);
    }

    #[cfg(unix)]
    #[test]
    fn tree_digest_does_not_depend_on_executable_mode() {
        use std::os::unix::fs::PermissionsExt as _;

        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("input");
        fs::write(&path, "contents").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        let regular = hash_tree(temp.path(), &SourcePolicy::default()).unwrap();

        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        let executable = hash_tree(temp.path(), &SourcePolicy::default()).unwrap();

        assert_eq!(regular, executable);
    }

    #[test]
    fn rejects_git_lfs_pointer_files() {
        let temp = tempfile::tempdir().unwrap();
        fs::write(
            temp.path().join("model.bin"),
            concat!(
                "version https://git-lfs.github.com/spec/v1\n",
                "oid sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\n",
                "size 123456\n",
            ),
        )
        .unwrap();

        let error = hash_tree(temp.path(), &SourcePolicy::default()).unwrap_err();

        assert!(error.contains("Git LFS pointer file"));
        assert!(error.contains("model.bin"));
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlink_entries() {
        use std::os::unix::fs::symlink;

        let temp = tempfile::tempdir().unwrap();
        fs::write(temp.path().join("real"), "contents").unwrap();
        symlink(temp.path().join("real"), temp.path().join("link")).unwrap();
        assert!(
            hash_tree(temp.path(), &SourcePolicy::default())
                .unwrap_err()
                .contains("symlink")
        );
    }

    #[cfg(unix)]
    #[test]
    fn detects_replacement_between_inspection_and_open() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("input");
        fs::write(&path, "original").unwrap();
        let expected = inspect_regular_file(&path, "source file").unwrap();

        fs::rename(&path, temp.path().join("original")).unwrap();
        fs::write(&path, "replaced").unwrap();

        let error = open_verified_file(&path, &expected, "source file").unwrap_err();
        assert!(error.contains("changed while it was hashed"));
    }

    #[cfg(unix)]
    #[test]
    fn detects_replacement_after_open() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("input");
        fs::write(&path, "original").unwrap();
        let expected = inspect_regular_file(&path, "source file").unwrap();
        let (file, before) = open_verified_file(&path, &expected, "source file").unwrap();

        fs::rename(&path, temp.path().join("original")).unwrap();
        fs::write(&path, "replaced").unwrap();

        let error =
            verify_file_unchanged(&path, &file, &before, before.len(), "source file").unwrap_err();
        assert!(error.contains("changed while it was hashed"));
    }

    #[test]
    fn enforces_source_size_limit() {
        let temp = tempfile::tempdir().unwrap();
        fs::write(temp.path().join("large"), [0_u8; 8]).unwrap();
        let policy = SourcePolicy {
            max_source_bytes: 4,
            ..SourcePolicy::default()
        };
        assert!(hash_tree(temp.path(), &policy).is_err());
    }
}
