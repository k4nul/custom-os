use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use custom_os_config::{
    FRAMEWORK_API_VERSION, GraphEdgeKind, MODULE_MANIFEST_SCHEMA_VERSION, MODULE_SDK_API_VERSION,
    ModuleKind, SUPPORTED_KERNEL_FEATURES,
};
use custom_os_image_builder::{create_uefi_image, validate_kernel_elf};
use custom_os_module_package::{
    LOCK_FILE, LOCK_SCHEMA_VERSION, LockedModuleSource, SourcePolicy, hash_tree,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::cli::BuildArgs;
use crate::commands::io::write_atomic;
use crate::project::{Project, ProjectLoadOptions, canonical_directory};

pub const TOOLCHAIN: &str = "nightly-2026-07-20";
pub const TARGET: &str = "x86_64-unknown-none";
const ARTIFACT_SCHEMA: u32 = 3;
const CARGO_LOCK_ARTIFACT: &str = "generated-kernel-Cargo.lock";
const SBOM_ARTIFACT: &str = "custom-os.cdx.json";
const GENERATED_STATE_FILE: &str = "generated-state.json";
const GENERATED_STATE_SCHEMA: u32 = 1;
const GENERATED_TRACKED_FILES: &[&str] = &[
    "active-config.toml",
    "module-registry.json",
    "kernel/Cargo.toml",
    "kernel/Cargo.lock",
    "kernel/entry.rs",
];
const CYCLONEDX_SPEC_VERSION: &str = "1.5";
const BOOT_MODE: &str = "uefi";
const SUPPORTED_TARGET_FEATURES: &[&str] = &["fxsr", "x87"];

#[derive(Clone, Debug)]
pub(crate) struct BuildOutput {
    pub kernel: PathBuf,
    pub image: PathBuf,
    pub cargo_lock: PathBuf,
    pub sbom: PathBuf,
    pub manifest: PathBuf,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "the internal options mirror four independent CLI build flags"
)]
pub(crate) struct BuildOptions {
    pub debug: bool,
    pub locked: bool,
    pub offline: bool,
    pub reproducible: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct GeneratedIdentity {
    generator: String,
    config_hash: String,
    module_lock_hash: Option<String>,
    framework_revision: String,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct GeneratedState {
    schema: u32,
    identity: GeneratedIdentity,
    files: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ArtifactManifest {
    pub schema: u32,
    pub custom_os_version: String,
    pub os_name: String,
    pub os_version: String,
    /// Legacy combined project revision retained for artifact consumers.
    pub git_commit: String,
    pub project_git_commit: String,
    pub project_dirty: Option<bool>,
    pub framework_version: String,
    pub framework_repository: String,
    pub framework_git_commit: String,
    pub framework_dirty: Option<bool>,
    pub framework_content_hash: Option<String>,
    pub sdk_api_version: String,
    pub module_manifest_schema: u32,
    pub module_lock_schema: u32,
    pub rust_toolchain: String,
    pub host_platform: String,
    pub target: String,
    pub boot_mode: String,
    pub profile: String,
    pub active_modules: Vec<String>,
    pub built_in_modules: Vec<String>,
    pub external_modules: Vec<String>,
    pub module_versions: Vec<ModuleVersion>,
    pub module_sources: Vec<ArtifactModuleIdentity>,
    pub capability_graph_hash: String,
    pub config_hash: String,
    pub module_lock_hash: Option<String>,
    pub resolved_module_lock_hash: Option<String>,
    pub cargo_lock_hash: String,
    pub kernel_hash: String,
    pub image_hash: String,
    pub sbom_hash: String,
    pub reproducible_build: bool,
    pub build_source_epoch: Option<u64>,
    pub build_time_unix: u64,
    pub build_workflow_identity: Option<String>,
    pub provenance_reference: Option<String>,
    pub kernel_path: String,
    pub image_path: String,
    pub cargo_lock_path: String,
    pub module_lock_path: Option<String>,
    pub sbom_path: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct ModuleVersion {
    pub name: String,
    pub version: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ArtifactModuleIdentity {
    pub name: String,
    pub version: String,
    pub license: String,
    pub external: bool,
    pub source: ArtifactModuleSource,
    pub manifest_hash: String,
    pub content_hash: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case", tag = "kind")]
pub(crate) enum ArtifactModuleSource {
    BuiltIn {
        framework_revision: String,
    },
    /// The content hash is the portable identity; host paths stay private.
    Path,
    Git {
        repository: String,
        commit: String,
        #[serde(default)]
        subdirectory: Option<PathBuf>,
    },
}

#[derive(Clone, Debug)]
struct GitState {
    commit: String,
    dirty: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct CargoLockDocument {
    version: u32,
    #[serde(default)]
    package: Vec<CargoLockPackage>,
}

#[derive(Clone, Debug, Deserialize)]
struct CargoLockPackage {
    name: String,
    version: String,
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    checksum: Option<String>,
    #[serde(default)]
    dependencies: Vec<String>,
}

type CargoPackageLookup = BTreeMap<String, Vec<(String, Option<String>, String)>>;

pub fn execute(root: &Path, args: &BuildArgs) -> Result<BuildOutput, String> {
    let options = BuildOptions {
        debug: args.debug,
        locked: args.locked || args.reproducible,
        offline: args.offline,
        reproducible: args.reproducible,
    };
    let project = Project::load_with_options(
        root,
        &ProjectLoadOptions {
            locked: options.locked,
            offline: options.offline,
            ..ProjectLoadOptions::default()
        },
    )?;
    let output = build_project_with_options(&project, options)?;
    println!("kernel:  {}", output.kernel.display());
    println!("image:   {}", output.image.display());
    println!("lockfile: {}", output.cargo_lock.display());
    println!("sbom:     {}", output.sbom.display());
    println!("manifest: {}", output.manifest.display());
    Ok(output)
}

pub(crate) fn build_project(project: &Project, debug: bool) -> Result<BuildOutput, String> {
    build_project_with_options(
        project,
        BuildOptions {
            debug,
            ..BuildOptions::default()
        },
    )
}

#[allow(
    clippy::too_many_lines,
    reason = "the build transaction keeps source verification and artifact publication ordered"
)]
pub(crate) fn build_project_with_options(
    project: &Project,
    options: BuildOptions,
) -> Result<BuildOutput, String> {
    let source_epoch = selected_source_epoch(project, options.reproducible)?;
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
    verify_generated_integrity(&generated)?;
    let external_source_snapshot = capture_external_source_snapshot(project)?;
    let snapshot = project
        .config
        .to_toml_string()
        .map_err(|error| error.to_string())?;
    let generated_identity = generated_identity(project, &snapshot)?;

    let entry_path = generated_kernel.join("entry.rs");
    let manifest_path = generated_kernel.join("Cargo.toml");
    let lockfile_path = generated_kernel.join("Cargo.lock");
    write_atomic(
        &entry_path,
        &annotate_generated(&render_entry(project)?, &generated_identity, "//"),
    )?;
    let rendered_manifest =
        annotate_generated(&render_kernel_manifest(project)?, &generated_identity, "#");
    let regenerate_lock = generated_manifest_changed(&manifest_path, &rendered_manifest)?;
    write_atomic(&manifest_path, &rendered_manifest)?;
    ensure_generated_lockfile(
        &manifest_path,
        &lockfile_path,
        &project.root,
        regenerate_lock,
        options.offline,
    )?;
    verify_external_source_snapshot(
        project,
        &external_source_snapshot,
        "before the kernel build",
    )?;

    write_atomic(
        &generated.join("active-config.toml"),
        &annotate_generated(&snapshot, &generated_identity, "#"),
    )?;
    write_atomic(
        &generated.join("module-registry.json"),
        &render_registry(project, &generated_identity)?,
    )?;
    write_generated_state(&generated, generated_identity, GENERATED_TRACKED_FILES)?;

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
    configure_cargo_environment(&mut cargo, project, options, source_epoch)?;
    if options.offline {
        cargo.arg("--offline");
    }
    let build_kind = if options.debug {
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
    verify_external_source_snapshot(
        project,
        &external_source_snapshot,
        "during the kernel build",
    )?;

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

    let module_sources = artifact_module_identities(project)?;
    let sbom = artifacts.join(SBOM_ARTIFACT);
    write_atomic(
        &sbom,
        &render_cyclonedx_sbom(project, &cargo_lock, &module_sources)?,
    )?;
    let artifact_manifest = create_artifact_manifest(
        project,
        &snapshot,
        &cargo_lock,
        &kernel,
        &image,
        &sbom,
        &module_sources,
        options.reproducible,
        source_epoch,
    )?;
    let serialized = serde_json::to_string_pretty(&artifact_manifest)
        .map_err(|error| format!("cannot serialize artifact manifest: {error}"))?;
    let artifact_manifest_path = generated.join("artifact-manifest.json");
    write_atomic(&artifact_manifest_path, &(serialized + "\n"))?;

    let checksum = render_checksums([
        (&cargo_lock, artifact_manifest.cargo_lock_hash.as_str()),
        (&kernel, artifact_manifest.kernel_hash.as_str()),
        (&image, artifact_manifest.image_hash.as_str()),
        (&sbom, artifact_manifest.sbom_hash.as_str()),
    ]);
    write_atomic(&artifacts.join("SHA256SUMS"), &checksum)?;

    Ok(BuildOutput {
        kernel,
        image,
        cargo_lock,
        sbom,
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
    let sbom = resolve_artifact_path(project, &manifest.sbom_path)?;
    verify_hash(&cargo_lock, &manifest.cargo_lock_hash)?;
    verify_hash(&kernel, &manifest.kernel_hash)?;
    verify_hash(&image, &manifest.image_hash)?;
    verify_hash(&sbom, &manifest.sbom_hash)?;
    if manifest.capability_graph_hash != capability_graph_hash(project)? {
        return Err(
            "the generated image does not match the active capability graph; run `custom-os build`"
                .into(),
        );
    }
    match (&manifest.module_lock_path, &manifest.module_lock_hash) {
        (Some(path), Some(hash)) => verify_hash(&resolve_artifact_path(project, path)?, hash)?,
        (None, None) => {}
        _ => return Err("artifact manifest contains an incomplete module lock identity".into()),
    }
    validate_kernel_elf(&kernel).map_err(|error| error.to_string())?;
    Ok(BuildOutput {
        kernel,
        image,
        cargo_lock,
        sbom,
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

fn render_registry(project: &Project, identity: &GeneratedIdentity) -> Result<String, String> {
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
        "generated": identity,
        "profile": project.config.profile.name,
        "initialization_order": project.graph.init_order(),
        "modules": modules,
    }))
    .map(|source| source + "\n")
    .map_err(|error| format!("cannot serialize generated module registry: {error}"))
}

#[allow(
    clippy::too_many_arguments,
    reason = "artifact identity inputs stay explicit at the publication boundary"
)]
fn create_artifact_manifest(
    project: &Project,
    config_snapshot: &str,
    cargo_lock: &Path,
    kernel: &Path,
    image: &Path,
    sbom: &Path,
    module_sources: &[ArtifactModuleIdentity],
    reproducible_build: bool,
    source_epoch: Option<u64>,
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
    let project_git = git_state(&project.root);
    let framework_git = git_state(&project.framework_root);
    let (module_lock_path, module_lock_hash) = module_lock_identity(project)?;
    let resolved_module_lock_hash = project
        .expected_lock
        .as_ref()
        .map(|lock| {
            lock.to_toml_string()
                .map(|source| hash_bytes(source.as_bytes()))
        })
        .transpose()?;
    let (framework_version, framework_repository, framework_content_hash) =
        project.expected_lock.as_ref().map_or_else(
            || {
                (
                    FRAMEWORK_API_VERSION.to_owned(),
                    env!("CARGO_PKG_REPOSITORY").to_owned(),
                    None,
                )
            },
            |lock| {
                (
                    lock.framework.version.clone(),
                    lock.framework.repository.clone(),
                    Some(lock.framework.content_hash.clone()),
                )
            },
        );
    let built_in_modules = module_sources
        .iter()
        .filter(|module| matches!(module.source, ArtifactModuleSource::BuiltIn { .. }))
        .map(|module| module.name.clone())
        .collect();
    let external_modules = module_sources
        .iter()
        .filter(|module| module.external)
        .map(|module| module.name.clone())
        .collect();
    Ok(ArtifactManifest {
        schema: ARTIFACT_SCHEMA,
        custom_os_version: env!("CARGO_PKG_VERSION").into(),
        os_name: project.config.os.name.clone(),
        os_version: project.config.os.version.clone(),
        git_commit: project_git.display_revision(),
        project_git_commit: project_git.commit,
        project_dirty: project_git.dirty,
        framework_version,
        framework_repository,
        framework_git_commit: framework_git.commit,
        framework_dirty: framework_git.dirty,
        framework_content_hash,
        sdk_api_version: MODULE_SDK_API_VERSION.into(),
        module_manifest_schema: MODULE_MANIFEST_SCHEMA_VERSION,
        module_lock_schema: LOCK_SCHEMA_VERSION,
        rust_toolchain: TOOLCHAIN.into(),
        host_platform: format!("{}-{}", std::env::consts::ARCH, std::env::consts::OS),
        target: TARGET.into(),
        boot_mode: BOOT_MODE.into(),
        profile: project.config.profile.name.clone(),
        active_modules,
        built_in_modules,
        external_modules,
        module_versions,
        module_sources: module_sources.to_vec(),
        capability_graph_hash: capability_graph_hash(project)?,
        config_hash: hash_bytes(config_snapshot.as_bytes()),
        module_lock_hash,
        resolved_module_lock_hash,
        cargo_lock_hash: hash_file(cargo_lock)?,
        kernel_hash: hash_file(kernel)?,
        image_hash: hash_file(image)?,
        sbom_hash: hash_file(sbom)?,
        reproducible_build,
        build_source_epoch: source_epoch,
        build_time_unix: build_timestamp(source_epoch)?,
        build_workflow_identity: build_workflow_identity(),
        provenance_reference: None,
        cargo_lock_path: project_relative(project, cargo_lock)?,
        module_lock_path,
        kernel_path: project_relative(project, kernel)?,
        image_path: project_relative(project, image)?,
        sbom_path: project_relative(project, sbom)?,
    })
}

impl GitState {
    fn display_revision(&self) -> String {
        match self.dirty {
            Some(true) => format!("{}-dirty", self.commit),
            Some(false) => self.commit.clone(),
            None if self.commit == "unknown" => self.commit.clone(),
            None => format!("{}-status-unknown", self.commit),
        }
    }
}

fn artifact_module_identities(project: &Project) -> Result<Vec<ArtifactModuleIdentity>, String> {
    if let Some(lock) = &project.expected_lock {
        let locked = lock
            .modules
            .iter()
            .map(|module| (module.name.as_str(), module))
            .collect::<BTreeMap<_, _>>();
        return project
            .graph
            .init_order()
            .iter()
            .map(|name| {
                let module = locked.get(name.as_str()).ok_or_else(|| {
                    format!("resolved module `{name}` is absent from the module lock identity")
                })?;
                let external = project
                    .resolved_sources
                    .get(name)
                    .is_some_and(|source| source.external);
                Ok(ArtifactModuleIdentity {
                    name: module.name.clone(),
                    version: module.version.clone(),
                    license: module.license.clone(),
                    external,
                    source: artifact_module_source(&module.source),
                    manifest_hash: module.manifest_hash.clone(),
                    content_hash: module.content_hash.clone(),
                })
            })
            .collect();
    }

    let framework_revision = git_state(&project.framework_root).commit;
    let framework_modules = project.framework_root.join("modules");
    let policy = SourcePolicy::default();
    project
        .graph
        .init_order()
        .iter()
        .map(|name| {
            let loaded = project
                .modules
                .get(name)
                .ok_or_else(|| format!("resolved module `{name}` is absent from the catalog"))?;
            let source_root =
                canonical_directory(loaded.module_dir(), &format!("module `{name}` source"))?;
            let built_in = source_root.starts_with(&framework_modules);
            let source = if built_in {
                ArtifactModuleSource::BuiltIn {
                    framework_revision: framework_revision.clone(),
                }
            } else {
                source_root.strip_prefix(&project.root).map_err(|_| {
                    format!("module `{name}` source escaped the project and framework roots")
                })?;
                ArtifactModuleSource::Path
            };
            let license = if loaded.manifest.package.license.is_empty() {
                if built_in { "MIT" } else { "NOASSERTION" }.to_owned()
            } else {
                loaded.manifest.package.license.clone()
            };
            Ok(ArtifactModuleIdentity {
                name: name.clone(),
                version: loaded.manifest.version.clone(),
                license,
                external: false,
                source,
                manifest_hash: hash_file(&loaded.manifest_path)?,
                content_hash: hash_tree(&source_root, &policy)?.sha256,
            })
        })
        .collect()
}

fn artifact_module_source(source: &LockedModuleSource) -> ArtifactModuleSource {
    match source {
        LockedModuleSource::BuiltIn { framework_revision } => ArtifactModuleSource::BuiltIn {
            framework_revision: framework_revision.clone(),
        },
        LockedModuleSource::Path { .. } => ArtifactModuleSource::Path,
        LockedModuleSource::Git {
            repository,
            commit,
            subdirectory,
        } => ArtifactModuleSource::Git {
            repository: repository.clone(),
            commit: commit.clone(),
            subdirectory: subdirectory.clone(),
        },
    }
}

fn module_lock_identity(project: &Project) -> Result<(Option<String>, Option<String>), String> {
    let path = project.root.join(LOCK_FILE);
    let metadata = match fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok((None, None)),
        Err(error) => {
            return Err(format!(
                "cannot inspect module lock {}: {error}",
                path.display()
            ));
        }
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(format!(
            "module lock {} must be a regular non-symlink file",
            path.display()
        ));
    }
    Ok((Some(LOCK_FILE.to_owned()), Some(hash_file(&path)?)))
}

fn capability_graph_hash(project: &Project) -> Result<String, String> {
    let modules = project
        .graph
        .modules()
        .map(|(name, manifest)| {
            let mut provides = manifest.provides.clone();
            let mut requires = manifest.requires.clone();
            provides.sort();
            requires.sort();
            serde_json::json!({
                "name": name,
                "provides": provides,
                "requires": requires,
            })
        })
        .collect::<Vec<_>>();
    let edges = project
        .graph
        .edges()
        .iter()
        .filter_map(|edge| match &edge.kind {
            GraphEdgeKind::Capability { capability } => Some(serde_json::json!({
                "provider": edge.from,
                "consumer": edge.to,
                "capability": capability,
            })),
            GraphEdgeKind::Dependency | GraphEdgeKind::OptionalDependency => None,
        })
        .collect::<Vec<_>>();
    serde_json::to_vec(&serde_json::json!({ "modules": modules, "edges": edges }))
        .map(|source| hash_bytes(&source))
        .map_err(|error| format!("cannot serialize capability graph: {error}"))
}

#[allow(
    clippy::too_many_lines,
    reason = "CycloneDX components and their dependency graph are serialized together"
)]
fn render_cyclonedx_sbom(
    project: &Project,
    cargo_lock: &Path,
    module_sources: &[ArtifactModuleIdentity],
) -> Result<String, String> {
    let cargo_source = fs::read_to_string(cargo_lock).map_err(|error| {
        format!(
            "cannot read kernel Cargo.lock {}: {error}",
            cargo_lock.display()
        )
    })?;
    let mut cargo: CargoLockDocument = toml::from_str(&cargo_source).map_err(|error| {
        format!(
            "cannot parse kernel Cargo.lock {}: {error}",
            cargo_lock.display()
        )
    })?;
    if cargo.version != 4 {
        return Err(format!(
            "unsupported kernel Cargo.lock format {}; expected 4",
            cargo.version
        ));
    }
    if cargo.package.is_empty() {
        return Err(
            "kernel Cargo.lock contains no packages; refusing to create an empty SBOM".into(),
        );
    }
    cargo.package.sort_by(|left, right| {
        (
            &left.name,
            &left.version,
            source_fingerprint(left.source.as_deref()),
        )
            .cmp(&(
                &right.name,
                &right.version,
                source_fingerprint(right.source.as_deref()),
            ))
    });

    let mut cargo_refs = BTreeMap::new();
    let mut package_lookup = CargoPackageLookup::new();
    let mut components = Vec::new();
    for package in &cargo.package {
        let reference = cargo_bom_ref(package);
        let identity = (
            package.name.clone(),
            package.version.clone(),
            package.source.clone(),
        );
        if cargo_refs.insert(identity, reference.clone()).is_some() {
            return Err(format!(
                "kernel Cargo.lock contains duplicate package identity `{} {}`",
                package.name, package.version
            ));
        }
        package_lookup
            .entry(package.name.clone())
            .or_default()
            .push((
                package.version.clone(),
                package.source.clone(),
                reference.clone(),
            ));
        components.push(cargo_component(package, &reference)?);
    }

    let mut module_refs = BTreeMap::new();
    for module in module_sources {
        let reference = format!("urn:custom-os:module:{}@{}", module.name, module.version);
        if module_refs
            .insert(module.name.clone(), reference.clone())
            .is_some()
        {
            return Err(format!(
                "resolved module graph contains duplicate module `{}`",
                module.name
            ));
        }
        components.push(module_component(module, &reference)?);
    }
    components.sort_by(|left, right| component_ref(left).cmp(component_ref(right)));

    let mut dependencies = Vec::new();
    for package in &cargo.package {
        let identity = (
            package.name.clone(),
            package.version.clone(),
            package.source.clone(),
        );
        let reference = cargo_refs
            .get(&identity)
            .expect("Cargo package references were constructed above");
        let mut depends_on = package
            .dependencies
            .iter()
            .map(|dependency| resolve_cargo_dependency(dependency, &package_lookup))
            .collect::<Result<Vec<_>, _>>()?;
        depends_on.sort();
        depends_on.dedup();
        dependencies.push(serde_json::json!({
            "ref": reference,
            "dependsOn": depends_on,
        }));
    }
    for name in project.graph.init_order() {
        let reference = module_refs
            .get(name)
            .ok_or_else(|| format!("SBOM identity is missing for resolved module `{name}`"))?;
        let mut depends_on = project
            .graph
            .edges()
            .iter()
            .filter(|edge| edge.to == *name)
            .map(|edge| {
                module_refs.get(&edge.from).cloned().ok_or_else(|| {
                    format!(
                        "SBOM identity is missing for module dependency `{}`",
                        edge.from
                    )
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        depends_on.sort();
        depends_on.dedup();
        dependencies.push(serde_json::json!({
            "ref": reference,
            "dependsOn": depends_on,
        }));
    }

    let root_ref = format!(
        "urn:custom-os:project:{}@{}",
        project.config.os.name, project.config.os.version
    );
    let generated_kernel_refs = package_lookup
        .get("custom-os-generated-kernel")
        .ok_or_else(|| {
            "kernel Cargo.lock does not contain the generated kernel root package".to_owned()
        })?;
    if generated_kernel_refs.len() != 1 {
        return Err("kernel Cargo.lock contains an ambiguous generated kernel package".into());
    }
    let mut root_dependencies = vec![generated_kernel_refs[0].2.clone()];
    root_dependencies.extend(module_refs.values().cloned());
    root_dependencies.sort();
    root_dependencies.dedup();
    dependencies.push(serde_json::json!({
        "ref": root_ref,
        "dependsOn": root_dependencies,
    }));
    dependencies.sort_by(|left, right| component_ref(left).cmp(component_ref(right)));

    let bom = serde_json::json!({
        "bomFormat": "CycloneDX",
        "specVersion": CYCLONEDX_SPEC_VERSION,
        "version": 1,
        "metadata": {
            "component": {
                "type": "operating-system",
                "bom-ref": root_ref,
                "name": project.config.os.name,
                "version": project.config.os.version,
                "properties": [
                    { "name": "custom-os:framework-version", "value": FRAMEWORK_API_VERSION },
                    { "name": "custom-os:sdk-api-version", "value": MODULE_SDK_API_VERSION },
                    { "name": "custom-os:target", "value": TARGET },
                    { "name": "custom-os:boot-mode", "value": BOOT_MODE },
                ],
            }
        },
        "components": components,
        "dependencies": dependencies,
    });
    serde_json::to_string_pretty(&bom)
        .map(|source| source + "\n")
        .map_err(|error| format!("cannot serialize CycloneDX SBOM: {error}"))
}

fn cargo_component(
    package: &CargoLockPackage,
    reference: &str,
) -> Result<serde_json::Value, String> {
    let source_kind = match package.source.as_deref() {
        None => "path",
        Some(source) if source.starts_with("registry+") => "registry",
        Some(source) if source.starts_with("git+") => "git",
        Some(_) => "other",
    };
    let mut component = serde_json::json!({
        "type": "library",
        "bom-ref": reference,
        "name": package.name,
        "version": package.version,
        "purl": format!("pkg:cargo/{}@{}", package.name, package.version),
        "properties": [
            { "name": "custom-os:inventory-kind", "value": "cargo-package" },
            { "name": "custom-os:cargo-source-kind", "value": source_kind },
            { "name": "custom-os:cargo-source-fingerprint", "value": source_fingerprint(package.source.as_deref()) },
        ],
    });
    if let Some(checksum) = &package.checksum {
        validate_sha256(checksum, "Cargo package checksum")?;
        component
            .as_object_mut()
            .expect("a JSON object was constructed")
            .insert(
                "hashes".into(),
                serde_json::json!([{ "alg": "SHA-256", "content": checksum }]),
            );
    }
    Ok(component)
}

fn module_component(
    module: &ArtifactModuleIdentity,
    reference: &str,
) -> Result<serde_json::Value, String> {
    validate_sha256(&module.content_hash, "module content hash")?;
    validate_sha256(&module.manifest_hash, "module manifest hash")?;
    let (source_kind, mut source_properties, external_references) = match &module.source {
        ArtifactModuleSource::BuiltIn { framework_revision } => (
            "built-in",
            vec![serde_json::json!({
                "name": "custom-os:framework-revision",
                "value": framework_revision,
            })],
            Vec::new(),
        ),
        ArtifactModuleSource::Path => (
            "path",
            vec![serde_json::json!({
                "name": "custom-os:reproducibility-warning",
                "value": "mutable path source; verify the locked content hash",
            })],
            Vec::new(),
        ),
        ArtifactModuleSource::Git {
            repository,
            commit,
            subdirectory,
        } => {
            let mut properties = vec![serde_json::json!({
                "name": "custom-os:git-commit",
                "value": commit,
            })];
            if let Some(subdirectory) = subdirectory {
                if subdirectory.is_absolute() {
                    return Err(format!(
                        "module `{}` has an absolute Git subdirectory identity",
                        module.name
                    ));
                }
                properties.push(serde_json::json!({
                    "name": "custom-os:git-subdirectory",
                    "value": subdirectory.to_string_lossy(),
                }));
            }
            (
                "git",
                properties,
                vec![serde_json::json!({
                    "type": "vcs",
                    "url": format!("{repository}#{commit}"),
                })],
            )
        }
    };
    source_properties.extend([
        serde_json::json!({ "name": "custom-os:inventory-kind", "value": "module" }),
        serde_json::json!({ "name": "custom-os:module-source-kind", "value": source_kind }),
        serde_json::json!({ "name": "custom-os:module-external", "value": module.external.to_string() }),
        serde_json::json!({ "name": "custom-os:module-manifest-sha256", "value": module.manifest_hash }),
    ]);
    source_properties.sort_by(|left, right| {
        left["name"]
            .as_str()
            .cmp(&right["name"].as_str())
            .then_with(|| left["value"].as_str().cmp(&right["value"].as_str()))
    });
    let license = if module.license == "NOASSERTION" {
        serde_json::json!({ "license": { "name": module.license } })
    } else {
        serde_json::json!({ "expression": module.license })
    };
    let mut component = serde_json::json!({
        "type": "library",
        "bom-ref": reference,
        "name": module.name,
        "version": module.version,
        "hashes": [{ "alg": "SHA-256", "content": module.content_hash }],
        "licenses": [license],
        "properties": source_properties,
    });
    if !external_references.is_empty() {
        component
            .as_object_mut()
            .expect("a JSON object was constructed")
            .insert("externalReferences".into(), external_references.into());
    }
    Ok(component)
}

fn cargo_bom_ref(package: &CargoLockPackage) -> String {
    let identity = format!(
        "{}\0{}\0{}",
        package.name,
        package.version,
        package.source.as_deref().unwrap_or("path")
    );
    format!("urn:custom-os:cargo:{}", hash_bytes(identity.as_bytes()))
}

fn source_fingerprint(source: Option<&str>) -> String {
    hash_bytes(source.unwrap_or("path").as_bytes())
}

fn resolve_cargo_dependency(
    dependency: &str,
    packages: &CargoPackageLookup,
) -> Result<String, String> {
    let mut fields = dependency.split_whitespace();
    let name = fields
        .next()
        .ok_or_else(|| "kernel Cargo.lock contains an empty dependency".to_owned())?;
    let version = fields
        .next()
        .filter(|field| field.as_bytes().first().is_some_and(u8::is_ascii_digit));
    let source = dependency
        .split_once(" (")
        .and_then(|(_, source)| source.strip_suffix(')'));
    let candidates = packages
        .get(name)
        .ok_or_else(|| format!("kernel Cargo.lock dependency `{dependency}` is unresolved"))?;
    let matches = candidates
        .iter()
        .filter(|(candidate_version, candidate_source, _)| {
            version.is_none_or(|version| version == candidate_version)
                && source.is_none_or(|source| candidate_source.as_deref() == Some(source))
        })
        .collect::<Vec<_>>();
    if matches.len() != 1 {
        return Err(format!(
            "kernel Cargo.lock dependency `{dependency}` has {} matching package identities",
            matches.len()
        ));
    }
    Ok(matches[0].2.clone())
}

fn component_ref(value: &serde_json::Value) -> &str {
    value
        .get("bom-ref")
        .or_else(|| value.get("ref"))
        .and_then(serde_json::Value::as_str)
        .expect("CycloneDX values are constructed with references")
}

fn validate_sha256(value: &str, label: &str) -> Result<(), String> {
    if value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        Ok(())
    } else {
        Err(format!("{label} must be a lowercase SHA-256 digest"))
    }
}

fn render_checksums<const N: usize>(artifacts: [(&Path, &str); N]) -> String {
    let sorted = artifacts
        .into_iter()
        .map(|(path, hash)| {
            (
                path.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
                hash,
            )
        })
        .collect::<BTreeMap<_, _>>();
    let mut output = String::new();
    for (name, hash) in sorted {
        writeln!(output, "{hash}  {name}").expect("writing to a String cannot fail");
    }
    output
}

fn capture_external_source_snapshot(project: &Project) -> Result<BTreeMap<String, String>, String> {
    let policy = crate::module_resolution::source_policy(&project.config.modules.policy, false)?;
    project
        .resolved_sources
        .iter()
        .filter(|(_, source)| source.external)
        .map(|(name, source)| {
            let digest =
                verified_source_digest(name, &source.source_root, &source.content_hash, &policy)?;
            Ok((name.clone(), digest))
        })
        .collect()
}

fn verified_source_digest(
    name: &str,
    root: &Path,
    expected: &str,
    policy: &SourcePolicy,
) -> Result<String, String> {
    let digest = hash_tree(root, policy)?.sha256;
    if digest != expected {
        return Err(format!(
            "external module `{name}` changed after source resolution; resolve and lock it again"
        ));
    }
    Ok(digest)
}

fn verify_external_source_snapshot(
    project: &Project,
    expected: &BTreeMap<String, String>,
    phase: &str,
) -> Result<(), String> {
    let actual = capture_external_source_snapshot(project)?;
    if &actual == expected {
        Ok(())
    } else {
        let changed = expected
            .iter()
            .find(|(name, hash)| actual.get(*name) != Some(*hash))
            .map_or("unknown", |(name, _)| name.as_str());
        Err(format!(
            "external module `{changed}` changed {phase}; refusing an artifact with ambiguous source provenance"
        ))
    }
}

fn generated_identity(
    project: &Project,
    config_snapshot: &str,
) -> Result<GeneratedIdentity, String> {
    let (_, module_lock_hash) = module_lock_identity(project)?;
    let framework_revision = project.expected_lock.as_ref().map_or_else(
        || git_state(&project.framework_root).commit,
        |lock| lock.framework.revision.clone(),
    );
    Ok(GeneratedIdentity {
        generator: format!("custom-os {}", env!("CARGO_PKG_VERSION")),
        config_hash: hash_bytes(config_snapshot.as_bytes()),
        module_lock_hash,
        framework_revision,
    })
}

fn annotate_generated(source: &str, identity: &GeneratedIdentity, comment: &str) -> String {
    let lock_hash = identity.module_lock_hash.as_deref().unwrap_or("none");
    format!(
        "{comment} @generated by {}; DO NOT EDIT.\n{comment} config-sha256: {}\n{comment} module-lock-sha256: {}\n{comment} framework-revision: {}\n\n{}",
        identity.generator, identity.config_hash, lock_hash, identity.framework_revision, source,
    )
}

fn verify_generated_integrity(generated: &Path) -> Result<(), String> {
    let state_path = generated.join(GENERATED_STATE_FILE);
    let metadata = match fs::symlink_metadata(&state_path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return reject_missing_generated_state(generated);
        }
        Err(error) => return Err(format!("cannot inspect {}: {error}", state_path.display())),
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(format!(
            "generated state {} must be a regular non-symlink file",
            state_path.display()
        ));
    }
    let source = fs::read_to_string(&state_path)
        .map_err(|error| format!("cannot read {}: {error}", state_path.display()))?;
    let state: GeneratedState = serde_json::from_str(&source)
        .map_err(|error| format!("invalid generated state {}: {error}", state_path.display()))?;
    if state.schema != GENERATED_STATE_SCHEMA {
        return Err(format!(
            "unsupported generated state schema {} in {}",
            state.schema,
            state_path.display()
        ));
    }
    validate_sha256(&state.identity.config_hash, "generated config hash")?;
    if let Some(hash) = &state.identity.module_lock_hash {
        validate_sha256(hash, "generated module lock hash")?;
    }
    let expected_files = GENERATED_TRACKED_FILES
        .iter()
        .map(|path| (*path).to_owned())
        .collect::<BTreeSet<_>>();
    let recorded_files = state.files.keys().cloned().collect::<BTreeSet<_>>();
    if recorded_files != expected_files {
        return Err(format!(
            "generated state {} has an incomplete or unexpected file inventory; run `custom-os clean` before rebuilding",
            state_path.display()
        ));
    }
    for (relative, expected_hash) in state.files {
        custom_os_config::validate_safe_relative_path(Path::new(&relative), "generated file")
            .map_err(|error| error.to_string())?;
        validate_sha256(&expected_hash, "generated file hash")?;
        let path = generated.join(&relative);
        let metadata = fs::symlink_metadata(&path).map_err(|error| {
            format!(
                "generated file {} is missing or unreadable: {error}; run `custom-os clean` before rebuilding",
                path.display()
            )
        })?;
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return Err(format!(
                "generated file {} must be a regular non-symlink file",
                path.display()
            ));
        }
        if hash_file(&path)? != expected_hash {
            return Err(format!(
                "generated file {} was modified after generation; run `custom-os clean` before rebuilding",
                path.display()
            ));
        }
    }
    Ok(())
}

fn reject_missing_generated_state(generated: &Path) -> Result<(), String> {
    let managed_suffix = format!("@generated by custom-os {};", env!("CARGO_PKG_VERSION"));
    for relative in GENERATED_TRACKED_FILES {
        let path = generated.join(relative);
        match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
                return Err(format!(
                    "generated file {} must be a regular non-symlink file",
                    path.display()
                ));
            }
            Ok(_) => {
                let prefix = fs::read_to_string(&path)
                    .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
                if prefix.lines().next().is_some_and(|line| {
                    line.trim_start_matches(['#', '/', ' '])
                        .starts_with(&managed_suffix)
                }) {
                    return Err(format!(
                        "generated state {} is missing for managed file {}; run `custom-os clean` before rebuilding",
                        generated.join(GENERATED_STATE_FILE).display(),
                        path.display()
                    ));
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("cannot inspect {}: {error}", path.display())),
        }
    }
    Ok(())
}

fn write_generated_state(
    generated: &Path,
    identity: GeneratedIdentity,
    files: &[&str],
) -> Result<(), String> {
    let files = files
        .iter()
        .map(|relative| {
            let path = generated.join(relative);
            hash_file(&path).map(|hash| ((*relative).to_owned(), hash))
        })
        .collect::<Result<BTreeMap<_, _>, _>>()?;
    let state = GeneratedState {
        schema: GENERATED_STATE_SCHEMA,
        identity,
        files,
    };
    let source = serde_json::to_string_pretty(&state)
        .map_err(|error| format!("cannot serialize generated state: {error}"))?;
    write_atomic(&generated.join(GENERATED_STATE_FILE), &(source + "\n"))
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
    offline: bool,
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

    let mut command = Command::new("cargo");
    command
        .arg(format!("+{TOOLCHAIN}"))
        .args(["generate-lockfile", "--manifest-path"])
        .arg(manifest)
        .current_dir(working_directory);
    if offline {
        command.arg("--offline").env("CARGO_NET_OFFLINE", "true");
    }
    let status = command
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
    git_state(root).display_revision()
}

fn git_state(root: &Path) -> GitState {
    let revision = Command::new("git")
        .args(["rev-parse", "--verify", "HEAD"])
        .current_dir(root)
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|value| value.trim().to_owned());
    let Some(revision) = revision else {
        return GitState {
            commit: "unknown".into(),
            dirty: None,
        };
    };
    match Command::new("git")
        .args(["status", "--porcelain=v1", "--untracked-files=all"])
        .current_dir(root)
        .output()
    {
        Ok(output) if output.status.success() => GitState {
            commit: revision,
            dirty: Some(!output.stdout.is_empty()),
        },
        _ => GitState {
            commit: revision,
            dirty: None,
        },
    }
}

fn source_date_epoch() -> Result<Option<u64>, String> {
    let Some(value) = std::env::var_os("SOURCE_DATE_EPOCH") else {
        return Ok(None);
    };
    let value = value
        .into_string()
        .map_err(|_| "SOURCE_DATE_EPOCH must be valid UTF-8".to_owned())?;
    value
        .parse()
        .map(Some)
        .map_err(|error| format!("invalid SOURCE_DATE_EPOCH `{value}`: {error}"))
}

fn selected_source_epoch(project: &Project, reproducible: bool) -> Result<Option<u64>, String> {
    let configured = source_date_epoch()?;
    if !reproducible {
        return Ok(configured);
    }

    let framework = git_state(&project.framework_root);
    if framework.commit == "unknown" || framework.dirty != Some(false) {
        return Err(format!(
            "reproducible builds require a clean, readable framework Git checkout; {} is not cleanly pinned",
            project.framework_root.display()
        ));
    }
    match configured {
        Some(epoch) => Ok(Some(epoch)),
        None => git_commit_epoch(&project.framework_root, &framework.commit).map(Some),
    }
}

fn git_commit_epoch(repository: &Path, revision: &str) -> Result<u64, String> {
    let output = Command::new("git")
        .args(["show", "-s", "--format=%ct", revision])
        .current_dir(repository)
        .output()
        .map_err(|error| format!("cannot derive SOURCE_DATE_EPOCH from Git: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "cannot derive SOURCE_DATE_EPOCH from framework revision {revision}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let value = String::from_utf8(output.stdout)
        .map_err(|_| "framework commit timestamp is not UTF-8".to_owned())?;
    value.trim().parse().map_err(|error| {
        format!(
            "invalid framework commit timestamp `{}`: {error}",
            value.trim()
        )
    })
}

fn configure_cargo_environment(
    command: &mut Command,
    project: &Project,
    options: BuildOptions,
    source_epoch: Option<u64>,
) -> Result<(), String> {
    if options.offline {
        command.env("CARGO_NET_OFFLINE", "true");
    }
    if !options.reproducible {
        return Ok(());
    }

    let epoch = source_epoch
        .ok_or_else(|| "reproducible build mode did not resolve a SOURCE_DATE_EPOCH".to_owned())?;
    command
        .env("SOURCE_DATE_EPOCH", epoch.to_string())
        .env("CARGO_INCREMENTAL", "0")
        .env("CARGO_BUILD_JOBS", "1")
        .env("LANG", "C")
        .env("LC_ALL", "C")
        .env("TZ", "UTC")
        .env("ZERO_AR_DATE", "1")
        .env("CARGO_ENCODED_RUSTFLAGS", reproducible_rustflags(project)?)
        .env_remove("RUSTFLAGS")
        .env_remove("RUSTC_WRAPPER")
        .env_remove("RUSTC_WORKSPACE_WRAPPER");
    Ok(())
}

fn reproducible_rustflags(project: &Project) -> Result<String, String> {
    let mut mappings = BTreeMap::from([
        (project.root.clone(), "/custom-os/project".to_owned()),
        (
            project.framework_root.clone(),
            "/custom-os/framework".to_owned(),
        ),
    ]);
    for (name, source) in &project.resolved_sources {
        if source.external {
            mappings
                .entry(source.source_root.clone())
                .or_insert_with(|| format!("/custom-os/modules/{name}"));
        }
    }
    let mut mappings = mappings.into_iter().collect::<Vec<_>>();
    mappings.sort_by(|(left, _), (right, _)| {
        right
            .components()
            .count()
            .cmp(&left.components().count())
            .then_with(|| left.cmp(right))
    });
    mappings
        .into_iter()
        .map(|(source, destination)| {
            let source = source.to_str().ok_or_else(|| {
                format!(
                    "reproducible build path {} must be valid UTF-8",
                    source.display()
                )
            })?;
            Ok(format!("--remap-path-prefix={source}={destination}"))
        })
        .collect::<Result<Vec<_>, String>>()
        .map(|flags| flags.join("\u{1f}"))
}

fn build_timestamp(source_epoch: Option<u64>) -> Result<u64, String> {
    if let Some(value) = source_epoch {
        return Ok(value);
    }
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .map_err(|error| format!("system clock is before the Unix epoch: {error}"))
}

fn build_workflow_identity() -> Option<String> {
    std::env::var("GITHUB_WORKFLOW_REF").ok().filter(|value| {
        !value.is_empty() && value.len() <= 1024 && !value.chars().any(char::is_control)
    })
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
            custom_os_version: "0.2.0".into(),
            os_name: "test-os".into(),
            os_version: "0.1.0".into(),
            git_commit: "abc".into(),
            project_git_commit: "abc".into(),
            project_dirty: Some(false),
            framework_version: "0.2.0".into(),
            framework_repository: "https://github.com/k4nul/custom-os".into(),
            framework_git_commit: "def".into(),
            framework_dirty: Some(false),
            framework_content_hash: Some("framework".into()),
            sdk_api_version: "1.0.0".into(),
            module_manifest_schema: 2,
            module_lock_schema: 1,
            rust_toolchain: TOOLCHAIN.into(),
            host_platform: "x86_64-linux".into(),
            target: TARGET.into(),
            boot_mode: BOOT_MODE.into(),
            profile: "minimal".into(),
            active_modules: vec!["serial".into()],
            built_in_modules: vec!["serial".into()],
            external_modules: Vec::new(),
            module_versions: vec![ModuleVersion {
                name: "serial".into(),
                version: "0.1.0".into(),
            }],
            module_sources: vec![ArtifactModuleIdentity {
                name: "serial".into(),
                version: "0.1.0".into(),
                license: "MIT".into(),
                external: false,
                source: ArtifactModuleSource::BuiltIn {
                    framework_revision: "def".into(),
                },
                manifest_hash: "manifest".into(),
                content_hash: "content".into(),
            }],
            capability_graph_hash: "capabilities".into(),
            config_hash: "config".into(),
            module_lock_hash: Some("module-lock".into()),
            resolved_module_lock_hash: Some("resolved-lock".into()),
            cargo_lock_hash: "lock".into(),
            kernel_hash: "kernel".into(),
            image_hash: "image".into(),
            sbom_hash: "sbom".into(),
            reproducible_build: true,
            build_source_epoch: Some(1),
            build_time_unix: 1,
            build_workflow_identity: Some(
                "owner/repo/.github/workflows/release.yml@refs/tags/v0.2.0".into(),
            ),
            provenance_reference: None,
            cargo_lock_path: ".custom-os/artifacts/generated-kernel-Cargo.lock".into(),
            module_lock_path: Some("custom-os.lock".into()),
            kernel_path: ".custom-os/artifacts/custom-os-kernel".into(),
            image_path: ".custom-os/artifacts/test.img".into(),
            sbom_path: ".custom-os/artifacts/custom-os.cdx.json".into(),
        };
        let serialized = serde_json::to_string(&manifest).unwrap();
        let restored: ArtifactManifest = serde_json::from_str(&serialized).unwrap();
        assert_eq!(restored.image_hash, "image");
        assert_eq!(restored.cargo_lock_hash, "lock");
        assert_eq!(restored.active_modules, ["serial"]);
        assert_eq!(restored.sdk_api_version, "1.0.0");
        assert!(restored.reproducible_build);
    }

    #[test]
    fn cyclonedx_sbom_is_deterministic_complete_and_path_independent() {
        let temporary = tempfile::tempdir().unwrap();
        crate::commands::new::execute(
            temporary.path(),
            &NewArgs {
                name: "sbom-project".into(),
                display_name: None,
                vendor: "custom-os-test".into(),
                destination: Some(temporary.path().to_path_buf()),
            },
        )
        .unwrap();
        let root = temporary.path().join("sbom-project");
        let project = Project::load(&root).unwrap();
        let mut modules = artifact_module_identities(&project).unwrap();
        let external = modules
            .iter_mut()
            .find(|module| module.name == "hello")
            .expect("the generated project contains its hello module");
        external.external = true;
        external.license = "Apache-2.0".into();
        external.source = ArtifactModuleSource::Git {
            repository: "https://example.com/external/hello".into(),
            commit: "b".repeat(40),
            subdirectory: Some("module".into()),
        };
        external.manifest_hash = "c".repeat(64);
        external.content_hash = "d".repeat(64);

        let cargo_lock = temporary.path().join("Cargo.lock");
        fs::write(
            &cargo_lock,
            format!(
                "version = 4\n\n[[package]]\nname = \"custom-os-generated-kernel\"\nversion = \"0.1.0\"\ndependencies = [\"dependency\"]\n\n[[package]]\nname = \"dependency\"\nversion = \"1.2.3\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\nchecksum = \"{}\"\n",
                "a".repeat(64)
            ),
        )
        .unwrap();

        let first = render_cyclonedx_sbom(&project, &cargo_lock, &modules).unwrap();
        let second = render_cyclonedx_sbom(&project, &cargo_lock, &modules).unwrap();
        assert_eq!(first, second);
        assert!(!first.contains(&temporary.path().to_string_lossy().into_owned()));
        assert!(!first.contains("\"timestamp\""));

        let bom: serde_json::Value = serde_json::from_str(&first).unwrap();
        assert_eq!(bom["bomFormat"], "CycloneDX");
        assert_eq!(bom["specVersion"], CYCLONEDX_SPEC_VERSION);
        assert!(bom["components"].as_array().unwrap().len() > modules.len());
        assert!(!bom["dependencies"].as_array().unwrap().is_empty());
        let external = bom["components"]
            .as_array()
            .unwrap()
            .iter()
            .find(|component| component["name"] == "hello")
            .unwrap();
        assert_eq!(external["licenses"][0]["expression"], "Apache-2.0");
        assert_eq!(external["hashes"][0]["content"], "d".repeat(64));
        assert!(
            external["externalReferences"][0]["url"]
                .as_str()
                .unwrap()
                .ends_with(&format!("#{}", "b".repeat(40)))
        );
        assert!(
            external["properties"]
                .as_array()
                .unwrap()
                .iter()
                .any(|property| {
                    property["name"] == "custom-os:module-source-kind" && property["value"] == "git"
                })
        );
        assert!(
            bom["components"]
                .as_array()
                .unwrap()
                .iter()
                .any(|component| {
                    component["name"] == "dependency"
                        && component["properties"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .any(|property| {
                                property["name"] == "custom-os:inventory-kind"
                                    && property["value"] == "cargo-package"
                            })
                })
        );
    }

    #[test]
    fn external_source_rehash_rejects_toctou_changes() {
        let temporary = tempfile::tempdir().unwrap();
        let source = temporary.path().join("source");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("lib.rs"), "pub fn value() -> u8 { 1 }\n").unwrap();
        let policy = SourcePolicy::default();
        let expected = hash_tree(&source, &policy).unwrap().sha256;
        assert_eq!(
            verified_source_digest("sample", &source, &expected, &policy).unwrap(),
            expected
        );
        fs::write(source.join("lib.rs"), "pub fn value() -> u8 { 2 }\n").unwrap();
        let error = verified_source_digest("sample", &source, &expected, &policy).unwrap_err();
        assert!(error.contains("external module `sample` changed"));
    }

    #[test]
    fn artifact_path_sources_never_serialize_host_paths() {
        let source = artifact_module_source(&LockedModuleSource::Path {
            path: PathBuf::from("/home/local-user/tmp/private-module"),
        });
        let serialized = serde_json::to_string(&source).unwrap();
        assert_eq!(serialized, r#"{"kind":"path"}"#);
        assert!(!serialized.contains("local-user"));
    }

    #[test]
    fn source_epoch_controls_the_manifest_timestamp() {
        assert_eq!(build_timestamp(Some(1_700_000_000)).unwrap(), 1_700_000_000);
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
    fn generated_state_detects_modified_managed_files() {
        let temporary = tempfile::tempdir().unwrap();
        let generated = temporary.path();
        for relative in GENERATED_TRACKED_FILES {
            let path = generated.join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, format!("generated {relative}\n")).unwrap();
        }
        let identity = GeneratedIdentity {
            generator: "custom-os 0.2.0".into(),
            config_hash: "a".repeat(64),
            module_lock_hash: Some("b".repeat(64)),
            framework_revision: "c".repeat(40),
        };
        write_generated_state(generated, identity, GENERATED_TRACKED_FILES).unwrap();
        verify_generated_integrity(generated).unwrap();

        let entry = generated.join("kernel/entry.rs");
        fs::write(&entry, "manual edit\n").unwrap();
        let error = verify_generated_integrity(generated).unwrap_err();
        assert!(error.contains("was modified after generation"), "{error}");
        assert!(error.contains("kernel/entry.rs"), "{error}");
    }

    #[test]
    fn managed_files_without_generated_state_are_rejected() {
        let temporary = tempfile::tempdir().unwrap();
        let entry = temporary.path().join("kernel/entry.rs");
        fs::create_dir_all(entry.parent().unwrap()).unwrap();
        fs::write(
            &entry,
            format!(
                "# @generated by custom-os {}; DO NOT EDIT.\n",
                env!("CARGO_PKG_VERSION")
            ),
        )
        .unwrap();

        let error = verify_generated_integrity(temporary.path()).unwrap_err();
        assert!(error.contains("generated state"), "{error}");
        assert!(error.contains("missing"), "{error}");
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

        ensure_generated_lockfile(&manifest, &lockfile, temp.path(), true, false).unwrap();
        let mut source = fs::read_to_string(&lockfile).unwrap();
        source.push_str("# reuse-marker\n");
        fs::write(&lockfile, source).unwrap();
        ensure_generated_lockfile(&manifest, &lockfile, temp.path(), false, false).unwrap();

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
