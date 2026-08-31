use std::ffi::OsString;
use std::fs;
use std::path::Path;

use custom_os_config::OsConfig;
use custom_os_module_package::{LOCK_FILE, LockedModuleSource, ModuleLock};

fn run(project: &Path, command: &[&str]) -> Result<(), String> {
    let mut arguments = vec![OsString::from("--project"), project.as_os_str().to_owned()];
    arguments.extend(command.iter().map(OsString::from));
    custom_os_cli::run_from(arguments)
}

fn run_with_source(project: &Path, command: &str, source: &Path) -> Result<(), String> {
    custom_os_cli::run_from([
        OsString::from("--project"),
        project.as_os_str().to_owned(),
        OsString::from("module"),
        OsString::from(command),
        source.as_os_str().to_owned(),
    ])
}

fn create_project_and_module(
    temporary: &Path,
    module_name: &str,
) -> (std::path::PathBuf, std::path::PathBuf) {
    custom_os_cli::run_from([
        OsString::from("new"),
        OsString::from("workflow-os"),
        OsString::from("--destination"),
        temporary.as_os_str().to_owned(),
    ])
    .unwrap();
    custom_os_cli::run_from([
        OsString::from("--project"),
        temporary.as_os_str().to_owned(),
        OsString::from("module"),
        OsString::from("new"),
        OsString::from(module_name),
        OsString::from("--external"),
    ])
    .unwrap();
    (temporary.join("workflow-os"), temporary.join(module_name))
}

#[test]
fn path_install_lock_verify_fetch_and_graph_are_strict() {
    let temporary = tempfile::tempdir().unwrap();
    let (project, module) = create_project_and_module(temporary.path(), "metrics-agent");
    let config_path = project.join("custom-os.toml");
    let config_before_check = fs::read_to_string(&config_path).unwrap();

    run_with_source(&project, "check", &module).unwrap();
    assert_eq!(
        fs::read_to_string(&config_path).unwrap(),
        config_before_check
    );
    assert!(!project.join(LOCK_FILE).exists());

    run_with_source(&project, "install", &module).unwrap();
    let config = OsConfig::load(&config_path).unwrap();
    assert!(
        config
            .modules
            .enabled
            .iter()
            .any(|module| module == "metrics-agent")
    );
    assert_eq!(
        config
            .modules
            .sources
            .get("metrics-agent")
            .map(String::as_str),
        Some("../metrics-agent")
    );

    let lock_path = project.join(LOCK_FILE);
    let lock = ModuleLock::load(&lock_path).unwrap();
    let installed = lock
        .modules
        .iter()
        .find(|module| module.name == "metrics-agent")
        .unwrap();
    assert_eq!(
        installed.source,
        LockedModuleSource::Path {
            path: "../metrics-agent".into(),
        }
    );

    run(&project, &["module", "verify", "metrics-agent"]).unwrap();
    run(&project, &["module", "verify", "--all"]).unwrap();
    run(&project, &["module", "verify"]).unwrap();
    let config_before_fetch = fs::read_to_string(&config_path).unwrap();
    let lock_before_fetch = fs::read_to_string(&lock_path).unwrap();
    run(&project, &["module", "fetch", "--offline"]).unwrap();
    assert_eq!(
        fs::read_to_string(&config_path).unwrap(),
        config_before_fetch
    );
    assert_eq!(fs::read_to_string(&lock_path).unwrap(), lock_before_fetch);
    run(&project, &["module", "graph", "--format", "json"]).unwrap();

    let update_error = run(&project, &["module", "update", "metrics-agent"]).unwrap_err();
    assert!(update_error.contains("not a Git source"), "{update_error}");

    let source_path = module.join("src/lib.rs");
    let mut source = fs::read_to_string(&source_path).unwrap();
    source.push_str("\n// identity change\n");
    fs::write(&source_path, source).unwrap();
    let verify_error = run(&project, &["module", "verify", "metrics-agent"]).unwrap_err();
    assert!(
        verify_error.contains("stale") || verify_error.contains("does not match"),
        "{verify_error}"
    );

    run(&project, &["module", "lock"]).unwrap();
    run(&project, &["module", "verify", "metrics-agent"]).unwrap();

    let canonical = fs::read_to_string(&lock_path).unwrap();
    fs::write(&lock_path, format!("\n{canonical}")).unwrap();
    assert!(ModuleLock::load(&lock_path).is_err());
    run(&project, &["module", "lock"]).unwrap();
    ModuleLock::load(&lock_path).unwrap();

    run(&project, &["module", "remove", "metrics-agent"]).unwrap();
    let config = OsConfig::load(&config_path).unwrap();
    assert!(!config.modules.sources.contains_key("metrics-agent"));
    let lock = ModuleLock::load(&lock_path).unwrap();
    assert!(
        lock.modules
            .iter()
            .all(|module| module.name != "metrics-agent")
    );
    run(&project, &["module", "verify", "--all"]).unwrap();
}

#[test]
fn rejected_install_does_not_modify_config_or_create_lock() {
    let temporary = tempfile::tempdir().unwrap();
    let (project, module) = create_project_and_module(temporary.path(), "invalid-agent");
    let cargo_path = module.join("Cargo.toml");
    let cargo = fs::read_to_string(&cargo_path)
        .unwrap()
        .replace("license = \"MIT\"", "license = \"Apache-2.0\"");
    fs::write(cargo_path, cargo).unwrap();

    let config_path = project.join("custom-os.toml");
    let config_before = fs::read_to_string(&config_path).unwrap();
    let error = run_with_source(&project, "install", &module).unwrap_err();
    assert!(error.contains("package.license"), "{error}");
    assert_eq!(fs::read_to_string(config_path).unwrap(), config_before);
    assert!(!project.join(LOCK_FILE).exists());

    let add_error = run_with_source(&project, "add", &module).unwrap_err();
    assert!(add_error.contains("module add accepts only"), "{add_error}");
    assert!(!project.join(LOCK_FILE).exists());
}

#[test]
fn verify_requires_a_lock_even_for_builtin_only_projects() {
    let temporary = tempfile::tempdir().unwrap();
    custom_os_cli::run_from([
        OsString::from("new"),
        OsString::from("unlocked-os"),
        OsString::from("--destination"),
        temporary.path().as_os_str().to_owned(),
    ])
    .unwrap();
    let project = temporary.path().join("unlocked-os");

    let error = run(&project, &["module", "verify", "serial"]).unwrap_err();
    assert!(
        error.contains("custom-os.lock") && error.contains("required"),
        "{error}"
    );
    run(&project, &["module", "install", "serial"]).unwrap();
    ModuleLock::load(&project.join(LOCK_FILE)).unwrap();
    run(&project, &["module", "verify", "serial"]).unwrap();
}

#[test]
fn external_module_test_builds_an_isolated_locked_harness_offline() {
    let temporary = tempfile::tempdir().unwrap();
    custom_os_cli::run_from([
        OsString::from("--project"),
        temporary.path().as_os_str().to_owned(),
        OsString::from("module"),
        OsString::from("new"),
        OsString::from("compatibility-sample"),
        OsString::from("--external"),
    ])
    .unwrap();
    let module = temporary.path().join("compatibility-sample");

    custom_os_cli::run_from([
        OsString::from("--project"),
        temporary.path().as_os_str().to_owned(),
        OsString::from("module"),
        OsString::from("test"),
        module.as_os_str().to_owned(),
        OsString::from("--offline"),
        OsString::from("--host-only"),
    ])
    .unwrap();
}
