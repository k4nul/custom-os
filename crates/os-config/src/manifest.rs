use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};

use crate::error::read_to_string;
use crate::graph::{resolve_modules, resolve_modules_with_features, validate_catalog_graph};
use crate::names::{validate_command_name, validate_slug};
use crate::{
    Error, FRAMEWORK_API_VERSION, MODULE_MANIFEST_SCHEMA_VERSION, MODULE_SDK_API_VERSION,
    MODULE_SDK_ARCHITECTURES, MODULE_SDK_BOOT_MODES, MODULE_SDK_RUST_TOOLCHAIN, OsConfig,
    ResolvedGraph, Result, validate_capability_name, validate_module_name,
    validate_safe_relative_path,
};

const MAX_MANIFESTS: usize = 1_024;
const MAX_GRAPH_ITEMS: usize = 256;
const LEGACY_MODULE_MANIFEST_SCHEMA_VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ModuleManifest {
    #[serde(skip)]
    pub manifest_path: PathBuf,
    pub schema_version: u32,
    pub name: String,
    pub version: String,
    pub description: String,
    pub package: ModulePackageMetadata,
    pub compatibility: ModuleCompatibility,
    pub kind: ModuleKind,
    pub dependencies: Vec<String>,
    pub optional_dependencies: Vec<String>,
    pub dependency_requirements: BTreeMap<String, String>,
    pub optional_dependency_requirements: BTreeMap<String, String>,
    pub provides: Vec<String>,
    pub exclusive_provides: Vec<String>,
    pub requires: Vec<String>,
    pub init_phase: InitPhase,
    pub shell_commands: Vec<String>,
    pub feature_dependencies: BTreeMap<String, Vec<String>>,
    pub conflicts: Vec<String>,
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
        let value: toml::Value = toml::from_str(source).map_err(|source| Error::Toml {
            path: path.to_path_buf(),
            source,
        })?;
        let table = value.as_table().ok_or_else(|| Error::InvalidManifest {
            path: path.to_path_buf(),
            module: "<unknown>".into(),
            message: "manifest root must be a TOML table".into(),
        })?;
        let module_name = table
            .get("module")
            .and_then(toml::Value::as_table)
            .and_then(|module| module.get("name"))
            .and_then(toml::Value::as_str)
            .or_else(|| table.get("name").and_then(toml::Value::as_str))
            .unwrap_or("<unknown>")
            .to_owned();
        let schema_version = manifest_schema(table, &module_name, path)?;
        let mut manifest = match schema_version {
            LEGACY_MODULE_MANIFEST_SCHEMA_VERSION => {
                if table.contains_key("module") {
                    parse_toml::<LegacyNestedManifest>(source, path)?.normalize()
                } else {
                    parse_toml::<LegacyFlatManifest>(source, path)?.normalize()
                }
            }
            MODULE_MANIFEST_SCHEMA_VERSION => {
                if !table.contains_key("schema_version") || table.contains_key("schema") {
                    return Err(Error::InvalidManifest {
                        path: path.to_path_buf(),
                        module: module_name,
                        message: "schema 2 requires `schema_version = 2`".into(),
                    });
                }
                parse_toml::<Schema2Manifest>(source, path)?.normalize()
            }
            unsupported => {
                return Err(Error::InvalidManifest {
                    path: path.to_path_buf(),
                    module: module_name,
                    message: format!(
                        "unsupported schema version {unsupported}; expected {LEGACY_MODULE_MANIFEST_SCHEMA_VERSION} or {MODULE_MANIFEST_SCHEMA_VERSION}"
                    ),
                });
            }
        };
        manifest.manifest_path = path.to_path_buf();
        manifest.validate()?;
        Ok(manifest)
    }

    /// Validates manifest names, metadata, relationships, paths, and schemas.
    ///
    /// # Errors
    ///
    /// Returns an error describing the first invalid manifest invariant.
    #[allow(
        clippy::too_many_lines,
        reason = "manifest validation keeps cross-field invariants in one ordered pass"
    )]
    pub fn validate(&self) -> Result<()> {
        if self.schema_version != LEGACY_MODULE_MANIFEST_SCHEMA_VERSION
            && self.schema_version != MODULE_MANIFEST_SCHEMA_VERSION
        {
            return self.invalid(format!(
                "unsupported schema_version {}; expected {LEGACY_MODULE_MANIFEST_SCHEMA_VERSION} or {MODULE_MANIFEST_SCHEMA_VERSION}",
                self.schema_version
            ));
        }
        validate_module_name(&self.name).map_err(|error| self.invalid_error(error.to_string()))?;
        Version::parse(&self.version).map_err(|error| {
            self.invalid_error(format!("version must be valid SemVer: {error}"))
        })?;
        validate_manifest_text(&self.description, 1, 1_024, "description")
            .map_err(|message| self.invalid_error(message))?;
        validate_safe_relative_path(&self.crate_path, "module crate").map_err(|error| {
            self.invalid_error(format!(
                "build.crate_path `{}` is invalid; expected a relative path contained by the module root, for example `.` or `src/module`: {error}",
                self.crate_path.display()
            ))
        })?;

        validate_list_size(self, "dependencies", self.dependencies.len())?;
        validate_list_size(
            self,
            "optional_dependencies",
            self.optional_dependencies.len(),
        )?;
        validate_list_size(self, "provides", self.provides.len())?;
        validate_list_size(self, "exclusive_provides", self.exclusive_provides.len())?;
        validate_list_size(self, "requires", self.requires.len())?;
        validate_list_size(self, "shell_commands", self.shell_commands.len())?;
        validate_list_size(self, "conflicts", self.conflicts.len())?;
        validate_unique(self, "dependency", &self.dependencies)?;
        validate_unique(self, "optional dependency", &self.optional_dependencies)?;
        validate_unique(self, "provided capability", &self.provides)?;
        validate_unique(
            self,
            "exclusively provided capability",
            &self.exclusive_provides,
        )?;
        validate_unique(self, "required capability", &self.requires)?;
        validate_unique(self, "shell command", &self.shell_commands)?;
        validate_unique(self, "conflict", &self.conflicts)?;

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
        for capability in &self.exclusive_provides {
            validate_capability_name(capability)
                .map_err(|error| self.invalid_error(error.to_string()))?;
            if !self.provides.contains(capability) {
                return self.invalid(format!(
                    "exclusive capability `{capability}` must also appear in provides"
                ));
            }
        }
        for command in &self.shell_commands {
            validate_command_name(command).map_err(|message| self.invalid_error(message))?;
        }
        for related in &self.conflicts {
            validate_module_name(related).map_err(|error| self.invalid_error(error.to_string()))?;
            if related == &self.name {
                return self.invalid("a module cannot conflict with itself");
            }
            if self.dependencies.contains(related) || self.optional_dependencies.contains(related) {
                return self.invalid(format!(
                    "module `{related}` cannot be both a dependency and a conflict"
                ));
            }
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
        if self.schema_version == MODULE_MANIFEST_SCHEMA_VERSION {
            self.validate_schema_2()?;
        }
        Ok(())
    }

    fn validate_schema_2(&self) -> Result<()> {
        self.package
            .validate()
            .map_err(|message| self.invalid_error(message))?;
        self.compatibility
            .validate()
            .map_err(|message| self.invalid_error(message))?;
        validate_requirement_map(
            self,
            "dependencies",
            &self.dependencies,
            &self.dependency_requirements,
        )?;
        validate_requirement_map(
            self,
            "optional_dependencies",
            &self.optional_dependencies,
            &self.optional_dependency_requirements,
        )?;
        if self.feature_dependencies.len() > MAX_GRAPH_ITEMS {
            return self.invalid(format!(
                "features cannot contain more than {MAX_GRAPH_ITEMS} entries"
            ));
        }
        let mut activated = BTreeSet::new();
        for (feature, dependencies) in &self.feature_dependencies {
            validate_feature_name(feature)
                .map_err(|message| self.invalid_error(format!("feature `{feature}`: {message}")))?;
            validate_unique(self, "feature dependency", dependencies)?;
            for dependency in dependencies {
                if !self.optional_dependencies.contains(dependency) {
                    return self.invalid(format!(
                        "feature `{feature}` activates `{dependency}`, which is not an optional dependency"
                    ));
                }
                activated.insert(dependency.as_str());
            }
        }
        if let Some(dependency) = self
            .optional_dependencies
            .iter()
            .find(|dependency| !activated.contains(dependency.as_str()))
        {
            return self.invalid(format!(
                "optional dependency `{dependency}` is not activated by any feature"
            ));
        }
        self.implementation
            .validate_schema_2()
            .map_err(|message| self.invalid_error(message))
    }

    fn invalid<T>(&self, message: impl Into<String>) -> Result<T> {
        Err(self.invalid_error(message))
    }

    fn invalid_error(&self, message: impl Into<String>) -> Error {
        Error::InvalidManifest {
            path: self.manifest_path.clone(),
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

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct ModulePackageMetadata {
    pub display_name: String,
    pub authors: Vec<String>,
    pub publisher: String,
    pub license: String,
    pub repository: String,
    pub documentation: String,
    pub keywords: Vec<String>,
}

impl ModulePackageMetadata {
    fn validate(&self) -> std::result::Result<(), String> {
        validate_manifest_text(&self.display_name, 1, 128, "package.display_name")?;
        validate_manifest_text(&self.publisher, 1, 128, "package.publisher")?;
        validate_license(&self.license)?;
        validate_https_url(&self.repository, "package.repository")?;
        validate_https_url(&self.documentation, "package.documentation")?;
        if self.authors.is_empty() || self.authors.len() > 32 {
            return Err("package.authors must contain between 1 and 32 entries".into());
        }
        let mut authors = BTreeSet::new();
        for author in &self.authors {
            validate_manifest_text(author, 1, 128, "package author")?;
            if !authors.insert(author) {
                return Err(format!("duplicate package author `{author}`"));
            }
        }
        if self.keywords.is_empty() || self.keywords.len() > 32 {
            return Err("package.keywords must contain between 1 and 32 entries".into());
        }
        let mut keywords = BTreeSet::new();
        for keyword in &self.keywords {
            validate_slug(keyword, "package keyword")?;
            if !keywords.insert(keyword) {
                return Err(format!("duplicate package keyword `{keyword}`"));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct ModuleCompatibility {
    pub framework: String,
    pub sdk: String,
    pub architectures: Vec<String>,
    pub boot_modes: Vec<String>,
    pub rust_toolchain: String,
}

impl ModuleCompatibility {
    fn validate(&self) -> std::result::Result<(), String> {
        validate_compatible_requirement(
            &self.framework,
            FRAMEWORK_API_VERSION,
            "compatibility.framework",
        )?;
        validate_compatible_requirement(&self.sdk, MODULE_SDK_API_VERSION, "compatibility.sdk")?;
        validate_supported_values(
            &self.architectures,
            MODULE_SDK_ARCHITECTURES,
            "compatibility.architectures",
        )?;
        validate_supported_values(
            &self.boot_modes,
            MODULE_SDK_BOOT_MODES,
            "compatibility.boot_modes",
        )?;
        if self.rust_toolchain != MODULE_SDK_RUST_TOOLCHAIN {
            return Err(format!(
                "compatibility.rust_toolchain must be exactly `{MODULE_SDK_RUST_TOOLCHAIN}`"
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "the external build contract intentionally records independent policy flags"
)]
pub struct ModuleImplementation {
    pub crate_name: String,
    pub package: String,
    pub registration: String,
    pub no_std: bool,
    pub unsafe_allowed: bool,
    pub default_features: bool,
    pub features: Vec<String>,
    pub target_features: Vec<String>,
    pub build_rs: bool,
    pub generated_code: bool,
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

    fn validate_schema_2(&self) -> std::result::Result<(), String> {
        if !self.registration.contains("::") {
            return Err(
                "build.registration must include its Rust crate prefix for schema 2".into(),
            );
        }
        validate_named_feature_list(&self.features, "build.features")?;
        validate_named_feature_list(&self.target_features, "build.target_features")?;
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
        Self::load_with_manifest_files(roots, std::iter::empty::<PathBuf>())
    }

    /// Loads recursive legacy `module.toml` roots plus exact external manifest files.
    ///
    /// Recursive discovery remains limited to files named `module.toml`. Each
    /// explicit path is loaded exactly once as supplied; its surrounding
    /// directory is not searched for other external manifests.
    ///
    /// # Errors
    ///
    /// Returns an error for inaccessible roots, symlink or non-regular explicit
    /// manifests, invalid or duplicate manifests, an oversized combined
    /// catalog, or invalid cross-manifest graph semantics.
    pub fn load_with_manifest_files<I, P, J, Q>(roots: I, explicit_manifests: J) -> Result<Self>
    where
        I: IntoIterator<Item = P>,
        P: AsRef<Path>,
        J: IntoIterator<Item = Q>,
        Q: AsRef<Path>,
    {
        let mut files = Vec::new();
        for root in roots {
            collect_manifest_files(root.as_ref(), 0, &mut files)?;
        }
        for manifest in explicit_manifests {
            let path = manifest.as_ref();
            validate_explicit_manifest_file(path)?;
            files.push(path.to_path_buf());
        }
        Self::load_manifest_files(files)
    }

    fn load_manifest_files(mut files: Vec<PathBuf>) -> Result<Self> {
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
            for dependency in &loaded.manifest.dependencies {
                let Some(dependency_module) = self.modules.get(dependency) else {
                    return Err(Error::UnknownDependency {
                        module: loaded.manifest.name.clone(),
                        dependency: dependency.clone(),
                    });
                };
                let requirement = loaded
                    .manifest
                    .dependency_requirements
                    .get(dependency)
                    .map_or("*", String::as_str);
                let requirement = VersionReq::parse(requirement).map_err(|error| {
                    loaded.manifest.invalid_error(format!(
                        "dependency `{dependency}` has invalid version requirement: {error}"
                    ))
                })?;
                let actual =
                    Version::parse(&dependency_module.manifest.version).map_err(|error| {
                        dependency_module
                            .manifest
                            .invalid_error(format!("version must be valid SemVer: {error}"))
                    })?;
                if !requirement.matches(&actual) {
                    return Err(Error::IncompatibleDependencyVersion {
                        module: loaded.manifest.name.clone(),
                        dependency: dependency.clone(),
                        requirement: requirement.to_string(),
                        actual: actual.to_string(),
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
        let graph =
            resolve_modules_with_features(self, &config.modules.enabled, &config.modules.features)?;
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
#[serde(deny_unknown_fields)]
struct LegacyNestedManifest {
    #[serde(alias = "schema")]
    schema_version: u32,
    module: LegacyNestedModuleMetadata,
    implementation: LegacyModuleImplementation,
    #[serde(default)]
    config_schema: BTreeMap<String, ConfigFieldSchema>,
}

impl LegacyNestedManifest {
    fn normalize(self) -> ModuleManifest {
        let dependencies = self.module.dependencies;
        let optional_dependencies = self.module.optional_dependencies;
        ModuleManifest {
            manifest_path: PathBuf::from("<unvalidated>"),
            schema_version: self.schema_version,
            package: legacy_package(&self.module.name),
            compatibility: legacy_compatibility(),
            dependency_requirements: wildcard_requirements(&dependencies),
            optional_dependency_requirements: wildcard_requirements(&optional_dependencies),
            name: self.module.name,
            version: self.module.version,
            description: self.module.description,
            kind: self.module.kind,
            dependencies,
            optional_dependencies,
            provides: self.module.provides,
            exclusive_provides: Vec::new(),
            requires: self.module.requires,
            init_phase: self.module.phase,
            shell_commands: self.module.shell_commands,
            feature_dependencies: BTreeMap::new(),
            conflicts: Vec::new(),
            config_schema: self.config_schema,
            crate_path: self.module.crate_path,
            implementation: self.implementation.normalize(),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct LegacyNestedModuleMetadata {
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
struct LegacyModuleImplementation {
    #[serde(rename = "crate")]
    crate_name: String,
    package: String,
    registration: String,
    no_std: bool,
    #[serde(default)]
    unsafe_allowed: bool,
}

impl LegacyModuleImplementation {
    fn normalize(self) -> ModuleImplementation {
        ModuleImplementation {
            crate_name: self.crate_name,
            package: self.package,
            registration: self.registration,
            no_std: self.no_std,
            unsafe_allowed: self.unsafe_allowed,
            default_features: true,
            features: Vec::new(),
            target_features: Vec::new(),
            build_rs: true,
            generated_code: true,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct LegacyFlatManifest {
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

impl LegacyFlatManifest {
    fn normalize(self) -> ModuleManifest {
        let crate_name = self.name.replace('-', "_");
        let dependencies = self.dependencies;
        let optional_dependencies = self.optional_dependencies;
        ModuleManifest {
            manifest_path: PathBuf::from("<unvalidated>"),
            schema_version: self.schema,
            package: legacy_package(&self.name),
            compatibility: legacy_compatibility(),
            dependency_requirements: wildcard_requirements(&dependencies),
            optional_dependency_requirements: wildcard_requirements(&optional_dependencies),
            name: self.name.clone(),
            version: self.version,
            description: self.description,
            kind: self.kind,
            dependencies,
            optional_dependencies,
            provides: self.provides,
            exclusive_provides: Vec::new(),
            requires: self.requires,
            init_phase: self.init_phase,
            shell_commands: self.shell_commands,
            feature_dependencies: BTreeMap::new(),
            conflicts: Vec::new(),
            config_schema: self.config_schema,
            crate_path: self.implementation,
            implementation: ModuleImplementation {
                crate_name: crate_name.clone(),
                package: self.name,
                registration: format!("{crate_name}::register"),
                no_std: true,
                unsafe_allowed: false,
                default_features: true,
                features: Vec::new(),
                target_features: Vec::new(),
                build_rs: true,
                generated_code: true,
            },
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Schema2Manifest {
    schema_version: u32,
    package: Schema2PackageMetadata,
    compatibility: Schema2Compatibility,
    module: Schema2ModuleContract,
    build: Schema2BuildContract,
    config_schema: BTreeMap<String, ConfigFieldSchema>,
}

impl Schema2Manifest {
    fn normalize(self) -> ModuleManifest {
        let dependencies = self.module.dependencies.keys().cloned().collect();
        let optional_dependencies = self.module.optional_dependencies.keys().cloned().collect();
        let crate_name = self.build.registration.split_once("::").map_or_else(
            || self.build.package.replace('-', "_"),
            |(name, _)| name.into(),
        );
        ModuleManifest {
            manifest_path: PathBuf::from("<unvalidated>"),
            schema_version: self.schema_version,
            name: self.module.name,
            version: self.module.version,
            description: self.module.description,
            package: self.package.normalize(),
            compatibility: self.compatibility.normalize(),
            kind: self.module.kind,
            dependencies,
            optional_dependencies,
            dependency_requirements: self.module.dependencies,
            optional_dependency_requirements: self.module.optional_dependencies,
            provides: self.module.provides,
            exclusive_provides: self.module.exclusive_provides,
            requires: self.module.requires,
            init_phase: self.module.phase,
            shell_commands: self.module.commands,
            feature_dependencies: self.module.features,
            conflicts: self.module.conflicts,
            config_schema: self.config_schema,
            crate_path: self.build.crate_path,
            implementation: ModuleImplementation {
                crate_name,
                package: self.build.package,
                registration: self.build.registration,
                no_std: self.build.no_std,
                unsafe_allowed: self.build.unsafe_allowed,
                default_features: self.build.default_features,
                features: self.build.features,
                target_features: self.build.target_features,
                build_rs: self.build.build_rs,
                generated_code: self.build.generated_code,
            },
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Schema2PackageMetadata {
    display_name: String,
    authors: Vec<String>,
    publisher: String,
    license: String,
    repository: String,
    documentation: String,
    keywords: Vec<String>,
}

impl Schema2PackageMetadata {
    fn normalize(self) -> ModulePackageMetadata {
        ModulePackageMetadata {
            display_name: self.display_name,
            authors: self.authors,
            publisher: self.publisher,
            license: self.license,
            repository: self.repository,
            documentation: self.documentation,
            keywords: self.keywords,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Schema2Compatibility {
    framework: String,
    sdk: String,
    architectures: Vec<String>,
    boot_modes: Vec<String>,
    rust_toolchain: String,
}

impl Schema2Compatibility {
    fn normalize(self) -> ModuleCompatibility {
        ModuleCompatibility {
            framework: self.framework,
            sdk: self.sdk,
            architectures: self.architectures,
            boot_modes: self.boot_modes,
            rust_toolchain: self.rust_toolchain,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Schema2ModuleContract {
    name: String,
    version: String,
    description: String,
    kind: ModuleKind,
    phase: InitPhase,
    dependencies: BTreeMap<String, String>,
    optional_dependencies: BTreeMap<String, String>,
    provides: Vec<String>,
    exclusive_provides: Vec<String>,
    requires: Vec<String>,
    commands: Vec<String>,
    features: BTreeMap<String, Vec<String>>,
    conflicts: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "the schema-2 build contract requires each policy flag explicitly"
)]
struct Schema2BuildContract {
    crate_path: PathBuf,
    package: String,
    registration: String,
    no_std: bool,
    unsafe_allowed: bool,
    default_features: bool,
    features: Vec<String>,
    target_features: Vec<String>,
    build_rs: bool,
    generated_code: bool,
}

fn parse_toml<T>(source: &str, path: &Path) -> Result<T>
where
    T: for<'de> Deserialize<'de>,
{
    toml::from_str(source).map_err(|source| Error::Toml {
        path: path.to_path_buf(),
        source,
    })
}

fn manifest_schema(table: &toml::Table, module: &str, path: &Path) -> Result<u32> {
    let schema_version = table.get("schema_version");
    let schema = table.get("schema");
    if schema_version.is_some() && schema.is_some() {
        return Err(Error::InvalidManifest {
            path: path.to_path_buf(),
            module: module.into(),
            message: "manifest cannot declare both `schema_version` and `schema`".into(),
        });
    }
    let value = schema_version
        .or(schema)
        .ok_or_else(|| Error::InvalidManifest {
            path: path.to_path_buf(),
            module: module.into(),
            message: "manifest must declare `schema_version` or legacy `schema`".into(),
        })?;
    let integer = value.as_integer().ok_or_else(|| Error::InvalidManifest {
        path: path.to_path_buf(),
        module: module.into(),
        message: "manifest schema version must be an integer".into(),
    })?;
    u32::try_from(integer).map_err(|_| Error::InvalidManifest {
        path: path.to_path_buf(),
        module: module.into(),
        message: "manifest schema version must fit in an unsigned 32-bit integer".into(),
    })
}

fn legacy_package(name: &str) -> ModulePackageMetadata {
    ModulePackageMetadata {
        display_name: name.into(),
        ..ModulePackageMetadata::default()
    }
}

fn legacy_compatibility() -> ModuleCompatibility {
    ModuleCompatibility {
        framework: "*".into(),
        sdk: "*".into(),
        architectures: MODULE_SDK_ARCHITECTURES
            .iter()
            .map(|value| (*value).into())
            .collect(),
        boot_modes: MODULE_SDK_BOOT_MODES
            .iter()
            .map(|value| (*value).into())
            .collect(),
        rust_toolchain: MODULE_SDK_RUST_TOOLCHAIN.into(),
    }
}

fn wildcard_requirements(names: &[String]) -> BTreeMap<String, String> {
    names
        .iter()
        .map(|name| (name.clone(), "*".into()))
        .collect()
}

fn validate_requirement_map(
    manifest: &ModuleManifest,
    field: &str,
    names: &[String],
    requirements: &BTreeMap<String, String>,
) -> Result<()> {
    if names.len() != requirements.len()
        || names.iter().any(|name| !requirements.contains_key(name))
    {
        return manifest.invalid(format!(
            "{field} names and version requirements must describe the same modules"
        ));
    }
    for (name, requirement) in requirements {
        validate_module_name(name).map_err(|error| manifest.invalid_error(error.to_string()))?;
        validate_version_requirement(requirement, field)
            .map_err(|message| manifest.invalid_error(format!("module `{name}`: {message}")))?;
    }
    Ok(())
}

fn validate_version_requirement(
    requirement: &str,
    field: &str,
) -> std::result::Result<VersionReq, String> {
    let parsed = VersionReq::parse(requirement)
        .map_err(|error| format!("{field} must contain valid SemVer requirements: {error}"))?;
    if requirement_uses_wildcard(requirement) {
        return Err(format!("{field} cannot use wildcard requirements"));
    }
    Ok(parsed)
}

fn requirement_uses_wildcard(requirement: &str) -> bool {
    requirement.split(',').any(|comparator| {
        let version = comparator.trim_start_matches(|character: char| {
            character.is_ascii_whitespace() || matches!(character, '=' | '^' | '~' | '>' | '<')
        });
        let core = version.split(['-', '+']).next().unwrap_or_default();
        core.split('.')
            .map(str::trim)
            .any(|component| component == "*" || component == "x" || component == "X")
    })
}

fn validate_compatible_requirement(
    requirement: &str,
    actual: &str,
    field: &str,
) -> std::result::Result<(), String> {
    let requirement = validate_version_requirement(requirement, field)?;
    let actual = Version::parse(actual).map_err(|error| {
        format!("internal version `{actual}` used for {field} is invalid: {error}")
    })?;
    if !requirement.matches(&actual) {
        return Err(format!(
            "{field} requirement `{requirement}` is incompatible with `{actual}`"
        ));
    }
    Ok(())
}

fn validate_supported_values(
    values: &[String],
    supported: &[&str],
    field: &str,
) -> std::result::Result<(), String> {
    if values.is_empty() {
        return Err(format!("{field} cannot be empty"));
    }
    let mut seen = BTreeSet::new();
    for value in values {
        if !supported.contains(&value.as_str()) {
            return Err(format!(
                "{field} contains unsupported value `{value}`; supported values: {}",
                supported.join(", ")
            ));
        }
        if !seen.insert(value) {
            return Err(format!("{field} contains duplicate value `{value}`"));
        }
    }
    Ok(())
}

pub(crate) fn validate_license(value: &str) -> std::result::Result<(), String> {
    validate_manifest_text(value, 1, 128, "package.license")?;
    let tokens = tokenize_spdx(value)?;
    let mut parser = SpdxParser {
        tokens,
        position: 0,
    };
    parser.parse_expression()?;
    if parser.position != parser.tokens.len() {
        return Err(format!(
            "package.license contains unexpected token `{}`; example: `MIT OR Apache-2.0`",
            parser.tokens[parser.position].display()
        ));
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum SpdxToken {
    Identifier,
    And,
    Or,
    With,
    LeftParenthesis,
    RightParenthesis,
}

impl SpdxToken {
    fn display(self) -> &'static str {
        match self {
            Self::Identifier => "license identifier",
            Self::And => "AND",
            Self::Or => "OR",
            Self::With => "WITH",
            Self::LeftParenthesis => "(",
            Self::RightParenthesis => ")",
        }
    }
}

fn tokenize_spdx(value: &str) -> std::result::Result<Vec<SpdxToken>, String> {
    let mut tokens = Vec::new();
    let mut position = 0;
    while position < value.len() {
        let remaining = &value[position..];
        let first = remaining
            .chars()
            .next()
            .expect("position is within the SPDX expression");
        if first.is_ascii_whitespace() {
            position += first.len_utf8();
            continue;
        }
        if first == '(' || first == ')' {
            tokens.push(if first == '(' {
                SpdxToken::LeftParenthesis
            } else {
                SpdxToken::RightParenthesis
            });
            position += 1;
            continue;
        }
        let length = remaining
            .find(|character: char| {
                character.is_ascii_whitespace() || matches!(character, '(' | ')')
            })
            .unwrap_or(remaining.len());
        let word = &remaining[..length];
        let token = match word {
            "AND" => SpdxToken::And,
            "OR" => SpdxToken::Or,
            "WITH" => SpdxToken::With,
            _ => {
                if !is_spdx_identifier(word) {
                    return Err(format!(
                        "package.license contains invalid SPDX identifier `{word}`; example: `MIT OR Apache-2.0`"
                    ));
                }
                SpdxToken::Identifier
            }
        };
        tokens.push(token);
        position += length;
    }
    if tokens.is_empty() {
        return Err("package.license cannot be empty; example: `MIT`".into());
    }
    Ok(tokens)
}

fn is_spdx_identifier(value: &str) -> bool {
    value
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphanumeric)
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'+'))
}

struct SpdxParser {
    tokens: Vec<SpdxToken>,
    position: usize,
}

impl SpdxParser {
    fn parse_expression(&mut self) -> std::result::Result<(), String> {
        self.parse_and_expression()?;
        while self.take(|token| matches!(token, SpdxToken::Or)) {
            self.parse_and_expression()?;
        }
        Ok(())
    }

    fn parse_and_expression(&mut self) -> std::result::Result<(), String> {
        self.parse_primary()?;
        while self.take(|token| matches!(token, SpdxToken::And)) {
            self.parse_primary()?;
        }
        Ok(())
    }

    fn parse_primary(&mut self) -> std::result::Result<(), String> {
        match self.tokens.get(self.position).copied() {
            Some(SpdxToken::Identifier) => {
                self.position += 1;
                if self.take(|token| matches!(token, SpdxToken::With)) {
                    match self.tokens.get(self.position) {
                        Some(SpdxToken::Identifier) => self.position += 1,
                        _ => {
                            return Err(
                                "package.license `WITH` must be followed by an SPDX exception identifier; example: `Apache-2.0 WITH LLVM-exception`".into(),
                            );
                        }
                    }
                }
                Ok(())
            }
            Some(SpdxToken::LeftParenthesis) => {
                self.position += 1;
                self.parse_expression()?;
                if !self.take(|token| matches!(token, SpdxToken::RightParenthesis)) {
                    return Err(
                        "package.license has an unmatched `(`; example: `(MIT OR Apache-2.0) AND BSD-2-Clause`".into(),
                    );
                }
                Ok(())
            }
            Some(token) => Err(format!(
                "package.license expected a license identifier or `(`, found `{}`; example: `MIT OR Apache-2.0`",
                token.display()
            )),
            None => Err(
                "package.license ended before a license identifier; example: `MIT OR Apache-2.0`"
                    .into(),
            ),
        }
    }

    fn take(&mut self, predicate: impl FnOnce(SpdxToken) -> bool) -> bool {
        if self
            .tokens
            .get(self.position)
            .copied()
            .is_some_and(predicate)
        {
            self.position += 1;
            true
        } else {
            false
        }
    }
}

fn validate_https_url(value: &str, field: &str) -> std::result::Result<(), String> {
    validate_manifest_text(value, 9, 2_048, field)?;
    let Some(remainder) = value.strip_prefix("https://") else {
        return Err(format!(
            "{field} `{value}` must be an absolute HTTPS URL; example: `https://example.com/project`"
        ));
    };
    if value.bytes().any(|byte| {
        byte.is_ascii_control() || byte.is_ascii_whitespace() || matches!(byte, b'\\' | b'@')
    }) {
        return Err(format!(
            "{field} `{value}` must not contain credentials, whitespace, controls, or backslashes"
        ));
    }
    let authority = remainder.split(['/', '?', '#']).next().unwrap_or_default();
    let (host, port) = authority
        .rsplit_once(':')
        .map_or((authority, None), |(host, port)| (host, Some(port)));
    let labels = host.split('.').collect::<Vec<_>>();
    let valid_host = labels.len() >= 2
        && labels.iter().all(|label| {
            !label.is_empty()
                && label.len() <= 63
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
        });
    let valid_port = port.is_none_or(|port| {
        !port.is_empty()
            && port.bytes().all(|byte| byte.is_ascii_digit())
            && port.parse::<u16>().is_ok_and(|value| value != 0)
    });
    if !valid_host || !valid_port {
        return Err(format!(
            "{field} `{value}` has an invalid HTTPS authority; example: `https://example.com/project`"
        ));
    }
    Ok(())
}

fn validate_feature_name(value: &str) -> std::result::Result<(), String> {
    if value.is_empty()
        || value.len() > 64
        || !value.as_bytes()[0].is_ascii_alphanumeric()
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'+' | b'.'))
    {
        return Err(
            "must start with an ASCII letter or digit and contain 1..=64 ASCII letters, digits, hyphens, underscores, pluses, or dots".into(),
        );
    }
    Ok(())
}

fn validate_named_feature_list(values: &[String], field: &str) -> std::result::Result<(), String> {
    if values.len() > MAX_GRAPH_ITEMS {
        return Err(format!(
            "{field} cannot contain more than {MAX_GRAPH_ITEMS} entries"
        ));
    }
    let mut seen = BTreeSet::new();
    for value in values {
        validate_feature_name(value).map_err(|message| format!("{field} `{value}` {message}"))?;
        if !seen.insert(value) {
            return Err(format!("{field} contains duplicate `{value}`"));
        }
    }
    Ok(())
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

fn validate_explicit_manifest_file(path: &Path) -> Result<()> {
    let metadata = fs::symlink_metadata(path).map_err(|source| Error::Io {
        path: path.to_path_buf(),
        source,
    })?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(Error::InvalidConfig(format!(
            "explicit module manifest `{}` must be a regular non-symlink file",
            path.display()
        )));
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
