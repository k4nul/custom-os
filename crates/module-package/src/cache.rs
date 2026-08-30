use std::env;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use crate::{
    GitSelector, GitSource, SourcePolicy, TreeDigest, cache_identity, hash_tree,
    normalize_git_repository, source::validate_git_ref,
};

const CACHE_SCHEMA_VERSION: u32 = 2;
const CACHE_NAMESPACE: &str = "custom-os";
const GIT_CACHE_DIRECTORY: &str = "git";
const CACHE_METADATA_FILE: &str = "metadata.toml";
const CACHE_SOURCE_DIRECTORY: &str = "source";
const POPULATION_LOCK_PREFIX: &str = ".lock-";
const MAX_GIT_TEXT_OUTPUT: usize = 64 * 1024;
const EXCLUDED_DIRECTORIES: &[&str] = &[".git"];

static NEXT_TEMPORARY_ID: AtomicU64 = AtomicU64::new(0);

/// Returns the platform cache directory used for custom-os module sources.
///
/// `XDG_CACHE_HOME` takes precedence. Otherwise Unix uses `$HOME/.cache`, macOS
/// uses `$HOME/Library/Caches`, and Windows uses `LOCALAPPDATA`.
///
/// # Errors
///
/// Returns an error when the selected cache base is unavailable or relative.
pub fn default_cache_root() -> Result<PathBuf, String> {
    if let Some(xdg) = environment_path("XDG_CACHE_HOME") {
        return absolute_cache_root(&xdg, "XDG_CACHE_HOME");
    }
    platform_cache_root()
}

/// A deterministic, content-addressed cache for immutable Git module sources.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ModuleCache {
    root: PathBuf,
}

impl ModuleCache {
    #[must_use]
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// Creates a cache using [`default_cache_root`].
    ///
    /// # Errors
    ///
    /// Returns an error when no safe platform cache directory is available.
    pub fn from_environment() -> Result<Self, String> {
        default_cache_root().map(Self::new)
    }

    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Resolves a Git selector to one full commit ID.
    ///
    /// With network disabled, a full revision selector is returned without
    /// invoking Git. Symbolic selectors require online resolution. Local fixture
    /// repositories are accepted only when `policy.allow_local_git` is true.
    ///
    /// # Errors
    ///
    /// Returns an error for invalid policy, repository, selector, Git failures,
    /// or an unavailable symbolic selector in offline mode.
    pub fn resolve_commit(
        &self,
        source: &GitSource,
        policy: &SourcePolicy,
    ) -> Result<String, String> {
        policy.validate()?;
        validate_subdirectory(source.subdirectory.as_deref())?;
        let repository = Repository::resolve(&source.repository, policy)?;
        let requested = selector_ref(&source.selector)?;

        if repository.is_network() && !policy.allow_network {
            return match &source.selector {
                GitSelector::Revision(commit) => normalize_commit(commit),
                GitSelector::Head | GitSelector::Tag(_) | GitSelector::Branch(_) => Err(
                    "offline mode cannot resolve a Git head, tag, or branch; use a locked commit"
                        .into(),
                ),
            };
        }

        let git_root = self.prepare_git_root()?;
        let temporary = TemporaryDirectory::create(&git_root, ".resolve")?;
        let bare = temporary.path().join("repository.git");
        git_init(&bare, true)?;
        git_fetch(&bare, &repository, &requested, GitFetchFilter::MetadataOnly)?;
        let commit = git_rev_parse(&bare, "FETCH_HEAD^{commit}")?;
        normalize_commit(&commit)
    }

    /// Returns a verified immutable source tree for one locked Git commit.
    ///
    /// The cache key covers normalized repository identity, commit, and package
    /// subdirectory. Existing entries are fully rehashed before use. Population
    /// is serialized per cache key across processes, staged below the cache root,
    /// and atomically renamed into place.
    ///
    /// Offline HTTPS access requires both an expected content hash and an
    /// already-populated valid cache entry. No Git process is started in that
    /// path.
    ///
    /// # Errors
    ///
    /// Returns an error for invalid input, a missing offline entry, Git failure,
    /// unsafe source content, policy-limit exhaustion, or cache corruption.
    #[allow(
        clippy::too_many_lines,
        reason = "cache verification and atomic publication share one fail-closed transaction"
    )]
    pub fn materialize_git(
        &self,
        source: &GitSource,
        locked_commit: &str,
        expected_content_hash: Option<&str>,
        policy: &SourcePolicy,
    ) -> Result<(PathBuf, TreeDigest), String> {
        policy.validate()?;
        let commit = normalize_commit(locked_commit)?;
        let subdirectory = normalize_subdirectory(source.subdirectory.as_deref())?;
        let expected_content_hash = expected_content_hash
            .map(validate_content_hash)
            .transpose()?;
        let repository = Repository::resolve(&source.repository, policy)?;

        if repository.is_network() && !policy.allow_network && expected_content_hash.is_none() {
            return Err("offline Git cache access requires the locked module content hash".into());
        }

        let git_root = self.prepare_git_root()?;
        let key = cache_identity(
            repository.identity(),
            &commit,
            subdirectory.as_deref().map(Path::new),
        );
        let destination = git_root.join(&key);
        if path_exists(&destination)? {
            return verify_cache_entry(
                &destination,
                repository.identity(),
                &commit,
                subdirectory.as_deref(),
                expected_content_hash.as_deref(),
                policy,
            );
        }

        let lock_path = git_root.join(format!("{POPULATION_LOCK_PREFIX}{key}"));
        let _population_lock = CachePopulationLock::acquire(&lock_path)?;
        if path_exists(&destination)? {
            return verify_cache_entry(
                &destination,
                repository.identity(),
                &commit,
                subdirectory.as_deref(),
                expected_content_hash.as_deref(),
                policy,
            );
        }

        if repository.is_network() && !policy.allow_network {
            return Err(format!(
                "offline Git cache entry for commit {commit} is unavailable"
            ));
        }

        let temporary = TemporaryDirectory::create(&git_root, ".populate")?;
        let checkout = temporary.path().join("checkout");
        git_init(&checkout, false)?;
        git_fetch(
            &checkout,
            &repository,
            &commit,
            GitFetchFilter::SourceLimit(policy.max_source_bytes),
        )?;
        let fetched_commit = normalize_commit(&git_rev_parse(&checkout, "FETCH_HEAD^{commit}")?)?;
        if fetched_commit != commit {
            return Err(format!(
                "Git repository resolved locked commit {commit} to unexpected commit {fetched_commit}"
            ));
        }
        validate_git_tree(&checkout, &commit, source.subdirectory.as_deref(), policy)?;
        git_checkout(&checkout, &commit)?;

        let package_root = source.subdirectory.as_deref().map_or_else(
            || checkout.clone(),
            |subdirectory| checkout.join(subdirectory),
        );
        let source_digest = hash_tree(&package_root, policy)?;
        if let Some(expected) = expected_content_hash.as_deref()
            && source_digest.sha256 != expected
        {
            return Err(format!(
                "Git source content hash mismatch: expected {expected}, found {}",
                source_digest.sha256
            ));
        }

        let staged_entry = temporary.path().join("entry");
        fs::create_dir(&staged_entry).map_err(|error| {
            format!(
                "cannot create staged Git cache entry {}: {error}",
                staged_entry.display()
            )
        })?;
        let staged_source = staged_entry.join(CACHE_SOURCE_DIRECTORY);
        copy_tree(&package_root, &staged_source)?;
        let staged_digest = hash_tree(&staged_source, policy)?;
        if staged_digest != source_digest {
            return Err("staged Git cache content changed while it was copied".into());
        }

        let metadata = CacheMetadata {
            schema: CACHE_SCHEMA_VERSION,
            repository: repository.identity().to_owned(),
            commit: commit.clone(),
            subdirectory: subdirectory.clone(),
            content_hash: staged_digest.sha256.clone(),
            files: staged_digest.files,
            bytes: staged_digest.bytes,
        };
        write_metadata(&staged_entry.join(CACHE_METADATA_FILE), &metadata)?;

        match fs::rename(&staged_entry, &destination) {
            Ok(()) => {}
            Err(rename_error) => {
                if !path_exists(&destination)? {
                    return Err(format!(
                        "cannot publish Git cache entry {}: {rename_error}",
                        destination.display()
                    ));
                }
            }
        }

        verify_cache_entry(
            &destination,
            repository.identity(),
            &commit,
            subdirectory.as_deref(),
            expected_content_hash.as_deref(),
            policy,
        )
    }

    fn prepare_git_root(&self) -> Result<PathBuf, String> {
        if !self.root.is_absolute() {
            return Err(format!(
                "module cache root {} must be an absolute path",
                self.root.display()
            ));
        }
        ensure_directory(&self.root, "module cache root")?;
        let git_root = self.root.join(GIT_CACHE_DIRECTORY);
        ensure_directory(&git_root, "Git module cache")?;
        Ok(git_root)
    }
}

#[derive(Clone, Debug)]
enum Repository {
    Network(String),
    Local { path: PathBuf, identity: String },
}

impl Repository {
    fn resolve(value: &str, policy: &SourcePolicy) -> Result<Self, String> {
        if value.contains("://") {
            return normalize_git_repository(value).map(Self::Network);
        }
        if !policy.allow_local_git {
            return Err("local Git repositories require source policy allow_local_git".into());
        }
        let declared = Path::new(value);
        let metadata = fs::symlink_metadata(declared).map_err(|error| {
            format!(
                "cannot inspect local Git repository {}: {error}",
                declared.display()
            )
        })?;
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err(format!(
                "local Git repository {} must be a non-symlink directory",
                declared.display()
            ));
        }
        let path = declared.canonicalize().map_err(|error| {
            format!(
                "cannot resolve local Git repository {}: {error}",
                declared.display()
            )
        })?;
        let portable = path
            .to_str()
            .ok_or_else(|| "local Git repository path must be UTF-8".to_owned())?
            .replace(std::path::MAIN_SEPARATOR, "/");
        Ok(Self::Local {
            path,
            identity: format!("local:{portable}"),
        })
    }

    fn identity(&self) -> &str {
        match self {
            Self::Network(repository) => repository,
            Self::Local { identity, .. } => identity,
        }
    }

    fn argument(&self) -> &OsStr {
        match self {
            Self::Network(repository) => OsStr::new(repository),
            Self::Local { path, .. } => path.as_os_str(),
        }
    }

    const fn is_network(&self) -> bool {
        matches!(self, Self::Network(_))
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct CacheMetadata {
    schema: u32,
    repository: String,
    commit: String,
    subdirectory: Option<String>,
    content_hash: String,
    files: usize,
    bytes: u64,
}

fn verify_cache_entry(
    entry: &Path,
    repository: &str,
    commit: &str,
    subdirectory: Option<&str>,
    expected_content_hash: Option<&str>,
    policy: &SourcePolicy,
) -> Result<(PathBuf, TreeDigest), String> {
    let metadata = fs::symlink_metadata(entry).map_err(|error| {
        format!(
            "cannot inspect Git cache entry {}: {error}",
            entry.display()
        )
    })?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(format!(
            "corrupt Git cache entry {} is not a non-symlink directory",
            entry.display()
        ));
    }
    validate_entry_layout(entry)?;
    let metadata_path = entry.join(CACHE_METADATA_FILE);
    let metadata = read_metadata(&metadata_path)?;
    if metadata.schema != CACHE_SCHEMA_VERSION
        || metadata.repository != repository
        || metadata.commit != commit
        || metadata.subdirectory.as_deref() != subdirectory
    {
        return Err(format!(
            "corrupt Git cache metadata does not match entry identity at {}",
            metadata_path.display()
        ));
    }
    validate_content_hash(&metadata.content_hash)?;
    let source = entry.join(CACHE_SOURCE_DIRECTORY);
    let digest = hash_tree(&source, policy)
        .map_err(|error| format!("corrupt Git cache entry {}: {error}", entry.display()))?;
    if digest.sha256 != metadata.content_hash
        || digest.files != metadata.files
        || digest.bytes != metadata.bytes
    {
        return Err(format!(
            "corrupt Git cache content does not match metadata at {}",
            entry.display()
        ));
    }
    if let Some(expected) = expected_content_hash
        && digest.sha256 != expected
    {
        return Err(format!(
            "Git cache content hash mismatch: expected {expected}, found {}",
            digest.sha256
        ));
    }
    Ok((source, digest))
}

fn validate_entry_layout(entry: &Path) -> Result<(), String> {
    let mut names = fs::read_dir(entry)
        .map_err(|error| format!("cannot read Git cache entry {}: {error}", entry.display()))?
        .map(|item| {
            item.map(|value| value.file_name()).map_err(|error| {
                format!("cannot read Git cache entry {}: {error}", entry.display())
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    names.sort();
    let expected = [
        OsString::from(CACHE_METADATA_FILE),
        OsString::from(CACHE_SOURCE_DIRECTORY),
    ];
    if names != expected {
        return Err(format!(
            "corrupt Git cache entry {} contains unexpected files",
            entry.display()
        ));
    }
    Ok(())
}

fn read_metadata(path: &Path) -> Result<CacheMetadata, String> {
    let metadata = fs::symlink_metadata(path).map_err(|error| {
        format!(
            "cannot inspect Git cache metadata {}: {error}",
            path.display()
        )
    })?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(format!(
            "Git cache metadata {} must be a regular non-symlink file",
            path.display()
        ));
    }
    let source = fs::read_to_string(path)
        .map_err(|error| format!("cannot read Git cache metadata {}: {error}", path.display()))?;
    toml::from_str(&source)
        .map_err(|error| format!("invalid Git cache metadata {}: {error}", path.display()))
}

fn write_metadata(path: &Path, metadata: &CacheMetadata) -> Result<(), String> {
    let source = toml::to_string(metadata)
        .map_err(|error| format!("cannot serialize Git cache metadata: {error}"))?;
    let mut file = fs::File::create(path).map_err(|error| {
        format!(
            "cannot create Git cache metadata {}: {error}",
            path.display()
        )
    })?;
    file.write_all(source.as_bytes()).map_err(|error| {
        format!(
            "cannot write Git cache metadata {}: {error}",
            path.display()
        )
    })?;
    file.sync_all()
        .map_err(|error| format!("cannot sync Git cache metadata {}: {error}", path.display()))
}

fn selector_ref(selector: &GitSelector) -> Result<String, String> {
    match selector {
        GitSelector::Head => Ok("HEAD".into()),
        GitSelector::Revision(commit) => normalize_commit(commit),
        GitSelector::Tag(tag) => {
            validate_git_ref(tag)?;
            Ok(format!("refs/tags/{tag}"))
        }
        GitSelector::Branch(branch) => {
            validate_git_ref(branch)?;
            Ok(format!("refs/heads/{branch}"))
        }
    }
}

fn normalize_commit(value: &str) -> Result<String, String> {
    if value.len() == 40 && value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        Ok(value.to_ascii_lowercase())
    } else {
        Err("locked Git commit must be a full 40-character hexadecimal object ID".into())
    }
}

fn validate_content_hash(value: &str) -> Result<String, String> {
    if value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        Ok(value.to_ascii_lowercase())
    } else {
        Err("locked Git content hash must be a 64-character hexadecimal SHA-256 value".into())
    }
}

fn validate_subdirectory(subdirectory: Option<&Path>) -> Result<(), String> {
    normalize_subdirectory(subdirectory).map(|_| ())
}

fn normalize_subdirectory(subdirectory: Option<&Path>) -> Result<Option<String>, String> {
    let Some(path) = subdirectory else {
        return Ok(None);
    };
    let raw = path
        .to_str()
        .ok_or_else(|| "Git package subdirectory must be UTF-8".to_owned())?;
    if raw.is_empty()
        || raw.starts_with('/')
        || raw.ends_with('/')
        || raw.contains(['\\', '%'])
        || raw
            .split('/')
            .any(|component| component.is_empty() || matches!(component, "." | ".."))
    {
        return Err("Git package subdirectory must be a non-empty relative path".into());
    }
    Ok(Some(raw.to_owned()))
}

fn validate_git_tree(
    repository: &Path,
    commit: &str,
    subdirectory: Option<&Path>,
    policy: &SourcePolicy,
) -> Result<(), String> {
    let output_limit = policy
        .max_source_files
        .checked_add(1)
        .and_then(|count| count.checked_mul(4_096))
        .ok_or_else(|| "Git tree inspection output limit overflowed".to_owned())?;
    let mut command = git_command(Some(repository));
    command.args(["ls-tree", "-r", "-z", "-l", "--full-tree", commit, "--"]);
    if let Some(subdirectory) = subdirectory {
        command.arg(subdirectory);
    }
    let output = run_git_output(&mut command, "inspect Git source tree", output_limit)?;
    let mut entries = 0_usize;
    let mut total_bytes = 0_u64;
    for record in output
        .split(|byte| *byte == 0)
        .filter(|record| !record.is_empty())
    {
        entries = entries
            .checked_add(1)
            .ok_or_else(|| "Git source entry count overflowed".to_owned())?;
        if entries > policy.max_source_files {
            return Err(format!(
                "Git source exceeds the configured {} file limit",
                policy.max_source_files
            ));
        }
        let header = record
            .split(|byte| *byte == b'\t')
            .next()
            .ok_or_else(|| "Git tree returned a malformed entry".to_owned())?;
        let fields = header
            .split(|byte| *byte == b' ')
            .filter(|field| !field.is_empty())
            .collect::<Vec<_>>();
        let mode = fields
            .first()
            .copied()
            .ok_or_else(|| "Git tree returned a malformed entry mode".to_owned())?;
        match mode {
            b"120000" => return Err("Git module source contains a disallowed symlink".into()),
            b"160000" => return Err("Git module source contains a disallowed submodule".into()),
            b"100644" | b"100755" => {
                let size = fields
                    .get(3)
                    .ok_or_else(|| "Git tree did not report a blob size".to_owned())?;
                let size = std::str::from_utf8(size)
                    .map_err(|_| "Git tree blob size is not UTF-8".to_owned())?
                    .parse::<u64>()
                    .map_err(|_| {
                        "Git source contains a blob unavailable under the source-size filter"
                            .to_owned()
                    })?;
                total_bytes = total_bytes
                    .checked_add(size)
                    .ok_or_else(|| "Git source byte count overflowed".to_owned())?;
                if total_bytes > policy.max_source_bytes {
                    return Err(format!(
                        "Git source exceeds the configured {} byte limit before checkout",
                        policy.max_source_bytes
                    ));
                }
            }
            _ => return Err("Git module source contains an unsupported tree entry".into()),
        }
    }
    Ok(())
}

fn git_init(path: &Path, bare: bool) -> Result<(), String> {
    let mut command = git_command(None);
    command.arg("init").arg("--quiet");
    if bare {
        command.arg("--bare");
    }
    command.arg(path);
    run_git(&mut command, "initialize temporary Git repository")
}

#[derive(Clone, Copy)]
enum GitFetchFilter {
    MetadataOnly,
    SourceLimit(u64),
}

fn git_fetch(
    repository: &Path,
    remote: &Repository,
    reference: &str,
    filter: GitFetchFilter,
) -> Result<(), String> {
    let mut command = git_command(Some(repository));
    if matches!(remote, Repository::Local { .. }) {
        command.args(["-c", "protocol.file.allow=always"]);
    }
    command.args(["fetch", "--quiet", "--force", "--no-tags", "--depth=1"]);
    match filter {
        GitFetchFilter::MetadataOnly => {
            command.arg("--filter=blob:none");
        }
        GitFetchFilter::SourceLimit(bytes) => {
            let limit = bytes.saturating_add(1);
            command.arg(format!("--filter=blob:limit={limit}"));
        }
    }
    command.arg("--");
    command.arg(remote.argument()).arg(reference);
    run_git(&mut command, "fetch Git module source")
}

fn git_rev_parse(repository: &Path, revision: &str) -> Result<String, String> {
    let mut command = git_command(Some(repository));
    command.args(["rev-parse", "--verify", "--end-of-options", revision]);
    let output = run_git_output(&mut command, "resolve Git commit", MAX_GIT_TEXT_OUTPUT)?;
    String::from_utf8(output)
        .map(|value| value.trim().to_owned())
        .map_err(|_| "Git commit output is not UTF-8".to_owned())
}

fn git_checkout(repository: &Path, commit: &str) -> Result<(), String> {
    let mut command = git_command(Some(repository));
    command.args(["checkout", "--quiet", "--detach", "--force", commit]);
    run_git(&mut command, "check out locked Git commit")
}

fn git_command(current_directory: Option<&Path>) -> Command {
    let mut command = Command::new("git");
    if let Some(current_directory) = current_directory {
        command.current_dir(current_directory);
    }
    for (name, _) in env::vars_os() {
        if name.to_string_lossy().starts_with("GIT_") {
            command.env_remove(name);
        }
    }
    command
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", null_device())
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "Never")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .arg("-c")
        .arg(format!("core.hooksPath={}", null_device()))
        .arg("-c")
        .arg("core.autocrlf=false")
        .arg("-c")
        .arg("core.fsmonitor=false")
        .arg("-c")
        .arg("credential.helper=")
        .arg("-c")
        .arg("protocol.allow=never")
        .arg("-c")
        .arg("protocol.https.allow=always");
    command
}

fn run_git(command: &mut Command, action: &str) -> Result<(), String> {
    let status = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|error| format!("cannot {action}: {error}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("cannot {action}: Git exited with {status}"))
    }
}

fn run_git_output(command: &mut Command, action: &str, limit: usize) -> Result<Vec<u8>, String> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("cannot {action}: {error}"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| format!("cannot {action}: Git stdout is unavailable"))?;
    let read_limit = u64::try_from(limit)
        .ok()
        .and_then(|value| value.checked_add(1))
        .ok_or_else(|| format!("cannot {action}: output limit overflowed"))?;
    let mut output = Vec::new();
    stdout
        .take(read_limit)
        .read_to_end(&mut output)
        .map_err(|error| format!("cannot {action}: {error}"))?;
    if output.len() > limit {
        let _ = child.kill();
        let _ = child.wait();
        return Err(format!(
            "cannot {action}: Git output exceeded {limit} bytes"
        ));
    }
    let status = child
        .wait()
        .map_err(|error| format!("cannot {action}: {error}"))?;
    if status.success() {
        Ok(output)
    } else {
        Err(format!("cannot {action}: Git exited with {status}"))
    }
}

fn copy_tree(source: &Path, destination: &Path) -> Result<(), String> {
    let metadata = fs::symlink_metadata(source)
        .map_err(|error| format!("cannot inspect Git source {}: {error}", source.display()))?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(format!(
            "Git package source {} must be a non-symlink directory",
            source.display()
        ));
    }
    fs::create_dir(destination).map_err(|error| {
        format!(
            "cannot create staged Git source {}: {error}",
            destination.display()
        )
    })?;
    let mut entries = fs::read_dir(source)
        .map_err(|error| format!("cannot read Git source {}: {error}", source.display()))?
        .map(|entry| {
            entry
                .map(|value| value.path())
                .map_err(|error| format!("cannot read Git source {}: {error}", source.display()))
        })
        .collect::<Result<Vec<_>, _>>()?;
    entries.sort();
    for path in entries {
        let metadata = fs::symlink_metadata(&path)
            .map_err(|error| format!("cannot inspect Git source {}: {error}", path.display()))?;
        if metadata.file_type().is_symlink() {
            return Err(format!(
                "Git module source contains disallowed symlink {}",
                path.display()
            ));
        }
        let name = path
            .file_name()
            .ok_or_else(|| format!("Git source path {} has no file name", path.display()))?;
        let target = destination.join(name);
        if metadata.is_dir() {
            if name
                .to_str()
                .is_some_and(|name| EXCLUDED_DIRECTORIES.contains(&name))
            {
                continue;
            }
            copy_tree(&path, &target)?;
        } else if metadata.is_file() {
            fs::copy(&path, &target).map_err(|error| {
                format!(
                    "cannot copy Git source {} to {}: {error}",
                    path.display(),
                    target.display()
                )
            })?;
        } else {
            return Err(format!(
                "Git source entry {} is not a regular file or directory",
                path.display()
            ));
        }
    }
    Ok(())
}

fn ensure_directory(path: &Path, label: &str) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => Err(format!(
            "{label} {} must be a non-symlink directory",
            path.display()
        )),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            fs::create_dir_all(path)
                .map_err(|error| format!("cannot create {label} {}: {error}", path.display()))?;
            let metadata = fs::symlink_metadata(path)
                .map_err(|error| format!("cannot inspect {label} {}: {error}", path.display()))?;
            if metadata.file_type().is_symlink() || !metadata.is_dir() {
                Err(format!(
                    "{label} {} must be a non-symlink directory",
                    path.display()
                ))
            } else {
                Ok(())
            }
        }
        Err(error) => Err(format!(
            "cannot inspect {label} {}: {error}",
            path.display()
        )),
    }
}

fn path_exists(path: &Path) -> Result<bool, String> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(format!("cannot inspect {}: {error}", path.display())),
    }
}

/// Holds an exclusive, cross-process population lock for one cache identity.
///
/// Lock files remain in the cache so waiters always synchronize on the same
/// inode; removing one after unlock would allow a new waiter to lock a different
/// file while an earlier waiter still holds the unlinked one.
struct CachePopulationLock {
    _file: fs::File,
}

impl CachePopulationLock {
    fn acquire(path: &Path) -> Result<Self, String> {
        let file = match fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(path)
        {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                let metadata = fs::symlink_metadata(path).map_err(|error| {
                    format!(
                        "cannot inspect Git cache population lock {}: {error}",
                        path.display()
                    )
                })?;
                if metadata.file_type().is_symlink() || !metadata.is_file() {
                    return Err(format!(
                        "Git cache population lock {} must be a regular non-symlink file",
                        path.display()
                    ));
                }
                fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open(path)
                    .map_err(|error| {
                        format!(
                            "cannot open Git cache population lock {}: {error}",
                            path.display()
                        )
                    })?
            }
            Err(error) => {
                return Err(format!(
                    "cannot create Git cache population lock {}: {error}",
                    path.display()
                ));
            }
        };
        file.lock().map_err(|error| {
            format!(
                "cannot acquire Git cache population lock {}: {error}",
                path.display()
            )
        })?;

        let opened = file.metadata().map_err(|error| {
            format!(
                "cannot inspect Git cache population lock {}: {error}",
                path.display()
            )
        })?;
        let current = fs::symlink_metadata(path).map_err(|error| {
            format!(
                "cannot reinspect Git cache population lock {}: {error}",
                path.display()
            )
        })?;
        if current.file_type().is_symlink()
            || !opened.is_file()
            || !current.is_file()
            || !same_file_identity(&opened, &current)
        {
            return Err(format!(
                "Git cache population lock {} must be a regular non-symlink file",
                path.display()
            ));
        }
        Ok(Self { _file: file })
    }
}

#[cfg(unix)]
fn same_file_identity(left: &fs::Metadata, right: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt as _;

    left.dev() == right.dev() && left.ino() == right.ino()
}

#[cfg(target_os = "windows")]
fn same_file_identity(left: &fs::Metadata, right: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt as _;

    match (
        left.volume_serial_number(),
        left.file_index(),
        right.volume_serial_number(),
        right.file_index(),
    ) {
        (Some(left_volume), Some(left_index), Some(right_volume), Some(right_index)) => {
            left_volume == right_volume && left_index == right_index
        }
        _ => false,
    }
}

#[cfg(not(any(unix, target_os = "windows")))]
fn same_file_identity(_left: &fs::Metadata, _right: &fs::Metadata) -> bool {
    true
}

struct TemporaryDirectory {
    path: PathBuf,
}

impl TemporaryDirectory {
    fn create(parent: &Path, prefix: &str) -> Result<Self, String> {
        for _ in 0..128 {
            let id = NEXT_TEMPORARY_ID.fetch_add(1, Ordering::Relaxed);
            let path = parent.join(format!("{prefix}-{}-{id}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self { path }),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => {
                    return Err(format!(
                        "cannot create temporary Git cache directory {}: {error}",
                        path.display()
                    ));
                }
            }
        }
        Err("cannot allocate a unique temporary Git cache directory".into())
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TemporaryDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn environment_path(name: &str) -> Option<PathBuf> {
    let value = env::var_os(name)?;
    if value.is_empty() {
        return None;
    }
    Some(PathBuf::from(value))
}

fn absolute_cache_root(base: &Path, variable: &str) -> Result<PathBuf, String> {
    if !base.is_absolute() {
        return Err(format!("{variable} must be an absolute path"));
    }
    Ok(base.join(CACHE_NAMESPACE))
}

#[cfg(target_os = "windows")]
fn platform_cache_root() -> Result<PathBuf, String> {
    let base = environment_path("LOCALAPPDATA")
        .ok_or_else(|| "LOCALAPPDATA is required when XDG_CACHE_HOME is not set".to_owned())?;
    absolute_cache_root(&base, "LOCALAPPDATA")
}

#[cfg(target_os = "macos")]
fn platform_cache_root() -> Result<PathBuf, String> {
    let home = environment_path("HOME")
        .ok_or_else(|| "HOME is required when XDG_CACHE_HOME is not set".to_owned())?;
    if !home.is_absolute() {
        return Err("HOME must be an absolute path".into());
    }
    Ok(home.join("Library").join("Caches").join(CACHE_NAMESPACE))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn platform_cache_root() -> Result<PathBuf, String> {
    let home = environment_path("HOME")
        .ok_or_else(|| "HOME is required when XDG_CACHE_HOME is not set".to_owned())?;
    if !home.is_absolute() {
        return Err("HOME must be an absolute path".into());
    }
    Ok(home.join(".cache").join(CACHE_NAMESPACE))
}

#[cfg(not(any(unix, target_os = "windows")))]
fn platform_cache_root() -> Result<PathBuf, String> {
    Err("this platform requires an absolute XDG_CACHE_HOME".into())
}

#[cfg(target_os = "windows")]
const fn null_device() -> &'static str {
    "NUL"
}

#[cfg(not(target_os = "windows"))]
const fn null_device() -> &'static str {
    "/dev/null"
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_fixture_git(repository: &Path, arguments: &[&str]) -> String {
        let mut command = git_command(Some(repository));
        command.args(arguments);
        let output = run_git_output(&mut command, "prepare Git fixture", MAX_GIT_TEXT_OUTPUT)
            .expect("fixture Git command");
        String::from_utf8(output).unwrap().trim().to_owned()
    }

    fn fixture_repository() -> (tempfile::TempDir, String) {
        let temporary = tempfile::tempdir().unwrap();
        git_init(temporary.path(), false).unwrap();
        run_fixture_git(temporary.path(), &["config", "user.name", "custom-os test"]);
        run_fixture_git(
            temporary.path(),
            &["config", "user.email", "test@example.invalid"],
        );
        fs::create_dir(temporary.path().join("module")).unwrap();
        fs::write(
            temporary.path().join("module/Cargo.toml"),
            "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        fs::write(
            temporary.path().join("module/lib.rs"),
            "pub fn fixture() {}\n",
        )
        .unwrap();
        run_fixture_git(temporary.path(), &["add", "module"]);
        run_fixture_git(temporary.path(), &["commit", "--quiet", "-m", "fixture"]);
        let commit = run_fixture_git(temporary.path(), &["rev-parse", "HEAD"]);
        (temporary, commit)
    }

    fn local_source(repository: &Path, commit: &str) -> GitSource {
        GitSource {
            repository: repository.to_string_lossy().into_owned(),
            selector: GitSelector::Revision(commit.to_owned()),
            subdirectory: Some(PathBuf::from("module")),
        }
    }

    fn local_policy() -> SourcePolicy {
        SourcePolicy {
            allow_local_git: true,
            ..SourcePolicy::default()
        }
    }

    #[test]
    fn validates_cache_root_and_portable_subdirectory_syntax() {
        let base = tempfile::tempdir().unwrap();
        assert_eq!(
            absolute_cache_root(base.path(), "test").unwrap(),
            base.path().join("custom-os")
        );
        assert!(absolute_cache_root(Path::new("relative"), "test").is_err());
        assert_eq!(
            normalize_subdirectory(Some(Path::new("nested/module"))).unwrap(),
            Some("nested/module".into())
        );
        assert!(normalize_subdirectory(Some(Path::new("nested//module"))).is_err());
        assert!(normalize_subdirectory(Some(Path::new("nested\\module"))).is_err());
    }

    #[test]
    fn parser_and_fetch_use_the_same_git_ref_rules() {
        for invalid in ["-release", "topic/release.lock", "topic/release.LOCK", "@"] {
            assert!(selector_ref(&GitSelector::Tag(invalid.into())).is_err());
            assert!(selector_ref(&GitSelector::Branch(invalid.into())).is_err());
        }
        assert_eq!(
            selector_ref(&GitSelector::Branch("topic/release".into())).unwrap(),
            "refs/heads/topic/release"
        );
    }

    #[test]
    fn cache_population_lock_is_exclusive_per_key() {
        let temporary = tempfile::tempdir().unwrap();
        let path = temporary.path().join("lock");
        let first = CachePopulationLock::acquire(&path).unwrap();
        let contender = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();

        assert!(matches!(
            contender.try_lock(),
            Err(fs::TryLockError::WouldBlock)
        ));
        drop(first);
        contender.lock().unwrap();
    }

    #[test]
    fn local_fixture_populates_and_reuses_verified_cache() {
        let (repository, commit) = fixture_repository();
        let cache_root = tempfile::tempdir().unwrap();
        let cache = ModuleCache::new(cache_root.path());
        let source = local_source(repository.path(), &commit);
        let policy = local_policy();

        assert_eq!(cache.resolve_commit(&source, &policy).unwrap(), commit);
        let (first_path, first_digest) = cache
            .materialize_git(&source, &commit, None, &policy)
            .unwrap();
        let (second_path, second_digest) = cache
            .materialize_git(&source, &commit, Some(&first_digest.sha256), &policy)
            .unwrap();
        assert_eq!(first_path, second_path);
        assert_eq!(first_digest, second_digest);
        assert!(first_path.join("Cargo.toml").is_file());
    }

    #[test]
    fn resolves_head_branch_tag_and_revision_to_full_commit() {
        let (repository, commit) = fixture_repository();
        let branch = run_fixture_git(repository.path(), &["symbolic-ref", "--short", "HEAD"]);
        run_fixture_git(
            repository.path(),
            &["tag", "--annotate", "--message", "fixture tag", "v1"],
        );
        let cache_root = tempfile::tempdir().unwrap();
        let cache = ModuleCache::new(cache_root.path());
        let policy = local_policy();
        for selector in [
            GitSelector::Head,
            GitSelector::Branch(branch),
            GitSelector::Tag("v1".into()),
            GitSelector::Revision(commit.clone()),
        ] {
            let source = GitSource {
                repository: repository.path().to_string_lossy().into_owned(),
                selector,
                subdirectory: Some(PathBuf::from("module")),
            };
            assert_eq!(cache.resolve_commit(&source, &policy).unwrap(), commit);
        }
    }

    #[test]
    fn rejects_local_fixture_without_explicit_policy() {
        let (repository, commit) = fixture_repository();
        let cache = ModuleCache::new(tempfile::tempdir().unwrap().path());
        let source = local_source(repository.path(), &commit);
        assert!(
            cache
                .resolve_commit(&source, &SourcePolicy::default())
                .unwrap_err()
                .contains("allow_local_git")
        );
    }

    #[test]
    fn detects_cached_source_corruption() {
        let (repository, commit) = fixture_repository();
        let cache_root = tempfile::tempdir().unwrap();
        let cache = ModuleCache::new(cache_root.path());
        let source = local_source(repository.path(), &commit);
        let policy = local_policy();
        let (path, digest) = cache
            .materialize_git(&source, &commit, None, &policy)
            .unwrap();
        fs::write(path.join("lib.rs"), "corrupt\n").unwrap();

        assert!(
            cache
                .materialize_git(&source, &commit, Some(&digest.sha256), &policy)
                .unwrap_err()
                .contains("corrupt")
        );
    }

    #[test]
    fn enforces_hash_tree_source_bounds_during_population() {
        let (repository, commit) = fixture_repository();
        let cache_root = tempfile::tempdir().unwrap();
        let cache = ModuleCache::new(cache_root.path());
        let source = local_source(repository.path(), &commit);
        let policy = SourcePolicy {
            allow_local_git: true,
            max_source_bytes: 1,
            ..SourcePolicy::default()
        };

        assert!(
            cache
                .materialize_git(&source, &commit, None, &policy)
                .unwrap_err()
                .contains("byte limit")
        );
    }

    #[test]
    fn rejects_git_lfs_pointer_in_materialized_source() {
        let (repository, _) = fixture_repository();
        fs::write(
            repository.path().join("module/model.bin"),
            concat!(
                "version https://git-lfs.github.com/spec/v1\n",
                "oid sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\n",
                "size 123456\n",
            ),
        )
        .unwrap();
        run_fixture_git(repository.path(), &["add", "module/model.bin"]);
        run_fixture_git(
            repository.path(),
            &["commit", "--quiet", "-m", "LFS pointer"],
        );
        let commit = run_fixture_git(repository.path(), &["rev-parse", "HEAD"]);
        let source = local_source(repository.path(), &commit);
        let cache_root = tempfile::tempdir().unwrap();
        let cache = ModuleCache::new(cache_root.path());

        let error = cache
            .materialize_git(&source, &commit, None, &local_policy())
            .unwrap_err();

        assert!(error.contains("Git LFS pointer file"));
        assert!(error.contains("model.bin"));
    }

    #[test]
    fn offline_https_requires_hash_and_existing_verified_entry() {
        let commit = "a".repeat(40);
        let source = GitSource {
            repository: "https://example.invalid/owner/module".into(),
            selector: GitSelector::Revision(commit.clone()),
            subdirectory: None,
        };
        let policy = SourcePolicy {
            allow_network: false,
            ..SourcePolicy::default()
        };
        let cache_root = tempfile::tempdir().unwrap();
        let cache = ModuleCache::new(cache_root.path());

        assert_eq!(cache.resolve_commit(&source, &policy).unwrap(), commit);
        assert!(
            cache
                .materialize_git(&source, &commit, None, &policy)
                .unwrap_err()
                .contains("requires the locked module content hash")
        );
        assert!(
            cache
                .materialize_git(&source, &commit, Some(&"b".repeat(64)), &policy)
                .unwrap_err()
                .contains("unavailable")
        );
    }

    #[test]
    fn concurrent_population_accepts_the_verified_winner() {
        let (repository, commit) = fixture_repository();
        let cache_root = tempfile::tempdir().unwrap();
        let cache = ModuleCache::new(cache_root.path());
        let source = local_source(repository.path(), &commit);
        let policy = local_policy();
        let first_cache = cache.clone();
        let first_source = source.clone();
        let first_commit = commit.clone();
        let first_policy = policy.clone();
        let first = std::thread::spawn(move || {
            first_cache.materialize_git(&first_source, &first_commit, None, &first_policy)
        });
        let second = cache.materialize_git(&source, &commit, None, &policy);
        let first = first.join().unwrap().unwrap();
        let second = second.unwrap();
        assert_eq!(first, second);
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlink_in_git_tree() {
        use std::os::unix::fs::symlink;

        let (repository, _) = fixture_repository();
        symlink("lib.rs", repository.path().join("module/link.rs")).unwrap();
        run_fixture_git(repository.path(), &["add", "module/link.rs"]);
        run_fixture_git(repository.path(), &["commit", "--quiet", "-m", "symlink"]);
        let commit = run_fixture_git(repository.path(), &["rev-parse", "HEAD"]);
        let source = local_source(repository.path(), &commit);
        let cache_root = tempfile::tempdir().unwrap();
        let cache = ModuleCache::new(cache_root.path());

        assert!(
            cache
                .materialize_git(&source, &commit, None, &local_policy())
                .unwrap_err()
                .contains("symlink")
        );
    }

    #[test]
    fn rejects_gitlink_submodule_entry() {
        let (repository, parent_commit) = fixture_repository();
        run_fixture_git(
            repository.path(),
            &[
                "update-index",
                "--add",
                "--cacheinfo",
                &format!("160000,{parent_commit},module/vendor"),
            ],
        );
        run_fixture_git(repository.path(), &["commit", "--quiet", "-m", "gitlink"]);
        let commit = run_fixture_git(repository.path(), &["rev-parse", "HEAD"]);
        let source = local_source(repository.path(), &commit);
        let cache_root = tempfile::tempdir().unwrap();
        let cache = ModuleCache::new(cache_root.path());

        assert!(
            cache
                .materialize_git(&source, &commit, None, &local_policy())
                .unwrap_err()
                .contains("submodule")
        );
    }
}
