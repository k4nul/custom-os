use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use os_config::{
    ConfigFieldSchema, ConfigValueType, Error, InclusionReason, InitPhase, ModuleCatalog,
    ModuleCompatibility, ModuleImplementation, ModuleKind, ModuleManifest, ModulePackageMetadata,
    OsConfig, ProfileCatalog, ProfileManifest, QemuAccelerator, TargetArchitecture,
    validate_safe_relative_path,
};

const COMPLETE_CONFIG: &str = r#"
schema = 2

[os]
name = "My Research OS"
version = "0.1.0"
vendor = "example-labs"
description = "A deterministic research image"

[target]
architecture = "x86_64"
boot = "uefi"

[profile]
name = "developer"

[modules]
enabled = ["serial", "logger", "memory", "console", "custom-tool"]

[modules.config.shell]
history = 64
color = true

[kernel]
features = ["timer"]

[shell]
banner = "MY OS READY"
prompt = "my-os> "
default_command = "help"

[logging]
level = "debug"
serial = true
console = false

[memory]
heap_initial_kib = 2048
heap_max_kib = 32768
stack_kib = 128
physical_memory_limit_mib = 512

[tests]
run_boot = true
boot_timeout_seconds = 45
expected_serial = ["MY OS READY", "SHELL READY"]
require_shell_ready = true
smoke_commands = ["echo ready", "write hello.txt hello"]
exit_after_smoke = true

[qemu]
binary = "qemu-system-x86_64"
machine = "q35"
accelerator = "tcg"
memory_mib = 256
cpus = 2
headless = true
firmware = "firmware/OVMF.fd"
extra_args = ["-no-reboot"]
"#;

#[test]
fn parses_every_configuration_section_and_round_trips() {
    let config = OsConfig::from_toml_str(COMPLETE_CONFIG).unwrap();

    assert_eq!(config.target.architecture, TargetArchitecture::X86_64);
    assert_eq!(
        config.modules.config["shell"]["history"].as_integer(),
        Some(64)
    );
    assert_eq!(config.tests.smoke_commands.len(), 2);
    assert!(config.tests.exit_after_smoke);
    assert_eq!(config.qemu.accelerator, QemuAccelerator::Tcg);

    let encoded = config.to_toml_string().unwrap();
    assert_eq!(OsConfig::from_toml_str(&encoded).unwrap(), config);
}

#[test]
fn rejects_wrong_schema_unsupported_target_and_missing_bootstrap() {
    let wrong_schema = COMPLETE_CONFIG.replacen("schema = 2", "schema = 1", 1);
    assert!(matches!(
        OsConfig::from_toml_str(&wrong_schema),
        Err(Error::InvalidConfig(message)) if message.contains("unsupported schema")
    ));

    let unsupported =
        COMPLETE_CONFIG.replace("architecture = \"x86_64\"", "architecture = \"aarch64\"");
    assert!(matches!(
        OsConfig::from_toml_str(&unsupported),
        Err(Error::Toml { .. })
    ));

    let missing = COMPLETE_CONFIG.replace(
        "[\"serial\", \"logger\", \"memory\", \"console\", \"custom-tool\"]",
        "[\"serial\", \"logger\", \"memory\"]",
    );
    assert!(matches!(
        OsConfig::from_toml_str(&missing),
        Err(Error::InvalidConfig(message)) if message.contains("`console`")
    ));
}

#[test]
fn enforces_configuration_limits_and_smoke_command_safety() {
    let bad_heap = COMPLETE_CONFIG.replace("heap_max_kib = 32768", "heap_max_kib = 1024");
    assert!(matches!(
        OsConfig::from_toml_str(&bad_heap),
        Err(Error::InvalidConfig(message)) if message.contains("heap_max_kib")
    ));

    let control = COMPLETE_CONFIG.replace(
        "smoke_commands = [\"echo ready\", \"write hello.txt hello\"]",
        "smoke_commands = [\"echo\\u0000ready\"]",
    );
    assert!(matches!(
        OsConfig::from_toml_str(&control),
        Err(Error::InvalidConfig(message)) if message.contains("smoke command")
    ));
}

#[test]
fn rejects_unsupported_kernel_features_in_configs_and_profiles() {
    let unsupported = COMPLETE_CONFIG.replace("features = [\"timer\"]", "features = [\"future\"]");
    assert!(matches!(
        OsConfig::from_toml_str(&unsupported),
        Err(Error::InvalidConfig(message)) if message.contains("unsupported kernel feature `future`")
    ));

    let mut unsupported_profile = profile("unsupported", None);
    unsupported_profile.kernel_features.push("future".into());
    assert!(matches!(
        ProfileCatalog::from_profiles([unsupported_profile]),
        Err(Error::InvalidProfile { message, .. }) if message.contains("unsupported kernel feature `future`")
    ));
}

#[test]
fn parses_nested_module_manifest_and_typed_config_schema() {
    let manifest = ModuleManifest::from_toml_str(
        r#"
schema_version = 1

[module]
name = "serial"
version = "0.1.0"
description = "Serial output"
kind = "driver"
phase = "early-boot"
crate_path = "modules/serial"
dependencies = []
optional_dependencies = []
provides = ["serial.output"]
requires = []
shell_commands = []

[implementation]
crate = "custom_os_serial"
package = "custom-os-serial"
registration = "custom_os_serial::register"
no_std = true
unsafe_allowed = true

[config_schema.baud]
type = "integer"
description = "UART baud rate"
default = 115200
"#,
    )
    .unwrap();

    assert_eq!(manifest.name, "serial");
    assert_eq!(manifest.init_phase, InitPhase::EarlyBoot);
    assert_eq!(
        manifest.config_schema["baud"]
            .default
            .as_ref()
            .unwrap()
            .as_integer(),
        Some(115_200)
    );
    assert!(manifest.implementation.unsafe_allowed);
}

#[test]
fn rejects_unknown_dependencies() {
    let mut consumer = module("consumer", InitPhase::RuntimeReady);
    consumer.dependencies.push("missing".into());

    assert!(matches!(
        ModuleCatalog::from_manifests([consumer]),
        Err(Error::UnknownDependency { module, dependency })
            if module == "consumer" && dependency == "missing"
    ));
}

#[test]
fn detects_required_and_activated_optional_cycles() {
    let mut first = module("first", InitPhase::RuntimeReady);
    first.dependencies.push("second".into());
    let mut second = module("second", InitPhase::RuntimeReady);
    second.dependencies.push("first".into());
    assert!(matches!(
        ModuleCatalog::from_manifests([first, second]),
        Err(Error::DependencyCycle(cycle)) if cycle.first() == cycle.last()
    ));

    let mut first = module("first", InitPhase::RuntimeReady);
    first.optional_dependencies.push("second".into());
    let mut second = module("second", InitPhase::RuntimeReady);
    second.optional_dependencies.push("first".into());
    let catalog = ModuleCatalog::from_manifests([first, second]).unwrap();
    assert!(matches!(
        catalog.resolve(["first", "second"]),
        Err(Error::DependencyCycle(_))
    ));
    assert_eq!(catalog.resolve(["first"]).unwrap().init_order(), ["first"]);
}

#[test]
fn expands_dependencies_and_orders_by_dependency_then_phase_then_name() {
    let serial = module("serial", InitPhase::EarlyBoot);
    let mut logger = module("logger", InitPhase::EarlyBoot);
    logger.dependencies.push("serial".into());
    let mut memory = module("memory", InitPhase::MemoryReady);
    memory.dependencies.push("serial".into());
    let mut console = module("console", InitPhase::UserInterfaceReady);
    console
        .dependencies
        .extend(["logger".into(), "memory".into()]);
    let catalog = ModuleCatalog::from_manifests([console, memory, logger, serial]).unwrap();

    let graph = catalog.resolve(["console"]).unwrap();
    assert_eq!(
        graph.init_order(),
        ["serial", "logger", "memory", "console"]
    );
    assert!(matches!(
        graph.explain("memory").unwrap(),
        [InclusionReason::Dependency { required_by }] if required_by == "console"
    ));
}

#[test]
fn deterministically_adds_capability_provider_and_explains_it() {
    let mut provider = module("ramfs", InitPhase::FilesystemReady);
    provider.provides.push("filesystem.write".into());
    let mut alternate = module("z-storage", InitPhase::FilesystemReady);
    alternate.provides.push("filesystem.write".into());
    let mut consumer = module("agent-runtime", InitPhase::RuntimeReady);
    consumer.requires.push("filesystem.write".into());
    let catalog = ModuleCatalog::from_manifests([consumer, alternate, provider]).unwrap();

    let graph = catalog.resolve(["agent-runtime"]).unwrap();
    assert!(graph.contains("ramfs"));
    assert!(!graph.contains("z-storage"));
    assert!(
        graph
            .explain_text("ramfs")
            .unwrap()
            .contains("`filesystem.write` required by `agent-runtime`")
    );
}

#[test]
fn rejects_missing_capabilities_phase_inversions_and_command_collisions() {
    let mut missing = module("agent-runtime", InitPhase::RuntimeReady);
    missing.requires.push("filesystem.write".into());
    assert!(matches!(
        ModuleCatalog::from_manifests([missing]),
        Err(Error::MissingCapabilityProvider { .. })
    ));

    let later = module("late-service", InitPhase::RuntimeReady);
    let mut early = module("early-consumer", InitPhase::EarlyBoot);
    early.dependencies.push("late-service".into());
    assert!(matches!(
        ModuleCatalog::from_manifests([early, later]),
        Err(Error::PhaseInversion { .. })
    ));

    let mut first = module("first", InitPhase::RuntimeReady);
    first.shell_commands.push("audit".into());
    let mut second = module("second", InitPhase::RuntimeReady);
    second.shell_commands.push("audit".into());
    let catalog = ModuleCatalog::from_manifests([first, second]).unwrap();
    catalog.resolve(["first"]).unwrap();
    assert!(matches!(
        catalog.resolve(["first", "second"]),
        Err(Error::DuplicateShellCommand { command, .. }) if command == "audit"
    ));
}

#[test]
fn graph_text_json_and_dot_are_stable() {
    let dependency = module("alpha", InitPhase::EarlyBoot);
    let mut consumer = module("beta", InitPhase::MemoryReady);
    consumer.dependencies.push("alpha".into());
    let graph = ModuleCatalog::from_manifests([consumer, dependency])
        .unwrap()
        .resolve(["beta"])
        .unwrap();

    assert_eq!(graph.to_text(), graph.to_text());
    assert_eq!(
        graph.to_json_pretty().unwrap(),
        graph.to_json_pretty().unwrap()
    );
    assert_eq!(graph.to_dot(), graph.to_dot());
    assert!(graph.to_text().contains("alpha -> beta [dependency]"));
    assert!(graph.to_json_pretty().unwrap().contains("\"init_order\""));
    assert!(graph.to_dot().contains("\"alpha\" -> \"beta\""));
}

#[test]
fn validates_active_module_configuration_against_manifest_schema() {
    let mut configured = module("configured", InitPhase::RuntimeReady);
    configured.config_schema.insert(
        "limit".into(),
        ConfigFieldSchema {
            value_type: ConfigValueType::Integer,
            description: "Bounded limit".into(),
            required: true,
            default: None,
            minimum: Some(1),
            maximum: Some(10),
            allowed_values: Vec::new(),
        },
    );
    let graph = ModuleCatalog::from_manifests([configured])
        .unwrap()
        .resolve(["configured"])
        .unwrap();

    let valid = BTreeMap::from([("configured".into(), table("limit = 5"))]);
    graph.validate_module_config(&valid).unwrap();

    let invalid = BTreeMap::from([("configured".into(), table("limit = 20"))]);
    assert!(matches!(
        graph.validate_module_config(&invalid),
        Err(Error::InvalidModuleConfig { field, .. }) if field == "limit"
    ));
}

#[test]
fn materializes_declared_module_defaults_and_preserves_explicit_values() {
    let mut configured = module("configured", InitPhase::RuntimeReady);
    configured.config_schema.insert(
        "limit".into(),
        ConfigFieldSchema {
            value_type: ConfigValueType::Integer,
            description: "Bounded limit".into(),
            required: false,
            default: Some(toml::Value::Integer(4)),
            minimum: Some(1),
            maximum: Some(10),
            allowed_values: Vec::new(),
        },
    );
    let graph = ModuleCatalog::from_manifests([configured])
        .unwrap()
        .resolve(["configured"])
        .unwrap();

    let defaults = graph.materialize_module_config(&BTreeMap::new()).unwrap();
    assert_eq!(defaults["configured"]["limit"].as_integer(), Some(4));

    let supplied = BTreeMap::from([("configured".into(), table("limit = 7"))]);
    let overridden = graph.materialize_module_config(&supplied).unwrap();
    assert_eq!(overridden["configured"]["limit"].as_integer(), Some(7));

    let non_table = BTreeMap::from([("configured".into(), toml::Value::Integer(7))]);
    assert!(matches!(
        graph.materialize_module_config(&non_table),
        Err(Error::InvalidModuleConfig { field, message, .. })
            if field == "<section>" && message.contains("TOML table")
    ));
}

#[test]
fn resolves_builtin_profiles_with_inheritance() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../profiles");
    let profiles = ProfileCatalog::load([root]).unwrap();

    let agentic = profiles.resolve("agentic").unwrap();
    assert_eq!(agentic.lineage, ["minimal", "developer", "agentic"]);
    assert!(agentic.modules.contains(&"serial".into()));
    assert!(agentic.modules.contains(&"shell".into()));
    assert!(agentic.modules.contains(&"agent-runtime".into()));
    assert_eq!(
        agentic.explain_module("shell").as_deref(),
        Some("`shell` is included by profile `developer`")
    );
}

#[test]
fn every_builtin_profile_resolves_against_the_real_module_catalog() {
    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let profiles = ProfileCatalog::load([repository.join("profiles")]).unwrap();
    let modules = ModuleCatalog::load([repository.join("modules")]).unwrap();

    for name in ["minimal", "developer", "agentic"] {
        let profile = profiles.resolve(name).unwrap();
        let graph = modules.resolve(&profile.modules).unwrap();
        assert_eq!(graph.modules().count(), profile.modules.len());
        let expected: &[&str] = match name {
            "minimal" => &["serial", "console", "logger", "memory"],
            "developer" => &[
                "serial",
                "console",
                "logger",
                "memory",
                "interrupts",
                "keyboard",
                "timer",
                "ramfs",
                "diagnostics",
                "shell",
            ],
            "agentic" => &[
                "serial",
                "console",
                "logger",
                "memory",
                "interrupts",
                "keyboard",
                "timer",
                "ramfs",
                "audit",
                "consent",
                "agent-runtime",
                "diagnostics",
                "shell",
            ],
            _ => unreachable!(),
        };
        assert_eq!(graph.init_order(), expected);
    }
}

#[test]
fn generated_manifest_relative_module_joins_developer_graph() {
    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let framework_modules = ModuleCatalog::load([repository.join("modules")]).unwrap();
    let rendered = include_str!("../../../templates/os/modules/hello/module.toml")
        .replace("{{PROJECT_NAME}}", "sample-os");
    let hello = ModuleManifest::from_toml_str(&rendered).unwrap();
    let catalog = ModuleCatalog::from_manifests(
        framework_modules
            .iter()
            .map(|(_, loaded)| loaded.manifest.clone())
            .chain([hello]),
    )
    .unwrap();
    let profiles = ProfileCatalog::load([repository.join("profiles")]).unwrap();
    let mut enabled = profiles.resolve("developer").unwrap().modules;
    enabled.push("hello".into());

    let graph = catalog.resolve(&enabled).unwrap();
    assert!(graph.contains("hello"));
    assert!(
        graph
            .init_order()
            .iter()
            .position(|module| module == "shell")
            < graph
                .init_order()
                .iter()
                .position(|module| module == "hello")
    );
}

#[test]
fn profile_merge_preserves_explicit_extras_and_deep_overrides_config() {
    let base = ProfileManifest {
        schema: 1,
        name: "base".into(),
        description: "Bootable base".into(),
        extends: None,
        modules: vec![
            "serial".into(),
            "logger".into(),
            "memory".into(),
            "console".into(),
        ],
        kernel_features: vec!["interrupts".into()],
        module_config: BTreeMap::new(),
    };
    let child = ProfileManifest {
        schema: 1,
        name: "developer".into(),
        description: "Development profile".into(),
        extends: Some("base".into()),
        modules: vec!["shell".into()],
        kernel_features: vec!["shell".into()],
        module_config: BTreeMap::from([("shell".into(), table("history = 20\ncolor = true"))]),
    };
    let profiles = ProfileCatalog::from_profiles([base, child]).unwrap();
    let config = OsConfig::from_toml_str(COMPLETE_CONFIG).unwrap();

    let merged = profiles.apply(&config).unwrap();
    assert!(merged.modules.enabled.contains(&"shell".into()));
    assert!(merged.modules.enabled.contains(&"custom-tool".into()));
    assert!(merged.kernel.features.contains(&"interrupts".into()));
    assert!(merged.kernel.features.contains(&"timer".into()));
    assert_eq!(
        merged.modules.config["shell"]["history"].as_integer(),
        Some(64)
    );
    assert_eq!(
        merged.modules.config["shell"]["color"].as_bool(),
        Some(true)
    );
}

#[test]
fn detects_profile_cycles_and_unknown_parents() {
    let first = profile("first", Some("second"));
    let second = profile("second", Some("first"));
    assert!(matches!(
        ProfileCatalog::from_profiles([first, second]),
        Err(Error::ProfileCycle(_))
    ));

    assert!(matches!(
        ProfileCatalog::from_profiles([profile("child", Some("missing"))]),
        Err(Error::UnknownProfile(name)) if name == "missing"
    ));
}

#[test]
fn rejects_unsafe_cross_platform_paths() {
    validate_safe_relative_path(Path::new("."), "test").unwrap();
    validate_safe_relative_path(Path::new("modules/serial/src/lib.rs"), "test").unwrap();
    assert!(matches!(
        validate_safe_relative_path(Path::new("../outside"), "test"),
        Err(Error::UnsafePath { .. })
    ));
    assert!(matches!(
        validate_safe_relative_path(Path::new("C:\\outside"), "test"),
        Err(Error::UnsafePath { .. })
    ));

    let unsafe_manifest = nested_manifest("serial", "../serial");
    assert!(matches!(
        ModuleManifest::from_toml_str(&unsafe_manifest),
        Err(Error::InvalidManifest { .. })
    ));
}

#[test]
fn loads_caller_directories_and_reports_duplicate_manifests() {
    let temporary = TestDirectory::new();
    let first = temporary.path.join("one");
    let second = temporary.path.join("two");
    std::fs::create_dir_all(&first).unwrap();
    std::fs::create_dir_all(&second).unwrap();
    std::fs::write(
        first.join("module.toml"),
        nested_manifest("serial", "modules/serial"),
    )
    .unwrap();
    std::fs::write(
        second.join("module.toml"),
        nested_manifest("serial", "modules/serial"),
    )
    .unwrap();

    assert!(matches!(
        ModuleCatalog::load([temporary.path.clone()]),
        Err(Error::DuplicateModule { name, .. }) if name == "serial"
    ));
}

fn module(name: &str, init_phase: InitPhase) -> ModuleManifest {
    ModuleManifest {
        manifest_path: PathBuf::from("<test>"),
        schema_version: 1,
        name: name.into(),
        version: "0.1.0".into(),
        description: format!("{name} module"),
        package: ModulePackageMetadata::default(),
        compatibility: ModuleCompatibility::default(),
        kind: ModuleKind::KernelService,
        dependencies: Vec::new(),
        optional_dependencies: Vec::new(),
        dependency_requirements: BTreeMap::new(),
        optional_dependency_requirements: BTreeMap::new(),
        provides: Vec::new(),
        exclusive_provides: Vec::new(),
        requires: Vec::new(),
        init_phase,
        shell_commands: Vec::new(),
        feature_dependencies: BTreeMap::new(),
        conflicts: Vec::new(),
        config_schema: BTreeMap::new(),
        crate_path: PathBuf::from(format!("modules/{name}")),
        implementation: ModuleImplementation {
            crate_name: name.replace('-', "_"),
            package: name.into(),
            registration: format!("{}::register", name.replace('-', "_")),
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

fn profile(name: &str, parent: Option<&str>) -> ProfileManifest {
    ProfileManifest {
        schema: 1,
        name: name.into(),
        description: format!("{name} profile"),
        extends: parent.map(str::to_owned),
        modules: Vec::new(),
        kernel_features: Vec::new(),
        module_config: BTreeMap::new(),
    }
}

fn table(source: &str) -> toml::Value {
    toml::Value::Table(toml::from_str(source).unwrap())
}

fn nested_manifest(name: &str, crate_path: &str) -> String {
    format!(
        r#"
schema_version = 1
[module]
name = "{name}"
version = "0.1.0"
description = "Test module"
kind = "kernel-service"
phase = "early-boot"
crate_path = "{crate_path}"
dependencies = []
optional_dependencies = []
provides = []
requires = []
shell_commands = []
[implementation]
crate = "{name}"
package = "{name}"
registration = "{name}::register"
no_std = true
unsafe_allowed = false
"#
    )
}

struct TestDirectory {
    path: PathBuf,
}

impl TestDirectory {
    fn new() -> Self {
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "custom-os-config-test-{}-{}",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        Self { path }
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}
