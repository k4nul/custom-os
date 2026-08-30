use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use custom_os_config::{ModuleCatalog, OsConfig, ProfileCatalog, ResolvedGraph};
use custom_os_module_package::ModuleLock;
use serde::Deserialize;

use crate::module_resolution::{
    ResolutionOptions, ResolvedModuleSource, lock_path, resolve as resolve_modules,
};

pub const CONFIG_FILE: &str = "custom-os.toml";
pub const GENERATED_DIR: &str = ".custom-os";

#[derive(Clone, Debug, Default)]
pub struct ProjectLoadOptions {
    pub locked: bool,
    pub offline: bool,
    pub allow_lock_update: bool,
    pub refresh_modules: BTreeSet<String>,
    pub(crate) framework_root_override: Option<PathBuf>,
}

#[derive(Debug)]
pub struct Project {
    pub root: PathBuf,
    pub framework_root: PathBuf,
    pub config: OsConfig,
    pub profiles: ProfileCatalog,
    pub modules: ModuleCatalog,
    pub graph: ResolvedGraph,
    #[allow(
        dead_code,
        reason = "consumed by module commands and generated manifests"
    )]
    pub(crate) resolved_sources: BTreeMap<String, ResolvedModuleSource>,
    #[allow(dead_code, reason = "consumed by module lock and build commands")]
    pub(crate) expected_lock: Option<ModuleLock>,
    #[allow(
        dead_code,
        reason = "consumed by module verification and update commands"
    )]
    pub(crate) loaded_lock: Option<ModuleLock>,
}

impl Project {
    pub fn load(root: &Path) -> Result<Self, String> {
        Self::load_with_options(root, &ProjectLoadOptions::default())
    }

    pub fn load_with_options(root: &Path, options: &ProjectLoadOptions) -> Result<Self, String> {
        Self::load_internal(root, None, options)
    }

    pub(crate) fn load_candidate(
        root: &Path,
        config: &OsConfig,
        options: &ProjectLoadOptions,
    ) -> Result<Self, String> {
        config.validate().map_err(|error| error.to_string())?;
        Self::load_internal(root, Some(config.clone()), options)
    }

    fn load_internal(
        root: &Path,
        candidate_config: Option<OsConfig>,
        options: &ProjectLoadOptions,
    ) -> Result<Self, String> {
        let root = canonical_directory(root, "project")?;
        let framework_root = options.framework_root_override.as_deref().map_or_else(
            || framework_root_for_project(&root),
            |framework_root| canonical_directory(framework_root, "framework"),
        )?;
        let config = match candidate_config {
            Some(config) => config,
            None => OsConfig::load(root.join(CONFIG_FILE)).map_err(|error| error.to_string())?,
        };

        let profile_roots =
            existing_roots([framework_root.join("profiles"), root.join("profiles")]);
        let profiles = ProfileCatalog::load(&profile_roots).map_err(|error| error.to_string())?;
        let config = config
            .with_resolved_profile(&profiles)
            .map_err(|error| error.to_string())?;

        let module_roots = existing_roots([framework_root.join("modules"), root.join("modules")]);
        let lock_exists = match fs::symlink_metadata(lock_path(&root)) {
            Ok(_) => true,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            Err(error) => return Err(format!("cannot inspect module lock: {error}")),
        };
        let needs_resolution = lock_exists
            || options.locked
            || options.allow_lock_update
            || !options.refresh_modules.is_empty()
            || !config.modules.sources.is_empty();
        let (modules, graph, resolved_sources, expected_lock, loaded_lock) = if needs_resolution {
            let resolution = resolve_modules(
                &root,
                &framework_root,
                &config,
                &module_roots,
                &ResolutionOptions {
                    locked: options.locked,
                    offline: options.offline,
                    allow_lock_update: options.allow_lock_update,
                    refresh_modules: options.refresh_modules.clone(),
                },
            )?;
            (
                resolution.modules,
                resolution.graph,
                resolution.sources,
                Some(resolution.expected_lock),
                resolution.loaded_lock,
            )
        } else {
            let modules = ModuleCatalog::load(&module_roots).map_err(|error| error.to_string())?;
            let graph = modules
                .resolve_config(&config)
                .map_err(|error| error.to_string())?;
            (modules, graph, BTreeMap::new(), None, None)
        };

        Ok(Self {
            root,
            framework_root,
            config,
            profiles,
            modules,
            graph,
            resolved_sources,
            expected_lock,
            loaded_lock,
        })
    }

    pub fn config_path(&self) -> PathBuf {
        self.root.join(CONFIG_FILE)
    }

    pub fn generated_dir(&self) -> PathBuf {
        self.root.join(GENERATED_DIR)
    }

    /// Makes scaffolded module dependencies resolve through generated state.
    pub fn prepare_framework_link(&self) -> Result<(), String> {
        prepare_framework_link(&self.generated_dir(), &self.framework_root)
    }
}

fn prepare_framework_link(generated: &Path, framework_root: &Path) -> Result<(), String> {
    match fs::symlink_metadata(generated) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
            return Err(format!(
                "generated path {} must be a non-symlink directory",
                generated.display()
            ));
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            fs::create_dir(generated)
                .map_err(|error| format!("cannot create {}: {error}", generated.display()))?;
        }
        Err(error) => return Err(format!("cannot inspect {}: {error}", generated.display())),
    }

    let link = generated.join("framework");
    match fs::symlink_metadata(&link) {
        Ok(metadata) if !metadata.file_type().is_symlink() => {
            return Err(format!(
                "generated framework path {} must be a directory symlink",
                link.display()
            ));
        }
        Ok(_) => match link.canonicalize() {
            Ok(current) if current == framework_root => return Ok(()),
            _ => fs::remove_file(&link)
                .map_err(|error| format!("cannot replace {}: {error}", link.display()))?,
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(format!("cannot inspect {}: {error}", link.display())),
    }

    create_directory_symlink(framework_root, &link)
        .map_err(|error| format!("cannot link {}: {error}", link.display()))
}

#[cfg(unix)]
fn create_directory_symlink(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(windows)]
fn create_directory_symlink(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::windows::fs::symlink_dir(target, link)
}

pub fn framework_root() -> Result<PathBuf, String> {
    let candidate = env::var_os("CUSTOM_OS_FRAMEWORK_ROOT").map_or_else(
        || {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .and_then(Path::parent)
                .map(Path::to_path_buf)
                .ok_or_else(|| "compiled framework root is unavailable".to_owned())
        },
        |value| Ok(PathBuf::from(value)),
    )?;
    canonical_directory(&candidate, "framework")
}

fn framework_root_for_project(project_root: &Path) -> Result<PathBuf, String> {
    if env::var_os("CUSTOM_OS_FRAMEWORK_ROOT").is_some() {
        return framework_root();
    }
    let pin_path = project_root.join("framework.toml");
    let metadata = match fs::symlink_metadata(&pin_path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return framework_root(),
        Err(error) => return Err(format!("cannot inspect {}: {error}", pin_path.display())),
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(format!(
            "framework pin {} must be a regular non-symlink file",
            pin_path.display()
        ));
    }
    let source = fs::read_to_string(&pin_path)
        .map_err(|error| format!("cannot read {}: {error}", pin_path.display()))?;
    let pin: FrameworkPin = toml::from_str(&source)
        .map_err(|error| format!("invalid framework pin {}: {error}", pin_path.display()))?;
    if pin.schema != 1 || pin.source != "path" {
        return Err(
            "framework pin must use schema 1 and source `path`; set CUSTOM_OS_FRAMEWORK_ROOT for a checked-out Git source"
                .to_owned(),
        );
    }
    let declared_path = PathBuf::from(&pin.path);
    let candidate = if declared_path.is_absolute() {
        declared_path
    } else {
        project_root.join(declared_path)
    };
    let root = canonical_directory(&candidate, "pinned framework")?;
    verify_framework_revision(&root, &pin.revision)?;
    Ok(root)
}

fn verify_framework_revision(root: &Path, expected: &str) -> Result<(), String> {
    if matches!(expected, "unpublished" | "workspace") {
        return Ok(());
    }
    if expected.len() != 40 || !expected.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("framework revision must be a 40-character Git object ID".into());
    }
    let output = Command::new("git")
        .args(["rev-parse", "--verify", "HEAD"])
        .current_dir(root)
        .output()
        .map_err(|error| format!("cannot inspect pinned framework revision: {error}"))?;
    if !output.status.success() {
        return Err("pinned framework path is not a readable Git checkout".into());
    }
    let actual = String::from_utf8(output.stdout)
        .map_err(|_| "framework Git revision is not UTF-8".to_owned())?;
    if actual.trim() != expected {
        return Err(format!(
            "framework revision mismatch: project pins {expected}, checkout is {}; checkout the pin or set CUSTOM_OS_FRAMEWORK_ROOT",
            actual.trim()
        ));
    }
    Ok(())
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FrameworkPin {
    schema: u32,
    #[allow(dead_code, reason = "retained as distributable framework metadata")]
    version: String,
    source: String,
    path: String,
    #[allow(
        dead_code,
        reason = "used by generated CI even for path-based local work"
    )]
    git: String,
    revision: String,
}

pub fn canonical_directory(path: &Path, label: &str) -> Result<PathBuf, String> {
    let metadata = fs::symlink_metadata(path).map_err(|error| {
        format!(
            "{label} directory {} is unavailable: {error}",
            path.display()
        )
    })?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(format!(
            "{label} path {} must be a non-symlink directory",
            path.display()
        ));
    }
    path.canonicalize().map_err(|error| {
        format!(
            "cannot resolve {label} directory {}: {error}",
            path.display()
        )
    })
}

fn existing_roots<const N: usize>(paths: [PathBuf; N]) -> Vec<PathBuf> {
    paths.into_iter().filter(|path| path.is_dir()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_missing_project_directory() {
        let temp = tempfile::tempdir().unwrap();
        let missing = temp.path().join("missing");
        assert!(canonical_directory(&missing, "project").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlinked_project_directory() {
        use std::os::unix::fs::symlink;

        let temp = tempfile::tempdir().unwrap();
        let actual = temp.path().join("actual");
        fs::create_dir(&actual).unwrap();
        let link = temp.path().join("link");
        symlink(&actual, &link).unwrap();
        assert!(canonical_directory(&link, "project").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn generated_framework_link_tracks_the_selected_checkout() {
        let temp = tempfile::tempdir().unwrap();
        let generated = temp.path().join(".custom-os");
        let first = temp.path().join("first-framework");
        let second = temp.path().join("second-framework");
        fs::create_dir(&first).unwrap();
        fs::create_dir(&second).unwrap();

        prepare_framework_link(&generated, &first.canonicalize().unwrap()).unwrap();
        assert_eq!(
            generated.join("framework").canonicalize().unwrap(),
            first.canonicalize().unwrap()
        );

        prepare_framework_link(&generated, &second.canonicalize().unwrap()).unwrap();
        assert_eq!(
            generated.join("framework").canonicalize().unwrap(),
            second.canonicalize().unwrap()
        );
    }
}
