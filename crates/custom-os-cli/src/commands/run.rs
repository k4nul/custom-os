use std::path::Path;

use crate::commands::build::{build_project, load_verified_artifact};
use crate::commands::qemu::QemuEnvironment;
use crate::project::Project;

const QEMU_DEBUG_EXIT_SUCCESS: i32 = 33;

pub fn execute(root: &Path, no_build: bool) -> Result<(), String> {
    let project = Project::load(root)?;
    let artifact = if no_build {
        load_verified_artifact(&project)?
    } else {
        build_project(&project, false, false)?
    };
    let environment = QemuEnvironment::discover(&project.config.qemu, &project.root)?;
    if environment.fallback {
        eprintln!(
            "WARNING: using snap-bundled QEMU fallback {}",
            environment.binary.display()
        );
    }
    let status = environment
        .command(&project.config.qemu, &project.root, &artifact.image)
        .status()
        .map_err(|error| format!("cannot start QEMU: {error}"))?;
    if status.success() || status.code() == Some(QEMU_DEBUG_EXIT_SUCCESS) {
        Ok(())
    } else {
        Err(format!("QEMU exited unsuccessfully with {status}"))
    }
}
