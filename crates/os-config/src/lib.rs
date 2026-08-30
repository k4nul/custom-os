//! Host-side configuration, profile, and module dependency resolution.

mod config;
mod error;
mod graph;
mod manifest;
mod names;
mod profile;

pub use config::{
    BootMode, KernelConfig, LogLevel, LoggingConfig, MemoryConfig, ModuleSelection,
    ModuleSourcePolicy, OsConfig, OsMetadata, ProfileSelection, QemuAccelerator, QemuConfig,
    ShellConfig, TargetArchitecture, TargetConfig, TestConfig,
};
pub use error::{Error, Result};
pub use graph::{GraphEdge, GraphEdgeKind, GraphModel, GraphNode, InclusionReason, ResolvedGraph};
pub use manifest::{
    ConfigFieldSchema, ConfigValueType, InitPhase, LoadedModule, ModuleCatalog,
    ModuleCompatibility, ModuleImplementation, ModuleKind, ModuleManifest, ModulePackageMetadata,
};
pub use names::{
    validate_capability_name, validate_module_name, validate_os_name, validate_profile_name,
    validate_safe_relative_path,
};
pub use profile::{ProfileCatalog, ProfileManifest, ResolvedProfile};

/// Current `custom-os.toml` configuration schema.
pub const SCHEMA_VERSION: u32 = 2;

/// Legacy `custom-os.toml` schema accepted only by the explicit migration loader.
pub const LEGACY_OS_CONFIG_SCHEMA_VERSION: u32 = 1;

/// Current version of the independently versioned external module manifest.
pub const MODULE_MANIFEST_SCHEMA_VERSION: u32 = 2;

/// Framework version against which schema-2 module compatibility is checked.
pub const FRAMEWORK_API_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Public module SDK API version implemented by this framework release.
pub const MODULE_SDK_API_VERSION: &str = "1.0.0";

/// Exact Rust toolchain required by schema-2 kernel modules.
pub const MODULE_SDK_RUST_TOOLCHAIN: &str = "nightly-2026-07-20";

/// Architectures currently supported by the module SDK.
pub const MODULE_SDK_ARCHITECTURES: &[&str] = &["x86_64"];

/// Boot modes currently supported by the module SDK.
pub const MODULE_SDK_BOOT_MODES: &[&str] = &["uefi"];

/// Modules required by every bootable configuration.
pub const BOOTSTRAP_MODULES: &[&str] = &["serial", "logger", "memory", "console"];

/// Cargo features supported by the generated kernel-core dependency.
pub const SUPPORTED_KERNEL_FEATURES: &[&str] = &["interrupts", "keyboard", "shell", "timer"];
