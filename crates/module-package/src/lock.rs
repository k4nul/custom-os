use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const LOCK_FILE: &str = "custom-os.lock";
pub const LOCK_SCHEMA_VERSION: u32 = 1;
const MAX_PARENT_PATH_COMPONENTS: usize = 32;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleLock {
    pub schema: u32,
    pub framework: LockedFramework,
    pub sdk_api: String,
    pub module_manifest_schema: u32,
    pub rust_toolchain: String,
    pub target: String,
    pub boot_mode: String,
    pub profile: String,
    pub config_hash: String,
    pub graph_hash: String,
    pub initialization_order: Vec<String>,
    pub modules: Vec<LockedModule>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LockedFramework {
    pub version: String,
    pub repository: String,
    pub revision: String,
    pub content_hash: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LockedModule {
    pub name: String,
    pub version: String,
    pub package: String,
    pub registration: String,
    pub source: LockedModuleSource,
    pub manifest_hash: String,
    pub content_hash: String,
    pub license: String,
    pub initialization_phase: String,
    #[serde(default)]
    pub dependencies: Vec<LockedDependency>,
    #[serde(default)]
    pub capabilities_provided: Vec<String>,
    #[serde(default)]
    pub capabilities_required: Vec<String>,
    #[serde(default)]
    pub features: Vec<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LockedDependency {
    pub name: String,
    pub requirement: String,
    pub optional: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", tag = "kind")]
pub enum LockedModuleSource {
    BuiltIn {
        framework_revision: String,
    },
    Path {
        path: PathBuf,
    },
    Git {
        repository: String,
        commit: String,
        #[serde(default)]
        subdirectory: Option<PathBuf>,
    },
}

impl ModuleLock {
    /// Reads and validates a canonical module lock file.
    ///
    /// # Errors
    ///
    /// Returns an error when the file cannot be read, parsed, validated, or is
    /// not in canonical deterministic order.
    pub fn load(path: &Path) -> Result<Self, String> {
        let metadata = fs::symlink_metadata(path)
            .map_err(|error| format!("cannot inspect module lock {}: {error}", path.display()))?;
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return Err(format!(
                "module lock {} must be a regular non-symlink file",
                path.display()
            ));
        }
        let source = fs::read_to_string(path)
            .map_err(|error| format!("cannot read module lock {}: {error}", path.display()))?;
        let lock: Self = toml::from_str(&source)
            .map_err(|error| format!("invalid module lock {}: {error}", path.display()))?;
        lock.validate()?;
        if lock.to_toml_string()? != source {
            return Err(format!(
                "module lock {} is not canonically serialized; run `custom-os module lock`",
                path.display()
            ));
        }
        Ok(lock)
    }

    /// Validates lock identity, ordering, hashes, revisions, and graph fields.
    ///
    /// # Errors
    ///
    /// Returns an error describing the first invalid invariant.
    pub fn validate(&self) -> Result<(), String> {
        if self.schema != LOCK_SCHEMA_VERSION {
            return Err(format!(
                "unsupported module lock schema {}; expected {LOCK_SCHEMA_VERSION}",
                self.schema
            ));
        }
        if self.framework.version.is_empty()
            || self.sdk_api.is_empty()
            || self.rust_toolchain.is_empty()
            || self.target.is_empty()
            || self.boot_mode.is_empty()
            || self.profile.is_empty()
        {
            return Err("module lock compatibility identity cannot contain empty values".into());
        }
        validate_repository_identity("framework.repository", &self.framework.repository)?;
        validate_hash("config_hash", &self.config_hash)?;
        validate_hash("graph_hash", &self.graph_hash)?;
        validate_hash("framework.content_hash", &self.framework.content_hash)?;
        validate_commit("framework.revision", &self.framework.revision)?;

        let mut order_positions = BTreeMap::new();
        for (position, name) in self.initialization_order.iter().enumerate() {
            validate_name(name)?;
            if order_positions.insert(name.as_str(), position).is_some() {
                return Err(format!(
                    "module lock initialization order repeats module `{name}`"
                ));
            }
        }
        let module_names = self
            .modules
            .iter()
            .map(|module| module.name.as_str())
            .collect::<Vec<_>>();
        if !module_names.windows(2).all(|pair| pair[0] < pair[1]) {
            return Err("module lock entries must be sorted uniquely by module name".into());
        }
        let module_name_set = module_names.iter().copied().collect::<BTreeSet<_>>();
        if order_positions.len() != module_name_set.len()
            || !order_positions
                .keys()
                .all(|name| module_name_set.contains(name))
        {
            return Err(
                "module lock initialization order must contain every locked module exactly once"
                    .into(),
            );
        }

        let module_versions = self
            .modules
            .iter()
            .map(|module| {
                semver::Version::parse(&module.version)
                    .map(|version| (module.name.as_str(), version))
                    .map_err(|error| {
                        format!("module `{}` has invalid version: {error}", module.name)
                    })
            })
            .collect::<Result<BTreeMap<_, _>, _>>()?;
        for module in &self.modules {
            module.validate(&module_versions, &order_positions, &self.framework.revision)?;
        }
        Ok(())
    }

    /// Serializes the lock in canonical, byte-stable TOML form.
    ///
    /// # Errors
    ///
    /// Returns an error if the normalized lock is invalid or TOML serialization
    /// fails.
    pub fn to_toml_string(&self) -> Result<String, String> {
        let mut normalized = self.clone();
        normalized
            .modules
            .sort_by(|left, right| left.name.cmp(&right.name));
        for module in &mut normalized.modules {
            module
                .dependencies
                .sort_by(|left, right| left.name.cmp(&right.name));
            module.capabilities_provided.sort();
            module.capabilities_required.sort();
            module.features.sort();
        }
        normalized.validate()?;
        toml::to_string_pretty(&normalized)
            .map_err(|error| format!("cannot serialize module lock: {error}"))
    }

    /// Computes the SHA-256 identity of canonical lock bytes.
    ///
    /// # Errors
    ///
    /// Returns an error if canonical serialization fails.
    pub fn content_hash(&self) -> Result<String, String> {
        let source = self.to_toml_string()?;
        Ok(format!("{:x}", Sha256::digest(source.as_bytes())))
    }
}

impl LockedModule {
    fn validate(
        &self,
        module_versions: &BTreeMap<&str, semver::Version>,
        order_positions: &BTreeMap<&str, usize>,
        framework_revision: &str,
    ) -> Result<(), String> {
        validate_name(&self.name)?;
        if self.package.is_empty()
            || self.registration.is_empty()
            || self.license.is_empty()
            || self.initialization_phase.is_empty()
        {
            return Err(format!(
                "module `{}` lock metadata contains an empty package, registration, license, or initialization phase",
                self.name
            ));
        }
        validate_hash(
            &format!("module.{}.manifest_hash", self.name),
            &self.manifest_hash,
        )?;
        validate_hash(
            &format!("module.{}.content_hash", self.name),
            &self.content_hash,
        )?;
        self.source.validate(&self.name, framework_revision)?;

        let dependency_names = self
            .dependencies
            .iter()
            .map(|dependency| dependency.name.as_str())
            .collect::<Vec<_>>();
        if !dependency_names.windows(2).all(|pair| pair[0] < pair[1]) {
            return Err(format!(
                "module `{}` dependencies must be sorted uniquely by name",
                self.name
            ));
        }
        let module_position = order_positions
            .get(self.name.as_str())
            .copied()
            .expect("validated initialization order contains every module");
        for dependency in &self.dependencies {
            validate_name(&dependency.name)?;
            let requirement =
                semver::VersionReq::parse(&dependency.requirement).map_err(|error| {
                    format!(
                        "module `{}` dependency `{}` has invalid requirement: {error}",
                        self.name, dependency.name
                    )
                })?;
            match module_versions.get(dependency.name.as_str()) {
                Some(version) => {
                    if !requirement.matches(version) {
                        return Err(format!(
                            "module `{}` requires dependency `{}` {}, but locked version is {version}",
                            self.name, dependency.name, dependency.requirement
                        ));
                    }
                    let dependency_position = order_positions
                        .get(dependency.name.as_str())
                        .copied()
                        .expect("validated initialization order contains every module");
                    if dependency_position >= module_position {
                        return Err(format!(
                            "module `{}` dependency `{}` must initialize before it",
                            self.name, dependency.name
                        ));
                    }
                }
                None if !dependency.optional => {
                    return Err(format!(
                        "module `{}` requires unlocked dependency `{}`",
                        self.name, dependency.name
                    ));
                }
                None => {}
            }
        }
        validate_sorted_unique(
            &format!("module `{}` provided capabilities", self.name),
            &self.capabilities_provided,
        )?;
        validate_sorted_unique(
            &format!("module `{}` required capabilities", self.name),
            &self.capabilities_required,
        )?;
        validate_sorted_unique(&format!("module `{}` features", self.name), &self.features)
    }
}

impl LockedModuleSource {
    fn validate(&self, module: &str, locked_framework_revision: &str) -> Result<(), String> {
        match self {
            Self::BuiltIn { framework_revision } => {
                validate_commit("built-in framework revision", framework_revision)?;
                if framework_revision != locked_framework_revision {
                    return Err(format!(
                        "module `{module}` built-in revision does not match the locked framework revision"
                    ));
                }
                Ok(())
            }
            Self::Path { path } => validate_portable_path(path).map_err(|message| {
                format!("module `{module}` path source is not portable: {message}")
            }),
            Self::Git {
                repository,
                commit,
                subdirectory,
            } => {
                validate_repository_identity(
                    &format!("module `{module}` Git repository"),
                    repository,
                )?;
                validate_commit("Git source commit", commit)?;
                if let Some(path) = subdirectory {
                    validate_safe_subdirectory(path)?;
                }
                Ok(())
            }
        }
    }
}

fn validate_name(name: &str) -> Result<(), String> {
    if !name.is_empty()
        && name.len() <= 64
        && name.as_bytes()[0].is_ascii_alphanumeric()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    {
        Ok(())
    } else {
        Err(format!("invalid locked module name `{name}`"))
    }
}

fn validate_hash(field: &str, value: &str) -> Result<(), String> {
    if value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        Ok(())
    } else {
        Err(format!("{field} must be a lowercase SHA-256 digest"))
    }
}

fn validate_commit(field: &str, value: &str) -> Result<(), String> {
    if value.len() == 40
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        Ok(())
    } else {
        Err(format!(
            "{field} must be a lowercase full 40-character Git commit ID"
        ))
    }
}

fn validate_repository_identity(field: &str, value: &str) -> Result<(), String> {
    let normalized = crate::normalize_git_repository(value)
        .map_err(|message| format!("{field} is invalid: {message}"))?;
    if normalized == value {
        Ok(())
    } else {
        Err(format!(
            "{field} must use its normalized HTTPS identity `{normalized}`"
        ))
    }
}

fn validate_sorted_unique(field: &str, values: &[String]) -> Result<(), String> {
    if values.windows(2).all(|pair| pair[0] < pair[1]) {
        Ok(())
    } else {
        Err(format!("{field} must be sorted and unique"))
    }
}

fn validate_portable_path(path: &Path) -> Result<(), String> {
    validate_portable_relative_path(path, true)
}

fn validate_safe_subdirectory(path: &Path) -> Result<(), String> {
    validate_portable_relative_path(path, false)
        .map_err(|message| format!("Git package subdirectory is invalid: {message}"))
}

fn validate_portable_relative_path(path: &Path, allow_parent: bool) -> Result<(), String> {
    let value = path
        .to_str()
        .ok_or_else(|| "path must contain only UTF-8".to_owned())?;
    if value.is_empty() || value.starts_with('/') {
        return Err("path must be non-empty and relative".into());
    }
    if value.contains('\\') || value.contains(':') {
        return Err("path cannot contain backslashes or platform prefixes".into());
    }

    let mut parent_components = 0;
    let mut saw_normal = false;
    for component in value.split('/') {
        match component {
            "" => return Err("path cannot contain empty components".into()),
            "." => return Err("path cannot contain `.` components".into()),
            ".." if !allow_parent => return Err("path cannot contain traversal".into()),
            ".." if saw_normal => {
                return Err("parent components must precede normal path components".into());
            }
            ".." => {
                parent_components += 1;
                if parent_components > MAX_PARENT_PATH_COMPONENTS {
                    return Err(format!(
                        "path cannot contain more than {MAX_PARENT_PATH_COMPONENTS} parent components"
                    ));
                }
            }
            _ => saw_normal = true,
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn digest(byte: char) -> String {
        std::iter::repeat_n(byte, 64).collect()
    }

    fn revision(byte: char) -> String {
        std::iter::repeat_n(byte, 40).collect()
    }

    fn lock() -> ModuleLock {
        let mut lock = ModuleLock {
            schema: LOCK_SCHEMA_VERSION,
            framework: LockedFramework {
                version: "0.2.0".into(),
                repository: "https://github.com/k4nul/custom-os".into(),
                revision: revision('a'),
                content_hash: digest('b'),
            },
            sdk_api: "1.0.0".into(),
            module_manifest_schema: 2,
            rust_toolchain: "nightly-2026-07-20".into(),
            target: "x86_64-unknown-none".into(),
            boot_mode: "uefi".into(),
            profile: "developer".into(),
            config_hash: digest('c'),
            graph_hash: digest('d'),
            initialization_order: vec!["serial".into(), "greeting".into()],
            modules: vec![
                LockedModule {
                    name: "serial".into(),
                    version: "0.2.0".into(),
                    package: "custom-os-module-serial".into(),
                    registration: "serial_module::REGISTRATION".into(),
                    source: LockedModuleSource::BuiltIn {
                        framework_revision: revision('a'),
                    },
                    manifest_hash: digest('e'),
                    content_hash: digest('f'),
                    license: "MIT".into(),
                    initialization_phase: "early-boot".into(),
                    dependencies: vec![],
                    capabilities_provided: vec!["serial.output".into()],
                    capabilities_required: vec![],
                    features: vec![],
                },
                LockedModule {
                    name: "greeting".into(),
                    version: "0.1.0".into(),
                    package: "custom-os-module-greeting".into(),
                    registration: "greeting_module::REGISTRATION".into(),
                    source: LockedModuleSource::Path {
                        path: PathBuf::from("../greeting"),
                    },
                    manifest_hash: digest('a'),
                    content_hash: digest('b'),
                    license: "MIT".into(),
                    initialization_phase: "user-interface-ready".into(),
                    dependencies: vec![LockedDependency {
                        name: "serial".into(),
                        requirement: "^0.2".into(),
                        optional: false,
                    }],
                    capabilities_provided: vec!["greeting.command".into()],
                    capabilities_required: vec!["serial.output".into()],
                    features: vec![],
                },
            ],
        };
        lock.modules
            .sort_by(|left, right| left.name.cmp(&right.name));
        lock
    }

    fn module_mut<'a>(lock: &'a mut ModuleLock, name: &str) -> &'a mut LockedModule {
        lock.modules
            .iter_mut()
            .find(|module| module.name == name)
            .unwrap()
    }

    #[test]
    fn canonical_serialization_is_order_independent_and_round_trips() {
        let first = lock();
        let source = first.to_toml_string().unwrap();
        let parsed: ModuleLock = toml::from_str(&source).unwrap();
        assert_eq!(parsed, first);
        assert_eq!(
            parsed.content_hash().unwrap(),
            first.content_hash().unwrap()
        );

        let mut reordered = first.clone();
        reordered.modules.reverse();
        assert_eq!(reordered.to_toml_string().unwrap(), source);

        let file = tempfile::NamedTempFile::new().unwrap();
        fs::write(file.path(), source).unwrap();
        assert_eq!(ModuleLock::load(file.path()).unwrap(), first);
    }

    #[test]
    fn rejects_absolute_path_and_tampered_hash() {
        let mut value = lock();
        value.modules[0].content_hash = "not-a-hash".into();
        assert!(value.validate().is_err());

        let mut value = lock();
        value.config_hash = digest('A');
        assert!(value.validate().is_err());

        let mut value = lock();
        value.modules[0].source = LockedModuleSource::Path {
            path: PathBuf::from("/home/user/greeting"),
        };
        assert!(value.validate().is_err());
    }

    #[test]
    fn rejects_dependency_version_and_initialization_order_tampering() {
        let mut value = lock();
        module_mut(&mut value, "greeting").dependencies[0].requirement = "^1.0".into();
        assert!(value.validate().unwrap_err().contains("locked version"));

        let mut value = lock();
        module_mut(&mut value, "greeting").dependencies[0].optional = true;
        module_mut(&mut value, "greeting").dependencies[0].requirement = "^1.0".into();
        assert!(value.validate().unwrap_err().contains("locked version"));

        let mut value = lock();
        value.initialization_order.reverse();
        assert!(
            value
                .validate()
                .unwrap_err()
                .contains("must initialize before")
        );

        let mut value = lock();
        module_mut(&mut value, "greeting")
            .dependencies
            .push(LockedDependency {
                name: "optional-tool".into(),
                requirement: "^1.0".into(),
                optional: true,
            });
        module_mut(&mut value, "greeting")
            .dependencies
            .sort_by(|left, right| left.name.cmp(&right.name));
        assert!(value.validate().is_ok());
    }

    #[test]
    fn rejects_noncanonical_repository_revision_and_metadata_tampering() {
        let mut value = lock();
        value.framework.version.clear();
        assert!(value.validate().is_err());

        let mut value = lock();
        value.framework.repository = "https://GitHub.COM/k4nul/custom-os.git".into();
        assert!(value.validate().unwrap_err().contains("normalized HTTPS"));

        let mut value = lock();
        value.framework.revision = revision('A');
        assert!(value.validate().unwrap_err().contains("lowercase"));

        let mut value = lock();
        let framework_revision = revision('b');
        module_mut(&mut value, "serial").source =
            LockedModuleSource::BuiltIn { framework_revision };
        assert!(
            value
                .validate()
                .unwrap_err()
                .contains("does not match the locked framework")
        );

        let mut value = lock();
        module_mut(&mut value, "greeting")
            .initialization_phase
            .clear();
        assert!(value.validate().is_err());

        let mut value = lock();
        module_mut(&mut value, "greeting").source = LockedModuleSource::Git {
            repository: "https://example.com/greeting.git".into(),
            commit: revision('c'),
            subdirectory: None,
        };
        assert!(value.validate().unwrap_err().contains("normalized HTTPS"));

        let mut value = lock();
        module_mut(&mut value, "greeting").source = LockedModuleSource::Git {
            repository: "https://example.com/greeting".into(),
            commit: revision('C'),
            subdirectory: None,
        };
        assert!(value.validate().unwrap_err().contains("lowercase"));
    }

    #[test]
    fn enforces_platform_independent_portable_path_grammar() {
        let bounded = format!("{}greeting", "../".repeat(MAX_PARENT_PATH_COMPONENTS));
        assert!(validate_portable_path(Path::new(&bounded)).is_ok());

        for invalid in [
            "module\\source",
            "module//source",
            "module/./source",
            "module/../source",
            "C:/module",
        ] {
            assert!(
                validate_portable_path(Path::new(invalid)).is_err(),
                "accepted invalid path {invalid}"
            );
        }
        let too_many = format!("{}greeting", "../".repeat(MAX_PARENT_PATH_COMPONENTS + 1));
        assert!(validate_portable_path(Path::new(&too_many)).is_err());

        assert!(validate_safe_subdirectory(Path::new("nested/module")).is_ok());
        for invalid in ["../module", "nested\\module", "nested//module"] {
            assert!(
                validate_safe_subdirectory(Path::new(invalid)).is_err(),
                "accepted invalid Git subdirectory {invalid}"
            );
        }
    }
}
