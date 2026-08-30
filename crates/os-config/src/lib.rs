//! Host-side configuration, profile, and module dependency resolution.

mod config;
mod error;
mod graph;
mod manifest;
mod names;
mod profile;

pub use config::{
    BootMode, KernelConfig, LogLevel, LoggingConfig, MemoryConfig, ModuleSelection, OsConfig,
    OsMetadata, ProfileSelection, QemuAccelerator, QemuConfig, ShellConfig, TargetArchitecture,
    TargetConfig, TestConfig,
};
pub use error::{Error, Result};
pub use graph::{GraphEdge, GraphEdgeKind, GraphModel, GraphNode, InclusionReason, ResolvedGraph};
pub use manifest::{
    ConfigFieldSchema, ConfigValueType, InitPhase, LoadedModule, ModuleCatalog,
    ModuleImplementation, ModuleKind, ModuleManifest,
};
pub use names::{
    validate_capability_name, validate_module_name, validate_os_name, validate_profile_name,
    validate_safe_relative_path,
};
pub use profile::{ProfileCatalog, ProfileManifest, ResolvedProfile};

/// Configuration schema supported by this crate.
pub const SCHEMA_VERSION: u32 = 1;

/// Modules required by every bootable configuration.
pub const BOOTSTRAP_MODULES: &[&str] = &["serial", "logger", "memory", "console"];

/// Cargo features supported by the generated kernel-core dependency.
pub const SUPPORTED_KERNEL_FEATURES: &[&str] = &["interrupts", "keyboard", "shell", "timer"];
