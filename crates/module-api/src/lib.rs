#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

use alloc::vec::Vec;
use core::fmt;
use spin::Mutex;

/// A stable capability name used by module metadata and host-side validation.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum Capability {
    ConsoleOutput,
    SerialOutput,
    MemoryAllocate,
    TimerTicks,
    KeyboardInput,
    FilesystemRead,
    FilesystemWrite,
    ShellCommands,
    AgentIntent,
    AgentConsent,
    AuditAppend,
    Custom(&'static str),
}

impl Capability {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ConsoleOutput => "console.output",
            Self::SerialOutput => "serial.output",
            Self::MemoryAllocate => "memory.allocate",
            Self::TimerTicks => "timer.ticks",
            Self::KeyboardInput => "input.keyboard",
            Self::FilesystemRead => "filesystem.read",
            Self::FilesystemWrite => "filesystem.write",
            Self::ShellCommands => "shell.commands",
            Self::AgentIntent => "agent.intent",
            Self::AgentConsent => "agent.consent",
            Self::AuditAppend => "audit.append",
            Self::Custom(name) => name,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum ModuleKind {
    KernelService,
    Driver,
    FileSystem,
    ShellCommand,
    Runtime,
    Diagnostics,
    Security,
}

impl ModuleKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::KernelService => "kernel-service",
            Self::Driver => "driver",
            Self::FileSystem => "file-system",
            Self::ShellCommand => "shell-command",
            Self::Runtime => "runtime",
            Self::Diagnostics => "diagnostics",
            Self::Security => "security",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum InitPhase {
    EarlyBoot,
    MemoryReady,
    InterruptsReady,
    DeviceReady,
    FilesystemReady,
    RuntimeReady,
    UserInterfaceReady,
}

impl InitPhase {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::EarlyBoot => "early-boot",
            Self::MemoryReady => "memory-ready",
            Self::InterruptsReady => "interrupts-ready",
            Self::DeviceReady => "device-ready",
            Self::FilesystemReady => "filesystem-ready",
            Self::RuntimeReady => "runtime-ready",
            Self::UserInterfaceReady => "user-interface-ready",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ModuleMetadata {
    pub name: &'static str,
    pub version: &'static str,
    pub description: &'static str,
    pub kind: ModuleKind,
    pub dependencies: &'static [&'static str],
    pub optional_dependencies: &'static [&'static str],
    pub provides: &'static [Capability],
    pub requires: &'static [Capability],
    pub phase: InitPhase,
    /// A short, human-readable schema summary. The canonical machine-readable
    /// schema remains in the module's `module.toml`.
    pub configuration_schema: &'static str,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ModuleErrorCode {
    InitializationFailed,
    InvalidConfiguration,
    ResourceExhausted,
    DependencyUnavailable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ModuleError {
    pub code: ModuleErrorCode,
    pub message: &'static str,
}

impl ModuleError {
    #[must_use]
    pub const fn new(code: ModuleErrorCode, message: &'static str) -> Self {
        Self { code, message }
    }
}

pub type ModuleResult = Result<(), ModuleError>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CommandErrorCode {
    InvalidArguments,
    UnknownCommand,
    DuplicateCommand,
    InvalidInput,
    NotFound,
    PermissionDenied,
    InvalidState,
    ResourceExhausted,
    Internal,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CommandError {
    pub code: CommandErrorCode,
    pub message: &'static str,
}

impl CommandError {
    #[must_use]
    pub const fn new(code: CommandErrorCode, message: &'static str) -> Self {
        Self { code, message }
    }
}

pub type CommandResult = Result<(), CommandError>;

/// The deliberately small output boundary available to shell commands.
pub trait CommandOutput {
    fn write_str(&mut self, text: &str);
    fn clear(&mut self);

    fn write_line(&mut self, text: &str) {
        self.write_str(text);
        self.write_str("\n");
    }
}

pub type CommandHandler = fn(&[&str], &mut dyn CommandOutput) -> CommandResult;

#[derive(Clone, Copy)]
pub struct ShellCommand {
    pub name: &'static str,
    pub usage: &'static str,
    pub description: &'static str,
    pub handler: CommandHandler,
}

impl core::fmt::Debug for ShellCommand {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter
            .debug_struct("ShellCommand")
            .field("name", &self.name)
            .field("usage", &self.usage)
            .field("description", &self.description)
            .finish_non_exhaustive()
    }
}

pub type CommandsProvider = fn() -> &'static [ShellCommand];

/// Read-only framework state supplied to a module initializer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InitializationContext {
    module: &'static str,
    runtime: RuntimeInfo,
    configuration: Option<&'static str>,
}

impl InitializationContext {
    #[must_use]
    pub const fn module_name(&self) -> &'static str {
        self.module
    }

    #[must_use]
    pub const fn runtime(&self) -> RuntimeInfo {
        self.runtime
    }

    #[must_use]
    pub const fn configuration(&self) -> Option<&'static str> {
        self.configuration
    }

    /// Emits a record through the host-installed logging service.
    pub fn log(&self, level: LogLevel, message: fmt::Arguments<'_>) {
        log(level, self.module, message);
    }
}

/// Creates the context used by the generated host registry.
///
/// This host-side constructor is intentionally not re-exported by the external
/// module SDK.
#[doc(hidden)]
#[must_use]
pub const fn initialization_context(
    module: &'static str,
    runtime: RuntimeInfo,
    configuration: Option<&'static str>,
) -> InitializationContext {
    InitializationContext {
        module,
        runtime,
        configuration,
    }
}

pub type ModuleInit = fn(&InitializationContext) -> ModuleResult;

#[derive(Clone, Copy, Debug)]
pub struct ModuleRegistration {
    pub metadata: ModuleMetadata,
    pub init: ModuleInit,
    pub commands: CommandsProvider,
}

/// Stable severity values accepted by the public module logging interface.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum LogLevel {
    Error,
    Warn,
    Info,
    Debug,
    Trace,
}

pub type LogProvider = fn(LogLevel, &str, fmt::Arguments<'_>);

static LOG_PROVIDER: Mutex<Option<LogProvider>> = Mutex::new(None);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LogInstallError {
    AlreadyInstalled,
}

/// Installs the platform logging callback exactly once.
///
/// This host-side operation is intentionally not re-exported by the external
/// module SDK.
///
/// # Errors
///
/// Returns [`LogInstallError::AlreadyInstalled`] after the first install.
pub fn install_log_provider(provider: LogProvider) -> Result<(), LogInstallError> {
    let mut current = LOG_PROVIDER.lock();
    if current.is_some() {
        return Err(LogInstallError::AlreadyInstalled);
    }
    *current = Some(provider);
    Ok(())
}

/// Emits a record through the host logger when it has been installed.
pub fn log(level: LogLevel, module: &str, message: fmt::Arguments<'_>) {
    let provider = *LOG_PROVIDER.lock();
    if let Some(provider) = provider {
        provider(level, module, message);
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RegistryError {
    DuplicateCommand(&'static str),
}

/// A deterministic registry. Entries are sorted by command name and a failed
/// registration leaves the existing registry unchanged.
#[derive(Clone, Debug, Default)]
pub struct CommandRegistry {
    entries: Vec<ShellCommand>,
}

impl CommandRegistry {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    /// Adds a static command slice while preserving lexical ordering.
    ///
    /// # Errors
    ///
    /// Returns [`RegistryError::DuplicateCommand`] if the new slice conflicts
    /// with an installed command or contains the same name more than once.
    pub fn register(&mut self, commands: &'static [ShellCommand]) -> Result<(), RegistryError> {
        let mut next = self.entries.clone();
        for command in commands {
            if next.iter().any(|existing| existing.name == command.name) {
                return Err(RegistryError::DuplicateCommand(command.name));
            }
            next.push(*command);
        }
        next.sort_unstable_by(|left, right| left.name.cmp(right.name));
        self.entries = next;
        Ok(())
    }

    /// Adds the commands exported by one module registration.
    ///
    /// # Errors
    ///
    /// Returns [`RegistryError::DuplicateCommand`] on a name collision.
    pub fn register_module(
        &mut self,
        registration: &'static ModuleRegistration,
    ) -> Result<(), RegistryError> {
        self.register((registration.commands)())
    }

    /// Adds every module's commands as one transaction.
    ///
    /// # Errors
    ///
    /// Returns [`RegistryError::DuplicateCommand`] on a name collision. The
    /// receiver is unchanged when any registration conflicts.
    pub fn register_modules(
        &mut self,
        registrations: &'static [&'static ModuleRegistration],
    ) -> Result<(), RegistryError> {
        let mut next = Self {
            entries: self.entries.clone(),
        };
        for registration in registrations {
            next.register_module(registration)?;
        }
        self.entries = next.entries;
        Ok(())
    }

    #[must_use]
    pub fn find(&self, name: &str) -> Option<ShellCommand> {
        self.entries
            .binary_search_by_key(&name, |command| command.name)
            .ok()
            .map(|index| self.entries[index])
    }

    #[must_use]
    pub fn commands(&self) -> &[ShellCommand] {
        &self.entries
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RuntimeInfo {
    pub os_name: &'static str,
    pub os_version: &'static str,
    pub vendor: &'static str,
    pub build_profile: &'static str,
    pub target: &'static str,
    pub git_commit: &'static str,
}

/// One host-validated module configuration encoded as deterministic TOML.
///
/// Typed built-in settings are also wired directly by the generated kernel;
/// this generic view lets user modules consume their own manifest-declared
/// fields without depending on a host-side TOML parser in `no_std` code.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ModuleConfiguration {
    pub module: &'static str,
    pub toml: &'static str,
}

impl RuntimeInfo {
    pub const DEVELOPMENT: Self = Self {
        os_name: "custom-os",
        os_version: env!("CARGO_PKG_VERSION"),
        vendor: "custom-os",
        build_profile: "development",
        target: "unknown",
        git_commit: "unknown",
    };
}

#[derive(Clone, Copy)]
struct RuntimeCatalog {
    info: RuntimeInfo,
    modules: &'static [&'static ModuleRegistration],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RuntimeInstallError {
    AlreadyInstalled,
}

static RUNTIME_CATALOG: Mutex<Option<RuntimeCatalog>> = Mutex::new(None);
static MODULE_CONFIGURATIONS: Mutex<Option<&'static [ModuleConfiguration]>> = Mutex::new(None);

/// Installs the generated runtime identity and module catalog exactly once.
///
/// # Errors
///
/// Returns [`RuntimeInstallError::AlreadyInstalled`] after the first install.
pub fn install_runtime_catalog(
    info: RuntimeInfo,
    modules: &'static [&'static ModuleRegistration],
) -> Result<(), RuntimeInstallError> {
    let mut catalog = RUNTIME_CATALOG.lock();
    if catalog.is_some() {
        return Err(RuntimeInstallError::AlreadyInstalled);
    }
    *catalog = Some(RuntimeCatalog { info, modules });
    Ok(())
}

#[must_use]
pub fn runtime_info() -> Option<RuntimeInfo> {
    RUNTIME_CATALOG.lock().as_ref().map(|catalog| catalog.info)
}

#[must_use]
pub fn installed_modules() -> Option<&'static [&'static ModuleRegistration]> {
    RUNTIME_CATALOG
        .lock()
        .as_ref()
        .map(|catalog| catalog.modules)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConfigurationInstallError {
    RuntimeNotInstalled,
    AlreadyInstalled,
    DuplicateModule(&'static str),
    UnknownModule(&'static str),
}

/// Installs the generated configuration slice after the runtime catalog and
/// before any module initializer runs.
///
/// # Errors
///
/// Returns an error when the runtime catalog is absent, configurations were
/// already installed, or an entry is duplicated or targets an inactive module.
pub fn install_module_configurations(
    configurations: &'static [ModuleConfiguration],
) -> Result<(), ConfigurationInstallError> {
    let catalog = RUNTIME_CATALOG
        .lock()
        .as_ref()
        .copied()
        .ok_or(ConfigurationInstallError::RuntimeNotInstalled)?;
    for (index, configuration) in configurations.iter().enumerate() {
        if configurations[..index]
            .iter()
            .any(|prior| prior.module == configuration.module)
        {
            return Err(ConfigurationInstallError::DuplicateModule(
                configuration.module,
            ));
        }
        if !catalog
            .modules
            .iter()
            .any(|registration| registration.metadata.name == configuration.module)
        {
            return Err(ConfigurationInstallError::UnknownModule(
                configuration.module,
            ));
        }
    }
    let mut installed = MODULE_CONFIGURATIONS.lock();
    if installed.is_some() {
        return Err(ConfigurationInstallError::AlreadyInstalled);
    }
    *installed = Some(configurations);
    Ok(())
}

/// Returns the host-validated TOML table for an active module, when the user
/// supplied explicit values for it.
#[must_use]
pub fn module_configuration(module: &str) -> Option<&'static str> {
    MODULE_CONFIGURATIONS
        .lock()
        .unwrap_or(&[])
        .iter()
        .find(|configuration| configuration.module == module)
        .map(|configuration| configuration.toml)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InitState {
    Succeeded,
    Failed(ModuleError),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InitRecord {
    pub module: &'static str,
    pub state: InitState,
}

static INIT_RECORDS: Mutex<Vec<InitRecord>> = Mutex::new(Vec::new());

pub fn record_init_result(module: &'static str, result: &ModuleResult) {
    let state = match result {
        Ok(()) => InitState::Succeeded,
        Err(error) => InitState::Failed(*error),
    };
    let mut records = INIT_RECORDS.lock();
    if let Some(existing) = records.iter_mut().find(|record| record.module == module) {
        existing.state = state;
    } else {
        records.push(InitRecord { module, state });
        records.sort_unstable_by_key(|record| record.module);
    }
}

#[must_use]
pub fn initialization_records() -> Vec<InitRecord> {
    INIT_RECORDS.lock().clone()
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SystemMetrics {
    pub uptime_ticks: u64,
    pub uptime_millis: u64,
    pub memory_total_bytes: u64,
    pub memory_used_bytes: u64,
}

pub type MetricsProvider = fn() -> SystemMetrics;

static METRICS_PROVIDER: Mutex<Option<MetricsProvider>> = Mutex::new(None);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MetricsInstallError {
    AlreadyInstalled,
}

/// Installs the kernel metrics callback exactly once.
///
/// # Errors
///
/// Returns [`MetricsInstallError::AlreadyInstalled`] after the first install.
pub fn install_metrics_provider(provider: MetricsProvider) -> Result<(), MetricsInstallError> {
    let mut current = METRICS_PROVIDER.lock();
    if current.is_some() {
        return Err(MetricsInstallError::AlreadyInstalled);
    }
    *current = Some(provider);
    Ok(())
}

#[must_use]
pub fn system_metrics() -> SystemMetrics {
    let provider = *METRICS_PROVIDER.lock();
    provider.map_or_else(SystemMetrics::default, |provider| provider())
}

#[cfg(test)]
mod tests {
    use core::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    static LOG_CALLS: AtomicUsize = AtomicUsize::new(0);

    fn test_log_provider(level: LogLevel, module: &str, message: fmt::Arguments<'_>) {
        assert_eq!(module, "configured");
        let call = LOG_CALLS.fetch_add(1, Ordering::Relaxed);
        match call {
            0 => {
                assert_eq!(level, LogLevel::Warn);
                assert_eq!(alloc::format!("{message}"), "configuration is deprecated");
                log(LogLevel::Trace, module, format_args!("nested record"));
            }
            1 => {
                assert_eq!(level, LogLevel::Trace);
                assert_eq!(alloc::format!("{message}"), "nested record");
            }
            _ => panic!("unexpected extra log record"),
        }
    }

    #[allow(clippy::unnecessary_wraps)]
    fn no_op(_arguments: &[&str], _output: &mut dyn CommandOutput) -> CommandResult {
        Ok(())
    }

    static ALPHA: [ShellCommand; 1] = [ShellCommand {
        name: "alpha",
        usage: "alpha",
        description: "alpha command",
        handler: no_op,
    }];
    static ZULU: [ShellCommand; 1] = [ShellCommand {
        name: "zulu",
        usage: "zulu",
        description: "zulu command",
        handler: no_op,
    }];

    #[allow(clippy::unnecessary_wraps, reason = "ModuleInit requires ModuleResult")]
    fn init(_context: &InitializationContext) -> ModuleResult {
        Ok(())
    }

    fn commands() -> &'static [ShellCommand] {
        &ALPHA
    }

    static CONFIGURED_MODULE: ModuleRegistration = ModuleRegistration {
        metadata: ModuleMetadata {
            name: "configured",
            version: "1",
            description: "configured test module",
            kind: ModuleKind::ShellCommand,
            dependencies: &[],
            optional_dependencies: &[],
            provides: &[],
            requires: &[],
            phase: InitPhase::UserInterfaceReady,
            configuration_schema: "message: string",
        },
        init,
        commands,
    };
    static CONFIGURED_MODULES: [&ModuleRegistration; 1] = [&CONFIGURED_MODULE];
    static CONFIGURATIONS: [ModuleConfiguration; 1] = [ModuleConfiguration {
        module: "configured",
        toml: "message = \"hello\"\n",
    }];

    #[test]
    fn registry_sorts_commands_and_rejects_duplicates_transactionally() {
        let mut registry = CommandRegistry::new();
        registry.register(&ZULU).unwrap();
        registry.register(&ALPHA).unwrap();

        let names: Vec<_> = registry
            .commands()
            .iter()
            .map(|command| command.name)
            .collect();
        assert_eq!(names, ["alpha", "zulu"]);
        assert_eq!(
            registry.register(&ALPHA),
            Err(RegistryError::DuplicateCommand("alpha"))
        );
        assert_eq!(registry.len(), 2);
    }

    #[test]
    fn capability_names_are_canonical() {
        assert_eq!(Capability::FilesystemWrite.as_str(), "filesystem.write");
        assert_eq!(Capability::AgentConsent.as_str(), "agent.consent");
    }

    #[test]
    fn initialization_context_dispatches_to_the_single_host_logger() {
        let context = initialization_context(
            "configured",
            RuntimeInfo::DEVELOPMENT,
            Some("message = \"hello\"\n"),
        );
        assert_eq!(context.module_name(), "configured");
        assert_eq!(context.runtime(), RuntimeInfo::DEVELOPMENT);
        assert_eq!(context.configuration(), Some("message = \"hello\"\n"));

        install_log_provider(test_log_provider).unwrap();
        context.log(LogLevel::Warn, format_args!("configuration is deprecated"));
        assert_eq!(LOG_CALLS.load(Ordering::Relaxed), 2);
        assert_eq!(
            install_log_provider(test_log_provider),
            Err(LogInstallError::AlreadyInstalled)
        );
    }

    #[test]
    fn installs_and_exposes_generated_module_configuration() {
        install_runtime_catalog(RuntimeInfo::DEVELOPMENT, &CONFIGURED_MODULES).unwrap();
        install_module_configurations(&CONFIGURATIONS).unwrap();
        assert_eq!(
            module_configuration("configured"),
            Some("message = \"hello\"\n")
        );
        assert_eq!(module_configuration("absent"), None);
    }
}
