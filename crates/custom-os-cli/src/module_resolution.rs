use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use custom_os_config::{
    FRAMEWORK_API_VERSION, GraphEdgeKind, MODULE_MANIFEST_SCHEMA_VERSION, MODULE_SDK_API_VERSION,
    MODULE_SDK_RUST_TOOLCHAIN, ModuleCatalog, ModuleManifest, ModuleSourcePolicy, OsConfig,
    ResolvedGraph,
};
use custom_os_module_package::{
    GitSelector, GitSource, InstallSource, LOCK_FILE, LOCK_SCHEMA_VERSION, LockedDependency,
    LockedFramework, LockedModule, LockedModuleSource, ModuleCache, ModuleLock, PackageContract,
    SourcePolicy, hash_file, hash_tree, inspect_package, parse_install_source, resolve_path_source,
};
use sha2::{Digest, Sha256};

const FRAMEWORK_REPOSITORY: &str = "https://github.com/k4nul/custom-os";
const TARGET: &str = "x86_64-unknown-none";
const BOOT_MODE: &str = "uefi";

#[derive(Clone, Debug, Default)]
pub(crate) struct ResolutionOptions {
    pub locked: bool,
    pub offline: bool,
    pub allow_lock_update: bool,
    pub refresh_modules: BTreeSet<String>,
}

#[derive(Clone, Debug)]
#[allow(
    dead_code,
    reason = "resolved roots and source kind are consumed by command and generator integration"
)]
pub(crate) struct ResolvedModuleSource {
    pub source_root: PathBuf,
    pub crate_root: PathBuf,
    pub locked_source: LockedModuleSource,
    pub manifest_hash: String,
    pub content_hash: String,
    pub external: bool,
}

#[derive(Clone, Debug)]
pub(crate) enum InspectedInstallSource {
    BuiltIn(String),
    External {
        manifest: Box<ModuleManifest>,
        canonical_source: String,
        resolved: ResolvedModuleSource,
    },
}

impl InspectedInstallSource {
    pub(crate) fn name(&self) -> &str {
        match self {
            Self::BuiltIn(name) => name,
            Self::External { manifest, .. } => &manifest.name,
        }
    }

    pub(crate) fn canonical_source(&self) -> Option<&str> {
        match self {
            Self::BuiltIn(_) => None,
            Self::External {
                canonical_source, ..
            } => Some(canonical_source),
        }
    }
}

#[derive(Debug)]
pub(crate) struct ModuleResolution {
    pub modules: ModuleCatalog,
    pub graph: ResolvedGraph,
    pub sources: BTreeMap<String, ResolvedModuleSource>,
    pub expected_lock: ModuleLock,
    pub loaded_lock: Option<ModuleLock>,
}

pub(crate) fn lock_path(project_root: &Path) -> PathBuf {
    project_root.join(LOCK_FILE)
}

#[allow(
    clippy::too_many_lines,
    reason = "source materialization and lock comparison form one fail-closed resolution transaction"
)]
pub(crate) fn resolve(
    project_root: &Path,
    framework_root: &Path,
    config: &OsConfig,
    module_roots: &[PathBuf],
    options: &ResolutionOptions,
) -> Result<ModuleResolution, String> {
    if options.offline && !options.refresh_modules.is_empty() {
        return Err("offline mode cannot refresh Git module selectors".into());
    }
    if !options.allow_lock_update && !options.refresh_modules.is_empty() {
        return Err("refreshing Git modules requires an explicit lock update operation".into());
    }

    let loaded_lock = load_optional_lock(&lock_path(project_root), options.allow_lock_update)?;
    let config_source = config.to_toml_string().map_err(|error| error.to_string())?;
    let config_hash = hash_bytes(config_source.as_bytes());
    if let Some(lock) = &loaded_lock
        && !options.allow_lock_update
        && lock.config_hash != config_hash
    {
        return Err(
            "custom-os.lock does not match the active configuration; run `custom-os module lock`"
                .into(),
        );
    }

    let has_external_sources = !config.modules.sources.is_empty();
    let has_git_sources = config
        .modules
        .sources
        .values()
        .any(|source| source.starts_with("git+"));
    let lock_required = options.locked
        || (has_external_sources && !config.modules.policy.allow_unlocked_builds)
        || (options.offline && has_git_sources);
    if loaded_lock.is_none() && lock_required && !options.allow_lock_update {
        return Err(format!(
            "{} is required for this project; run `custom-os module lock`",
            lock_path(project_root).display()
        ));
    }

    let policy = source_policy(&config.modules.policy, options.offline)?;
    let cache = has_git_sources
        .then(ModuleCache::from_environment)
        .transpose()?;
    let mut external_sources = BTreeMap::new();
    let mut explicit_manifests = Vec::new();
    let mut refreshed = BTreeSet::new();

    for (declared_name, source_specification) in &config.modules.sources {
        let install_source = parse_install_source(source_specification)
            .map_err(|error| format!("invalid source for module `{declared_name}`: {error}"))?;
        let resolved = match install_source {
            InstallSource::BuiltIn(_) => {
                return Err(format!(
                    "modules.sources.{declared_name} must select a path or git+https source; built-in modules do not need source declarations"
                ));
            }
            InstallSource::Path(source) => {
                if source.declared.is_absolute() {
                    return Err(format!(
                        "modules.sources.{declared_name} must use a project-relative path so configuration and lock identities remain portable"
                    ));
                }
                let source = resolve_path_source(project_root, &source, &policy)
                    .map_err(|error| format!("cannot resolve module `{declared_name}`: {error}"))?;
                let manifest_path = source.root.join("custom-os-module.toml");
                let manifest = load_external_manifest(declared_name, &manifest_path)?;
                let package = inspect_external_package(&source.root, &manifest, &policy)?;
                let resolved = ResolvedModuleSource {
                    source_root: source.root,
                    crate_root: package.root,
                    locked_source: LockedModuleSource::Path {
                        path: source.lock_path,
                    },
                    manifest_hash: hash_file(&manifest_path)?,
                    content_hash: source.digest.sha256,
                    external: true,
                };
                explicit_manifests.push(manifest_path);
                resolved
            }
            InstallSource::Git(source) => {
                let cache = cache
                    .as_ref()
                    .expect("a cache is constructed when a Git source exists");
                let previous = loaded_lock
                    .as_ref()
                    .and_then(|lock| locked_module(lock, declared_name));
                let refresh = options.refresh_modules.contains(declared_name);
                if refresh {
                    refreshed.insert(declared_name.clone());
                }
                let preserved = previous.and_then(|module| match &module.source {
                    LockedModuleSource::Git {
                        repository,
                        commit,
                        subdirectory,
                    } if repository == &source.repository
                        && subdirectory.as_deref() == source.subdirectory.as_deref() =>
                    {
                        Some((commit.clone(), module.content_hash.clone()))
                    }
                    _ => None,
                });
                if previous.is_some() && preserved.is_none() && !options.allow_lock_update {
                    return Err(format!(
                        "locked Git identity for module `{declared_name}` does not match its configured source"
                    ));
                }
                let (commit, expected_hash) = if refresh {
                    (cache.resolve_commit(&source, &policy)?, None)
                } else {
                    match preserved {
                        Some((commit, hash)) => (commit, Some(hash)),
                        None => (cache.resolve_commit(&source, &policy)?, None),
                    }
                };
                let (source_root, digest) =
                    cache.materialize_git(&source, &commit, expected_hash.as_deref(), &policy)?;
                let manifest_path = source_root.join("custom-os-module.toml");
                let manifest = load_external_manifest(declared_name, &manifest_path)?;
                let package = inspect_external_package(&source_root, &manifest, &policy)?;
                let resolved = ResolvedModuleSource {
                    source_root,
                    crate_root: package.root,
                    locked_source: locked_git_source(&source, commit),
                    manifest_hash: hash_file(&manifest_path)?,
                    content_hash: digest.sha256,
                    external: true,
                };
                explicit_manifests.push(manifest_path);
                resolved
            }
        };
        external_sources.insert(declared_name.clone(), resolved);
    }

    if refreshed != options.refresh_modules {
        let unknown = options
            .refresh_modules
            .difference(&refreshed)
            .next()
            .expect("different sets contain an element");
        return Err(format!(
            "module `{unknown}` is not an installed Git source and cannot be refreshed"
        ));
    }

    let modules = ModuleCatalog::load_with_manifest_files(module_roots, &explicit_manifests)
        .map_err(|error| error.to_string())?;
    let graph = modules
        .resolve_config(config)
        .map_err(|error| error.to_string())?;
    for name in config.modules.sources.keys() {
        if !graph.contains(name) {
            return Err(format!(
                "declared external source `{name}` is not active in the resolved module graph"
            ));
        }
    }

    let framework = framework_identity(framework_root)?;
    let mut sources = external_sources;
    for name in graph.init_order() {
        if sources.contains_key(name) {
            continue;
        }
        let loaded = modules
            .get(name)
            .ok_or_else(|| format!("resolved module `{name}` is absent from the catalog"))?;
        sources.insert(
            name.clone(),
            resolve_local_module_source(project_root, framework_root, &framework, loaded)?,
        );
    }

    let graph_source = graph.to_json_pretty().map_err(|error| error.to_string())?;
    let expected_lock = build_lock(
        config,
        &graph,
        &sources,
        framework,
        config_hash,
        hash_bytes(graph_source.as_bytes()),
    )?;
    if let Some(lock) = &loaded_lock
        && !options.allow_lock_update
        && lock != &expected_lock
    {
        return Err(
            "custom-os.lock is stale or does not match resolved module sources; run `custom-os module lock`"
                .into(),
        );
    }

    Ok(ModuleResolution {
        modules,
        graph,
        sources,
        expected_lock,
        loaded_lock,
    })
}

pub(crate) fn source_policy(
    configured: &ModuleSourcePolicy,
    offline: bool,
) -> Result<SourcePolicy, String> {
    let policy = SourcePolicy {
        allow_network: configured.allow_network && !offline,
        allow_local_git: configured.allow_local_git,
        allow_build_scripts: configured.allow_build_scripts,
        allow_generated_code: configured.allow_generated_code,
        allow_unsafe_code: configured.allow_unsafe_code,
        allow_proc_macros: configured.allow_proc_macros,
        allow_native_dependencies: configured.allow_native_dependencies,
        allow_unlocked_builds: configured.allow_unlocked_builds,
        allow_dirty_paths: configured.allow_dirty_paths,
        allowed_licenses: configured.allowed_licenses.clone(),
        denied_licenses: configured.denied_licenses.clone(),
        max_source_bytes: configured.max_source_bytes,
        max_source_files: configured.max_source_files,
    };
    policy.validate()?;
    Ok(policy)
}

pub(crate) fn inspect_install_source(
    project_root: &Path,
    source_specification: &str,
    configured_policy: &ModuleSourcePolicy,
    offline: bool,
) -> Result<InspectedInstallSource, String> {
    let project_root = canonical_directory(project_root, "project")?;
    let policy = source_policy(configured_policy, offline)?;
    match parse_install_source(source_specification)? {
        InstallSource::BuiltIn(name) => Ok(InspectedInstallSource::BuiltIn(name)),
        InstallSource::Path(source) => {
            let source = resolve_path_source(&project_root, &source, &policy)?;
            let manifest_path = source.root.join("custom-os-module.toml");
            let manifest = load_external_manifest_source(&manifest_path)?;
            let package = inspect_external_package(&source.root, &manifest, &policy)?;
            let resolved = ResolvedModuleSource {
                source_root: source.root,
                crate_root: package.root,
                locked_source: LockedModuleSource::Path {
                    path: source.lock_path.clone(),
                },
                manifest_hash: hash_file(&manifest_path)?,
                content_hash: source.digest.sha256,
                external: true,
            };
            Ok(InspectedInstallSource::External {
                manifest: Box::new(manifest),
                canonical_source: canonical_path_source(&source.lock_path)?,
                resolved,
            })
        }
        InstallSource::Git(source) => {
            let cache = ModuleCache::from_environment()?;
            let commit = cache.resolve_commit(&source, &policy)?;
            let (source_root, digest) = cache.materialize_git(&source, &commit, None, &policy)?;
            let manifest_path = source_root.join("custom-os-module.toml");
            let manifest = load_external_manifest_source(&manifest_path)?;
            let package = inspect_external_package(&source_root, &manifest, &policy)?;
            let resolved = ResolvedModuleSource {
                source_root,
                crate_root: package.root,
                locked_source: locked_git_source(&source, commit),
                manifest_hash: hash_file(&manifest_path)?,
                content_hash: digest.sha256,
                external: true,
            };
            Ok(InspectedInstallSource::External {
                manifest: Box::new(manifest),
                canonical_source: canonical_git_source(&source)?,
                resolved,
            })
        }
    }
}

fn load_optional_lock(path: &Path, allow_rewrite: bool) -> Result<Option<ModuleLock>, String> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => Err(format!(
            "module lock {} must be a regular non-symlink file",
            path.display()
        )),
        Ok(_) if allow_rewrite => {
            let source = fs::read_to_string(path)
                .map_err(|error| format!("cannot read module lock {}: {error}", path.display()))?;
            let lock: ModuleLock = toml::from_str(&source)
                .map_err(|error| format!("invalid module lock {}: {error}", path.display()))?;
            lock.validate()?;
            Ok(Some(lock))
        }
        Ok(_) => ModuleLock::load(path).map(Some),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!(
            "cannot inspect module lock {}: {error}",
            path.display()
        )),
    }
}

fn load_external_manifest_source(path: &Path) -> Result<ModuleManifest, String> {
    let manifest = ModuleManifest::load(path).map_err(|error| error.to_string())?;
    if manifest.schema_version != MODULE_MANIFEST_SCHEMA_VERSION {
        return Err(format!(
            "external module `{}` must use manifest schema {MODULE_MANIFEST_SCHEMA_VERSION}",
            manifest.name
        ));
    }
    Ok(manifest)
}

fn load_external_manifest(name: &str, path: &Path) -> Result<ModuleManifest, String> {
    let manifest = load_external_manifest_source(path)?;
    if manifest.name != name {
        return Err(format!(
            "source declared as module `{name}` contains manifest for `{}`",
            manifest.name
        ));
    }
    Ok(manifest)
}

fn canonical_path_source(path: &Path) -> Result<String, String> {
    let source = path
        .to_str()
        .ok_or_else(|| "module source path is not portable UTF-8".to_owned())?;
    if source.starts_with('.') || source.contains(['/', '\\']) {
        Ok(source.to_owned())
    } else {
        Ok(format!("./{source}"))
    }
}

fn canonical_git_source(source: &GitSource) -> Result<String, String> {
    let mut parameters = Vec::new();
    match &source.selector {
        GitSelector::Head => {}
        GitSelector::Revision(revision) => parameters.push(format!("rev={revision}")),
        GitSelector::Tag(tag) => parameters.push(format!("tag={tag}")),
        GitSelector::Branch(branch) => parameters.push(format!("branch={branch}")),
    }
    if let Some(subdirectory) = &source.subdirectory {
        let subdirectory = subdirectory
            .to_str()
            .ok_or_else(|| "Git package subdirectory must be portable UTF-8".to_owned())?;
        parameters.push(format!("subdir={subdirectory}"));
    }
    let mut specification = format!("git+{}", source.repository);
    if !parameters.is_empty() {
        specification.push('?');
        specification.push_str(&parameters.join("&"));
    }
    Ok(specification)
}

fn inspect_external_package(
    source_root: &Path,
    manifest: &ModuleManifest,
    policy: &SourcePolicy,
) -> Result<custom_os_module_package::ValidatedPackage, String> {
    let contract = PackageContract {
        package: manifest.implementation.package.clone(),
        version: manifest.version.clone(),
        license: manifest.package.license.clone(),
        repository: manifest.package.repository.clone(),
        crate_path: manifest.crate_path.clone(),
        unsafe_allowed: manifest.implementation.unsafe_allowed,
        build_rs: manifest.implementation.build_rs,
        generated_code: manifest.implementation.generated_code,
    };
    inspect_package(source_root, &contract, policy)
        .map_err(|error| format!("module `{}` package is invalid: {error}", manifest.name))
}

fn locked_git_source(source: &GitSource, commit: String) -> LockedModuleSource {
    LockedModuleSource::Git {
        repository: source.repository.clone(),
        commit,
        subdirectory: source.subdirectory.clone(),
    }
}

fn locked_module<'a>(lock: &'a ModuleLock, name: &str) -> Option<&'a LockedModule> {
    lock.modules.iter().find(|module| module.name == name)
}

fn resolve_local_module_source(
    project_root: &Path,
    framework_root: &Path,
    framework: &LockedFramework,
    loaded: &custom_os_config::LoadedModule,
) -> Result<ResolvedModuleSource, String> {
    let source_root = canonical_directory(loaded.module_dir(), "module source")?;
    let framework_modules = framework_root.join("modules");
    let (locked_source, external, built_in) = if source_root.starts_with(&framework_modules) {
        (
            LockedModuleSource::BuiltIn {
                framework_revision: framework.revision.clone(),
            },
            false,
            true,
        )
    } else if source_root.starts_with(project_root) {
        let relative = source_root.strip_prefix(project_root).map_err(|_| {
            format!(
                "project module source {} escaped project root",
                source_root.display()
            )
        })?;
        if relative.as_os_str().is_empty() {
            return Err("the project root cannot also be a module source".into());
        }
        (
            LockedModuleSource::Path {
                path: relative.to_path_buf(),
            },
            false,
            false,
        )
    } else {
        return Err(format!(
            "module `{}` is outside the framework, project, and declared external sources",
            loaded.manifest.name
        ));
    };
    let crate_root = resolve_crate_root(framework_root, &source_root, &loaded.manifest, built_in)?;
    let digest = hash_tree(&source_root, &SourcePolicy::default())?;
    Ok(ResolvedModuleSource {
        source_root,
        crate_root,
        locked_source,
        manifest_hash: hash_file(&loaded.manifest_path)?,
        content_hash: digest.sha256,
        external,
    })
}

fn resolve_crate_root(
    framework_root: &Path,
    source_root: &Path,
    manifest: &ModuleManifest,
    built_in: bool,
) -> Result<PathBuf, String> {
    let candidate = if built_in {
        framework_root.join(&manifest.crate_path)
    } else {
        source_root.join(&manifest.crate_path)
    };
    canonical_directory(&candidate, &format!("module `{}` crate", manifest.name))
}

fn framework_identity(framework_root: &Path) -> Result<LockedFramework, String> {
    let revision = git_output(
        framework_root,
        &["rev-parse", "--verify", "HEAD"],
        "framework revision",
    )?;
    if revision.len() != 40
        || !revision
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(
            "framework revision must be a lowercase full 40-character Git commit ID".into(),
        );
    }
    let tree = git_output(
        framework_root,
        &["rev-parse", "--verify", "HEAD^{tree}"],
        "framework tree",
    )?;
    let mut hasher = Sha256::new();
    hasher.update(b"custom-os-framework-tree-v1\0");
    hasher.update(tree.as_bytes());
    Ok(LockedFramework {
        version: FRAMEWORK_API_VERSION.into(),
        repository: FRAMEWORK_REPOSITORY.into(),
        revision,
        content_hash: format!("{:x}", hasher.finalize()),
    })
}

fn git_output(root: &Path, arguments: &[&str], label: &str) -> Result<String, String> {
    let output = Command::new("git")
        .args(arguments)
        .current_dir(root)
        .output()
        .map_err(|error| format!("cannot inspect {label}: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "cannot inspect {label} in {}: {}",
            root.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    String::from_utf8(output.stdout)
        .map(|value| value.trim().to_owned())
        .map_err(|_| format!("{label} is not UTF-8"))
}

fn build_lock(
    config: &OsConfig,
    graph: &ResolvedGraph,
    sources: &BTreeMap<String, ResolvedModuleSource>,
    framework: LockedFramework,
    config_hash: String,
    graph_hash: String,
) -> Result<ModuleLock, String> {
    let mut modules = Vec::new();
    for (name, manifest) in graph.modules() {
        let source = sources
            .get(name)
            .ok_or_else(|| format!("resolved source metadata is missing for module `{name}`"))?;
        let mut dependencies = BTreeMap::new();
        for edge in graph.edges().iter().filter(|edge| edge.to == name) {
            let (requirement, optional) = match &edge.kind {
                GraphEdgeKind::Dependency => (
                    manifest
                        .dependency_requirements
                        .get(&edge.from)
                        .map_or("*", String::as_str),
                    false,
                ),
                GraphEdgeKind::OptionalDependency => (
                    manifest
                        .optional_dependency_requirements
                        .get(&edge.from)
                        .map_or("*", String::as_str),
                    true,
                ),
                GraphEdgeKind::Capability { .. } => continue,
            };
            dependencies.insert(
                edge.from.clone(),
                LockedDependency {
                    name: edge.from.clone(),
                    requirement: requirement.to_owned(),
                    optional,
                },
            );
        }
        let features = manifest
            .implementation
            .features
            .iter()
            .chain(config.modules.features.get(name).into_iter().flatten())
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let mut capabilities_provided = manifest.provides.clone();
        capabilities_provided.sort();
        let mut capabilities_required = manifest.requires.clone();
        capabilities_required.sort();
        let license = if manifest.package.license.is_empty() {
            match source.locked_source {
                LockedModuleSource::BuiltIn { .. } => "MIT".to_owned(),
                LockedModuleSource::Path { .. } => "NOASSERTION".to_owned(),
                LockedModuleSource::Git { .. } => {
                    return Err(format!("external module `{name}` has no license metadata"));
                }
            }
        } else {
            manifest.package.license.clone()
        };
        modules.push(LockedModule {
            name: name.to_owned(),
            version: manifest.version.clone(),
            package: manifest.implementation.package.clone(),
            registration: manifest.implementation.registration.clone(),
            source: source.locked_source.clone(),
            manifest_hash: source.manifest_hash.clone(),
            content_hash: source.content_hash.clone(),
            license,
            initialization_phase: manifest.init_phase.to_string(),
            dependencies: dependencies.into_values().collect(),
            capabilities_provided,
            capabilities_required,
            features,
        });
    }
    modules.sort_by(|left, right| left.name.cmp(&right.name));
    let lock = ModuleLock {
        schema: LOCK_SCHEMA_VERSION,
        framework,
        sdk_api: MODULE_SDK_API_VERSION.into(),
        module_manifest_schema: MODULE_MANIFEST_SCHEMA_VERSION,
        rust_toolchain: MODULE_SDK_RUST_TOOLCHAIN.into(),
        target: TARGET.into(),
        boot_mode: BOOT_MODE.into(),
        profile: config.profile.name.clone(),
        config_hash,
        graph_hash,
        initialization_order: graph.init_order().to_vec(),
        modules,
    };
    lock.validate()?;
    Ok(lock)
}

fn canonical_directory(path: &Path, label: &str) -> Result<PathBuf, String> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| format!("cannot inspect {label} {}: {error}", path.display()))?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(format!(
            "{label} {} must be a non-symlink directory",
            path.display()
        ));
    }
    path.canonicalize()
        .map_err(|error| format!("cannot resolve {label} {}: {error}", path.display()))
}

fn hash_bytes(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::{Project, ProjectLoadOptions};

    struct ExternalFixture {
        _temporary: tempfile::TempDir,
        project: PathBuf,
        module: PathBuf,
    }

    impl ExternalFixture {
        fn new() -> Self {
            let temporary = tempfile::tempdir().unwrap();
            let project = temporary.path().join("project");
            let module = temporary.path().join("greeting");
            fs::create_dir(&project).unwrap();
            fs::create_dir_all(module.join("src")).unwrap();
            fs::write(project.join("custom-os.toml"), project_config()).unwrap();
            fs::write(module.join("Cargo.toml"), package_manifest()).unwrap();
            fs::write(
                module.join("custom-os-module.toml"),
                external_manifest("greeting", false),
            )
            .unwrap();
            fs::write(
                module.join("src/lib.rs"),
                "#![no_std]\n#![forbid(unsafe_code)]\npub const READY: bool = true;\n",
            )
            .unwrap();
            Self {
                _temporary: temporary,
                project,
                module,
            }
        }

        fn resolve_for_lock(&self) -> Project {
            Project::load_with_options(
                &self.project,
                &ProjectLoadOptions {
                    allow_lock_update: true,
                    ..ProjectLoadOptions::default()
                },
            )
            .unwrap()
        }

        fn write_lock(&self) -> String {
            let project = self.resolve_for_lock();
            let source = project
                .expected_lock
                .as_ref()
                .unwrap()
                .to_toml_string()
                .unwrap();
            fs::write(self.project.join(LOCK_FILE), &source).unwrap();
            source
        }
    }

    #[test]
    fn path_external_requires_lock_and_resolves_deterministically() {
        let fixture = ExternalFixture::new();
        let error = Project::load(&fixture.project).unwrap_err();
        assert!(error.contains("custom-os.lock is required"), "{error}");

        let first = fixture.write_lock();
        let verified = Project::load(&fixture.project).unwrap();
        assert_eq!(verified.loaded_lock, verified.expected_lock);
        assert!(verified.resolved_sources["greeting"].external);
        assert_eq!(
            verified.resolved_sources["greeting"].locked_source,
            LockedModuleSource::Path {
                path: PathBuf::from("../greeting")
            }
        );

        let second = verified
            .expected_lock
            .as_ref()
            .unwrap()
            .to_toml_string()
            .unwrap();
        assert_eq!(first, second);
    }

    #[test]
    fn rejects_source_configuration_and_lock_tampering() {
        let source_fixture = ExternalFixture::new();
        source_fixture.write_lock();
        fs::write(
            source_fixture.module.join("src/lib.rs"),
            "#![no_std]\n#![forbid(unsafe_code)]\npub const READY: bool = false;\n",
        )
        .unwrap();
        let error = Project::load(&source_fixture.project).unwrap_err();
        assert!(
            error.contains("stale") || error.contains("does not match"),
            "{error}"
        );

        let config_fixture = ExternalFixture::new();
        config_fixture.write_lock();
        let config_path = config_fixture.project.join("custom-os.toml");
        let source = fs::read_to_string(&config_path).unwrap();
        fs::write(
            &config_path,
            source.replace("vendor = \"example\"", "vendor = \"changed\""),
        )
        .unwrap();
        let error = Project::load(&config_fixture.project).unwrap_err();
        assert!(error.contains("active configuration"), "{error}");

        let lock_fixture = ExternalFixture::new();
        lock_fixture.write_lock();
        let lock_path = lock_fixture.project.join(LOCK_FILE);
        let mut lock = ModuleLock::load(&lock_path).unwrap();
        lock.graph_hash = "a".repeat(64);
        fs::write(&lock_path, lock.to_toml_string().unwrap()).unwrap();
        let error = Project::load(&lock_fixture.project).unwrap_err();
        assert!(
            error.contains("stale") || error.contains("does not match"),
            "{error}"
        );
    }

    #[test]
    fn rejects_external_manifest_name_and_policy_mismatches() {
        let name_fixture = ExternalFixture::new();
        fs::write(
            name_fixture.module.join("custom-os-module.toml"),
            external_manifest("other", false),
        )
        .unwrap();
        let error = Project::load_with_options(
            &name_fixture.project,
            &ProjectLoadOptions {
                allow_lock_update: true,
                ..ProjectLoadOptions::default()
            },
        )
        .unwrap_err();
        assert!(error.contains("declared as module `greeting`"), "{error}");

        let policy_fixture = ExternalFixture::new();
        fs::write(
            policy_fixture.module.join("custom-os-module.toml"),
            external_manifest("greeting", true),
        )
        .unwrap();
        fs::write(
            policy_fixture.module.join("src/lib.rs"),
            "#![no_std]\npub unsafe fn initialize() {}\n",
        )
        .unwrap();
        let error = Project::load_with_options(
            &policy_fixture.project,
            &ProjectLoadOptions {
                allow_lock_update: true,
                ..ProjectLoadOptions::default()
            },
        )
        .unwrap_err();
        assert!(error.contains("allow_unsafe_code"), "{error}");
    }

    #[test]
    fn rejects_absolute_external_paths_as_nonportable() {
        let fixture = ExternalFixture::new();
        let absolute = fixture.module.to_str().unwrap().replace('\\', "\\\\");
        fs::write(
            fixture.project.join("custom-os.toml"),
            project_config().replace("../greeting", &absolute),
        )
        .unwrap();

        let error = Project::load_with_options(
            &fixture.project,
            &ProjectLoadOptions {
                allow_lock_update: true,
                ..ProjectLoadOptions::default()
            },
        )
        .unwrap_err();
        assert!(error.contains("project-relative path"), "{error}");
    }

    #[test]
    fn project_crate_paths_do_not_fall_back_to_framework_paths() {
        let temporary = tempfile::tempdir().unwrap();
        let source_root = temporary.path().join("source");
        fs::create_dir_all(source_root.join("modules/serial")).unwrap();
        let framework_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .unwrap();
        let manifest =
            ModuleManifest::load(framework_root.join("modules/serial/module.toml")).unwrap();

        let project_crate =
            resolve_crate_root(&framework_root, &source_root, &manifest, false).unwrap();
        assert_eq!(project_crate, source_root.join("modules/serial"));

        let built_in_crate =
            resolve_crate_root(&framework_root, &source_root, &manifest, true).unwrap();
        assert_eq!(built_in_crate, framework_root.join("modules/serial"));
    }

    #[test]
    fn install_sources_are_serialized_canonically() {
        assert_eq!(
            canonical_path_source(Path::new("greeting")).unwrap(),
            "./greeting"
        );
        assert_eq!(
            canonical_path_source(Path::new("../greeting")).unwrap(),
            "../greeting"
        );

        let InstallSource::Git(source) = parse_install_source(
            "git+https://EXAMPLE.com/team/greeting.git?subdir=module&branch=stable",
        )
        .unwrap() else {
            panic!("expected Git source");
        };
        assert_eq!(
            canonical_git_source(&source).unwrap(),
            "git+https://example.com/team/greeting?branch=stable&subdir=module"
        );
    }

    fn project_config() -> &'static str {
        r#"schema = 2

[os]
name = "External Test"
version = "0.1.0"
vendor = "example"

[target]
architecture = "x86_64"
boot = "uefi"

[profile]
name = "minimal"

[modules]
enabled = ["serial", "logger", "memory", "console", "greeting"]

[modules.sources]
greeting = "../greeting"
"#
    }

    fn package_manifest() -> &'static str {
        r#"[package]
name = "custom-os-module-greeting"
version = "0.1.0"
edition = "2024"
license = "MIT"
repository = "https://example.com/custom-os-module-greeting"
publish = false

[dependencies]
custom-os-module-sdk = "=0.2.0"
"#
    }

    fn external_manifest(name: &str, unsafe_allowed: bool) -> String {
        format!(
            r#"schema_version = 2

[package]
display_name = "Greeting Module"
authors = ["Example Author"]
publisher = "example"
license = "MIT"
repository = "https://example.com/custom-os-module-greeting"
documentation = "https://example.com/custom-os-module-greeting#readme"
keywords = ["example"]

[compatibility]
framework = "^0.2.0"
sdk = "^1.0.0"
architectures = ["x86_64"]
boot_modes = ["uefi"]
rust_toolchain = "nightly-2026-07-20"

[module]
name = "{name}"
version = "0.1.0"
description = "External test module"
kind = "diagnostics"
phase = "runtime-ready"
dependencies = {{}}
optional_dependencies = {{}}
provides = []
exclusive_provides = []
requires = []
commands = []
features = {{}}
conflicts = []

[build]
crate_path = "."
package = "custom-os-module-greeting"
registration = "custom_os_module_greeting::REGISTRATION"
no_std = true
unsafe_allowed = {unsafe_allowed}
default_features = false
features = []
target_features = []
build_rs = false
generated_code = false

[config_schema]
"#
        )
    }
}
