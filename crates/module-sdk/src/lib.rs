#![no_std]
#![forbid(unsafe_code)]

//! The supported author-facing API for statically linked custom-os modules.
//!
//! Framework installation and mutation functions intentionally remain in the
//! internal module API and are not exposed by this facade.
//!
//! ```compile_fail
//! use custom_os_module_sdk::install_runtime_catalog;
//! ```
//!
//! ```compile_fail
//! use custom_os_module_sdk::install_module_configurations;
//! ```
//!
//! ```compile_fail
//! use custom_os_module_sdk::record_init_result;
//! ```
//!
//! ```compile_fail
//! use custom_os_module_sdk::install_metrics_provider;
//! ```
//!
//! ```compile_fail
//! use custom_os_module_sdk::install_log_provider;
//! ```
//!
//! ```compile_fail
//! use custom_os_module_sdk::initialization_context;
//! ```
//!
//! ```compile_fail
//! use custom_os_module_sdk::log;
//! ```
//!
//! ```compile_fail
//! use custom_os_module_sdk::{InitializationContext, RuntimeInfo};
//! let _ = InitializationContext::new("forged", RuntimeInfo::DEVELOPMENT, None);
//! ```
//!
//! ```compile_fail
//! use custom_os_module_sdk::CommandRegistry;
//! ```
//!
//! ```compile_fail
//! use custom_os_module_sdk::KernelConfig;
//! ```

/// The major external module API version implemented by this SDK.
pub const API_VERSION_MAJOR: u32 = 1;

/// The external module API version implemented by this SDK.
pub const API_VERSION: &str = "1.0.0";

pub use module_api::{
    Capability, CommandError, CommandErrorCode, CommandHandler, CommandOutput, CommandResult,
    CommandsProvider, InitPhase, InitRecord, InitState, InitializationContext, LogLevel,
    ModuleError, ModuleErrorCode, ModuleInit, ModuleKind, ModuleMetadata, ModuleRegistration,
    ModuleResult, RuntimeInfo, ShellCommand, SystemMetrics, initialization_records,
    module_configuration, runtime_info, system_metrics,
};

/// Common imports for module implementations.
pub mod prelude {
    pub use crate::{
        API_VERSION, API_VERSION_MAJOR, Capability, CommandError, CommandErrorCode, CommandHandler,
        CommandOutput, CommandResult, CommandsProvider, InitPhase, InitRecord, InitState,
        InitializationContext, LogLevel, ModuleError, ModuleErrorCode, ModuleInit, ModuleKind,
        ModuleMetadata, ModuleRegistration, ModuleResult, RuntimeInfo, ShellCommand, SystemMetrics,
        initialization_records, module_configuration, runtime_info, system_metrics,
    };
}

/// Logs through the host-provided module logger at error severity.
#[macro_export]
macro_rules! error {
    ($context:expr, $($arg:tt)*) => {
        $context.log($crate::LogLevel::Error, core::format_args!($($arg)*))
    };
}

/// Logs through the host-provided module logger at warning severity.
#[macro_export]
macro_rules! warn {
    ($context:expr, $($arg:tt)*) => {
        $context.log($crate::LogLevel::Warn, core::format_args!($($arg)*))
    };
}

/// Logs through the host-provided module logger at informational severity.
#[macro_export]
macro_rules! info {
    ($context:expr, $($arg:tt)*) => {
        $context.log($crate::LogLevel::Info, core::format_args!($($arg)*))
    };
}

/// Logs through the host-provided module logger at debug severity.
#[macro_export]
macro_rules! debug {
    ($context:expr, $($arg:tt)*) => {
        $context.log($crate::LogLevel::Debug, core::format_args!($($arg)*))
    };
}

/// Logs through the host-provided module logger at trace severity.
#[macro_export]
macro_rules! trace {
    ($context:expr, $($arg:tt)*) => {
        $context.log($crate::LogLevel::Trace, core::format_args!($($arg)*))
    };
}

#[cfg(test)]
mod tests {
    use super::{API_VERSION, API_VERSION_MAJOR};

    #[test]
    fn api_version_is_independent_of_package_version() {
        assert_eq!(API_VERSION_MAJOR, 1);
        assert_eq!(API_VERSION, "1.0.0");
        assert_ne!(API_VERSION, env!("CARGO_PKG_VERSION"));
    }
}
