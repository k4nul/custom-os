use std::ffi::OsString;
use std::fmt::Write as _;
use std::fs;
use std::path::Path;
use std::process::Command;

use custom_os_config::{InitPhase, ModuleKind, ModuleManifest};

fn scaffold_external(base: &Path, name: &str) -> Result<(), String> {
    custom_os_cli::run_from([
        OsString::from("--project"),
        base.as_os_str().to_owned(),
        OsString::from("module"),
        OsString::from("new"),
        OsString::from(name),
        OsString::from("--external"),
    ])
}

#[test]
fn external_flag_creates_an_independent_schema_2_module() {
    let temporary = tempfile::tempdir().unwrap();
    scaffold_external(temporary.path(), "metrics-agent").unwrap();

    let module = temporary.path().join("metrics-agent");
    for relative in [
        ".github/workflows/ci.yml",
        "Cargo.lock",
        "Cargo.toml",
        "LICENSE",
        "README.md",
        "custom-os-module.toml",
        "rust-toolchain.toml",
        "src/lib.rs",
        "tests/compatibility.rs",
    ] {
        assert!(module.join(relative).is_file(), "missing {relative}");
    }
    assert!(!temporary.path().join("modules").exists());
    assert!(!temporary.path().join(".custom-os").exists());
    assert!(!module.join("module.toml").exists());

    let cargo_source = fs::read_to_string(module.join("Cargo.toml")).unwrap();
    let cargo: toml::Value = toml::from_str(&cargo_source).unwrap();
    let dependencies = cargo["dependencies"].as_table().unwrap();
    assert_eq!(dependencies.len(), 1);
    assert_eq!(
        dependencies["custom-os-module-sdk"].as_str(),
        Some("=0.2.0")
    );
    assert_eq!(cargo["package"]["publish"].as_bool(), Some(false));
    let cargo_lock = fs::read_to_string(module.join("Cargo.lock")).unwrap();
    assert!(cargo_lock.contains("name = \"custom-os-module-metrics-agent\""));
    assert!(cargo_lock.contains("name = \"custom-os-module-sdk\""));
    assert!(cargo_lock.contains("version = \"0.2.0\""));

    let manifest = ModuleManifest::load(module.join("custom-os-module.toml")).unwrap();
    assert_eq!(manifest.schema_version, 2);
    assert_eq!(manifest.name, "metrics-agent");
    assert_eq!(manifest.compatibility.framework, "^0.2.0");
    assert_eq!(manifest.compatibility.sdk, "^1.0.0");
    assert_eq!(manifest.kind, ModuleKind::ShellCommand);
    assert_eq!(manifest.init_phase, InitPhase::UserInterfaceReady);
    assert_eq!(manifest.requires, ["shell.commands"]);
    assert_eq!(manifest.shell_commands, ["metrics-agent"]);
    assert_eq!(
        manifest.implementation.registration,
        "custom_os_module_metrics_agent::REGISTRATION"
    );
    assert!(manifest.implementation.no_std);
    assert!(!manifest.implementation.unsafe_allowed);

    let source = fs::read_to_string(module.join("src/lib.rs")).unwrap();
    assert!(source.contains("#![no_std]"));
    assert!(source.contains("InitializationContext"));
    assert!(source.contains("pub const REGISTRATION"));
    assert!(source.contains("EXTERNAL MODULE READY: metrics-agent"));
    assert!(source.contains("hello from metrics-agent"));
    assert!(!source.contains("module_api"));

    let readme = fs::read_to_string(module.join("README.md")).unwrap();
    assert!(readme.contains("not published to"));
    assert!(readme.contains("crates.io in v0.2.0"));
    assert!(readme.contains("patch.crates-io.custom-os-module-sdk.path"));
    assert!(readme.contains("not installed into an OS project automatically"));

    let workflow = fs::read_to_string(module.join(".github/workflows/ci.yml")).unwrap();
    assert!(workflow.contains("nightly-2026-07-20"));
    assert!(workflow.contains("actions/checkout@11bd71901bbe5b1630ceea73d27597364c9af683"));
    assert!(workflow.contains("checkout --detach"));
    assert!(workflow.contains("cargo test --all-targets --locked"));
    assert!(workflow.contains("CARGO_TARGET_DIR: ../custom-os-module-target"));
    assert!(!workflow.contains("{{"));
    let revision = workflow
        .lines()
        .find(|line| line.contains("checkout --detach"))
        .and_then(|line| line.split('"').nth(1))
        .unwrap();
    assert_eq!(revision.len(), 40);
    assert!(revision.bytes().all(|byte| byte.is_ascii_hexdigit()));

    let error = scaffold_external(temporary.path(), "metrics-agent").unwrap_err();
    assert!(error.contains("already exists"), "{error}");
}

#[test]
fn external_name_limit_matches_generated_cargo_identifiers() {
    let temporary = tempfile::tempdir().unwrap();
    let maximum = "a".repeat(47);
    scaffold_external(temporary.path(), &maximum).unwrap();
    ModuleManifest::load(
        temporary
            .path()
            .join(&maximum)
            .join("custom-os-module.toml"),
    )
    .unwrap();

    let too_long = "b".repeat(48);
    let error = scaffold_external(temporary.path(), &too_long).unwrap_err();
    assert!(error.contains("at most 47 bytes"), "{error}");
    assert!(!temporary.path().join(too_long).exists());
}

#[test]
fn external_scaffold_compiles_offline_against_this_checkout() {
    let temporary = tempfile::tempdir().unwrap();
    scaffold_external(temporary.path(), "compile-check").unwrap();
    let module = temporary.path().join("compile-check");

    let framework = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let sdk = framework.join("crates/module-sdk");
    let cargo_manifest = module.join("Cargo.toml");
    let mut cargo_source = fs::read_to_string(&cargo_manifest).unwrap();
    write!(
        cargo_source,
        "\n[patch.crates-io]\ncustom-os-module-sdk = {{ path = {:?} }}\n",
        sdk.to_string_lossy()
    )
    .unwrap();
    fs::write(&cargo_manifest, cargo_source).unwrap();

    let target = temporary.path().join("cargo-target");
    assert_cargo_success(&module, &target, &["fmt", "--all", "--", "--check"]);
    assert_cargo_success(
        &module,
        &target,
        &[
            "clippy",
            "--all-targets",
            "--locked",
            "--offline",
            "--",
            "-D",
            "warnings",
        ],
    );
    assert_cargo_success(
        &module,
        &target,
        &["test", "--all-targets", "--locked", "--offline"],
    );
    assert_cargo_success(
        &module,
        &target,
        &[
            "check",
            "--lib",
            "--locked",
            "--target",
            "x86_64-unknown-none",
            "--offline",
        ],
    );
}

fn assert_cargo_success(module: &Path, target: &Path, arguments: &[&str]) {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| OsString::from("cargo"));
    let output = Command::new(cargo)
        .args(arguments)
        .current_dir(module)
        .env("CARGO_TARGET_DIR", target)
        .env("CARGO_NET_OFFLINE", "true")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "cargo {arguments:?} failed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
