use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use custom_os_module_package::{InstallSource, parse_install_source};
use semver::Version;
use serde::{Deserialize, Deserializer, Serialize};

use crate::error::read_to_string;
use crate::manifest::validate_license;
use crate::names::{validate_command_name, validate_feature_name, validate_slug};
use crate::{
    BOOTSTRAP_MODULES, Error, LEGACY_OS_CONFIG_SCHEMA_VERSION, ProfileCatalog, Result,
    SCHEMA_VERSION, validate_module_name, validate_os_name, validate_profile_name,
    validate_safe_relative_path,
};

const MAX_MODULES: usize = 256;
const MAX_KERNEL_FEATURES: usize = 128;
const MAX_MODULE_CONFIGS: usize = 256;
const MAX_QEMU_ARGS: usize = 128;
const MAX_SOURCE_SPEC_BYTES: usize = 2_048;
const DEFAULT_MAX_SOURCE_BYTES: u64 = 16 * 1024 * 1024;
const DEFAULT_MAX_SOURCE_FILES: usize = 4_096;

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct OsConfig {
    pub schema: u32,
    pub os: OsMetadata,
    pub target: TargetConfig,
    #[serde(default)]
    pub profile: ProfileSelection,
    #[serde(default)]
    pub modules: ModuleSelection,
    #[serde(default)]
    pub kernel: KernelConfig,
    #[serde(default)]
    pub shell: ShellConfig,
    #[serde(default)]
    pub logging: LoggingConfig,
    #[serde(default)]
    pub memory: MemoryConfig,
    #[serde(default)]
    pub tests: TestConfig,
    #[serde(default)]
    pub qemu: QemuConfig,
}

impl OsConfig {
    /// Loads and validates a `custom-os.toml` file.
    ///
    /// # Errors
    ///
    /// Returns an error when the file cannot be read, parsed, or validated.
    pub fn load(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let source = read_to_string(path)?;
        Self::parse(&source, path)
    }

    /// Parses and validates configuration from TOML text.
    ///
    /// # Errors
    ///
    /// Returns an error when the text is not valid TOML or violates the schema.
    pub fn from_toml_str(source: &str) -> Result<Self> {
        Self::parse(source, Path::new("<inline custom-os.toml>"))
    }

    /// Loads a schema-1 `custom-os.toml` for an explicit migration operation.
    ///
    /// The returned value is upgraded in memory to the current schema. Normal
    /// [`Self::load`] calls reject schema 1 rather than silently upgrading it.
    ///
    /// # Errors
    ///
    /// Returns an error when the file is not a valid schema-1 configuration.
    pub fn load_legacy_for_migration(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let source = read_to_string(path)?;
        Self::parse_legacy_for_migration(&source, path)
    }

    /// Parses and upgrades schema-1 configuration for an explicit migration.
    ///
    /// # Errors
    ///
    /// Returns an error when the text is not a valid schema-1 configuration.
    pub fn from_legacy_toml_str_for_migration(source: &str) -> Result<Self> {
        Self::parse_legacy_for_migration(source, Path::new("<inline custom-os.toml>"))
    }

    fn parse(source: &str, path: &Path) -> Result<Self> {
        let config: Self = toml::from_str(source).map_err(|source| Error::Toml {
            path: path.to_path_buf(),
            source,
        })?;
        config.validate()?;
        Ok(config)
    }

    fn parse_legacy_for_migration(source: &str, path: &Path) -> Result<Self> {
        let mut value: toml::Value = toml::from_str(source).map_err(|source| Error::Toml {
            path: path.to_path_buf(),
            source,
        })?;
        let table = value.as_table_mut().ok_or_else(|| {
            Error::InvalidConfig("legacy configuration root must be a TOML table".into())
        })?;
        let schema = table
            .get("schema")
            .and_then(toml::Value::as_integer)
            .ok_or_else(|| {
                Error::InvalidConfig("legacy configuration must declare integer `schema`".into())
            })?;
        if schema != i64::from(LEGACY_OS_CONFIG_SCHEMA_VERSION) {
            return Err(Error::InvalidConfig(format!(
                "legacy migration requires schema {LEGACY_OS_CONFIG_SCHEMA_VERSION}, found {schema}"
            )));
        }
        if table
            .get("modules")
            .and_then(toml::Value::as_table)
            .is_some_and(|modules| {
                modules.contains_key("sources") || modules.contains_key("policy")
            })
        {
            return Err(Error::InvalidConfig(
                "schema 1 cannot declare modules.sources or modules.policy".into(),
            ));
        }
        table.insert(
            "schema".into(),
            toml::Value::Integer(i64::from(SCHEMA_VERSION)),
        );
        let config: Self = value.try_into().map_err(|source| Error::Toml {
            path: path.to_path_buf(),
            source,
        })?;
        config.validate()?;
        Ok(config)
    }

    /// Validates all target-independent and target-specific configuration invariants.
    ///
    /// # Errors
    ///
    /// Returns an error describing the first invalid field or invariant.
    #[allow(clippy::too_many_lines)]
    pub fn validate(&self) -> Result<()> {
        if self.schema != SCHEMA_VERSION {
            return Err(Error::InvalidConfig(format!(
                "unsupported schema {}; expected {SCHEMA_VERSION}",
                self.schema
            )));
        }
        validate_os_name(&self.os.name)?;
        Version::parse(&self.os.version).map_err(|error| {
            Error::InvalidConfig(format!("OS version must be valid SemVer: {error}"))
        })?;
        validate_text("OS vendor", &self.os.vendor, 1, 128, false)?;
        validate_text("OS description", &self.os.description, 0, 1_024, true)?;

        if self.target.architecture != TargetArchitecture::X86_64 {
            return Err(Error::InvalidConfig(
                "only the x86_64 architecture is supported".into(),
            ));
        }
        if self.target.boot != BootMode::Uefi {
            return Err(Error::InvalidConfig("only UEFI boot is supported".into()));
        }
        validate_profile_name(&self.profile.name)?;

        validate_count("enabled modules", self.modules.enabled.len(), MAX_MODULES)?;
        validate_unique("enabled module", &self.modules.enabled)?;
        for module in &self.modules.enabled {
            validate_module_name(module)?;
        }
        for mandatory in BOOTSTRAP_MODULES {
            if !self
                .modules
                .enabled
                .iter()
                .any(|module| module == mandatory)
            {
                return Err(Error::InvalidConfig(format!(
                    "mandatory bootstrap module `{mandatory}` is not enabled"
                )));
            }
        }
        validate_count(
            "module configuration sections",
            self.modules.config.len(),
            MAX_MODULE_CONFIGS,
        )?;
        validate_count(
            "module feature sections",
            self.modules.features.len(),
            MAX_MODULES,
        )?;
        validate_count(
            "module source declarations",
            self.modules.sources.len(),
            MAX_MODULES,
        )?;
        let mut declared_sources = Vec::new();
        for (module, source) in &self.modules.sources {
            validate_module_name(module)?;
            let identity = parse_module_source(module, source)?;
            if let Some((_, previous, previous_source)) = declared_sources
                .iter()
                .find(|(declared, _, _)| declared == &identity)
            {
                return Err(Error::InvalidConfig(format!(
                    "modules `{previous}` and `{module}` declare the same source identity (`{previous_source}` and `{source}`)"
                )));
            }
            declared_sources.push((identity, module, source));
        }
        self.modules.policy.validate()?;
        for (module, features) in &self.modules.features {
            validate_module_name(module)?;
            validate_count(
                &format!("features for module `{module}`"),
                features.len(),
                MAX_KERNEL_FEATURES,
            )?;
            validate_unique("module feature", features)?;
            for feature in features {
                validate_slug(feature, "module feature").map_err(Error::InvalidConfig)?;
            }
        }
        for (module, value) in &self.modules.config {
            validate_module_name(module)?;
            if !value.is_table() {
                return Err(Error::InvalidConfig(format!(
                    "configuration for module `{module}` must be a TOML table"
                )));
            }
        }

        validate_count(
            "kernel features",
            self.kernel.features.len(),
            MAX_KERNEL_FEATURES,
        )?;
        validate_unique("kernel feature", &self.kernel.features)?;
        for feature in &self.kernel.features {
            validate_feature_name(feature).map_err(Error::InvalidConfig)?;
        }

        validate_text("shell banner", &self.shell.banner, 0, 4_096, true)?;
        validate_text("shell prompt", &self.shell.prompt, 1, 128, false)?;
        validate_command_name(&self.shell.default_command).map_err(Error::InvalidConfig)?;

        if !(64..=1_048_576).contains(&self.memory.heap_initial_kib) {
            return Err(Error::InvalidConfig(
                "memory.heap_initial_kib must be between 64 and 1048576".into(),
            ));
        }
        if self.memory.heap_max_kib < self.memory.heap_initial_kib
            || self.memory.heap_max_kib > 4_194_304
        {
            return Err(Error::InvalidConfig(
                "memory.heap_max_kib must be at least heap_initial_kib and no more than 4194304"
                    .into(),
            ));
        }
        if !(16..=16_384).contains(&self.memory.stack_kib) {
            return Err(Error::InvalidConfig(
                "memory.stack_kib must be between 16 and 16384".into(),
            ));
        }
        if self
            .memory
            .physical_memory_limit_mib
            .is_some_and(|limit| !(16..=1_048_576).contains(&limit))
        {
            return Err(Error::InvalidConfig(
                "memory.physical_memory_limit_mib must be between 16 and 1048576".into(),
            ));
        }

        if !(1..=600).contains(&self.tests.boot_timeout_seconds) {
            return Err(Error::InvalidConfig(
                "tests.boot_timeout_seconds must be between 1 and 600".into(),
            ));
        }
        if self.tests.expected_serial.len() > 64 {
            return Err(Error::InvalidConfig(
                "tests.expected_serial cannot contain more than 64 markers".into(),
            ));
        }
        for marker in &self.tests.expected_serial {
            validate_text("serial test marker", marker, 1, 512, true)?;
        }
        if self.tests.smoke_commands.len() > 64 {
            return Err(Error::InvalidConfig(
                "tests.smoke_commands cannot contain more than 64 commands".into(),
            ));
        }
        for command in &self.tests.smoke_commands {
            validate_text("smoke command", command, 1, 512, false)?;
        }

        validate_executable_name(&self.qemu.binary)?;
        if !matches!(self.qemu.machine.as_str(), "q35" | "pc") {
            return Err(Error::InvalidConfig(
                "qemu.machine must be `q35` or `pc`".into(),
            ));
        }
        if !(32..=1_048_576).contains(&self.qemu.memory_mib) {
            return Err(Error::InvalidConfig(
                "qemu.memory_mib must be between 32 and 1048576".into(),
            ));
        }
        if !(1..=256).contains(&self.qemu.cpus) {
            return Err(Error::InvalidConfig(
                "qemu.cpus must be between 1 and 256".into(),
            ));
        }
        if let Some(firmware) = &self.qemu.firmware {
            validate_safe_relative_path(firmware, "QEMU firmware")?;
        }
        if self.qemu.extra_args.len() > MAX_QEMU_ARGS {
            return Err(Error::InvalidConfig(format!(
                "qemu.extra_args cannot contain more than {MAX_QEMU_ARGS} arguments"
            )));
        }
        for argument in &self.qemu.extra_args {
            validate_text("QEMU argument", argument, 1, 512, false)?;
        }
        Ok(())
    }

    /// Applies the selected profile while retaining explicitly enabled modules,
    /// kernel features, and explicitly supplied module configuration.
    ///
    /// # Errors
    ///
    /// Returns an error when the profile cannot be resolved or the merge is invalid.
    pub fn with_resolved_profile(&self, profiles: &ProfileCatalog) -> Result<Self> {
        profiles.apply(self)
    }

    /// Serializes validated configuration to deterministic pretty TOML.
    ///
    /// # Errors
    ///
    /// Returns an error when validation or TOML serialization fails.
    pub fn to_toml_string(&self) -> Result<String> {
        self.validate()?;
        Ok(toml::to_string_pretty(self)?)
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct OsMetadata {
    pub name: String,
    pub version: String,
    pub vendor: String,
    #[serde(default)]
    pub description: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TargetConfig {
    pub architecture: TargetArchitecture,
    pub boot: BootMode,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TargetArchitecture {
    X86_64,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum BootMode {
    Uefi,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileSelection {
    #[serde(default = "default_profile")]
    pub name: String,
}

impl Default for ProfileSelection {
    fn default() -> Self {
        Self {
            name: default_profile(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleSelection {
    #[serde(default = "default_modules")]
    pub enabled: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub sources: BTreeMap<String, String>,
    #[serde(default)]
    pub policy: ModuleSourcePolicy,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub features: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub config: BTreeMap<String, toml::Value>,
}

impl Default for ModuleSelection {
    fn default() -> Self {
        Self {
            enabled: default_modules(),
            sources: BTreeMap::new(),
            policy: ModuleSourcePolicy::default(),
            features: BTreeMap::new(),
            config: BTreeMap::new(),
        }
    }
}

/// Security and resource policy for external module sources.
#[allow(
    clippy::struct_excessive_bools,
    reason = "each switch independently gates a user-visible source capability"
)]
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleSourcePolicy {
    #[serde(default = "default_true")]
    pub allow_network: bool,
    #[serde(default)]
    pub allow_local_git: bool,
    #[serde(default)]
    pub allow_dirty_paths: bool,
    #[serde(default)]
    pub allow_unlocked_builds: bool,
    #[serde(default)]
    pub allow_build_scripts: bool,
    #[serde(default)]
    pub allow_proc_macros: bool,
    #[serde(default)]
    pub allow_native_dependencies: bool,
    #[serde(default)]
    pub allow_generated_code: bool,
    #[serde(default)]
    pub allow_unsafe_code: bool,
    #[serde(default, deserialize_with = "deserialize_unique_strings")]
    pub allowed_licenses: BTreeSet<String>,
    #[serde(default, deserialize_with = "deserialize_unique_strings")]
    pub denied_licenses: BTreeSet<String>,
    #[serde(default = "default_max_source_bytes")]
    pub max_source_bytes: u64,
    #[serde(default = "default_max_source_files")]
    pub max_source_files: usize,
}

impl Default for ModuleSourcePolicy {
    fn default() -> Self {
        Self {
            allow_network: true,
            allow_local_git: false,
            allow_dirty_paths: false,
            allow_unlocked_builds: false,
            allow_build_scripts: false,
            allow_proc_macros: false,
            allow_native_dependencies: false,
            allow_generated_code: false,
            allow_unsafe_code: false,
            allowed_licenses: BTreeSet::new(),
            denied_licenses: BTreeSet::new(),
            max_source_bytes: DEFAULT_MAX_SOURCE_BYTES,
            max_source_files: DEFAULT_MAX_SOURCE_FILES,
        }
    }
}

impl ModuleSourcePolicy {
    /// Validates policy limits and license-set invariants.
    ///
    /// # Errors
    ///
    /// Returns an error for unsafe limits or contradictory license rules.
    pub fn validate(&self) -> Result<()> {
        if self.max_source_bytes == 0 || self.max_source_bytes > 1024 * 1024 * 1024 {
            return Err(Error::InvalidConfig(
                "modules.policy.max_source_bytes must be between 1 byte and 1 GiB".into(),
            ));
        }
        if self.max_source_files == 0 || self.max_source_files > 100_000 {
            return Err(Error::InvalidConfig(
                "modules.policy.max_source_files must be between 1 and 100000".into(),
            ));
        }
        for license in self.allowed_licenses.iter().chain(&self.denied_licenses) {
            if license.trim() != license {
                return Err(Error::InvalidConfig(format!(
                    "module policy license `{license}` must not contain surrounding whitespace"
                )));
            }
            validate_license(license).map_err(|message| {
                Error::InvalidConfig(message.replace("package.license", "module policy license"))
            })?;
        }
        if let Some(license) = self
            .allowed_licenses
            .intersection(&self.denied_licenses)
            .next()
        {
            return Err(Error::InvalidConfig(format!(
                "module license `{license}` cannot be both allowed and denied"
            )));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct KernelConfig {
    #[serde(default)]
    pub features: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ShellConfig {
    #[serde(default = "default_banner")]
    pub banner: String,
    #[serde(default = "default_prompt")]
    pub prompt: String,
    #[serde(default = "default_command")]
    pub default_command: String,
}

impl Default for ShellConfig {
    fn default() -> Self {
        Self {
            banner: default_banner(),
            prompt: default_prompt(),
            default_command: default_command(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LoggingConfig {
    #[serde(default)]
    pub level: LogLevel,
    #[serde(default = "default_true")]
    pub serial: bool,
    #[serde(default = "default_true")]
    pub console: bool,
}

impl Default for LoggingConfig {
    fn default() -> Self {
        Self {
            level: LogLevel::default(),
            serial: true,
            console: true,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum LogLevel {
    Trace,
    Debug,
    #[default]
    Info,
    Warn,
    Error,
    Off,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryConfig {
    #[serde(default = "default_heap_initial")]
    pub heap_initial_kib: u64,
    #[serde(default = "default_heap_max")]
    pub heap_max_kib: u64,
    #[serde(default = "default_stack")]
    pub stack_kib: u64,
    #[serde(default)]
    pub physical_memory_limit_mib: Option<u64>,
}

impl Default for MemoryConfig {
    fn default() -> Self {
        Self {
            heap_initial_kib: default_heap_initial(),
            heap_max_kib: default_heap_max(),
            stack_kib: default_stack(),
            physical_memory_limit_mib: None,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TestConfig {
    #[serde(default = "default_true")]
    pub run_boot: bool,
    #[serde(default = "default_boot_timeout")]
    pub boot_timeout_seconds: u64,
    #[serde(default = "default_serial_markers")]
    pub expected_serial: Vec<String>,
    #[serde(default)]
    pub require_shell_ready: bool,
    #[serde(default)]
    pub smoke_commands: Vec<String>,
    #[serde(default)]
    pub exit_after_smoke: bool,
}

impl Default for TestConfig {
    fn default() -> Self {
        Self {
            run_boot: true,
            boot_timeout_seconds: default_boot_timeout(),
            expected_serial: default_serial_markers(),
            require_shell_ready: false,
            smoke_commands: Vec::new(),
            exit_after_smoke: false,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct QemuConfig {
    #[serde(default = "default_qemu_binary")]
    pub binary: String,
    #[serde(default = "default_qemu_machine")]
    pub machine: String,
    #[serde(default)]
    pub accelerator: QemuAccelerator,
    #[serde(default = "default_qemu_memory")]
    pub memory_mib: u64,
    #[serde(default = "default_qemu_cpus")]
    pub cpus: u16,
    #[serde(default = "default_true")]
    pub headless: bool,
    #[serde(default)]
    pub firmware: Option<PathBuf>,
    #[serde(default)]
    pub extra_args: Vec<String>,
}

impl Default for QemuConfig {
    fn default() -> Self {
        Self {
            binary: default_qemu_binary(),
            machine: default_qemu_machine(),
            accelerator: QemuAccelerator::default(),
            memory_mib: default_qemu_memory(),
            cpus: default_qemu_cpus(),
            headless: true,
            firmware: None,
            extra_args: Vec::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum QemuAccelerator {
    #[default]
    Auto,
    Tcg,
    Kvm,
}

fn validate_text(
    field: &str,
    value: &str,
    minimum: usize,
    maximum: usize,
    allow_newlines: bool,
) -> Result<()> {
    if value.len() < minimum || value.len() > maximum {
        return Err(Error::InvalidConfig(format!(
            "{field} must contain {minimum} to {maximum} bytes"
        )));
    }
    if value.chars().any(|character| {
        character.is_control() && !(allow_newlines && matches!(character, '\n' | '\r' | '\t'))
    }) {
        return Err(Error::InvalidConfig(format!(
            "{field} contains a disallowed control character"
        )));
    }
    Ok(())
}

fn validate_count(field: &str, actual: usize, maximum: usize) -> Result<()> {
    if actual > maximum {
        return Err(Error::InvalidConfig(format!(
            "{field} cannot contain more than {maximum} entries"
        )));
    }
    Ok(())
}

fn validate_unique(field: &str, values: &[String]) -> Result<()> {
    let mut seen = BTreeSet::new();
    for value in values {
        if !seen.insert(value) {
            return Err(Error::InvalidConfig(format!("duplicate {field} `{value}`")));
        }
    }
    Ok(())
}

fn parse_module_source(module: &str, source: &str) -> Result<InstallSource> {
    validate_text(
        &format!("source for module `{module}`"),
        source,
        1,
        MAX_SOURCE_SPEC_BYTES,
        false,
    )?;
    if source.trim() != source {
        return Err(Error::InvalidConfig(format!(
            "source for module `{module}` must not contain surrounding whitespace"
        )));
    }
    let parsed = parse_install_source(source).map_err(|message| {
        Error::InvalidConfig(format!("invalid source for module `{module}`: {message}"))
    })?;
    match parsed {
        InstallSource::BuiltIn(_) => Err(Error::InvalidConfig(format!(
            "source for module `{module}` must be an external path or Git source"
        ))),
        InstallSource::Path(_) | InstallSource::Git(_) => Ok(parsed),
    }
}

fn deserialize_unique_strings<'de, D>(
    deserializer: D,
) -> std::result::Result<BTreeSet<String>, D::Error>
where
    D: Deserializer<'de>,
{
    let values = Vec::<String>::deserialize(deserializer)?;
    let mut unique = BTreeSet::new();
    for value in values {
        if !unique.insert(value.clone()) {
            return Err(<D::Error as serde::de::Error>::custom(format!(
                "duplicate value `{value}`"
            )));
        }
    }
    Ok(unique)
}

fn validate_executable_name(value: &str) -> Result<()> {
    if value.is_empty()
        || value.len() > 128
        || !value.as_bytes()[0].is_ascii_alphanumeric()
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err(Error::InvalidConfig(format!(
            "QEMU binary `{value}` must be a command name without path separators"
        )));
    }
    Ok(())
}

fn default_profile() -> String {
    "minimal".into()
}

fn default_modules() -> Vec<String> {
    BOOTSTRAP_MODULES
        .iter()
        .map(|module| (*module).to_owned())
        .collect()
}

fn default_banner() -> String {
    "CUSTOM-OS BOOT OK".into()
}

fn default_prompt() -> String {
    "custom-os> ".into()
}

fn default_command() -> String {
    "help".into()
}

const fn default_true() -> bool {
    true
}

const fn default_max_source_bytes() -> u64 {
    DEFAULT_MAX_SOURCE_BYTES
}

const fn default_max_source_files() -> usize {
    DEFAULT_MAX_SOURCE_FILES
}

const fn default_heap_initial() -> u64 {
    1_024
}

const fn default_heap_max() -> u64 {
    16_384
}

const fn default_stack() -> u64 {
    64
}

const fn default_boot_timeout() -> u64 {
    30
}

fn default_serial_markers() -> Vec<String> {
    vec!["CUSTOM-OS BOOT OK".into()]
}

fn default_qemu_binary() -> String {
    "qemu-system-x86_64".into()
}

fn default_qemu_machine() -> String {
    "q35".into()
}

const fn default_qemu_memory() -> u64 {
    128
}

const fn default_qemu_cpus() -> u16 {
    1
}
