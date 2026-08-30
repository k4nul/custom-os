use std::ffi::OsString;
use std::path::Path;
use std::process::{Command, ExitCode};

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let mut arguments = std::env::args_os().skip(1).collect::<Vec<_>>();
    match arguments.first().and_then(|argument| argument.to_str()) {
        Some("validate") => run_validation(&arguments[1..]),
        Some("test-boot") => {
            arguments.splice(
                0..1,
                [
                    OsString::from("test"),
                    OsString::from("--boot-only"),
                    OsString::from("--require-qemu"),
                ],
            );
            custom_os_cli::run_from(arguments)
        }
        _ => custom_os_cli::run_from(arguments),
    }
}

fn run_validation(extra: &[OsString]) -> Result<(), String> {
    if !extra.is_empty() {
        return Err("cargo xtask validate does not accept arguments".into());
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .ok_or_else(|| "workspace root is unavailable".to_owned())?;
    let status = Command::new("sh")
        .arg(root.join("scripts/validate.sh"))
        .current_dir(root)
        .status()
        .map_err(|error| format!("cannot start repository validation: {error}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("repository validation failed with {status}"))
    }
}
