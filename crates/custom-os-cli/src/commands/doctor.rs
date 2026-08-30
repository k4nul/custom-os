use std::path::Path;
use std::process::Command;

use custom_os_config::{OsConfig, QemuConfig};
use custom_os_image_builder::validate_kernel_elf;

use crate::commands::{build::load_verified_artifact, qemu::QemuEnvironment};
use crate::project::{CONFIG_FILE, GENERATED_DIR, Project, canonical_directory};

const TOOLCHAIN: &str = "nightly-2026-07-20";

#[derive(Clone, Copy)]
enum Status {
    Pass,
    Warning,
    Fail,
    OptionalMissing,
}

impl Status {
    const fn label(self) -> &'static str {
        match self {
            Self::Pass => "PASS",
            Self::Warning => "WARNING",
            Self::Fail => "FAIL",
            Self::OptionalMissing => "OPTIONAL_MISSING",
        }
    }
}

pub fn execute(root: &Path) -> Result<(), String> {
    let root = canonical_directory(root, "project")?;
    let mut failures = 0_u32;

    check_toolchain(&root, &mut failures);

    check_image_builder(&mut failures);

    let config_path = root.join(CONFIG_FILE);
    let mut loaded_project = None;
    let config = if config_path.is_file() {
        match Project::load(&root) {
            Ok(project) => {
                report(
                    Status::Pass,
                    "project configuration",
                    &format!(
                        "{} modules resolve in deterministic order",
                        project.graph.init_order().len()
                    ),
                );
                let config = project.config.clone();
                loaded_project = Some(project);
                Some(config)
            }
            Err(error) => {
                failures += 1;
                report(Status::Fail, "project configuration", &error);
                OsConfig::load(&config_path).ok()
            }
        }
    } else {
        report(
            Status::Warning,
            "project configuration",
            "custom-os.toml is absent; project-specific checks were skipped",
        );
        None
    };

    check_qemu(&root, config.as_ref());
    check_generated_state(&root, loaded_project.as_ref(), &mut failures);

    if failures == 0 {
        Ok(())
    } else {
        Err(format!("{failures} required doctor check(s) failed"))
    }
}

fn check_image_builder(failures: &mut u32) {
    match std::env::current_exe()
        .map_err(|error| error.to_string())
        .and_then(|path| validate_kernel_elf(&path).map_err(|error| error.to_string()))
    {
        Ok(()) => report(
            Status::Pass,
            "boot image builder",
            "linked x86_64 ELF validator passed; build performs UEFI image creation",
        ),
        Err(error) => {
            *failures += 1;
            report(Status::Fail, "boot image builder", &error);
        }
    }
}

fn check_toolchain(root: &Path, failures: &mut u32) {
    check_command(
        failures,
        "Rust nightly",
        Command::new("rustc")
            .arg(format!("+{TOOLCHAIN}"))
            .arg("--version")
            .current_dir(root),
    );
    check_output_contains(
        failures,
        "x86_64-unknown-none target",
        Command::new("rustup").args(["target", "list", "--installed", "--toolchain", TOOLCHAIN]),
        "x86_64-unknown-none",
    );
    check_output_contains(
        failures,
        "x86_64-unknown-uefi target",
        Command::new("rustup").args(["target", "list", "--installed", "--toolchain", TOOLCHAIN]),
        "x86_64-unknown-uefi",
    );
    check_output_contains(
        failures,
        "LLVM tools",
        Command::new("rustup").args(["component", "list", "--installed", "--toolchain", TOOLCHAIN]),
        "llvm-tools",
    );
    check_output_contains(
        failures,
        "Rust source",
        Command::new("rustup").args(["component", "list", "--installed", "--toolchain", TOOLCHAIN]),
        "rust-src",
    );
}

fn check_qemu(root: &Path, config: Option<&OsConfig>) {
    let qemu = config
        .as_ref()
        .map_or_else(QemuConfig::default, |config| config.qemu.clone());
    match QemuEnvironment::discover(&qemu, root) {
        Ok(environment) if environment.fallback => report(
            Status::Warning,
            "QEMU and OVMF",
            &format!(
                "using non-portable LXD fallback {} with TCG firmware {}",
                environment.binary.display(),
                environment.firmware_code.display()
            ),
        ),
        Ok(environment) => report(
            Status::Pass,
            "QEMU and OVMF",
            &format!(
                "{} with firmware {}",
                environment.binary.display(),
                environment.firmware_code.display()
            ),
        ),
        Err(error) => report(Status::OptionalMissing, "QEMU and OVMF", &error),
    }
}

fn check_generated_state(root: &Path, project: Option<&Project>, failures: &mut u32) {
    let generated = root.join(GENERATED_DIR);
    if !generated.join("artifact-manifest.json").is_file() {
        report(
            Status::Warning,
            "generated state",
            "no verified artifact manifest; run custom-os build",
        );
    } else if let Some(project) = project {
        match load_verified_artifact(project) {
            Ok(artifact) => report(
                Status::Pass,
                "generated state",
                &format!(
                    "config, generated Cargo.lock, ELF, kernel hash, and image hash verified for {}",
                    artifact.image.display()
                ),
            ),
            Err(error) => {
                *failures += 1;
                report(Status::Fail, "generated state", &error);
            }
        }
    } else {
        report(
            Status::Warning,
            "generated state",
            "artifact exists but project configuration could not be loaded",
        );
    }
}

fn check_command(failures: &mut u32, name: &str, command: &mut Command) {
    match command.output() {
        Ok(output) if output.status.success() => {
            let detail = String::from_utf8_lossy(&output.stdout);
            report(Status::Pass, name, detail.trim());
        }
        Ok(output) => {
            *failures += 1;
            let detail = String::from_utf8_lossy(&output.stderr);
            report(Status::Fail, name, detail.trim());
        }
        Err(error) => {
            *failures += 1;
            report(Status::Fail, name, &error.to_string());
        }
    }
}

fn check_output_contains(failures: &mut u32, name: &str, command: &mut Command, expected: &str) {
    match command.output() {
        Ok(output)
            if output.status.success()
                && String::from_utf8_lossy(&output.stdout).contains(expected) =>
        {
            report(Status::Pass, name, expected);
        }
        Ok(output) => {
            *failures += 1;
            let detail = String::from_utf8_lossy(&output.stderr);
            report(
                Status::Fail,
                name,
                if detail.trim().is_empty() {
                    "required item is not installed"
                } else {
                    detail.trim()
                },
            );
        }
        Err(error) => {
            *failures += 1;
            report(Status::Fail, name, &error.to_string());
        }
    }
}

fn report(status: Status, name: &str, detail: &str) {
    println!("{:<16} {:<28} {}", status.label(), name, detail);
}
