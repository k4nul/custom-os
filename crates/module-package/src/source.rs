use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{SourcePolicy, TreeDigest, hash_tree};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum InstallSource {
    BuiltIn(String),
    Path(PathSource),
    Git(GitSource),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PathSource {
    pub declared: PathBuf,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResolvedPathSource {
    pub root: PathBuf,
    pub lock_path: PathBuf,
    pub digest: TreeDigest,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", tag = "kind", content = "value")]
pub enum GitSelector {
    Head,
    Revision(String),
    Tag(String),
    Branch(String),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GitSource {
    pub repository: String,
    pub selector: GitSelector,
    pub subdirectory: Option<PathBuf>,
}

/// Parses a built-in name, local path, or `git+https://` install source.
///
/// Git query parameters support exactly one of `tag`, `branch`, or `rev`, plus
/// an optional `subdir`. A bare fragment is a tag selector.
///
/// # Errors
///
/// Returns an error for ambiguous selectors, unsafe paths, malformed names, or
/// unsupported Git protocols.
pub fn parse_install_source(value: &str) -> Result<InstallSource, String> {
    let value = value.trim();
    if value.is_empty() {
        return Err("module source cannot be empty".into());
    }
    if value.starts_with("git+") {
        return parse_git_source(value).map(InstallSource::Git);
    }
    let path = Path::new(value);
    if path.is_absolute() || value.starts_with('.') || value.contains('/') || value.contains('\\') {
        return Ok(InstallSource::Path(PathSource {
            declared: path.to_path_buf(),
        }));
    }
    validate_module_name(value)?;
    Ok(InstallSource::BuiltIn(value.to_owned()))
}

/// Canonicalizes and verifies a local path source without modifying it.
///
/// The canonical absolute root is used only while building. The returned lock
/// path is lexical and relative to the canonical project root so host-specific
/// absolute paths never enter `custom-os.lock`.
///
/// # Errors
///
/// Returns an error for symlink roots, missing package files, non-portable
/// paths, dirty Git worktrees forbidden by policy, or unsafe source contents.
pub fn resolve_path_source(
    project_root: &Path,
    source: &PathSource,
    policy: &SourcePolicy,
) -> Result<ResolvedPathSource, String> {
    policy.validate()?;
    let project_root = canonical_directory(project_root, "project root")?;
    let candidate = if source.declared.is_absolute() {
        source.declared.clone()
    } else {
        project_root.join(&source.declared)
    };
    reject_symlink_components(
        if source.declared.is_absolute() {
            Path::new("")
        } else {
            &project_root
        },
        &source.declared,
    )?;
    let root = canonical_directory(&candidate, "module source")?;
    require_regular_file(&root.join("custom-os-module.toml"), "module manifest")?;
    require_regular_file(&root.join("Cargo.toml"), "Cargo manifest")?;
    if !policy.allow_dirty_paths {
        reject_dirty_git_source(&root)?;
    }
    let digest = hash_tree(&root, policy)?;
    let lock_path = relative_path(&project_root, &root)?;
    Ok(ResolvedPathSource {
        root,
        lock_path,
        digest,
    })
}

fn reject_symlink_components(base: &Path, declared: &Path) -> Result<(), String> {
    let mut current = base.to_path_buf();
    for component in declared.components() {
        match component {
            Component::Prefix(_) | Component::RootDir => current.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                current.pop();
            }
            Component::Normal(value) => {
                current.push(value);
                match fs::symlink_metadata(&current) {
                    Ok(metadata) if metadata.file_type().is_symlink() => {
                        return Err(format!(
                            "module source path traverses disallowed symlink {}",
                            current.display()
                        ));
                    }
                    Ok(_) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => {
                        return Err(format!(
                            "cannot inspect module source component {}: {error}",
                            current.display()
                        ));
                    }
                }
            }
        }
    }
    Ok(())
}

fn canonical_directory(path: &Path, label: &str) -> Result<PathBuf, String> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| format!("cannot inspect {label} {}: {error}", path.display()))?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(format!(
            "{label} {} must be a non-symlink directory",
            path.display()
        ));
    }
    fs::canonicalize(path)
        .map_err(|error| format!("cannot canonicalize {label} {}: {error}", path.display()))
}

fn require_regular_file(path: &Path, label: &str) -> Result<(), String> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| format!("cannot inspect {label} {}: {error}", path.display()))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(format!(
            "{label} {} must be a regular non-symlink file",
            path.display()
        ));
    }
    Ok(())
}

fn reject_dirty_git_source(root: &Path) -> Result<(), String> {
    let mut command = Command::new("git");
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("GIT_") {
            command.env_remove(name);
        }
    }
    let output = command
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "credential.helper=",
            "-C",
            root.to_str()
                .ok_or_else(|| format!("module source {} is not UTF-8", root.display()))?,
            "status",
            "--porcelain=v1",
            "--untracked-files=all",
            "--ignored=matching",
            "--",
            ".",
        ])
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", null_device())
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .map_err(|error| format!("cannot inspect module Git state: {error}"))?;
    if output.status.success() {
        if output.stdout.is_empty() {
            Ok(())
        } else {
            Err(format!(
                "local module source {} has uncommitted, untracked, or ignored files; permit dirty paths explicitly for development",
                root.display()
            ))
        }
    } else if output.status.code() == Some(128) {
        Ok(())
    } else {
        Err(format!(
            "cannot inspect local module Git state: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

#[cfg(target_os = "windows")]
const fn null_device() -> &'static str {
    "NUL"
}

#[cfg(not(target_os = "windows"))]
const fn null_device() -> &'static str {
    "/dev/null"
}

fn relative_path(from: &Path, to: &Path) -> Result<PathBuf, String> {
    let from_components = from.components().collect::<Vec<_>>();
    let to_components = to.components().collect::<Vec<_>>();
    let shared = from_components
        .iter()
        .zip(&to_components)
        .take_while(|(left, right)| left == right)
        .count();
    if shared == 0 {
        return Err("project and module source do not share a portable filesystem root".into());
    }
    let mut relative = PathBuf::new();
    for _ in shared..from_components.len() {
        relative.push("..");
    }
    for component in &to_components[shared..] {
        match component {
            Component::Normal(value) if value.to_str().is_some() => relative.push(value),
            _ => return Err("module source path is not portable UTF-8".into()),
        }
    }
    if relative.as_os_str().is_empty() {
        return Err("the project root cannot also be the external module root".into());
    }
    Ok(relative)
}

fn parse_git_source(value: &str) -> Result<GitSource, String> {
    let specification = value
        .strip_prefix("git+")
        .expect("caller checked Git prefix");
    let (without_fragment, fragment) = specification
        .split_once('#')
        .map_or((specification, None), |(base, selector)| {
            (base, Some(selector))
        });
    if fragment.is_some_and(str::is_empty) {
        return Err("Git tag fragment cannot be empty".into());
    }
    if fragment.is_some_and(|selector| selector.contains('#')) {
        return Err("Git source cannot contain more than one fragment".into());
    }
    let (repository, query) = without_fragment
        .split_once('?')
        .map_or((without_fragment, None), |(base, query)| {
            (base, Some(query))
        });
    let repository = normalize_git_repository(repository)?;

    let mut selector = fragment.map(|tag| GitSelector::Tag(tag.to_owned()));
    let mut subdirectory = None;
    if let Some(query) = query {
        if query.is_empty() {
            return Err("Git source query cannot be empty".into());
        }
        for pair in query.split('&') {
            let (key, raw) = pair
                .split_once('=')
                .ok_or_else(|| format!("Git source parameter `{pair}` must use key=value"))?;
            if raw.is_empty() {
                return Err(format!("Git source parameter `{key}` cannot be empty"));
            }
            match key {
                "tag" => set_selector(&mut selector, GitSelector::Tag(raw.to_owned()))?,
                "branch" => set_selector(&mut selector, GitSelector::Branch(raw.to_owned()))?,
                "rev" => set_selector(&mut selector, GitSelector::Revision(raw.to_owned()))?,
                "subdir" => {
                    if subdirectory.is_some() {
                        return Err("Git source cannot repeat `subdir`".into());
                    }
                    let path = PathBuf::from(raw);
                    validate_package_subdirectory(&path)?;
                    subdirectory = Some(path);
                }
                _ => {
                    return Err(format!(
                        "unsupported Git source parameter `{key}`; expected tag, branch, rev, or subdir"
                    ));
                }
            }
        }
    }
    let selector = selector.unwrap_or(GitSelector::Head);
    validate_selector(&selector)?;
    Ok(GitSource {
        repository,
        selector,
        subdirectory,
    })
}

fn set_selector(slot: &mut Option<GitSelector>, value: GitSelector) -> Result<(), String> {
    if slot.replace(value).is_some() {
        return Err(
            "Git source must declare exactly one tag, branch, revision, or fragment".into(),
        );
    }
    Ok(())
}

fn validate_selector(selector: &GitSelector) -> Result<(), String> {
    match selector {
        GitSelector::Head => Ok(()),
        GitSelector::Revision(revision) => {
            if revision.len() == 40 && revision.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                Ok(())
            } else {
                Err("Git revision must be a full 40-character hexadecimal commit ID".into())
            }
        }
        GitSelector::Tag(value) | GitSelector::Branch(value) => validate_git_ref(value),
    }
}

pub(crate) fn validate_git_ref(value: &str) -> Result<(), String> {
    let invalid = value.is_empty()
        || value.len() > 255
        || value == "@"
        || value.starts_with(['.', '/', '-'])
        || value.ends_with('.')
        || value.ends_with('/')
        || value.contains("..")
        || value.contains("@{")
        || value.contains("//")
        || value.split('/').any(|component| {
            component.starts_with('.')
                || Path::new(component)
                    .extension()
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("lock"))
        })
        || value.bytes().any(|byte| {
            byte.is_ascii_control()
                || byte.is_ascii_whitespace()
                || matches!(byte, b'~' | b'^' | b':' | b'?' | b'*' | b'[' | b'\\')
        });
    if invalid {
        Err(format!(
            "Git ref `{value}` is not a safe branch or tag name"
        ))
    } else {
        Ok(())
    }
}

/// Normalizes and validates a network Git repository identity.
///
/// HTTPS is the only network protocol accepted. Credentials, query strings,
/// fragments, traversal, and local protocols are rejected.
///
/// # Errors
///
/// Returns an error when the repository does not meet the safe network-source
/// contract.
pub fn normalize_git_repository(value: &str) -> Result<String, String> {
    let (scheme, remainder) = value
        .split_once("://")
        .ok_or_else(|| "Git repository must be an https:// URL".to_owned())?;
    if !scheme.eq_ignore_ascii_case("https") {
        return Err(format!(
            "unsupported Git protocol `{scheme}`; only https is allowed"
        ));
    }
    if remainder.contains('?') || remainder.contains('#') {
        return Err(
            "Git repository URL query and fragment must use the module source syntax".into(),
        );
    }
    let (authority, path) = remainder
        .split_once('/')
        .ok_or_else(|| "Git repository URL must include a repository path".to_owned())?;
    if !valid_https_authority(authority) {
        return Err("Git repository authority must not contain credentials or whitespace".into());
    }
    validate_repository_path(path)?;
    let trimmed_path = path.trim_end_matches('/');
    let normalized_path = trimmed_path.strip_suffix(".git").unwrap_or(trimmed_path);
    if normalized_path.is_empty() {
        return Err("Git repository path cannot be empty".into());
    }
    Ok(format!(
        "https://{}/{}",
        authority.to_ascii_lowercase(),
        normalized_path
    ))
}

fn validate_repository_path(path: &str) -> Result<(), String> {
    if path.is_empty()
        || path.len() > 1_024
        || path.starts_with('/')
        || path
            .split('/')
            .any(|part| part.is_empty() || matches!(part, "." | ".."))
        || path.bytes().any(|byte| {
            byte.is_ascii_control()
                || byte.is_ascii_whitespace()
                || matches!(byte, b'\\' | b'?' | b'#' | b'%')
        })
    {
        return Err("Git repository path is malformed or unsafe".into());
    }
    Ok(())
}

fn valid_https_authority(authority: &str) -> bool {
    if authority.is_empty() || authority.contains('@') {
        return false;
    }
    let (host, port) = authority
        .rsplit_once(':')
        .map_or((authority, None), |(host, port)| (host, Some(port)));
    let labels = host.split('.').collect::<Vec<_>>();
    labels.len() >= 2
        && labels.iter().all(|label| {
            !label.is_empty()
                && label
                    .as_bytes()
                    .first()
                    .is_some_and(u8::is_ascii_alphanumeric)
                && label
                    .as_bytes()
                    .last()
                    .is_some_and(u8::is_ascii_alphanumeric)
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
        && port.is_none_or(|port| {
            !port.is_empty()
                && port.bytes().all(|byte| byte.is_ascii_digit())
                && port.parse::<u16>().is_ok_and(|value| value != 0)
        })
}

fn validate_package_subdirectory(path: &Path) -> Result<(), String> {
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
    Ok(())
}

fn validate_module_name(name: &str) -> Result<(), String> {
    let valid = !name.is_empty()
        && name.len() <= 64
        && name.as_bytes()[0].is_ascii_alphanumeric()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-');
    if valid {
        Ok(())
    } else {
        Err(format!(
            "built-in module name `{name}` must use lowercase ASCII letters, digits, and hyphens"
        ))
    }
}

/// Returns the deterministic cache key for one immutable Git package source.
#[must_use]
pub fn cache_identity(repository: &str, commit: &str, subdirectory: Option<&Path>) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"custom-os-module-cache-v2\0");
    hasher.update(repository.as_bytes());
    hasher.update(b"\0");
    hasher.update(commit.as_bytes());
    hasher.update(b"\0");
    if let Some(subdirectory) = subdirectory {
        hasher.update(subdirectory.as_os_str().as_encoded_bytes());
    }
    format!("{:x}", hasher.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_fixture_git(repository: &Path, arguments: &[&str]) {
        let status = Command::new("git")
            .arg("-C")
            .arg(repository)
            .args(arguments)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", null_device())
            .status()
            .expect("fixture Git command");
        assert!(status.success());
    }

    #[test]
    fn parses_builtin_path_and_git_sources() {
        assert_eq!(
            parse_install_source("serial").unwrap(),
            InstallSource::BuiltIn("serial".into())
        );
        assert!(matches!(
            parse_install_source("../greeting").unwrap(),
            InstallSource::Path(_)
        ));
        assert_eq!(
            parse_install_source(
                "git+https://GitHub.COM/example/greeting.git?branch=main&subdir=module"
            )
            .unwrap(),
            InstallSource::Git(GitSource {
                repository: "https://github.com/example/greeting".into(),
                selector: GitSelector::Branch("main".into()),
                subdirectory: Some(PathBuf::from("module")),
            })
        );
        assert_eq!(
            parse_install_source("git+https://github.com/example/greeting.git#v0.1.0").unwrap(),
            InstallSource::Git(GitSource {
                repository: "https://github.com/example/greeting".into(),
                selector: GitSelector::Tag("v0.1.0".into()),
                subdirectory: None,
            })
        );
    }

    #[test]
    fn rejects_credentials_protocols_and_ambiguous_selectors() {
        assert!(parse_install_source("git+file:///tmp/repo#v1").is_err());
        assert!(
            parse_install_source("git+https://token@example.com/repo#v1")
                .unwrap_err()
                .contains("credentials")
        );
        assert!(parse_install_source("git+https://example.com/repo?branch=main&tag=v1").is_err());
        assert!(parse_install_source("git+https://example.com/repo?rev=abc").is_err());
        assert!(parse_install_source("git+https://example.com/repo?subdir=../escape").is_err());
        assert!(parse_install_source("git+https://example.com/repo?subdir=a%2fb").is_err());
        assert!(parse_install_source("git+https://example..com/repo#v1").is_err());
        assert!(parse_install_source("git+https://example.com/repo#v1#v2").is_err());
        assert!(parse_install_source("git+https://example.com/repo#foo.lock").is_err());
        assert!(parse_install_source("git+https://example.com/repo#-release").is_err());
        assert!(
            parse_install_source("git+https://example.com/repo?branch=topic/release.LOCK").is_err()
        );
    }

    #[test]
    fn cache_identity_is_stable_and_subdirectory_sensitive() {
        let first = cache_identity("https://example.com/repo", &"a".repeat(40), None);
        assert_eq!(
            first,
            cache_identity("https://example.com/repo", &"a".repeat(40), None)
        );
        assert_ne!(
            first,
            cache_identity(
                "https://example.com/repo",
                &"a".repeat(40),
                Some(Path::new("module"))
            )
        );
    }

    #[test]
    fn resolves_path_to_a_portable_lock_identity() {
        let parent = tempfile::tempdir().unwrap();
        let project = parent.path().join("project");
        let module = parent.path().join("greeting");
        fs::create_dir(&project).unwrap();
        fs::create_dir(&module).unwrap();
        fs::write(module.join("custom-os-module.toml"), "schema = 2\n").unwrap();
        fs::write(module.join("Cargo.toml"), "[package]\nname='greeting'\n").unwrap();
        fs::create_dir(module.join("src")).unwrap();
        fs::write(module.join("src/lib.rs"), "").unwrap();

        let policy = SourcePolicy {
            allow_dirty_paths: true,
            ..SourcePolicy::default()
        };
        let resolved = resolve_path_source(
            &project,
            &PathSource {
                declared: PathBuf::from("../greeting"),
            },
            &policy,
        )
        .unwrap();
        assert_eq!(resolved.root, fs::canonicalize(module).unwrap());
        assert_eq!(resolved.lock_path, PathBuf::from("../greeting"));
        assert_eq!(resolved.digest.files, 3);
    }

    #[test]
    fn clean_git_policy_rejects_ignored_files_that_are_hashed() {
        let parent = tempfile::tempdir().unwrap();
        let project = parent.path().join("project");
        let module = parent.path().join("greeting");
        fs::create_dir(&project).unwrap();
        fs::create_dir(&module).unwrap();
        fs::write(module.join("custom-os-module.toml"), "schema = 2\n").unwrap();
        fs::write(module.join("Cargo.toml"), "[package]\nname='greeting'\n").unwrap();
        fs::write(module.join(".gitignore"), "generated/\n").unwrap();
        run_fixture_git(&module, &["init", "--quiet"]);
        run_fixture_git(&module, &["config", "user.name", "custom-os test"]);
        run_fixture_git(&module, &["config", "user.email", "test@example.invalid"]);
        run_fixture_git(&module, &["add", "."]);
        run_fixture_git(&module, &["commit", "--quiet", "-m", "fixture"]);
        fs::create_dir(module.join("generated")).unwrap();
        fs::write(module.join("generated/input.rs"), "ignored build input\n").unwrap();

        let source = PathSource {
            declared: PathBuf::from("../greeting"),
        };
        let error = resolve_path_source(&project, &source, &SourcePolicy::default()).unwrap_err();
        assert!(error.contains("ignored files"));

        let resolved = resolve_path_source(
            &project,
            &source,
            &SourcePolicy {
                allow_dirty_paths: true,
                ..SourcePolicy::default()
            },
        )
        .unwrap();
        assert_eq!(resolved.digest.files, 4);
    }

    #[cfg(unix)]
    #[test]
    fn rejects_a_symlink_module_root() {
        use std::os::unix::fs::symlink;

        let parent = tempfile::tempdir().unwrap();
        let project = parent.path().join("project");
        let module = parent.path().join("module");
        fs::create_dir(&project).unwrap();
        fs::create_dir(&module).unwrap();
        symlink(&module, parent.path().join("linked")).unwrap();
        let error = resolve_path_source(
            &project,
            &PathSource {
                declared: PathBuf::from("../linked"),
            },
            &SourcePolicy::default(),
        )
        .unwrap_err();
        assert!(error.contains("disallowed symlink"));
    }

    #[cfg(unix)]
    #[test]
    fn rejects_an_intermediate_symlink_in_a_module_path() {
        use std::os::unix::fs::symlink;

        let parent = tempfile::tempdir().unwrap();
        let project = parent.path().join("project");
        let container = parent.path().join("container");
        let module = container.join("module");
        fs::create_dir(&project).unwrap();
        fs::create_dir(&container).unwrap();
        fs::create_dir(&module).unwrap();
        symlink(&container, parent.path().join("linked-container")).unwrap();
        let error = resolve_path_source(
            &project,
            &PathSource {
                declared: PathBuf::from("../linked-container/module"),
            },
            &SourcePolicy::default(),
        )
        .unwrap_err();
        assert!(error.contains("traverses disallowed symlink"));
    }
}
