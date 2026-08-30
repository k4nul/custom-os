#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use module_api::{
    Capability, CommandError, CommandErrorCode, CommandOutput, CommandResult, InitPhase,
    ModuleKind, ModuleMetadata, ModuleRegistration, ModuleResult, ShellCommand,
};
use spin::Mutex;

pub const MAX_PATH_BYTES: usize = 256;
pub const MAX_COMPONENT_BYTES: usize = 64;
pub const MAX_COMPONENTS: usize = 16;
pub const MAX_FILE_BYTES: usize = 16 * 1024;
pub const MAX_ENTRIES: usize = 128;
pub const EXAMPLE_PATH: &str = "/welcome.txt";
pub const EXAMPLE_CONTENT: &[u8] = b"Welcome to custom-os RAMFS.\n";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FsError {
    EmptyPath,
    PathTooLong,
    TooManyComponents,
    ComponentTooLong,
    InvalidComponent,
    ParentNotFound,
    NotFound,
    AlreadyExists,
    NotDirectory,
    IsDirectory,
    FileTooLarge,
    EntryLimitReached,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EntryKind {
    Directory,
    File,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DirectoryEntry {
    pub name: String,
    pub path: String,
    pub kind: EntryKind,
    pub size: usize,
}

#[derive(Debug)]
pub struct RamFs {
    directories: BTreeSet<String>,
    files: BTreeMap<String, Vec<u8>>,
    initialized: bool,
}

impl Default for RamFs {
    fn default() -> Self {
        Self::new()
    }
}

impl RamFs {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            directories: BTreeSet::new(),
            files: BTreeMap::new(),
            initialized: false,
        }
    }

    /// Creates the root and bundled example file once.
    ///
    /// # Errors
    ///
    /// Returns [`FsError`] if the fixed RAMFS bounds prevent initialization.
    pub fn initialize(&mut self) -> Result<(), FsError> {
        if self.initialized {
            return Ok(());
        }
        self.directories.insert("/".to_string());
        self.write_file(EXAMPLE_PATH, EXAMPLE_CONTENT)?;
        self.initialized = true;
        Ok(())
    }

    #[must_use]
    pub fn is_initialized(&self) -> bool {
        self.initialized
    }

    /// Creates one directory below an existing parent.
    ///
    /// # Errors
    ///
    /// Returns [`FsError`] for an unsafe path, a missing parent, a collision,
    /// or an exhausted entry bound.
    pub fn create_dir(&mut self, path: &str) -> Result<(), FsError> {
        let path = normalize_path(path)?;
        if path == "/" || self.directories.contains(&path) || self.files.contains_key(&path) {
            return Err(FsError::AlreadyExists);
        }
        self.ensure_capacity()?;
        let parent = parent_path(&path);
        if !self.directories.contains(parent) {
            return Err(FsError::ParentNotFound);
        }
        self.directories.insert(path);
        Ok(())
    }

    /// Creates or replaces a bounded file below an existing directory.
    ///
    /// # Errors
    ///
    /// Returns [`FsError`] for an unsafe path, invalid parent/type, or an
    /// exceeded file or entry bound.
    pub fn write_file(&mut self, path: &str, contents: &[u8]) -> Result<(), FsError> {
        if contents.len() > MAX_FILE_BYTES {
            return Err(FsError::FileTooLarge);
        }
        let path = normalize_path(path)?;
        if path == "/" || self.directories.contains(&path) {
            return Err(FsError::IsDirectory);
        }
        if !self.files.contains_key(&path) {
            self.ensure_capacity()?;
        }
        let parent = parent_path(&path);
        if !self.directories.contains(parent) {
            return Err(FsError::ParentNotFound);
        }
        self.files.insert(path, contents.to_vec());
        Ok(())
    }

    /// Returns an owned snapshot of a file's bytes.
    ///
    /// # Errors
    ///
    /// Returns [`FsError`] when the path is unsafe, missing, or a directory.
    pub fn read_file(&self, path: &str) -> Result<Vec<u8>, FsError> {
        let path = normalize_path(path)?;
        if self.directories.contains(&path) {
            return Err(FsError::IsDirectory);
        }
        self.files.get(&path).cloned().ok_or(FsError::NotFound)
    }

    /// Lists direct children in lexical order.
    ///
    /// # Errors
    ///
    /// Returns [`FsError`] when the path is unsafe, missing, or not a directory.
    pub fn list_dir(&self, path: &str) -> Result<Vec<DirectoryEntry>, FsError> {
        let path = normalize_path(path)?;
        if self.files.contains_key(&path) {
            return Err(FsError::NotDirectory);
        }
        if !self.directories.contains(&path) {
            return Err(FsError::NotFound);
        }

        let mut entries = Vec::new();
        for directory in &self.directories {
            if directory != &path && parent_path(directory) == path {
                entries.push(DirectoryEntry {
                    name: base_name(directory).to_string(),
                    path: directory.clone(),
                    kind: EntryKind::Directory,
                    size: 0,
                });
            }
        }
        for (file, contents) in &self.files {
            if parent_path(file) == path {
                entries.push(DirectoryEntry {
                    name: base_name(file).to_string(),
                    path: file.clone(),
                    kind: EntryKind::File,
                    size: contents.len(),
                });
            }
        }
        entries.sort_unstable_by(|left, right| left.name.cmp(&right.name));
        Ok(entries)
    }

    fn ensure_capacity(&self) -> Result<(), FsError> {
        let entry_count = self
            .directories
            .len()
            .saturating_sub(usize::from(self.directories.contains("/")))
            .saturating_add(self.files.len());
        if entry_count >= MAX_ENTRIES {
            Err(FsError::EntryLimitReached)
        } else {
            Ok(())
        }
    }
}

/// Converts a bounded relative or absolute path into a canonical absolute path.
///
/// # Errors
///
/// Returns [`FsError`] for traversal components, unsupported characters, NUL,
/// or any exceeded path/component bound.
pub fn normalize_path(path: &str) -> Result<String, FsError> {
    let path = path.trim();
    if path.is_empty() {
        return Err(FsError::EmptyPath);
    }
    if path.len() > MAX_PATH_BYTES || path.as_bytes().contains(&0) {
        return Err(FsError::PathTooLong);
    }

    let mut normalized = String::from("/");
    let mut count = 0_usize;
    for component in path.split('/') {
        if component.is_empty() {
            continue;
        }
        count = count.checked_add(1).ok_or(FsError::TooManyComponents)?;
        if count > MAX_COMPONENTS {
            return Err(FsError::TooManyComponents);
        }
        if component.len() > MAX_COMPONENT_BYTES {
            return Err(FsError::ComponentTooLong);
        }
        if component == "."
            || component == ".."
            || !component
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        {
            return Err(FsError::InvalidComponent);
        }
        if normalized.len() > 1 {
            normalized.push('/');
        }
        normalized.push_str(component);
    }
    if normalized.len() > MAX_PATH_BYTES {
        return Err(FsError::PathTooLong);
    }
    Ok(normalized)
}

fn parent_path(path: &str) -> &str {
    path.rsplit_once('/').map_or(
        "/",
        |(parent, _)| {
            if parent.is_empty() { "/" } else { parent }
        },
    )
}

fn base_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

static FILESYSTEM: Mutex<RamFs> = Mutex::new(RamFs::new());

/// Creates a directory in the global RAMFS.
///
/// # Errors
///
/// Returns [`FsError`] when validation or creation fails.
pub fn create_dir(path: &str) -> Result<(), FsError> {
    FILESYSTEM.lock().create_dir(path)
}

/// Creates or replaces a file in the global RAMFS.
///
/// # Errors
///
/// Returns [`FsError`] when validation or writing fails.
pub fn write_file(path: &str, contents: &[u8]) -> Result<(), FsError> {
    FILESYSTEM.lock().write_file(path, contents)
}

/// Reads an owned byte snapshot from the global RAMFS.
///
/// # Errors
///
/// Returns [`FsError`] when validation or reading fails.
pub fn read_file(path: &str) -> Result<Vec<u8>, FsError> {
    FILESYSTEM.lock().read_file(path)
}

/// Lists a global RAMFS directory in lexical order.
///
/// # Errors
///
/// Returns [`FsError`] when validation or listing fails.
pub fn list_dir(path: &str) -> Result<Vec<DirectoryEntry>, FsError> {
    FILESYSTEM.lock().list_dir(path)
}

fn command_error(error: FsError) -> CommandError {
    let (code, message) = match error {
        FsError::NotFound | FsError::ParentNotFound => {
            (CommandErrorCode::NotFound, "RAMFS path was not found")
        }
        FsError::EntryLimitReached | FsError::FileTooLarge => (
            CommandErrorCode::ResourceExhausted,
            "RAMFS bound would be exceeded",
        ),
        _ => (CommandErrorCode::InvalidInput, "invalid RAMFS operation"),
    };
    CommandError::new(code, message)
}

fn ls(arguments: &[&str], output: &mut dyn CommandOutput) -> CommandResult {
    if arguments.len() > 1 {
        return Err(CommandError::new(
            CommandErrorCode::InvalidArguments,
            "usage: ls [path]",
        ));
    }
    let path = arguments.first().copied().unwrap_or("/");
    for entry in list_dir(path).map_err(command_error)? {
        let kind = if entry.kind == EntryKind::Directory {
            "dir "
        } else {
            "file"
        };
        output.write_line(&format!("{kind} {:>5} {}", entry.size, entry.name));
    }
    Ok(())
}

fn cat(arguments: &[&str], output: &mut dyn CommandOutput) -> CommandResult {
    let [path] = arguments else {
        return Err(CommandError::new(
            CommandErrorCode::InvalidArguments,
            "usage: cat <path>",
        ));
    };
    let contents = read_file(path).map_err(command_error)?;
    let text = core::str::from_utf8(&contents).map_err(|_| {
        CommandError::new(
            CommandErrorCode::InvalidInput,
            "file is not valid UTF-8 text",
        )
    })?;
    output.write_str(text);
    if !text.ends_with('\n') {
        output.write_str("\n");
    }
    Ok(())
}

fn write(arguments: &[&str], output: &mut dyn CommandOutput) -> CommandResult {
    if arguments.len() < 2 {
        return Err(CommandError::new(
            CommandErrorCode::InvalidArguments,
            "usage: write <path> <text...>",
        ));
    }
    let contents = arguments[1..].join(" ");
    write_file(arguments[0], contents.as_bytes()).map_err(command_error)?;
    output.write_line("written");
    Ok(())
}

static COMMANDS: [ShellCommand; 3] = [
    ShellCommand {
        name: "cat",
        usage: "cat <path>",
        description: "print a RAMFS text file",
        handler: cat,
    },
    ShellCommand {
        name: "ls",
        usage: "ls [path]",
        description: "list a RAMFS directory",
        handler: ls,
    },
    ShellCommand {
        name: "write",
        usage: "write <path> <text...>",
        description: "write a RAMFS text file",
        handler: write,
    },
];

fn commands() -> &'static [ShellCommand] {
    &COMMANDS
}

fn init(_context: &module_api::InitializationContext) -> ModuleResult {
    FILESYSTEM.lock().initialize().map_err(|_| {
        module_api::ModuleError::new(
            module_api::ModuleErrorCode::InitializationFailed,
            "RAMFS example file initialization failed",
        )
    })
}

pub const REGISTRATION: ModuleRegistration = ModuleRegistration {
    metadata: ModuleMetadata {
        name: "ramfs",
        version: env!("CARGO_PKG_VERSION"),
        description: "bounded in-memory filesystem with normalized safe paths",
        kind: ModuleKind::FileSystem,
        dependencies: &[],
        optional_dependencies: &[],
        provides: &[Capability::FilesystemRead, Capability::FilesystemWrite],
        requires: &[Capability::MemoryAllocate],
        phase: InitPhase::FilesystemReady,
        configuration_schema: "fixed limits: 256-byte paths, 16 KiB files, 128 entries",
    },
    init,
    commands,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initializes_example_and_supports_directories_and_files() {
        let mut filesystem = RamFs::new();
        filesystem.initialize().unwrap();
        assert_eq!(filesystem.read_file(EXAMPLE_PATH).unwrap(), EXAMPLE_CONTENT);

        filesystem.create_dir("/notes").unwrap();
        filesystem.write_file("/notes/one.txt", b"one").unwrap();
        assert_eq!(filesystem.read_file("notes/one.txt").unwrap(), b"one");

        let root = filesystem.list_dir("/").unwrap();
        assert_eq!(root.len(), 2);
        assert_eq!(root[0].name, "notes");
        assert_eq!(root[1].name, "welcome.txt");
    }

    #[test]
    fn rejects_traversal_and_enforces_bounds() {
        assert_eq!(normalize_path("../../disk"), Err(FsError::InvalidComponent));
        assert_eq!(
            normalize_path("/safe/../disk"),
            Err(FsError::InvalidComponent)
        );

        let mut filesystem = RamFs::new();
        filesystem.initialize().unwrap();
        assert_eq!(
            filesystem.write_file("/large", &alloc::vec![0; MAX_FILE_BYTES + 1]),
            Err(FsError::FileTooLarge)
        );
        assert_eq!(
            filesystem.write_file("/missing/file", b"x"),
            Err(FsError::ParentNotFound)
        );
    }

    #[test]
    fn list_is_lexically_deterministic() {
        let mut filesystem = RamFs::new();
        filesystem.initialize().unwrap();
        filesystem.write_file("/z", b"").unwrap();
        filesystem.write_file("/a", b"").unwrap();
        let names: Vec<_> = filesystem
            .list_dir("/")
            .unwrap()
            .into_iter()
            .map(|entry| entry.name)
            .collect();
        assert_eq!(names, ["a", "welcome.txt", "z"]);
    }
}
