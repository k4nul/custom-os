use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use semver::Version;
use serde::{Deserialize, Serialize};

use crate::error::read_to_string;
use crate::graph::{resolve_modules, validate_catalog_graph};
use crate::names::{validate_command_name, validate_slug};
use crate::{
    Error, OsConfig, ResolvedGraph, Result, SCHEMA_VERSION, validate_capability_name,
    validate_module_name, validate_safe_relative_path,
};

const MAX_MANIFESTS: usize = 1_024;
const MAX_GRAPH_ITEMS: usize = 256;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ModuleManifest {
    pub schema_version: u32,
    pub name: String,
    pub version: String,
    pub description: String,
    pub kind: ModuleKind,
    pub dependencies: Vec<String>,
    pub optional_dependencies: Vec<String>,
    pub provides: Vec<String>,
    pub requires: Vec<String>,
    pub init_phase: InitPhase,
    pub shell_commands: Vec<String>,
    pub config_schema: BTreeMap<String, ConfigFieldSchema>,
    pub crate_path: PathBuf,
    pub implementation: ModuleImplementation,
}

impl ModuleManifest {
    /// Loads and validates one module manifest.
    ///
    /// # Errors
    ///
    /// Returns an error when the file cannot be read, parsed, or validated.
    pub fn load(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let source = read_to_string(path)?;
        Self::parse(&source, path)
    }

    /// Parses and validates a module manifest from TOML text.
    ///
    /// # Errors
    ///
    /// Returns an error when the text or manifest semantics are invalid.
    pub fn from_toml_str(source: &str) -> Result<Self> {
        Self::parse(source, Path::new("<inline module.toml>"))
    }

    fn parse(source: &str, path: &Path) -> Result<Self> {
        let raw: RawModuleManifest = toml::from_str(source).map_err(|source| Error::Toml {
            path: path.to_path_buf(),
            source,
        })?;
        let manifest = raw.normalize();
        manifest.validate()?;
        Ok(manifest)
    }

    /// Validates manifest names, metadata, relationships, paths, and schemas.
    ///
    /// # Errors
    ///
    /// Returns an error describing the first invalid manifest invariant.
    pub fn validate(&self) -> Result<()> {
        if self.schema_version != SCHEMA_VERSION {
            return self.invalid(format!(
                "unsupported schema_version {}; expected {SCHEMA_VERSION}",
                self.schema_version
            ));
        }
        validate_module_name(&self.name).map_err(|error| self.invalid_error(error.to_string()))?;
        Version::parse(&self.version).map_err(|error| {
            self.invalid_error(format!("version must be valid SemVer: {error}"))
        })?;
        validate_manifest_text(&self.description, 1, 1_024, "description")
            .map_err(|message| self.invalid_error(message))?;
        validate_safe_relative_path(&self.crate_path, "module crate")?;

        validate_list_size(self, "dependencies", self.dependencies.len())?;
        validate_list_size(
            self,
            "optional_dependencies",
            self.optional_dependencies.len(),
        )?;
        validate_list_size(self, "provides", self.provides.len())?;
        validate_list_size(self, "requires", self.requires.len())?;
        validate_list_size(self, "shell_commands", self.shell_commands.len())?;
        validate_unique(self, "dependency", &self.dependencies)?;
        validate_unique(self, "optional dependency", &self.optional_dependencies)?;
        validate_unique(self, "provided capability", &self.provides)?;
        validate_unique(self, "required capability", &self.requires)?;
        validate_unique(self, "shell command", &self.shell_commands)?;

        for dependency in self.dependencies.iter().chain(&self.optional_dependencies) {
            validate_slug(dependency, "dependency")
                .map_err(|message| self.invalid_error(message))?;
            if dependency == &self.name {
                return self.invalid("a module cannot depend on itself");
            }
        }
        if let Some(dependency) = self
            .dependencies
            .iter()
            .find(|dependency| self.optional_dependencies.contains(dependency))
        {
            return self.invalid(format!(
                "dependency `{dependency}` cannot be both required and optional"
            ));
        }
        for capability in self.provides.iter().chain(&self.requires) {
            validate_capability_name(capability)
                .map_err(|error| self.invalid_error(error.to_string()))?;
        }
        for command in &self.shell_commands {
            validate_command_name(command).map_err(|message| self.invalid_error(message))?;
        }
        if self.config_schema.len() > MAX_GRAPH_ITEMS {
            return self.invalid(format!(
                "config_schema cannot contain more than {MAX_GRAPH_ITEMS} fields"
            ));
        }
        for (name, field) in &self.config_schema {
            if !is_config_key(name) {
                return self.invalid(format!(
                    "configuration field `{name}` must be a lowercase snake_case identifier"
                ));
            }
            field
                .validate(name)
                .map_err(|message| self.invalid_error(message))?;
        }
        self.implementation
            .validate()
            .map_err(|message| self.invalid_error(message))?;
        Ok(())
    }

    fn invalid<T>(&self, message: impl Into<String>) -> Result<T> {
        Err(self.invalid_error(message))
    }

    fn invalid_error(&self, message: impl Into<String>) -> Error {
        Error::InvalidManifest {
            module: self.name.clone(),
            message: message.into(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ModuleKind {
    KernelService,
    Driver,
    FileSystem,
    ShellCommand,
    Runtime,
    Diagnostics,
    Security,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum InitPhase {
    #[serde(alias = "EARLY_BOOT", alias = "early_boot")]
    EarlyBoot,
    #[serde(alias = "MEMORY_READY", alias = "memory_ready")]
    MemoryReady,
    #[serde(alias = "INTERRUPTS_READY", alias = "interrupts_ready")]
    InterruptsReady,
    #[serde(alias = "DEVICE_READY", alias = "device_ready")]
    DeviceReady,
    #[serde(alias = "FILESYSTEM_READY", alias = "filesystem_ready")]
    FilesystemReady,
    #[serde(alias = "RUNTIME_READY", alias = "runtime_ready")]
    RuntimeReady,
    #[serde(alias = "USER_INTERFACE_READY", alias = "user_interface_ready")]
    UserInterfaceReady,
}

impl std::fmt::Display for InitPhase {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let value = match self {
            Self::EarlyBoot => "early-boot",
            Self::MemoryReady => "memory-ready",
            Self::InterruptsReady => "interrupts-ready",
            Self::DeviceReady => "device-ready",
            Self::FilesystemReady => "filesystem-ready",
            Self::RuntimeReady => "runtime-ready",
            Self::UserInterfaceReady => "user-interface-ready",
        };
        formatter.write_str(value)
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleImplementation {
    #[serde(rename = "crate")]
    pub crate_name: String,
    pub package: String,
    pub registration: String,
    pub no_std: bool,
    #[serde(default)]
    pub unsafe_allowed: bool,
}

impl ModuleImplementation {
    fn validate(&self) -> std::result::Result<(), String> {
        validate_crate_name(&self.crate_name, "implementation.crate")?;
        validate_crate_name(&self.package, "implementation.package")?;
        validate_rust_path(&self.registration)?;
        if !self.no_std {
            return Err("implementation.no_std must be true for kernel modules".into());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ConfigFieldSchema {
    #[serde(rename = "type")]
    pub value_type: ConfigValueType,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub default: Option<toml::Value>,
    #[serde(default)]
    pub minimum: Option<i64>,
    #[serde(default)]
    pub maximum: Option<i64>,
    #[serde(default, rename = "enum")]
    pub allowed_values: Vec<toml::Value>,
}

impl ConfigFieldSchema {
    fn validate(&self, name: &str) -> std::result::Result<(), String> {
        validate_manifest_text(&self.description, 0, 512, "config field description")?;
        if self.required && self.default.is_some() {
            return Err(format!(
                "configuration field `{name}` cannot be required and have a default"
            ));
        }
        if let Some(default) = &self.default
            && !self.value_type.matches(default)
        {
            return Err(format!(
                "default for configuration field `{name}` does not match its declared type"
            ));
        }
        if (self.minimum.is_some() || self.maximum.is_some())
            && self.value_type != ConfigValueType::Integer
        {
            return Err(format!(
                "configuration field `{name}` can use minimum/maximum only with integer type"
            ));
        }
        if let (Some(minimum), Some(maximum)) = (self.minimum, self.maximum)
            && minimum > maximum
        {
            return Err(format!(
                "configuration field `{name}` has minimum greater than maximum"
            ));
        }
        if let Some(default) = self.default.as_ref().and_then(toml::Value::as_integer)
            && (self.minimum.is_some_and(|minimum| default < minimum)
                || self.maximum.is_some_and(|maximum| default > maximum))
        {
            return Err(format!(
                "default for configuration field `{name}` is outside its declared bounds"
            ));
        }
        if self.allowed_values.len() > 64 {
            return Err(format!(
                "configuration field `{name}` cannot declare more than 64 enum values"
            ));
        }
        if self
            .allowed_values
            .iter()
            .any(|value| !self.value_type.matches(value))
        {
            return Err(format!(
                "enum value for configuration field `{name}` does not match its declared type"
            ));
        }
        if let Some(default) = &self.default
            && !self.allowed_values.is_empty()
            && !self.allowed_values.contains(default)
        {
            return Err(format!(
                "default for configuration field `{name}` is not one of its enum values"
            ));
        }
        Ok(())
    }

    pub(crate) fn validate_value(&self, value: &toml::Value) -> std::result::Result<(), String> {
        if !self.value_type.matches(value) {
            return Err("value does not match the declared type".into());
        }
        if let Some(integer) = value.as_integer()
            && (self.minimum.is_some_and(|minimum| integer < minimum)
                || self.maximum.is_some_and(|maximum| integer > maximum))
        {
            return Err("value is outside the declared bounds".into());
        }
        if !self.allowed_values.is_empty() && !self.allowed_values.contains(value) {
            return Err("value is not one of the declared enum values".into());
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ConfigValueType {
    Boolean,
    Integer,
    String,
    StringList,
}

impl ConfigValueType {
    fn matches(self, value: &toml::Value) -> bool {
        match self {
            Self::Boolean => value.is_bool(),
            Self::Integer => value.is_integer(),
            Self::String => value.is_str(),
            Self::StringList => value
                .as_array()
                .is_some_and(|values| values.iter().all(toml::Value::is_str)),
        }
    }
}

#[derive(Clone, Debug)]
pub struct LoadedModule {
    pub manifest: ModuleManifest,
    pub manifest_path: PathBuf,
}

impl LoadedModule {
    #[must_use]
    pub fn module_dir(&self) -> &Path {
        self.manifest_path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."))
    }
}

#[derive(Clone, Debug, Default)]
pub struct ModuleCatalog {
    pub(crate) modules: BTreeMap<String, LoadedModule>,
}

impl ModuleCatalog {
    /// Recursively loads every file named `module.toml` below caller-provided roots.
    /// Directory symlinks are intentionally not followed.
    ///
    /// # Errors
    ///
    /// Returns an error for inaccessible roots, invalid or duplicate manifests,
    /// or an invalid catalog graph.
    pub fn load<I, P>(roots: I) -> Result<Self>
    where
        I: IntoIterator<Item = P>,
        P: AsRef<Path>,
    {
        let mut files = Vec::new();
        for root in roots {
            collect_manifest_files(root.as_ref(), 0, &mut files)?;
        }
        files.sort();
        files.dedup();
        if files.len() > MAX_MANIFESTS {
            return Err(Error::InvalidConfig(format!(
                "module catalog cannot contain more than {MAX_MANIFESTS} manifests"
            )));
        }

        let mut modules: BTreeMap<String, LoadedModule> = BTreeMap::new();
        for path in files {
            let manifest = ModuleManifest::load(&path)?;
            if let Some(previous) = modules.get(&manifest.name) {
                return Err(Error::DuplicateModule {
                    name: manifest.name,
                    first: previous.manifest_path.clone(),
                    second: path,
                });
            }
            modules.insert(
                manifest.name.clone(),
                LoadedModule {
                    manifest,
                    manifest_path: path,
                },
            );
        }
        let catalog = Self { modules };
        catalog.validate()?;
        Ok(catalog)
    }

    /// Builds and validates a catalog from in-memory manifests.
    ///
    /// # Errors
    ///
    /// Returns an error for duplicate manifests or invalid catalog semantics.
    pub fn from_manifests<I>(manifests: I) -> Result<Self>
    where
        I: IntoIterator<Item = ModuleManifest>,
    {
        let mut modules = BTreeMap::new();
        for manifest in manifests {
            manifest.validate()?;
            if modules.contains_key(&manifest.name) {
                return Err(Error::DuplicateModule {
                    name: manifest.name.clone(),
                    first: PathBuf::from("<memory>"),
                    second: PathBuf::from("<memory>"),
                });
            }
            modules.insert(
                manifest.name.clone(),
                LoadedModule {
                    manifest,
                    manifest_path: PathBuf::from("<memory>"),
                },
            );
        }
        let catalog = Self { modules };
        catalog.validate()?;
        Ok(catalog)
    }

    /// Validates all manifests and cross-manifest graph invariants.
    ///
    /// # Errors
    ///
    /// Returns an error for invalid dependencies, capabilities, phases, or commands.
    pub fn validate(&self) -> Result<()> {
        for loaded in self.modules.values() {
            loaded.manifest.validate()?;
            for dependency in loaded
                .manifest
                .dependencies
                .iter()
                .chain(&loaded.manifest.optional_dependencies)
            {
                if !self.modules.contains_key(dependency) {
                    return Err(Error::UnknownDependency {
                        module: loaded.manifest.name.clone(),
                        dependency: dependency.clone(),
                    });
                }
            }
            for capability in &loaded.manifest.requires {
                if self.providers(capability).next().is_none() {
                    return Err(Error::MissingCapabilityProvider {
                        module: loaded.manifest.name.clone(),
                        capability: capability.clone(),
                    });
                }
            }
        }
        validate_catalog_graph(self)
    }

    #[must_use]
    pub fn get(&self, name: &str) -> Option<&LoadedModule> {
        self.modules.get(name)
    }

    #[must_use]
    pub fn contains(&self, name: &str) -> bool {
        self.modules.contains_key(name)
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.modules.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.modules.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &LoadedModule)> {
        self.modules
            .iter()
            .map(|(name, module)| (name.as_str(), module))
    }

    /// Expands and validates the requested module graph.
    ///
    /// # Errors
    ///
    /// Returns an error for unknown modules or invalid resolved graph semantics.
    pub fn resolve<I, S>(&self, enabled: I) -> Result<ResolvedGraph>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        resolve_modules(self, enabled)
    }

    /// Resolves enabled modules and validates their module-specific settings
    /// against each manifest's typed configuration schema.
    ///
    /// # Errors
    ///
    /// Returns an error when configuration, resolution, or module settings are invalid.
    pub fn resolve_config(&self, config: &OsConfig) -> Result<ResolvedGraph> {
        config.validate()?;
        let graph = self.resolve(&config.modules.enabled)?;
        graph.validate_module_config(&config.modules.config)?;
        Ok(graph)
    }

    pub(crate) fn providers<'a>(
        &'a self,
        capability: &'a str,
    ) -> impl Iterator<Item = &'a LoadedModule> + 'a {
        self.modules.values().filter(move |loaded| {
            loaded
                .manifest
                .provides
                .iter()
                .any(|item| item == capability)
        })
    }
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum RawModuleManifest {
    Nested(NestedManifest),
    Flat(FlatManifest),
}

impl RawModuleManifest {
    fn normalize(self) -> ModuleManifest {
        match self {
            Self::Nested(raw) => ModuleManifest {
                schema_version: raw.schema_version,
                name: raw.module.name,
                version: raw.module.version,
                description: raw.module.description,
                kind: raw.module.kind,
                dependencies: raw.module.dependencies,
                optional_dependencies: raw.module.optional_dependencies,
                provides: raw.module.provides,
                requires: raw.module.requires,
                init_phase: raw.module.phase,
                shell_commands: raw.module.shell_commands,
                config_schema: raw.config_schema,
                crate_path: raw.module.crate_path,
                implementation: raw.implementation,
            },
            Self::Flat(raw) => {
                let crate_name = raw.name.replace('-', "_");
                ModuleManifest {
                    schema_version: raw.schema,
                    name: raw.name.clone(),
                    version: raw.version,
                    description: raw.description,
                    kind: raw.kind,
                    dependencies: raw.dependencies,
                    optional_dependencies: raw.optional_dependencies,
                    provides: raw.provides,
                    requires: raw.requires,
                    init_phase: raw.init_phase,
                    shell_commands: raw.shell_commands,
                    config_schema: raw.config_schema,
                    crate_path: raw.implementation,
                    implementation: ModuleImplementation {
                        crate_name: crate_name.clone(),
                        package: raw.name,
                        registration: format!("{crate_name}::register"),
                        no_std: true,
                        unsafe_allowed: false,
                    },
                }
            }
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct NestedManifest {
    #[serde(alias = "schema")]
    schema_version: u32,
    module: NestedModuleMetadata,
    implementation: ModuleImplementation,
    #[serde(default)]
    config_schema: BTreeMap<String, ConfigFieldSchema>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct NestedModuleMetadata {
    name: String,
    version: String,
    description: String,
    kind: ModuleKind,
    phase: InitPhase,
    crate_path: PathBuf,
    #[serde(default)]
    dependencies: Vec<String>,
    #[serde(default)]
    optional_dependencies: Vec<String>,
    #[serde(default)]
    provides: Vec<String>,
    #[serde(default)]
    requires: Vec<String>,
    #[serde(default)]
    shell_commands: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FlatManifest {
    schema: u32,
    name: String,
    version: String,
    description: String,
    kind: ModuleKind,
    #[serde(default)]
    dependencies: Vec<String>,
    #[serde(default)]
    optional_dependencies: Vec<String>,
    #[serde(default)]
    provides: Vec<String>,
    #[serde(default)]
    requires: Vec<String>,
    init_phase: InitPhase,
    #[serde(default)]
    shell_commands: Vec<String>,
    #[serde(default)]
    config_schema: BTreeMap<String, ConfigFieldSchema>,
    implementation: PathBuf,
}

fn collect_manifest_files(root: &Path, depth: usize, output: &mut Vec<PathBuf>) -> Result<()> {
    if depth > 16 {
        return Err(Error::InvalidConfig(format!(
            "module search root `{}` exceeds the maximum directory depth",
            root.display()
        )));
    }
    let metadata = fs::metadata(root).map_err(|source| Error::Io {
        path: root.to_path_buf(),
        source,
    })?;
    if metadata.is_file() {
        if root.file_name().is_some_and(|name| name == "module.toml") {
            output.push(root.to_path_buf());
        }
        return Ok(());
    }
    if !metadata.is_dir() {
        return Ok(());
    }

    let entries = fs::read_dir(root).map_err(|source| Error::Io {
        path: root.to_path_buf(),
        source,
    })?;
    let mut paths = entries
        .map(|entry| {
            entry.map(|value| value.path()).map_err(|source| Error::Io {
                path: root.to_path_buf(),
                source,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    paths.sort();
    for path in paths {
        let file_type = fs::symlink_metadata(&path)
            .map_err(|source| Error::Io {
                path: path.clone(),
                source,
            })?
            .file_type();
        if file_type.is_symlink() {
            continue;
        }
        if file_type.is_dir() {
            collect_manifest_files(&path, depth + 1, output)?;
        } else if file_type.is_file() && path.file_name().is_some_and(|name| name == "module.toml")
        {
            output.push(path);
        }
    }
    Ok(())
}

fn validate_list_size(manifest: &ModuleManifest, field: &str, size: usize) -> Result<()> {
    if size > MAX_GRAPH_ITEMS {
        return manifest.invalid(format!(
            "{field} cannot contain more than {MAX_GRAPH_ITEMS} entries"
        ));
    }
    Ok(())
}

fn validate_unique(manifest: &ModuleManifest, field: &str, values: &[String]) -> Result<()> {
    let mut seen = BTreeSet::new();
    for value in values {
        if !seen.insert(value) {
            return manifest.invalid(format!("duplicate {field} `{value}`"));
        }
    }
    Ok(())
}

fn validate_manifest_text(
    value: &str,
    minimum: usize,
    maximum: usize,
    field: &str,
) -> std::result::Result<(), String> {
    if value.len() < minimum || value.len() > maximum {
        return Err(format!("{field} must contain {minimum} to {maximum} bytes"));
    }
    if value
        .chars()
        .any(|character| character.is_control() && !matches!(character, '\n' | '\r' | '\t'))
    {
        return Err(format!("{field} contains a disallowed control character"));
    }
    Ok(())
}

fn validate_crate_name(value: &str, field: &str) -> std::result::Result<(), String> {
    if value.is_empty()
        || value.len() > 64
        || !value.as_bytes()[0].is_ascii_alphabetic()
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err(format!(
            "{field} `{value}` is not a safe Rust crate/package name"
        ));
    }
    Ok(())
}

fn validate_rust_path(value: &str) -> std::result::Result<(), String> {
    if value.is_empty()
        || value.len() > 256
        || !value
            .split("::")
            .all(|segment| !segment.is_empty() && is_rust_identifier(segment))
    {
        return Err(format!(
            "implementation.registration `{value}` must be a safe absolute-style Rust item path without a leading `::`"
        ));
    }
    Ok(())
}

fn is_config_key(value: &str) -> bool {
    value.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
        && value.len() <= 64
}

fn is_rust_identifier(value: &str) -> bool {
    value
        .as_bytes()
        .first()
        .is_some_and(|byte| byte.is_ascii_alphabetic() || *byte == b'_')
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}
