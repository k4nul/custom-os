use std::ffi::OsString;
use std::fs;
use std::path::Path;
use std::process::Command;

fn run(arguments: Vec<OsString>) -> Result<(), String> {
    custom_os_cli::run_from(arguments)
}

fn project_arguments(project: &Path, command: &[&str]) -> Vec<OsString> {
    let mut arguments = vec![OsString::from("--project"), project.as_os_str().to_owned()];
    arguments.extend(command.iter().map(|argument| OsString::from(*argument)));
    arguments
}

#[test]
fn generated_project_supports_module_graph_and_docs_workflow() {
    let temporary = tempfile::tempdir().unwrap();
    run(vec![
        OsString::from("new"),
        OsString::from("workflow-os"),
        OsString::from("--destination"),
        temporary.path().as_os_str().to_owned(),
    ])
    .unwrap();

    let project = temporary.path().join("workflow-os");
    assert!(
        fs::read_to_string(project.join("Cargo.lock"))
            .unwrap()
            .contains("workflow-os-module-hello")
    );
    assert!(
        fs::read_to_string(project.join("Cargo.toml"))
            .unwrap()
            .contains("exclude = [\".custom-os\"]")
    );
    assert_eq!(
        project.join(".custom-os/framework").canonicalize().unwrap(),
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .unwrap()
    );
    run(project_arguments(&project, &["clean"])).unwrap();
    assert!(!project.join(".custom-os").exists());

    run(project_arguments(&project, &["profile", "use", "minimal"])).unwrap();
    run(project_arguments(
        &project,
        &["docs", "--output", "docs/minimal.generated.md"],
    ))
    .unwrap();
    let minimal_documentation =
        fs::read_to_string(project.join("docs/minimal.generated.md")).unwrap();
    assert!(minimal_documentation.contains("Profile: minimal"));
    run(project_arguments(
        &project,
        &["profile", "use", "developer"],
    ))
    .unwrap();

    run(project_arguments(&project, &["module", "new", "scratch"])).unwrap();
    run(project_arguments(&project, &["module", "add", "scratch"])).unwrap();
    run(project_arguments(
        &project,
        &["module", "remove", "scratch"],
    ))
    .unwrap();

    run(project_arguments(&project, &["module", "new", "metrics"])).unwrap();
    let manifest_path = project.join("modules/metrics/module.toml");
    let manifest = fs::read_to_string(&manifest_path).unwrap().replace(
        "dependencies = [\"shell\"]",
        "dependencies = [\"shell\", \"hello\"]",
    );
    fs::write(&manifest_path, manifest).unwrap();
    run(project_arguments(&project, &["module", "add", "metrics"])).unwrap();

    let config_path = project.join("custom-os.toml");
    let config_before_failed_remove = fs::read_to_string(&config_path).unwrap();
    let error = run(project_arguments(&project, &["module", "remove", "hello"])).unwrap_err();
    assert!(error.contains("cannot remove module hello"), "{error}");
    assert_eq!(
        fs::read_to_string(&config_path).unwrap(),
        config_before_failed_remove,
        "a rejected module removal must not modify project configuration"
    );

    run(project_arguments(&project, &["graph", "--format", "json"])).unwrap();
    run(project_arguments(
        &project,
        &["docs", "--output", "docs/workflow.generated.md"],
    ))
    .unwrap();

    let documentation = fs::read_to_string(project.join("docs/workflow.generated.md")).unwrap();
    assert!(documentation.contains("### metrics"));
    assert!(documentation.contains("Profile: developer"));

    let cargo_check = Command::new("cargo")
        .args(["check", "--workspace", "--all-targets"])
        .current_dir(&project)
        .status()
        .unwrap();
    assert!(
        cargo_check.success(),
        "generated project cargo check failed"
    );

    let mut config = fs::read_to_string(&config_path).unwrap();
    config.push_str("\n[modules.config.audit]\nenabled = true\n");
    fs::write(&config_path, config).unwrap();

    let error = run(project_arguments(&project, &["graph"])).unwrap_err();
    assert!(error.contains("module `audit`"), "{error}");
    assert!(error.contains("not active"), "{error}");
}
