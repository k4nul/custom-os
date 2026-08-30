use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Output};
use std::time::{SystemTime, UNIX_EPOCH};

const GENERATED_DIR: &str = ".custom-os";
const ARTIFACTS_DIR: &str = ".custom-os/artifacts";
const REMAPPED_PROJECT_ROOT: &str = "/custom-os/project";
const REMAPPED_FRAMEWORK_ROOT: &str = "/custom-os/framework";

struct ArtifactSpec {
    label: &'static str,
    relative_path: &'static str,
}

const ARTIFACTS: &[ArtifactSpec] = &[
    ArtifactSpec {
        label: "generated active configuration",
        relative_path: ".custom-os/active-config.toml",
    },
    ArtifactSpec {
        label: "generated module registry",
        relative_path: ".custom-os/module-registry.json",
    },
    ArtifactSpec {
        label: "module lock",
        relative_path: "custom-os.lock",
    },
    ArtifactSpec {
        label: "kernel",
        relative_path: ".custom-os/artifacts/custom-os-kernel",
    },
    ArtifactSpec {
        label: "artifact manifest",
        relative_path: ".custom-os/artifact-manifest.json",
    },
    ArtifactSpec {
        label: "CycloneDX SBOM",
        relative_path: ".custom-os/artifacts/custom-os.cdx.json",
    },
    ArtifactSpec {
        label: "artifact checksums",
        relative_path: ".custom-os/artifacts/SHA256SUMS",
    },
];

#[derive(Debug, Eq, PartialEq)]
struct ComparedArtifact {
    label: String,
    sha256: String,
    bytes: u64,
}

struct ScratchRoot {
    path: PathBuf,
    preserve: bool,
}

struct BuildSlot {
    path: PathBuf,
}

impl Drop for ScratchRoot {
    fn drop(&mut self) {
        if !self.preserve {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

impl Drop for BuildSlot {
    fn drop(&mut self) {
        let _ = fs::remove_dir(&self.path);
    }
}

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
        Some("compare-builds") => run_compare_builds(&arguments[1..]),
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
    let root = workspace_root()?;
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

fn run_compare_builds(extra: &[OsString]) -> Result<(), String> {
    if extra.len() == 1 && matches!(extra[0].to_str(), Some("-h" | "--help")) {
        println!("Usage: cargo xtask compare-builds [PROJECT]");
        println!("Defaults to examples/minimal and performs two clean release builds.");
        return Ok(());
    }
    if extra.len() > 1 {
        return Err("cargo xtask compare-builds accepts at most one project path".into());
    }

    let workspace = workspace_root()?;
    let workspace = workspace.canonicalize().map_err(|error| {
        format!(
            "cannot resolve workspace root {}: {error}",
            workspace.display()
        )
    })?;
    let project = match extra.first() {
        Some(path) => absolute_path(path)?,
        None => workspace.join("examples/minimal"),
    };
    let project = canonical_project(&project)?;
    let framework_revision = git_revision(&workspace)?;
    let epoch = source_date_epoch(&workspace, &framework_revision)?;
    let executable = std::env::current_exe()
        .map_err(|error| format!("cannot locate the running xtask executable: {error}"))?;
    let build_flags = available_build_flags(&executable)?;
    let scratch = ScratchRoot {
        path: create_scratch_root()?,
        preserve: std::env::var_os("CUSTOM_OS_KEEP_COMPARE_BUILDS").is_some(),
    };
    let first = scratch.path.join("build-a");
    let second = scratch.path.join("build-b");
    let first_framework = scratch.path.join("framework-a");
    let second_framework = scratch.path.join("framework-b");
    copy_clean_project(&project, &first)?;
    copy_clean_project(&project, &second)?;
    clone_framework(&workspace, &first_framework, &framework_revision)?;
    clone_framework(&workspace, &second_framework, &framework_revision)?;
    let build_slot = acquire_build_slot()?;
    let active_project = build_slot.path.join("project");
    let active_framework = build_slot.path.join("framework");
    if scratch.preserve {
        println!("preserving comparison roots: {}", scratch.path.display());
    }

    println!("source project: {}", project.display());
    println!("SOURCE_DATE_EPOCH: {epoch}");
    println!(
        "build mode: release{}",
        if build_flags.is_empty() {
            " (CLI has no additional reproducibility flags)".to_owned()
        } else {
            format!(" with {}", build_flags.join(" "))
        }
    );
    println!("building clean copy A");
    run_staged_build(
        &executable,
        &first,
        &first_framework,
        &active_project,
        &active_framework,
        &epoch,
        &build_flags,
    )?;
    println!("building clean copy B");
    run_staged_build(
        &executable,
        &second,
        &second_framework,
        &active_project,
        &active_framework,
        &epoch,
        &build_flags,
    )?;

    let compared = compare_build_outputs(&first, &second)?;
    for artifact in &compared {
        println!(
            "identical: {} ({} bytes, sha256 {})",
            artifact.label, artifact.bytes, artifact.sha256
        );
    }
    println!(
        "reproducibility verified: {} artifacts are byte-identical",
        compared.len()
    );
    Ok(())
}

fn workspace_root() -> Result<PathBuf, String> {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| "workspace root is unavailable".to_owned())
}

fn absolute_path(path: &OsStr) -> Result<PathBuf, String> {
    let path = PathBuf::from(path);
    if path.is_absolute() {
        Ok(path)
    } else {
        std::env::current_dir()
            .map(|current| current.join(path))
            .map_err(|error| format!("cannot inspect the current directory: {error}"))
    }
}

fn canonical_project(path: &Path) -> Result<PathBuf, String> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| format!("project {} is unavailable: {error}", path.display()))?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(format!(
            "project {} must be a non-symlink directory",
            path.display()
        ));
    }
    let root = path
        .canonicalize()
        .map_err(|error| format!("cannot resolve project {}: {error}", path.display()))?;
    require_regular_file(&root.join("custom-os.toml"), "project configuration")?;
    Ok(root)
}

fn create_scratch_root() -> Result<PathBuf, String> {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| format!("system clock is before the Unix epoch: {error}"))?
        .as_nanos();
    for attempt in 0..100_u8 {
        let path = std::env::temp_dir().join(format!(
            "custom-os-compare-builds-{}-{timestamp}-{attempt}",
            std::process::id()
        ));
        match fs::create_dir(&path) {
            Ok(()) => return Ok(path),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => {
                return Err(format!(
                    "cannot create comparison directory {}: {error}",
                    path.display()
                ));
            }
        }
    }
    Err("cannot allocate a unique comparison directory".into())
}

fn acquire_build_slot() -> Result<BuildSlot, String> {
    let path = std::env::var_os("CUSTOM_OS_REPRODUCIBLE_BUILD_SLOT").map_or_else(
        || std::env::temp_dir().join("custom-os-reproducible-build-slot"),
        PathBuf::from,
    );
    fs::create_dir(&path).map_err(|error| {
        format!(
            "cannot acquire stable reproducibility build slot {}: {error}; another comparison may be running or a prior interrupted run may require inspection",
            path.display()
        )
    })?;
    let path = match path.canonicalize() {
        Ok(path) => path,
        Err(error) => {
            let _ = fs::remove_dir(&path);
            return Err(format!(
                "cannot resolve build slot {}: {error}",
                path.display()
            ));
        }
    };
    Ok(BuildSlot { path })
}

fn copy_clean_project(source: &Path, destination: &Path) -> Result<(), String> {
    fs::create_dir(destination).map_err(|error| {
        format!(
            "cannot create clean project copy {}: {error}",
            destination.display()
        )
    })?;
    copy_directory_contents(source, destination)
}

fn clone_framework(source: &Path, destination: &Path, revision: &str) -> Result<(), String> {
    let status = Command::new("git")
        .args([
            "clone",
            "--quiet",
            "--local",
            "--no-hardlinks",
            "--no-tags",
            "--no-checkout",
        ])
        .arg(source)
        .arg(destination)
        .status()
        .map_err(|error| format!("cannot start local framework clone: {error}"))?;
    if !status.success() {
        return Err(format!(
            "cannot clone clean framework tree from {} to {}: {status}",
            source.display(),
            destination.display()
        ));
    }
    let status = Command::new("git")
        .args(["checkout", "--quiet", "--detach", revision])
        .current_dir(destination)
        .status()
        .map_err(|error| format!("cannot start framework checkout: {error}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!(
            "cannot check out framework revision {revision} in {}: {status}",
            destination.display()
        ))
    }
}

fn copy_directory_contents(source: &Path, destination: &Path) -> Result<(), String> {
    let mut entries = fs::read_dir(source)
        .map_err(|error| {
            format!(
                "cannot read project directory {}: {error}",
                source.display()
            )
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("cannot enumerate project directory: {error}"))?;
    entries.sort_by_key(fs::DirEntry::file_name);

    for entry in entries {
        let name = entry.file_name();
        if matches!(name.to_str(), Some(GENERATED_DIR | "target" | ".git")) {
            continue;
        }
        let source_path = entry.path();
        let destination_path = destination.join(&name);
        let metadata = fs::symlink_metadata(&source_path)
            .map_err(|error| format!("cannot inspect {}: {error}", source_path.display()))?;
        if metadata.file_type().is_symlink() {
            return Err(format!(
                "project source {} is a symlink; clean reproducibility copies reject symlinks",
                source_path.display()
            ));
        }
        if metadata.is_dir() {
            fs::create_dir(&destination_path).map_err(|error| {
                format!("cannot create {}: {error}", destination_path.display())
            })?;
            fs::set_permissions(&destination_path, metadata.permissions()).map_err(|error| {
                format!(
                    "cannot preserve permissions for {}: {error}",
                    destination_path.display()
                )
            })?;
            copy_directory_contents(&source_path, &destination_path)?;
        } else if metadata.is_file() {
            fs::copy(&source_path, &destination_path).map_err(|error| {
                format!(
                    "cannot copy {} to {}: {error}",
                    source_path.display(),
                    destination_path.display()
                )
            })?;
            fs::set_permissions(&destination_path, metadata.permissions()).map_err(|error| {
                format!(
                    "cannot preserve permissions for {}: {error}",
                    destination_path.display()
                )
            })?;
        } else {
            return Err(format!(
                "project source {} is not a regular file or directory",
                source_path.display()
            ));
        }
    }
    Ok(())
}

fn available_build_flags(executable: &Path) -> Result<Vec<&'static str>, String> {
    let output = Command::new(executable)
        .args(["build", "--help"])
        .output()
        .map_err(|error| format!("cannot inspect build command options: {error}"))?;
    let help = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    if !help.contains("Usage:") {
        return Err(format!(
            "cannot inspect build command options (status {}): {}",
            output.status,
            help.trim()
        ));
    }
    Ok(["--release", "--locked", "--reproducible"]
        .into_iter()
        .filter(|flag| help.contains(flag))
        .collect())
}

fn git_revision(workspace: &Path) -> Result<String, String> {
    let output = Command::new("git")
        .args(["rev-parse", "--verify", "HEAD"])
        .current_dir(workspace)
        .output()
        .map_err(|error| format!("cannot inspect framework Git revision: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "cannot inspect framework Git revision (status {})",
            output.status
        ));
    }
    let revision = String::from_utf8(output.stdout)
        .map_err(|_| "framework Git revision is not UTF-8".to_owned())?;
    let revision = revision.trim();
    if revision.len() != 40 || !revision.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("framework Git revision is not a full object ID".into());
    }
    Ok(revision.to_owned())
}

fn source_date_epoch(workspace: &Path, revision: &str) -> Result<String, String> {
    if let Some(value) = std::env::var_os("SOURCE_DATE_EPOCH") {
        let value = value
            .into_string()
            .map_err(|_| "SOURCE_DATE_EPOCH must be valid UTF-8".to_owned())?;
        value
            .parse::<u64>()
            .map_err(|error| format!("invalid SOURCE_DATE_EPOCH `{value}`: {error}"))?;
        return Ok(value);
    }

    let output = Command::new("git")
        .args(["show", "-s", "--format=%ct", revision])
        .current_dir(workspace)
        .output()
        .map_err(|error| format!("cannot derive SOURCE_DATE_EPOCH from Git: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "cannot derive SOURCE_DATE_EPOCH from framework revision {revision} (status {})",
            output.status
        ));
    }
    let value = String::from_utf8(output.stdout)
        .map_err(|_| "Git commit timestamp is not UTF-8".to_owned())?;
    let value = value.trim();
    value
        .parse::<u64>()
        .map_err(|error| format!("invalid Git commit timestamp `{value}`: {error}"))?;
    Ok(value.to_owned())
}

fn run_deterministic_build(
    executable: &Path,
    project: &Path,
    framework: &Path,
    epoch: &str,
    build_flags: &[&str],
) -> Result<(), String> {
    if !path_exists(&project.join("custom-os.lock"))? {
        let mut lock = deterministic_command(executable, project, framework, epoch);
        lock.arg("--project").arg(project).args(["module", "lock"]);
        let status = lock.status().map_err(|error| {
            format!(
                "cannot create the module lock for {}: {error}",
                project.display()
            )
        })?;
        if !status.success() {
            return Err(format!(
                "module lock creation for {} failed with {status}",
                project.display()
            ));
        }
    }

    let mut command = deterministic_command(executable, project, framework, epoch);
    command
        .arg("--project")
        .arg(project)
        .arg("build")
        .args(build_flags);
    let status = command.status().map_err(|error| {
        format!(
            "cannot start clean build for {}: {error}",
            project.display()
        )
    })?;
    if status.success() {
        Ok(())
    } else {
        Err(format!(
            "clean build for {} failed with {status}",
            project.display()
        ))
    }
}

#[allow(
    clippy::too_many_arguments,
    reason = "the two source roots and their stable staging paths are intentionally explicit"
)]
fn run_staged_build(
    executable: &Path,
    project: &Path,
    framework: &Path,
    active_project: &Path,
    active_framework: &Path,
    epoch: &str,
    build_flags: &[&str],
) -> Result<(), String> {
    fs::rename(project, active_project).map_err(|error| {
        format!(
            "cannot stage project {} at {}: {error}",
            project.display(),
            active_project.display()
        )
    })?;
    if let Err(error) = fs::rename(framework, active_framework) {
        let _ = fs::rename(active_project, project);
        return Err(format!(
            "cannot stage framework {} at {}: {error}",
            framework.display(),
            active_framework.display()
        ));
    }

    let build = run_deterministic_build(
        executable,
        active_project,
        active_framework,
        epoch,
        build_flags,
    );
    let framework_restore = fs::rename(active_framework, framework).map_err(|error| {
        format!(
            "cannot restore framework {} to {}: {error}",
            active_framework.display(),
            framework.display()
        )
    });
    let project_restore = fs::rename(active_project, project).map_err(|error| {
        format!(
            "cannot restore project {} to {}: {error}",
            active_project.display(),
            project.display()
        )
    });

    build.and(framework_restore).and(project_restore)
}

fn deterministic_command(
    executable: &Path,
    project: &Path,
    framework: &Path,
    epoch: &str,
) -> Command {
    let remap_flags = [
        format!(
            "--remap-path-prefix={}={REMAPPED_PROJECT_ROOT}",
            project.display()
        ),
        format!(
            "--remap-path-prefix={}={REMAPPED_FRAMEWORK_ROOT}",
            framework.display()
        ),
    ]
    .join("\u{1f}");
    let mut command = Command::new(executable);
    command
        .current_dir(project)
        .env("SOURCE_DATE_EPOCH", epoch)
        .env("CARGO_INCREMENTAL", "0")
        .env("CARGO_BUILD_JOBS", "1")
        .env("CARGO_ENCODED_RUSTFLAGS", remap_flags)
        .env("CUSTOM_OS_FRAMEWORK_ROOT", framework)
        .env("GITHUB_WORKFLOW_REF", "")
        .env("LANG", "C")
        .env("LC_ALL", "C")
        .env("TZ", "UTC")
        .env("ZERO_AR_DATE", "1")
        .env_remove("RUSTFLAGS")
        .env_remove("RUSTC_WRAPPER")
        .env_remove("RUSTC_WORKSPACE_WRAPPER");
    command
}

fn compare_build_outputs(first: &Path, second: &Path) -> Result<Vec<ComparedArtifact>, String> {
    let mut compared = Vec::new();
    for artifact in ARTIFACTS {
        compared.push(compare_file(
            artifact.label,
            &first.join(artifact.relative_path),
            &second.join(artifact.relative_path),
        )?);
    }

    let first_image = find_uefi_image(first, "build A")?;
    let second_image = find_uefi_image(second, "build B")?;
    if first_image.file_name() != second_image.file_name() {
        return Err(format!(
            "UEFI image names differ: build A produced {}, build B produced {}",
            first_image.display(),
            second_image.display()
        ));
    }
    compared.push(compare_file("UEFI image", &first_image, &second_image)?);
    Ok(compared)
}

fn find_uefi_image(project: &Path, build: &str) -> Result<PathBuf, String> {
    let artifacts = project.join(ARTIFACTS_DIR);
    let mut images = fs::read_dir(&artifacts)
        .map_err(|error| {
            format!(
                "required artifact directory {} is missing from {build}: {error}",
                artifacts.display()
            )
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("cannot enumerate {build} artifacts: {error}"))?
        .into_iter()
        .filter_map(|entry| {
            (entry.path().extension() == Some(OsStr::new("img"))).then_some(entry.path())
        })
        .collect::<Vec<_>>();
    images.sort();
    match images.as_slice() {
        [image] => {
            require_regular_file(image, &format!("{build} UEFI image"))?;
            Ok(image.clone())
        }
        [] => Err(format!(
            "required UEFI image is missing from {build} artifact directory {}",
            artifacts.display()
        )),
        _ => Err(format!(
            "{build} produced multiple UEFI images; expected exactly one: {}",
            images
                .iter()
                .map(|path| path.display().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

fn compare_file(label: &str, first: &Path, second: &Path) -> Result<ComparedArtifact, String> {
    let first_exists = path_exists(first)?;
    let second_exists = path_exists(second)?;
    match (first_exists, second_exists) {
        (false, false) => {
            return Err(format!(
                "required artifact `{label}` is missing from both builds: {} and {}",
                first.display(),
                second.display()
            ));
        }
        (false, true) => {
            return Err(format!(
                "artifact `{label}` is missing from build A but exists in build B: {}",
                second.display()
            ));
        }
        (true, false) => {
            return Err(format!(
                "artifact `{label}` exists in build A but is missing from build B: {}",
                first.display()
            ));
        }
        (true, true) => {}
    }

    let first_metadata = require_regular_file(first, &format!("build A {label}"))?;
    let second_metadata = require_regular_file(second, &format!("build B {label}"))?;
    let first_hash = sha256_file(first)?;
    let second_hash = sha256_file(second)?;
    if first_hash != second_hash || first_metadata.len() != second_metadata.len() {
        return Err(format!(
            "reproducibility mismatch for `{label}`: build A is {} bytes with sha256 {first_hash}; build B is {} bytes with sha256 {second_hash}",
            first_metadata.len(),
            second_metadata.len()
        ));
    }
    if !files_are_byte_identical(first, second)? {
        return Err(format!(
            "reproducibility mismatch for `{label}` despite equal SHA-256 digests; byte streams differ"
        ));
    }
    Ok(ComparedArtifact {
        label: label.to_owned(),
        sha256: first_hash,
        bytes: first_metadata.len(),
    })
}

fn path_exists(path: &Path) -> Result<bool, String> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(format!("cannot inspect {}: {error}", path.display())),
    }
}

fn require_regular_file(path: &Path, label: &str) -> Result<fs::Metadata, String> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| format!("{label} {} is unavailable: {error}", path.display()))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(format!(
            "{label} {} must be a regular non-symlink file",
            path.display()
        ));
    }
    Ok(metadata)
}

fn sha256_file(path: &Path) -> Result<String, String> {
    let output = match Command::new("sha256sum").arg("--binary").arg(path).output() {
        Ok(output) => output,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Command::new("shasum")
            .args([OsStr::new("-a"), OsStr::new("256"), path.as_os_str()])
            .output()
            .map_err(|fallback| {
                format!(
                    "cannot calculate SHA-256 for {}: sha256sum is unavailable ({error}); shasum failed ({fallback})",
                    path.display()
                )
            })?,
        Err(error) => {
            return Err(format!(
                "cannot calculate SHA-256 for {}: {error}",
                path.display()
            ));
        }
    };
    parse_sha256_output(path, &output)
}

fn parse_sha256_output(path: &Path, output: &Output) -> Result<String, String> {
    if !output.status.success() {
        return Err(format!(
            "SHA-256 calculation failed for {} with {}: {}",
            path.display(),
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let stdout = String::from_utf8(output.stdout.clone())
        .map_err(|_| format!("SHA-256 output for {} is not UTF-8", path.display()))?;
    let digest = stdout
        .split_ascii_whitespace()
        .next()
        .ok_or_else(|| format!("SHA-256 output for {} is empty", path.display()))?;
    if digest.len() != 64
        || !digest
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(format!(
            "SHA-256 tool returned an invalid digest for {}: {digest}",
            path.display()
        ));
    }
    Ok(digest.to_owned())
}

fn files_are_byte_identical(first: &Path, second: &Path) -> Result<bool, String> {
    let first =
        File::open(first).map_err(|error| format!("cannot open {}: {error}", first.display()))?;
    let second =
        File::open(second).map_err(|error| format!("cannot open {}: {error}", second.display()))?;
    let mut first = BufReader::new(first);
    let mut second = BufReader::new(second);
    let mut first_buffer = vec![0_u8; 64 * 1024];
    let mut second_buffer = vec![0_u8; 64 * 1024];
    loop {
        let first_read = first
            .read(&mut first_buffer)
            .map_err(|error| format!("cannot read build A artifact: {error}"))?;
        let second_read = second
            .read(&mut second_buffer)
            .map_err(|error| format!("cannot read build B artifact: {error}"))?;
        if first_read != second_read || first_buffer[..first_read] != second_buffer[..second_read] {
            return Ok(false);
        }
        if first_read == 0 {
            return Ok(true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_root() -> ScratchRoot {
        ScratchRoot {
            path: create_scratch_root().unwrap(),
            preserve: false,
        }
    }

    fn write_file(path: &Path, contents: &[u8]) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, contents).unwrap();
    }

    #[test]
    fn identical_files_report_exact_sha256_and_length() {
        let scratch = test_root();
        let first = scratch.path.join("first");
        let second = scratch.path.join("second");
        write_file(&first, b"abc");
        write_file(&second, b"abc");

        let compared = compare_file("fixture", &first, &second).unwrap();
        assert_eq!(compared.bytes, 3);
        assert_eq!(
            compared.sha256,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn different_files_report_both_sha256_digests() {
        let scratch = test_root();
        let first = scratch.path.join("first");
        let second = scratch.path.join("second");
        write_file(&first, b"a");
        write_file(&second, b"b");

        let error = compare_file("fixture", &first, &second).unwrap_err();
        assert!(error.contains("reproducibility mismatch for `fixture`"));
        assert!(error.contains("ca978112ca1bbdcafac231b39a23dc4da786eff8147c4e72b9807785afee48bb"));
        assert!(error.contains("3e23e8160039594a33894f6564e1b1348bbd7a0088d42c4acb73eeaed59c009d"));
    }

    #[test]
    fn missing_files_are_rejected() {
        let scratch = test_root();
        let first = scratch.path.join("first");
        let second = scratch.path.join("second");
        let error = compare_file("required", &first, &second).unwrap_err();
        assert!(error.contains("missing from both builds"));

        write_file(&first, b"only one");
        let error = compare_file("required", &first, &second).unwrap_err();
        assert!(error.contains("exists in build A but is missing from build B"));
    }

    #[test]
    fn complete_build_outputs_are_compared_and_mismatches_are_named() {
        let scratch = test_root();
        let first = scratch.path.join("first");
        let second = scratch.path.join("second");
        for root in [&first, &second] {
            for artifact in ARTIFACTS {
                write_file(
                    &root.join(artifact.relative_path),
                    artifact.label.as_bytes(),
                );
            }
            write_file(
                &root.join(".custom-os/artifacts/fixture.img"),
                b"UEFI image",
            );
        }

        let compared = compare_build_outputs(&first, &second).unwrap();
        assert_eq!(compared.len(), 8);

        fs::remove_file(second.join(".custom-os/artifacts/custom-os.cdx.json")).unwrap();
        let error = compare_build_outputs(&first, &second).unwrap_err();
        assert!(error.contains("CycloneDX SBOM"));
        assert!(error.contains("missing from build B"));
        write_file(
            &second.join(".custom-os/artifacts/custom-os.cdx.json"),
            b"CycloneDX SBOM",
        );

        write_file(&second.join(".custom-os/module-registry.json"), b"changed");
        let error = compare_build_outputs(&first, &second).unwrap_err();
        assert!(error.contains("generated module registry"));
    }

    #[test]
    fn multiple_uefi_images_are_rejected() {
        let scratch = test_root();
        let project = scratch.path.join("project");
        write_file(&project.join(".custom-os/artifacts/first.img"), b"first");
        write_file(&project.join(".custom-os/artifacts/second.img"), b"second");

        let error = find_uefi_image(&project, "test build").unwrap_err();
        assert!(error.contains("produced multiple UEFI images"));
        assert!(error.contains("first.img"));
        assert!(error.contains("second.img"));
    }
}
