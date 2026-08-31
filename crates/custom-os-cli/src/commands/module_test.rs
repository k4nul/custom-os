use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use custom_os_config::{ModuleSourcePolicy, OsConfig};
use custom_os_module_package::LockedModuleSource;

use crate::cli::{ModuleCommand, NewArgs, ProfileCommand};
use crate::commands::build::{BuildOptions, TOOLCHAIN, build_project_with_options};
use crate::commands::io::write_atomic;
use crate::commands::test::run_boot_artifact;
use crate::module_resolution::{InspectedInstallSource, inspect_install_source};
use crate::project::{
    CONFIG_FILE, Project, ProjectLoadOptions, canonical_directory, framework_root,
};

static HARNESS_SEQUENCE: AtomicU64 = AtomicU64::new(0);

pub fn execute(
    base: &Path,
    source: &str,
    offline: bool,
    host_only: bool,
    require_qemu: bool,
) -> Result<(), String> {
    let base = canonical_directory(base, "module test base")?;
    let policy = test_policy(&base)?;
    let inspected = inspect_install_source(&base, source, &policy, offline)
        .map_err(|error| format!("module source validation failed: {error}"))?;
    let InspectedInstallSource::External {
        manifest, resolved, ..
    } = inspected
    else {
        return Err("module test requires an external path or Git source".into());
    };
    let name = manifest.name.clone();
    let version = manifest.version.clone();
    let marker = format!("EXTERNAL MODULE READY: {name}");
    let smoke_command = manifest.shell_commands.first().cloned();
    println!("PASS module source validation: {name} {version}");

    let workspace = HarnessWorkspace::create()?;
    run_external_cargo_tests(
        &resolved.crate_root,
        &workspace.root.join("module-target"),
        offline,
    )?;
    println!("PASS external module host and target compile tests");

    super::new::execute(
        &workspace.root,
        &NewArgs {
            name: "module-test-os".into(),
            display_name: Some("Module Test OS".into()),
            vendor: "custom-os-module-test".into(),
            destination: Some(workspace.root.clone()),
        },
    )?;
    let harness = workspace.root.join("module-test-os");
    configure_harness_policy(&harness, policy)?;
    super::profiles::execute(
        &harness,
        ProfileCommand::Use {
            profile: "agentic".into(),
        },
    )?;

    let install_source = match &resolved.locked_source {
        LockedModuleSource::Path { .. } => resolved
            .source_root
            .to_str()
            .ok_or_else(|| "external module path must be valid UTF-8".to_owned())?
            .to_owned(),
        LockedModuleSource::Git { .. } => source.to_owned(),
        LockedModuleSource::BuiltIn { .. } => {
            return Err("module test received an unexpected built-in source".into());
        }
    };
    super::modules::execute(
        &harness,
        ModuleCommand::Install {
            source: install_source,
        },
    )?;
    configure_harness_expectations(&harness, &marker, smoke_command.as_deref())?;
    super::modules::execute(&harness, ModuleCommand::Lock)?;

    let project = Project::load_with_options(
        &harness,
        &ProjectLoadOptions {
            locked: true,
            offline,
            ..ProjectLoadOptions::default()
        },
    )?;
    if !project.graph.contains(&name) {
        return Err(format!(
            "module test harness did not resolve external module `{name}`"
        ));
    }
    let artifact = build_project_with_options(
        &project,
        BuildOptions {
            locked: true,
            offline,
            ..BuildOptions::default()
        },
    )?;
    verify_generated_registry(&project, &name, &version)?;
    println!("PASS generated registry and kernel build: {name} {version}");

    if host_only {
        println!("OPTIONAL_MISSING QEMU module boot test was explicitly disabled");
        return Ok(());
    }
    run_boot_artifact(&project, &artifact, require_qemu)?;
    println!("PASS external module compatibility test: {name} {version}");
    Ok(())
}

fn test_policy(base: &Path) -> Result<ModuleSourcePolicy, String> {
    let config = base.join(CONFIG_FILE);
    match fs::symlink_metadata(&config) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => Err(format!(
            "module test configuration {} must be a regular non-symlink file",
            config.display()
        )),
        Ok(_) => OsConfig::load(config)
            .map(|config| config.modules.policy)
            .map_err(|error| error.to_string()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Ok(ModuleSourcePolicy::default())
        }
        Err(error) => Err(format!("cannot inspect {}: {error}", config.display())),
    }
}

fn configure_harness_policy(harness: &Path, policy: ModuleSourcePolicy) -> Result<(), String> {
    let path = harness.join(CONFIG_FILE);
    let mut config = OsConfig::load(&path).map_err(|error| error.to_string())?;
    config.modules.policy = policy;
    config.validate().map_err(|error| error.to_string())?;
    write_atomic(
        &path,
        &config.to_toml_string().map_err(|error| error.to_string())?,
    )
}

fn configure_harness_expectations(
    harness: &Path,
    marker: &str,
    smoke_command: Option<&str>,
) -> Result<(), String> {
    let path = harness.join(CONFIG_FILE);
    let mut config = OsConfig::load(&path).map_err(|error| error.to_string())?;
    if !config
        .tests
        .expected_serial
        .iter()
        .any(|expected| expected == marker)
    {
        config.tests.expected_serial.push(marker.to_owned());
    }
    if let Some(command) = smoke_command
        && !config
            .tests
            .smoke_commands
            .iter()
            .any(|configured| configured == command)
    {
        config.tests.smoke_commands.push(command.to_owned());
    }
    config.tests.run_boot = true;
    config.tests.exit_after_smoke = false;
    config.tests.boot_timeout_seconds = config.tests.boot_timeout_seconds.max(120);
    config.validate().map_err(|error| error.to_string())?;
    write_atomic(
        &path,
        &config.to_toml_string().map_err(|error| error.to_string())?,
    )
}

fn run_external_cargo_tests(
    crate_root: &Path,
    target_directory: &Path,
    offline: bool,
) -> Result<(), String> {
    let manifest = crate_root.join("Cargo.toml");
    let sdk = framework_root()?.join("crates/module-sdk");
    let sdk = sdk
        .to_str()
        .ok_or_else(|| "module SDK path must be valid UTF-8".to_owned())?;
    let patch = format!(
        "patch.crates-io.custom-os-module-sdk.path={}",
        toml::Value::String(sdk.to_owned())
    );
    for (label, arguments) in [
        (
            "external module host tests",
            vec!["test", "--all-targets", "--locked"],
        ),
        (
            "external module kernel-target compile",
            vec![
                "check",
                "--lib",
                "--locked",
                "--target",
                "x86_64-unknown-none",
            ],
        ),
    ] {
        let mut command = Command::new("cargo");
        command
            .arg(format!("+{TOOLCHAIN}"))
            .args(["--config", &patch])
            .args(arguments)
            .args(["--manifest-path"])
            .arg(&manifest)
            .env("CARGO_TARGET_DIR", target_directory);
        if offline {
            command.arg("--offline").env("CARGO_NET_OFFLINE", "true");
        }
        let status = command
            .status()
            .map_err(|error| format!("cannot start {label}: {error}"))?;
        if !status.success() {
            return Err(format!("{label} failed with {status}"));
        }
    }
    Ok(())
}

fn verify_generated_registry(project: &Project, name: &str, version: &str) -> Result<(), String> {
    let registry_path = project.generated_dir().join("module-registry.json");
    let registry_source = fs::read_to_string(&registry_path)
        .map_err(|error| format!("cannot read {}: {error}", registry_path.display()))?;
    let registry: serde_json::Value = serde_json::from_str(&registry_source)
        .map_err(|error| format!("invalid generated registry: {error}"))?;
    if registry_contains(&registry, name, version) {
        Ok(())
    } else {
        Err(format!(
            "generated registry does not contain tested module `{name}` {version}"
        ))
    }
}

fn registry_contains(registry: &serde_json::Value, name: &str, version: &str) -> bool {
    registry["modules"].as_array().is_some_and(|modules| {
        modules.iter().any(|module| {
            module["name"].as_str() == Some(name) && module["version"].as_str() == Some(version)
        })
    })
}

struct HarnessWorkspace {
    root: PathBuf,
    preserve: bool,
}

impl HarnessWorkspace {
    fn create() -> Result<Self, String> {
        for _ in 0..128 {
            let sequence = HARNESS_SEQUENCE.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!(
                "custom-os-module-test-{}-{sequence}",
                std::process::id()
            ));
            match fs::create_dir(&root) {
                Ok(()) => {
                    let preserve = std::env::var_os("CUSTOM_OS_KEEP_MODULE_TEST").is_some();
                    if preserve {
                        println!("module test harness: {}", root.display());
                    }
                    return Ok(Self { root, preserve });
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => {
                    return Err(format!(
                        "cannot create module test harness {}: {error}",
                        root.display()
                    ));
                }
            }
        }
        Err("cannot allocate a unique module test harness after 128 attempts".into())
    }
}

impl Drop for HarnessWorkspace {
    fn drop(&mut self) {
        if !self.preserve {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standalone_directories_use_the_strict_default_policy() {
        let temporary = tempfile::tempdir().unwrap();
        let policy = test_policy(temporary.path()).unwrap();
        assert!(policy.allow_network);
        assert!(!policy.allow_build_scripts);
        assert!(!policy.allow_proc_macros);
        assert!(!policy.allow_native_dependencies);
        assert!(!policy.allow_dirty_paths);
    }

    #[test]
    fn generated_registry_check_requires_name_and_version() {
        let registry: serde_json::Value =
            serde_json::from_str(r#"{"modules":[{"name":"sample","version":"1.2.3"}]}"#).unwrap();
        assert!(registry_contains(&registry, "sample", "1.2.3"));
        assert!(!registry_contains(&registry, "sample", "2.0.0"));
    }
}
