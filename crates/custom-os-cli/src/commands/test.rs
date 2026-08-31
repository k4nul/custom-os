use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use wait_timeout::ChildExt;

use crate::commands::build::{BuildOutput, TOOLCHAIN, build_project};
use crate::commands::qemu::QemuEnvironment;
use crate::project::Project;

const QEMU_DEBUG_EXIT_SUCCESS: i32 = 33;

pub fn execute(
    root: &Path,
    host_only: bool,
    boot_only: bool,
    require_qemu: bool,
) -> Result<(), String> {
    let project = Project::load(root)?;
    if !boot_only {
        run_host_tests(&project)?;
    }
    if host_only || !project.config.tests.run_boot {
        println!("OPTIONAL_MISSING QEMU boot smoke test was explicitly disabled");
        return Ok(());
    }
    run_boot_smoke(&project, require_qemu)
}

fn run_host_tests(project: &Project) -> Result<(), String> {
    run_checked(
        Command::new("cargo")
            .arg(format!("+{TOOLCHAIN}"))
            .args(["test", "--workspace", "--all-targets"])
            .current_dir(&project.framework_root),
        "framework host tests",
    )?;
    if project.root != project.framework_root && project.root.join("Cargo.toml").is_file() {
        project.prepare_framework_link()?;
        run_checked(
            Command::new("cargo")
                .arg(format!("+{TOOLCHAIN}"))
                .args(["test", "--workspace", "--all-targets"])
                .current_dir(&project.root),
            "project host tests",
        )?;
    }
    Ok(())
}

pub(crate) fn run_boot_smoke(project: &Project, require_qemu: bool) -> Result<(), String> {
    let artifact = build_project(project, false)?;
    run_boot_artifact(project, &artifact, require_qemu)
}

pub(crate) fn run_boot_artifact(
    project: &Project,
    artifact: &BuildOutput,
    require_qemu: bool,
) -> Result<(), String> {
    let environment = match QemuEnvironment::discover(&project.config.qemu, &project.root) {
        Ok(environment) => environment,
        Err(error) if !require_qemu && std::env::var_os("CUSTOM_OS_REQUIRE_QEMU").is_none() => {
            println!("OPTIONAL_MISSING QEMU boot smoke test: {error}");
            return Ok(());
        }
        Err(error) => {
            return Err(format!(
                "required QEMU boot smoke test is unavailable: {error}"
            ));
        }
    };
    if environment.fallback {
        eprintln!(
            "WARNING: using snap-bundled QEMU fallback {}",
            environment.binary.display()
        );
    }
    let mut command =
        environment.smoke_command(&project.config.qemu, &project.root, &artifact.image);
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("cannot start QEMU: {error}"))?;
    let timeout = Duration::from_secs(project.config.tests.boot_timeout_seconds);
    let timed_out = child
        .wait_timeout(timeout)
        .map_err(|error| format!("cannot wait for QEMU: {error}"))?
        .is_none();
    if timed_out {
        child
            .kill()
            .map_err(|error| format!("cannot stop timed-out QEMU: {error}"))?;
    }
    let output = child
        .wait_with_output()
        .map_err(|error| format!("cannot collect QEMU output: {error}"))?;
    let serial = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    print!("{serial}");
    if timed_out {
        return Err(format!(
            "QEMU boot smoke test exceeded {} seconds",
            project.config.tests.boot_timeout_seconds
        ));
    }
    if output.status.code() != Some(QEMU_DEBUG_EXIT_SUCCESS) {
        return Err(format!(
            "QEMU did not report guest success (expected exit 33, got {})",
            output.status
        ));
    }

    let mut expected = project.config.tests.expected_serial.clone();
    expected.push("CUSTOM-OS BOOT OK".into());
    expected.push(format!("PROFILE: {}", project.config.profile.name));
    expected.push("MODULES: ".into());
    if project.graph.contains("shell") || project.config.tests.require_shell_ready {
        expected.push("SHELL READY".into());
    }
    if project.graph.contains("agent-runtime") {
        expected.push("AGENTIC RUNTIME READY".into());
    }
    expected.sort();
    expected.dedup();
    let missing = expected
        .iter()
        .filter(|marker| !serial.contains(marker.as_str()))
        .cloned()
        .collect::<Vec<_>>();
    if !missing.is_empty() {
        return Err(format!(
            "QEMU serial output is missing marker(s): {}",
            missing.join(", ")
        ));
    }
    let expected_modules = project.graph.init_order().join(",");
    let actual_modules = serial
        .lines()
        .find_map(|line| line.strip_prefix("MODULES: "))
        .ok_or_else(|| "QEMU serial output has no MODULES marker".to_owned())?;
    if actual_modules != expected_modules {
        return Err(format!(
            "QEMU serial module list mismatch: expected `{expected_modules}`, found `{actual_modules}`"
        ));
    }
    println!("PASS QEMU boot smoke test");
    Ok(())
}

fn run_checked(command: &mut Command, label: &str) -> Result<(), String> {
    let status = command
        .status()
        .map_err(|error| format!("cannot start {label}: {error}"))?;
    if status.success() {
        println!("PASS {label}");
        Ok(())
    } else {
        Err(format!("{label} failed with {status}"))
    }
}
