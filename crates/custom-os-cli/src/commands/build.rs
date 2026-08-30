use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use custom_os_config::{ModuleKind, SUPPORTED_KERNEL_FEATURES};
use custom_os_image_builder::{create_uefi_image, validate_kernel_elf};
use custom_os_module_package::LockedModuleSource;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::commands::io::write_atomic;
use crate::project::{Project, canonical_directory};

pub const TOOLCHAIN: &str = "nightly-2026-07-20";
pub const TARGET: &str = "x86_64-unknown-none";
const ARTIFACT_SCHEMA: u32 = 2;
const CARGO_LOCK_ARTIFACT: &str = "generated-kernel-Cargo.lock";
const SUPPORTED_TARGET_FEATURES: &[&str] = &["fxsr", "x87"];

#[derive(Clone, Debug)]
pub(crate) struct BuildOutput {
    pub kernel: PathBuf,
    pub image: PathBuf,
    pub cargo_lock: PathBuf,
    pub manifest: PathBuf,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct ArtifactManifest {
    pub schema: u32,
    pub os_name: String,
    pub os_version: String,
    pub git_commit: String,
    pub rust_toolchain: String,
    pub target: String,
    pub profile: String,
    pub active_modules: Vec<String>,
    pub module_versions: Vec<ModuleVersion>,
    pub config_hash: String,
    pub cargo_lock_hash: String,
    pub kernel_hash: String,
    pub image_hash: String,
    pub build_time_unix: u64,
    pub kernel_path: String,
    pub image_path: String,
    pub cargo_lock_path: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct ModuleVersion {
    pub name: String,
    pub version: String,
}

pub fn execute(root: &Path, debug: bool) -> Result<BuildOutput, String> {
    let project = Project::load(root)?;
    let output = build_project(&project, debug)?;
    println!("kernel:  {}", output.kernel.display());
    println!("image:   {}", output.image.display());
    println!("lockfile: {}", output.cargo_lock.display());
    println!("manifest: {}", output.manifest.display());
    Ok(output)
}

pub(crate) fn build_project(project: &Project, debug: bool) -> Result<BuildOutput, String> {
    project.prepare_framework_link()?;
    let generated = project.generated_dir();
    reject_generated_root(&generated)?;
    let generated_kernel = generated.join("kernel");
    let artifacts = generated.join("artifacts");
    fs::create_dir_all(&generated_kernel).map_err(|error| {
        format!(
            "cannot create generated kernel directory {}: {error}",
            generated_kernel.display()
        )
    })?;
    fs::create_dir_all(&artifacts).map_err(|error| {
        format!(
            "cannot create artifact directory {}: {error}",
            artifacts.display()
        )
    })?;

    let entry_path = generated_kernel.join("entry.rs");
    let manifest_path = generated_kernel.join("Cargo.toml");
    let lockfile_path = generated_kernel.join("Cargo.lock");
    write_atomic(&entry_path, &render_entry(project)?)?;
    let rendered_manifest = render_kernel_manifest(project)?;
    let regenerate_lock = generated_manifest_changed(&manifest_path, &rendered_manifest)?;
    write_atomic(&manifest_path, &rendered_manifest)?;
    ensure_generated_lockfile(
        &manifest_path,
        &lockfile_path,
        &project.root,
        regenerate_lock,
    )?;

    let snapshot = project
        .config
        .to_toml_string()
        .map_err(|error| error.to_string())?;
    write_atomic(&generated.join("active-config.toml"), &snapshot)?;
    write_atomic(
        &generated.join("module-registry.json"),
        &render_registry(project)?,
    )?;

    let target_dir = generated.join("target");
    let mut cargo = Command::new("cargo");
    cargo
        .arg(format!("+{TOOLCHAIN}"))
        .args(["build", "--manifest-path"])
        .arg(&manifest_path)
        .arg("--locked")
        .args(["--target", TARGET, "--target-dir"])
        .arg(&target_dir)
        .current_dir(&project.root)
        .env("CUSTOM_OS_GENERATED_ENTRY", &entry_path)
        .env("CUSTOM_OS_GIT_COMMIT", git_commit(&project.root));
    let build_kind = if debug {
        "debug"
    } else {
        cargo.arg("--release");
        "release"
    };
    let status = cargo
        .status()
        .map_err(|error| format!("cannot start kernel build: {error}"))?;
    if !status.success() {
        return Err(format!("kernel build failed with {status}"));
    }

    let built_kernel = target_dir
        .join(TARGET)
        .join(build_kind)
        .join("custom-os-kernel");
    validate_kernel_elf(&built_kernel).map_err(|error| error.to_string())?;
    let kernel = artifacts.join("custom-os-kernel");
    copy_regular_file(&built_kernel, &kernel)?;
    let cargo_lock = artifacts.join(CARGO_LOCK_ARTIFACT);
    copy_regular_file(&lockfile_path, &cargo_lock)?;

    let image = artifacts.join(format!(
        "{}-{}.img",
        project.config.os.name, project.config.profile.name
    ));
    create_uefi_image(&kernel, &image).map_err(|error| error.to_string())?;

    let artifact_manifest =
        create_artifact_manifest(project, &snapshot, &cargo_lock, &kernel, &image)?;
    let serialized = serde_json::to_string_pretty(&artifact_manifest)
        .map_err(|error| format!("cannot serialize artifact manifest: {error}"))?;
    let artifact_manifest_path = generated.join("artifact-manifest.json");
    write_atomic(&artifact_manifest_path, &(serialized + "\n"))?;

    let checksum = format!(
        "{}  {}\n{}  {}\n{}  {}\n",
        artifact_manifest.cargo_lock_hash,
        cargo_lock.file_name().unwrap_or_default().to_string_lossy(),
        artifact_manifest.kernel_hash,
        kernel.file_name().unwrap_or_default().to_string_lossy(),
        artifact_manifest.image_hash,
        image.file_name().unwrap_or_default().to_string_lossy()
    );
    write_atomic(&artifacts.join("SHA256SUMS"), &checksum)?;

    Ok(BuildOutput {
        kernel,
        image,
        cargo_lock,
        manifest: artifact_manifest_path,
    })
}

pub(crate) fn load_verified_artifact(project: &Project) -> Result<BuildOutput, String> {
    let manifest_path = project.generated_dir().join("artifact-manifest.json");
    let source = fs::read_to_string(&manifest_path).map_err(|error| {
        format!(
            "cannot read {}: {error}; run `custom-os build` first",
            manifest_path.display()
        )
    })?;
    let manifest: ArtifactManifest = serde_json::from_str(&source).map_err(|error| {
        format!(
            "invalid artifact manifest {}: {error}",
            manifest_path.display()
        )
    })?;
    if manifest.schema != ARTIFACT_SCHEMA {
        return Err(format!(
            "unsupported artifact manifest schema {}",
            manifest.schema
        ));
    }
    let current_config = project
        .config
        .to_toml_string()
        .map_err(|error| error.to_string())?;
    let current_config_hash = hash_bytes(current_config.as_bytes());
    if manifest.config_hash != current_config_hash {
        return Err(
            "the generated image does not match the active configuration; run `custom-os build`"
                .into(),
        );
    }
    let kernel = resolve_artifact_path(project, &manifest.kernel_path)?;
    let image = resolve_artifact_path(project, &manifest.image_path)?;
    let cargo_lock = resolve_artifact_path(project, &manifest.cargo_lock_path)?;
    verify_hash(&cargo_lock, &manifest.cargo_lock_hash)?;
    verify_hash(&kernel, &manifest.kernel_hash)?;
    verify_hash(&image, &manifest.image_hash)?;
    validate_kernel_elf(&kernel).map_err(|error| error.to_string())?;
    Ok(BuildOutput {
        kernel,
        image,
        cargo_lock,
        manifest: manifest_path,
    })
}

fn render_kernel_manifest(project: &Project) -> Result<String, String> {
    let kernel_source =
        canonical_regular_file(&project.root.join("kernel/src/main.rs"), "kernel source")?;
    let kernel_core = linked_framework_directory(
        project,
        Path::new("crates/kernel-core"),
        "kernel core crate",
    )?;
    let module_api =
        linked_framework_directory(project, Path::new("crates/module-api"), "module API crate")?;
    let kernel_features = resolved_kernel_features(project)
        .into_iter()
        .map(|name| format!("\"{name}\""))
        .collect::<Vec<_>>()
        .join(", ");
    let mut output = format!(
        "[package]\nname = \"custom-os-generated-kernel\"\nversion = \"{}\"\nedition = \"2024\"\npublish = false\n\n[[bin]]\nname = \"custom-os-kernel\"\npath = {}\n\n[workspace]\n\n[dependencies]\ncustom_os_kernel_core = {{ package = \"custom-os-kernel-core\", path = {}, default-features = false, features = [{kernel_features}] }}\nmodule_api = {{ package = \"custom-os-module-api\", path = {} }}\n",
        project.config.os.version,
        toml_string(&kernel_source),
        toml_string(&kernel_core),
        toml_string(&module_api),
    );

    let mut aliases = BTreeSet::new();
    for name in project.graph.init_order() {
        let loaded = project
            .modules
            .get(name)
            .ok_or_else(|| format!("resolved module `{name}` is absent from the catalog"))?;
        let implementation = &loaded.manifest.implementation;
        validate_target_features(name, &implementation.target_features)?;
        let alias = registration_crate(implementation);
        if !aliases.insert(alias.clone()) {
            return Err(format!("duplicate generated Rust crate name `{alias}`"));
        }
        let crate_directory = resolve_crate_directory(project, loaded)?;
        let features = implementation
            .features
            .iter()
            .chain(
                project
                    .config
                    .modules
                    .features
                    .get(name)
                    .into_iter()
                    .flatten(),
            )
            .collect::<BTreeSet<_>>()
            .into_iter()
            .map(|feature| rust_string(feature))
            .collect::<Vec<_>>()
            .join(", ");
        writeln!(
            output,
            "{alias} = {{ package = {}, path = {}, default-features = {}, features = [{features}] }}",
            toml_string(Path::new(&implementation.package)),
            toml_string(&crate_directory),
            implementation.default_features,
        )
        .expect("writing to a String cannot fail");
    }
    if project
        .resolved_sources
        .values()
        .any(|source| source.external)
    {
        let module_sdk = linked_framework_directory(
            project,
            Path::new("crates/module-sdk"),
            "module SDK crate",
        )?;
        write!(
            output,
            "\n[patch.crates-io]\ncustom-os-module-sdk = {{ path = {} }}\n",
            toml_string(&module_sdk),
        )
        .expect("writing to a String cannot fail");
    }
    output.push_str("\n[profile.release]\npanic = \"abort\"\nlto = true\ncodegen-units = 1\n");
    Ok(output)
}

fn render_entry(project: &Project) -> Result<String, String> {
    let mut registrations = String::new();
    for manifest in project
        .graph
        .init_order()
        .iter()
        .filter_map(|name| project.graph.manifest(name))
    {
        let implementation = &manifest.implementation;
        let registration = if implementation.registration.contains("::") {
            implementation.registration.clone()
        } else {
            format!(
                "{}::{}",
                registration_crate(implementation),
                implementation.registration
            )
        };
        writeln!(registrations, "    &{registration},").expect("writing to a String cannot fail");
    }
    let expected_module_contracts = render_expected_module_contracts(project)?;
    let execute_smoke = project.config.tests.exit_after_smoke;
    let mut smoke_commands = String::new();
    for command in &project.config.tests.smoke_commands {
        writeln!(smoke_commands, "        {},", rust_string(command))
            .expect("writing to a String cannot fail");
    }
    let kernel_features = render_rust_string_slice(&resolved_kernel_features(project));
    let module_configurations = render_module_configurations(project)?;
    let heap_bytes = configured_integer(project, "memory", "heap_bytes").map_or_else(
        || {
            kib_to_usize(
                project.config.memory.heap_initial_kib,
                "memory.heap_initial_kib",
            )
        },
        |value| {
            usize::try_from(value)
                .map_err(|_| "modules.config.memory.heap_bytes exceeds usize".to_owned())
        },
    )?;
    let heap_max_bytes = kib_to_usize(project.config.memory.heap_max_kib, "memory.heap_max_kib")?;
    if heap_bytes > heap_max_bytes {
        return Err(format!(
            "configured memory heap {heap_bytes} bytes exceeds memory.heap_max_kib"
        ));
    }
    let stack_bytes = project
        .config
        .memory
        .stack_kib
        .checked_mul(1024)
        .ok_or_else(|| "memory.stack_kib overflows bytes".to_owned())?;
    let physical_limit = project
        .config
        .memory
        .physical_memory_limit_mib
        .map(|value| {
            value
                .checked_mul(1024 * 1024)
                .ok_or_else(|| "memory.physical_memory_limit_mib overflows bytes".to_owned())
        })
        .transpose()?;
    let log_level = configured_string(project, "logger", "level").map_or_else(
        || format!("{:?}", project.config.logging.level).to_ascii_lowercase(),
        str::to_owned,
    );
    let timer_frequency = configured_integer(project, "timer", "frequency_hz").unwrap_or(100);
    let timer_frequency = u32::try_from(timer_frequency)
        .map_err(|_| "modules.config.timer.frequency_hz exceeds u32".to_owned())?;
    let keyboard_capacity =
        configured_integer(project, "keyboard", "queue_capacity").unwrap_or(256);
    let keyboard_capacity = usize::try_from(keyboard_capacity)
        .map_err(|_| "modules.config.keyboard.queue_capacity exceeds usize".to_owned())?;
    let shell_prompt = configured_string(project, "shell", "prompt")
        .unwrap_or(project.config.shell.prompt.as_str());
    let physical_limit =
        physical_limit.map_or_else(|| "None".into(), |value| format!("Some({value})"));

    Ok(format!(
        "use custom_os_kernel_core::{{BootInfo, ExpectedModuleContract, KernelConfig, entry_point}};\nuse module_api::{{ModuleConfiguration, ModuleRegistration}};\n\nstatic MODULES: &[&ModuleRegistration] = &[\n{registrations}];\nstatic EXPECTED_MODULE_CONTRACTS: &[ExpectedModuleContract] = &[\n{expected_module_contracts}];\nstatic MODULE_CONFIGURATIONS: &[ModuleConfiguration] = &[\n{module_configurations}];\nstatic KERNEL_FEATURES: &[&str] = &[\n{kernel_features}];\nstatic SMOKE_COMMANDS: &[&str] = &[\n{smoke_commands}];\nconst BOOTLOADER_CONFIG: custom_os_kernel_core::BootloaderConfig =\n    custom_os_kernel_core::bootloader_config({stack_bytes});\n\nfn kernel_main(boot_info: &'static mut BootInfo) -> ! {{\n    custom_os_kernel_core::boot(\n        boot_info,\n        KernelConfig {{\n            os_name: {},\n            version: {},\n            vendor: {},\n            profile: {},\n            banner: {},\n            prompt: {},\n            default_command: {},\n            log_level: {},\n            log_serial: {},\n            log_console: {},\n            heap_bytes: {heap_bytes},\n            heap_max_bytes: {heap_max_bytes},\n            physical_memory_limit_bytes: {physical_limit},\n            kernel_features: KERNEL_FEATURES,\n            timer_frequency_hz: {timer_frequency},\n            keyboard_queue_capacity: {keyboard_capacity},\n            expected_module_contracts: EXPECTED_MODULE_CONTRACTS,\n            module_configurations: MODULE_CONFIGURATIONS,\n            smoke_commands: SMOKE_COMMANDS,\n            exit_after_smoke: {execute_smoke},\n        }},\n        MODULES,\n    )\n}}\n\nentry_point!(kernel_main, config = &BOOTLOADER_CONFIG);\n",
        rust_string(&project.config.os.name),
        rust_string(&project.config.os.version),
        rust_string(&project.config.os.vendor),
        rust_string(&project.config.profile.name),
        rust_string(&project.config.shell.banner),
        rust_string(shell_prompt),
        rust_string(&project.config.shell.default_command),
        rust_string(&log_level),
        project.config.logging.serial,
        project.config.logging.console,
    ))
}

fn render_registry(project: &Project) -> Result<String, String> {
    let configurations = project
        .graph
        .materialize_module_config(&project.config.modules.config)
        .map_err(|error| error.to_string())?;
    let modules = project
        .graph
        .init_order()
        .iter()
        .map(|name| {
            let manifest = project.graph.manifest(name).expect("resolved manifest");
            serde_json::json!({
                "name": manifest.name,
                "version": manifest.version,
                "kind": manifest.kind,
                "phase": manifest.init_phase,
                "dependencies": manifest.dependencies,
                "optional_dependencies": manifest.optional_dependencies,
                "provides": manifest.provides,
                "requires": manifest.requires,
                "shell_commands": manifest.shell_commands,
                "registration": manifest.implementation.registration,
                "configuration": configurations.get(name),
            })
        })
        .collect::<Vec<_>>();
    serde_json::to_string_pretty(&serde_json::json!({
        "schema": 1,
        "profile": project.config.profile.name,
        "initialization_order": project.graph.init_order(),
        "modules": modules,
    }))
    .map(|source| source + "\n")
    .map_err(|error| format!("cannot serialize generated module registry: {error}"))
}

fn create_artifact_manifest(
    project: &Project,
    config_snapshot: &str,
    cargo_lock: &Path,
    kernel: &Path,
    image: &Path,
) -> Result<ArtifactManifest, String> {
    let active_modules = project.graph.init_order().to_vec();
    let module_versions = active_modules
        .iter()
        .filter_map(|name| project.graph.manifest(name))
        .map(|manifest| ModuleVersion {
            name: manifest.name.clone(),
            version: manifest.version.clone(),
        })
        .collect();
    Ok(ArtifactManifest {
        schema: ARTIFACT_SCHEMA,
        os_name: project.config.os.name.clone(),
        os_version: project.config.os.version.clone(),
        git_commit: git_commit(&project.root),
        rust_toolchain: TOOLCHAIN.into(),
        target: TARGET.into(),
        profile: project.config.profile.name.clone(),
        active_modules,
        module_versions,
        config_hash: hash_bytes(config_snapshot.as_bytes()),
        cargo_lock_hash: hash_file(cargo_lock)?,
        kernel_hash: hash_file(kernel)?,
        image_hash: hash_file(image)?,
        build_time_unix: build_timestamp()?,
        cargo_lock_path: project_relative(project, cargo_lock)?,
        kernel_path: project_relative(project, kernel)?,
        image_path: project_relative(project, image)?,
    })
}

fn generated_manifest_changed(path: &Path, expected: &str) -> Result<bool, String> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(true),
        Err(error) => return Err(format!("cannot inspect {}: {error}", path.display())),
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(format!(
            "generated manifest {} must be a regular non-symlink file",
            path.display()
        ));
    }
    fs::read_to_string(path)
        .map(|current| current != expected)
        .map_err(|error| format!("cannot read generated manifest {}: {error}", path.display()))
}

fn ensure_generated_lockfile(
    manifest: &Path,
    lockfile: &Path,
    working_directory: &Path,
    regenerate: bool,
) -> Result<(), String> {
    let lock_exists = match fs::symlink_metadata(lockfile) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
            return Err(format!(
                "generated lockfile {} must be a regular non-symlink file",
                lockfile.display()
            ));
        }
        Ok(_) => true,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => return Err(format!("cannot inspect {}: {error}", lockfile.display())),
    };
    if lock_exists && !regenerate {
        return Ok(());
    }

    let status = Command::new("cargo")
        .arg(format!("+{TOOLCHAIN}"))
        .args(["generate-lockfile", "--manifest-path"])
        .arg(manifest)
        .current_dir(working_directory)
        .status()
        .map_err(|error| format!("cannot generate kernel Cargo.lock: {error}"))?;
    if !status.success() {
        return Err(format!("kernel Cargo.lock generation failed with {status}"));
    }
    canonical_regular_file(lockfile, "generated lockfile").map(|_| ())
}

fn resolve_crate_directory(
    project: &Project,
    loaded: &custom_os_config::LoadedModule,
) -> Result<PathBuf, String> {
    if let Some(source) = project.resolved_sources.get(&loaded.manifest.name) {
        return match &source.locked_source {
            LockedModuleSource::BuiltIn { .. } => {
                let relative = source
                    .crate_root
                    .strip_prefix(&project.framework_root)
                    .map_err(|_| {
                        format!(
                            "built-in module `{}` crate escaped the framework root",
                            loaded.manifest.name
                        )
                    })?;
                linked_framework_directory(
                    project,
                    relative,
                    &format!("module `{}` crate", loaded.manifest.name),
                )
            }
            LockedModuleSource::Path { .. } | LockedModuleSource::Git { .. } => {
                canonical_directory(
                    &source.crate_root,
                    &format!("module `{}` crate", loaded.manifest.name),
                )
            }
        };
    }
    let declared = &loaded.manifest.crate_path;
    let candidate = if declared == Path::new(".") {
        loaded.module_dir().to_path_buf()
    } else {
        let framework_candidate = project.framework_root.join(declared);
        if framework_candidate.is_dir() {
            linked_framework_directory(
                project,
                declared,
                &format!("module `{}` crate", loaded.manifest.name),
            )?
        } else {
            loaded.module_dir().join(declared)
        }
    };
    canonical_directory(
        &candidate,
        &format!("module `{}` crate", loaded.manifest.name),
    )?;
    Ok(candidate)
}

fn validate_target_features(module: &str, features: &[String]) -> Result<(), String> {
    if let Some(unsupported) = features
        .iter()
        .find(|feature| !SUPPORTED_TARGET_FEATURES.contains(&feature.as_str()))
    {
        return Err(format!(
            "module `{module}` requires unsupported target feature `{unsupported}`; {TARGET} guarantees only {}",
            SUPPORTED_TARGET_FEATURES.join(", ")
        ));
    }
    Ok(())
}

fn linked_framework_directory(
    project: &Project,
    relative: &Path,
    label: &str,
) -> Result<PathBuf, String> {
    let path = project.generated_dir().join("framework").join(relative);
    canonical_directory(&path, label)?;
    Ok(path)
}

fn registration_crate(implementation: &custom_os_config::ModuleImplementation) -> String {
    implementation.registration.split_once("::").map_or_else(
        || implementation.crate_name.replace('-', "_"),
        |(prefix, _)| prefix.to_owned(),
    )
}

fn configured_integer(project: &Project, module: &str, field: &str) -> Option<i64> {
    project
        .config
        .modules
        .config
        .get(module)
        .and_then(toml::Value::as_table)
        .and_then(|table| table.get(field))
        .and_then(toml::Value::as_integer)
}

fn configured_string<'a>(project: &'a Project, module: &str, field: &str) -> Option<&'a str> {
    project
        .config
        .modules
        .config
        .get(module)
        .and_then(toml::Value::as_table)
        .and_then(|table| table.get(field))
        .and_then(toml::Value::as_str)
}

fn kib_to_usize(value: u64, field: &str) -> Result<usize, String> {
    let bytes = value
        .checked_mul(1024)
        .ok_or_else(|| format!("{field} overflows bytes"))?;
    usize::try_from(bytes).map_err(|_| format!("{field} exceeds usize"))
}

fn render_rust_string_slice(values: &[String]) -> String {
    let mut output = String::new();
    for value in values {
        writeln!(output, "        {},", rust_string(value))
            .expect("writing to a String cannot fail");
    }
    output
}

fn render_expected_module_contracts(project: &Project) -> Result<String, String> {
    let mut output = String::new();
    for name in project.graph.init_order() {
        let manifest = project
            .graph
            .manifest(name)
            .ok_or_else(|| format!("resolved module `{name}` is absent from the graph"))?;
        writeln!(
            output,
            "    ExpectedModuleContract {{ name: {}, version: {}, kind: {}, phase: {}, dependencies: {}, optional_dependencies: {}, provides: {}, requires: {}, commands: {} }},",
            rust_string(&manifest.name),
            rust_string(&manifest.version),
            rust_string(module_kind_name(&manifest.kind)),
            rust_string(&manifest.init_phase.to_string()),
            inline_rust_string_slice(&manifest.dependencies),
            inline_rust_string_slice(&manifest.optional_dependencies),
            inline_rust_string_slice(&manifest.provides),
            inline_rust_string_slice(&manifest.requires),
            inline_rust_string_slice(&manifest.shell_commands),
        )
        .expect("writing to a String cannot fail");
    }
    Ok(output)
}

const fn module_kind_name(kind: &ModuleKind) -> &'static str {
    match kind {
        ModuleKind::KernelService => "kernel-service",
        ModuleKind::Driver => "driver",
        ModuleKind::FileSystem => "file-system",
        ModuleKind::ShellCommand => "shell-command",
        ModuleKind::Runtime => "runtime",
        ModuleKind::Diagnostics => "diagnostics",
        ModuleKind::Security => "security",
    }
}

fn inline_rust_string_slice(values: &[String]) -> String {
    format!(
        "&[{}]",
        values
            .iter()
            .map(|value| rust_string(value))
            .collect::<Vec<_>>()
            .join(", ")
    )
}

fn render_module_configurations(project: &Project) -> Result<String, String> {
    let configurations = project
        .graph
        .materialize_module_config(&project.config.modules.config)
        .map_err(|error| error.to_string())?;
    let mut output = String::new();
    for name in project.graph.init_order() {
        let Some(configuration) = configurations.get(name) else {
            continue;
        };
        let encoded = toml::to_string(configuration).map_err(|error| {
            format!("cannot serialize configuration for module `{name}`: {error}")
        })?;
        writeln!(
            output,
            "    ModuleConfiguration {{ module: {}, toml: {} }},",
            rust_string(name),
            rust_string(&encoded),
        )
        .expect("writing to a String cannot fail");
    }
    Ok(output)
}

fn resolved_kernel_features(project: &Project) -> Vec<String> {
    resolve_kernel_feature_names(&project.config.kernel.features, project.graph.init_order())
}

fn resolve_kernel_feature_names(configured: &[String], active_modules: &[String]) -> Vec<String> {
    let mut enabled = configured
        .iter()
        .map(String::as_str)
        .chain(active_modules.iter().map(String::as_str))
        .collect::<BTreeSet<_>>();
    if enabled.contains("shell") {
        enabled.insert("keyboard");
    }
    if enabled.contains("keyboard") || enabled.contains("timer") {
        enabled.insert("interrupts");
    }
    SUPPORTED_KERNEL_FEATURES
        .iter()
        .filter(|feature| enabled.contains(**feature))
        .map(|feature| (*feature).to_owned())
        .collect()
}

fn reject_generated_root(path: &Path) -> Result<(), String> {
    if let Ok(metadata) = fs::symlink_metadata(path)
        && (metadata.file_type().is_symlink() || !metadata.is_dir())
    {
        return Err(format!(
            "generated path {} must be a non-symlink directory",
            path.display()
        ));
    }
    Ok(())
}

fn canonical_regular_file(path: &Path, label: &str) -> Result<PathBuf, String> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| format!("{label} {} is unavailable: {error}", path.display()))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(format!(
            "{label} {} must be a regular non-symlink file",
            path.display()
        ));
    }
    path.canonicalize()
        .map_err(|error| format!("cannot resolve {label} {}: {error}", path.display()))
}

fn copy_regular_file(source: &Path, destination: &Path) -> Result<(), String> {
    if let Ok(metadata) = fs::symlink_metadata(destination)
        && (metadata.file_type().is_symlink() || !metadata.is_file())
    {
        return Err(format!(
            "artifact destination {} must be a regular non-symlink file",
            destination.display()
        ));
    }
    fs::copy(source, destination).map_err(|error| {
        format!(
            "cannot copy kernel {} to {}: {error}",
            source.display(),
            destination.display()
        )
    })?;
    Ok(())
}

fn resolve_artifact_path(project: &Project, relative: &str) -> Result<PathBuf, String> {
    let relative = Path::new(relative);
    custom_os_config::validate_safe_relative_path(relative, "artifact path")
        .map_err(|error| error.to_string())?;
    let path = project.root.join(relative);
    canonical_regular_file(&path, "artifact")
}

fn project_relative(project: &Project, path: &Path) -> Result<String, String> {
    path.strip_prefix(&project.root)
        .map(|path| path.to_string_lossy().into_owned())
        .map_err(|_| format!("artifact {} escaped the project root", path.display()))
}

fn verify_hash(path: &Path, expected: &str) -> Result<(), String> {
    let actual = hash_file(path)?;
    if actual == expected {
        Ok(())
    } else {
        Err(format!(
            "artifact checksum mismatch for {}: expected {expected}, found {actual}",
            path.display()
        ))
    }
}

fn hash_file(path: &Path) -> Result<String, String> {
    let mut file =
        fs::File::open(path).map_err(|error| format!("cannot hash {}: {error}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 16 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| format!("cannot hash {}: {error}", path.display()))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn hash_bytes(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn git_commit(root: &Path) -> String {
    let revision = Command::new("git")
        .args(["rev-parse", "--verify", "HEAD"])
        .current_dir(root)
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|value| value.trim().to_owned());
    let Some(revision) = revision else {
        return "unknown".into();
    };
    match Command::new("git")
        .args(["status", "--porcelain=v1", "--untracked-files=all"])
        .current_dir(root)
        .output()
    {
        Ok(output) if output.status.success() && output.stdout.is_empty() => revision,
        Ok(output) if output.status.success() => format!("{revision}-dirty"),
        _ => format!("{revision}-status-unknown"),
    }
}

fn build_timestamp() -> Result<u64, String> {
    if let Ok(value) = std::env::var("SOURCE_DATE_EPOCH") {
        return value
            .parse()
            .map_err(|error| format!("invalid SOURCE_DATE_EPOCH `{value}`: {error}"));
    }
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .map_err(|error| format!("system clock is before the Unix epoch: {error}"))
}

fn toml_string(path: &Path) -> String {
    format!("{:?}", path.to_string_lossy())
}

fn rust_string(value: &str) -> String {
    format!("{value:?}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::NewArgs;

    #[test]
    fn hashes_are_stable_and_sensitive() {
        assert_eq!(hash_bytes(b"same"), hash_bytes(b"same"));
        assert_ne!(hash_bytes(b"same"), hash_bytes(b"different"));
    }

    #[test]
    fn generated_string_literals_escape_content() {
        assert_eq!(rust_string("a\n\"b"), "\"a\\n\\\"b\"");
        assert_eq!(toml_string(Path::new("a b")), "\"a b\"");
    }

    #[test]
    fn kernel_features_union_config_and_active_modules_with_dependencies() {
        let configured = vec!["shell".to_owned()];
        let active_modules = vec!["timer".to_owned()];
        assert_eq!(
            resolve_kernel_feature_names(&configured, &active_modules),
            ["interrupts", "keyboard", "shell", "timer"]
        );
    }

    #[test]
    fn generated_entry_materializes_custom_default_and_honors_prompt_precedence() {
        let temporary = tempfile::tempdir().unwrap();
        crate::commands::new::execute(
            temporary.path(),
            &NewArgs {
                name: "codegen-defaults".into(),
                display_name: None,
                vendor: "custom-os-test".into(),
                destination: Some(temporary.path().to_path_buf()),
            },
        )
        .unwrap();
        let root = temporary.path().join("codegen-defaults");
        let manifest_path = root.join("modules/hello/module.toml");
        let mut manifest = fs::read_to_string(&manifest_path).unwrap();
        manifest.push_str(
            "\n[config_schema.greeting]\ntype = \"string\"\ndefault = \"hello-default\"\n",
        );
        fs::write(&manifest_path, manifest).unwrap();

        let project = Project::load(&root).unwrap();
        assert!(!project.config.modules.config.contains_key("hello"));
        let configurations = render_module_configurations(&project).unwrap();
        assert!(configurations.contains("module: \"hello\""));
        assert!(configurations.contains("greeting = \\\"hello-default\\\""));
        let cargo_manifest = render_kernel_manifest(&project).unwrap();
        assert!(
            cargo_manifest
                .contains("features = [\"interrupts\", \"keyboard\", \"shell\", \"timer\"]")
        );
        let fallback_entry = render_entry(&project).unwrap();
        assert!(fallback_entry.contains("prompt: \"codegen-defaults> \""));
        assert!(fallback_entry.contains("        \"hello\","));
        assert!(
            fallback_entry.contains("static EXPECTED_MODULE_CONTRACTS: &[ExpectedModuleContract]")
        );
        assert!(fallback_entry.contains("expected_module_contracts: EXPECTED_MODULE_CONTRACTS"));
        assert!(
            fallback_entry.contains("ExpectedModuleContract { name: \"hello\", version: \"0.1.0\"")
        );
        assert!(fallback_entry.contains("exit_after_smoke: false"));
        for feature in SUPPORTED_KERNEL_FEATURES {
            assert!(fallback_entry.contains(&format!("        \"{feature}\",")));
        }

        let config_path = root.join("custom-os.toml");
        let mut config = fs::read_to_string(&config_path).unwrap();
        config.push_str("\n[modules.config.shell]\nprompt = \"module> \"\n");
        fs::write(config_path, config).unwrap();
        let overridden = Project::load(&root).unwrap();
        let overridden_entry = render_entry(&overridden).unwrap();
        assert!(overridden_entry.contains("prompt: \"module> \""));
    }

    #[test]
    fn target_feature_contract_accepts_only_target_baseline() {
        assert!(validate_target_features("sample", &["fxsr".into(), "x87".into()]).is_ok());
        let error = validate_target_features("sample", &["sse2".into()]).unwrap_err();
        assert!(error.contains("module `sample`"));
        assert!(error.contains("unsupported target feature `sse2`"));
    }

    #[test]
    fn artifact_manifest_round_trips() {
        let manifest = ArtifactManifest {
            schema: ARTIFACT_SCHEMA,
            os_name: "test-os".into(),
            os_version: "0.1.0".into(),
            git_commit: "abc".into(),
            rust_toolchain: TOOLCHAIN.into(),
            target: TARGET.into(),
            profile: "minimal".into(),
            active_modules: vec!["serial".into()],
            module_versions: vec![ModuleVersion {
                name: "serial".into(),
                version: "0.1.0".into(),
            }],
            config_hash: "config".into(),
            cargo_lock_hash: "lock".into(),
            kernel_hash: "kernel".into(),
            image_hash: "image".into(),
            build_time_unix: 1,
            cargo_lock_path: ".custom-os/artifacts/generated-kernel-Cargo.lock".into(),
            kernel_path: ".custom-os/artifacts/custom-os-kernel".into(),
            image_path: ".custom-os/artifacts/test.img".into(),
        };
        let serialized = serde_json::to_string(&manifest).unwrap();
        let restored: ArtifactManifest = serde_json::from_str(&serialized).unwrap();
        assert_eq!(restored.image_hash, "image");
        assert_eq!(restored.cargo_lock_hash, "lock");
        assert_eq!(restored.active_modules, ["serial"]);
    }

    #[test]
    fn generated_manifest_change_detection_is_content_based() {
        let temp = tempfile::tempdir().unwrap();
        let manifest = temp.path().join("Cargo.toml");
        assert!(generated_manifest_changed(&manifest, "one").unwrap());
        fs::write(&manifest, "one").unwrap();
        assert!(!generated_manifest_changed(&manifest, "one").unwrap());
        assert!(generated_manifest_changed(&manifest, "two").unwrap());
    }

    #[test]
    fn generated_lockfile_is_created_once_and_then_reused() {
        let temp = tempfile::tempdir().unwrap();
        let manifest = temp.path().join("Cargo.toml");
        let lockfile = temp.path().join("Cargo.lock");
        fs::create_dir(temp.path().join("src")).unwrap();
        fs::write(temp.path().join("src/lib.rs"), "").unwrap();
        fs::write(
            &manifest,
            "[package]\nname = \"lock-test\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[workspace]\n",
        )
        .unwrap();

        ensure_generated_lockfile(&manifest, &lockfile, temp.path(), true).unwrap();
        let mut source = fs::read_to_string(&lockfile).unwrap();
        source.push_str("# reuse-marker\n");
        fs::write(&lockfile, source).unwrap();
        ensure_generated_lockfile(&manifest, &lockfile, temp.path(), false).unwrap();

        assert!(
            fs::read_to_string(lockfile)
                .unwrap()
                .contains("# reuse-marker")
        );
    }

    #[test]
    fn lockfile_hash_verification_rejects_tampering() {
        let temp = tempfile::tempdir().unwrap();
        let lockfile = temp.path().join("Cargo.lock");
        fs::write(&lockfile, "version = 4\n").unwrap();
        let expected = hash_file(&lockfile).unwrap();
        fs::write(&lockfile, "version = 3\n").unwrap();
        assert!(verify_hash(&lockfile, &expected).is_err());
    }

    #[test]
    fn git_provenance_marks_untracked_source_but_ignores_generated_state() {
        let temp = tempfile::tempdir().unwrap();
        let run_git = |arguments: &[&str]| {
            let status = Command::new("git")
                .args(arguments)
                .current_dir(temp.path())
                .status()
                .unwrap();
            assert!(status.success(), "git {arguments:?} failed");
        };
        run_git(&["init", "--quiet"]);
        run_git(&["config", "user.name", "custom-os test"]);
        run_git(&["config", "user.email", "test@example.invalid"]);
        fs::write(temp.path().join(".gitignore"), ".custom-os/\n").unwrap();
        fs::write(temp.path().join("tracked"), "clean\n").unwrap();
        run_git(&["add", ".gitignore", "tracked"]);
        run_git(&[
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--quiet",
            "-m",
            "initial",
        ]);

        let clean = git_commit(temp.path());
        assert_eq!(clean.len(), 40);
        fs::create_dir(temp.path().join(".custom-os")).unwrap();
        fs::write(temp.path().join(".custom-os/artifact"), "ignored\n").unwrap();
        assert_eq!(git_commit(temp.path()), clean);
        fs::write(temp.path().join("untracked-source"), "dirty\n").unwrap();
        assert_eq!(git_commit(temp.path()), format!("{clean}-dirty"));
    }
}
