use std::collections::BTreeSet;
use std::path::Path;

use custom_os_config::OsConfig;
use custom_os_module_package::{
    InstallSource, LockedModule, LockedModuleSource, ModuleLock, parse_install_source,
};

use crate::cli::ModuleCommand;
use crate::commands::{
    io::write_atomic,
    new::{scaffold_external_module, scaffold_module},
};
use crate::module_resolution::{InspectedInstallSource, inspect_install_source, lock_path};
use crate::project::{CONFIG_FILE, Project, ProjectLoadOptions, canonical_directory};

pub fn execute(root: &Path, command: ModuleCommand) -> Result<(), String> {
    match command {
        ModuleCommand::List => list(root),
        ModuleCommand::Graph(args) => super::graph::execute(root, args.format),
        ModuleCommand::Add { module } => add(root, &module),
        ModuleCommand::Install { source } => install(root, &source),
        ModuleCommand::Remove { module } => remove(root, &module),
        ModuleCommand::New {
            name,
            external: false,
        } => scaffold_module(root, &name),
        ModuleCommand::New {
            name,
            external: true,
        } => scaffold_external_module(root, &name),
        ModuleCommand::Lock => lock(root),
        ModuleCommand::Verify { name, all } => verify(root, name.as_deref(), all),
        ModuleCommand::Fetch { offline } => fetch(root, offline),
        ModuleCommand::Update { name } => update(root, name.as_deref()),
        ModuleCommand::Check { source, offline } => check(root, &source, offline),
        ModuleCommand::Test {
            source,
            offline,
            host_only,
            require_qemu,
        } => super::module_test::execute(root, &source, offline, host_only, require_qemu),
    }
}

fn list(root: &Path) -> Result<(), String> {
    let project = Project::load(root)?;
    for (name, loaded) in project.modules.iter() {
        let state = if project.graph.contains(name) {
            "enabled"
        } else {
            "available"
        };
        println!(
            "{name:<16} {state:<10} {:?} {}",
            loaded.manifest.kind, loaded.manifest.description
        );
    }
    Ok(())
}

fn install(root: &Path, source: &str) -> Result<(), String> {
    let root = canonical_directory(root, "project")?;
    let mut raw = load_raw_config(&root)?;
    let inspected = inspect_install_source(&root, source, &raw.modules.policy, false)
        .map_err(|error| format!("module source validation failed: {error}"))?;
    let name = inspected.name().to_owned();

    let baseline = Project::load_candidate(
        &root,
        &raw,
        &ProjectLoadOptions {
            allow_lock_update: true,
            ..ProjectLoadOptions::default()
        },
    )?;
    match &inspected {
        InspectedInstallSource::BuiltIn(_) => {
            if raw.modules.sources.contains_key(&name) {
                return Err(format!(
                    "module `{name}` already has an external source; install by source or remove it first"
                ));
            }
            if !baseline.modules.contains(&name) {
                return Err(format!("unknown built-in or project module: {name}"));
            }
        }
        InspectedInstallSource::External {
            canonical_source, ..
        } => {
            if let Some(existing) = raw.modules.sources.get(&name)
                && existing != canonical_source
            {
                return Err(format!(
                    "module `{name}` is already installed from `{existing}`; remove it before selecting `{canonical_source}`"
                ));
            }
            raw.modules
                .sources
                .insert(name.clone(), canonical_source.clone());
        }
    }

    if !baseline.graph.contains(&name) && !raw.modules.enabled.contains(&name) {
        raw.modules.enabled.push(name.clone());
    }
    raw.validate().map_err(|error| error.to_string())?;
    let mut candidate = Project::load_candidate(
        &root,
        &raw,
        &ProjectLoadOptions {
            allow_lock_update: true,
            ..ProjectLoadOptions::default()
        },
    )?;

    let previous = baseline
        .graph
        .modules()
        .map(|(module, _)| module.to_owned())
        .collect::<BTreeSet<_>>();
    let added = candidate
        .graph
        .init_order()
        .iter()
        .filter(|module| !previous.contains(*module))
        .cloned()
        .collect::<Vec<_>>();
    for module in &added {
        if !raw.modules.enabled.contains(module) {
            raw.modules.enabled.push(module.clone());
        }
    }
    if added.iter().any(|module| module != &name) {
        raw.validate().map_err(|error| error.to_string())?;
        candidate = Project::load_candidate(
            &root,
            &raw,
            &ProjectLoadOptions {
                allow_lock_update: true,
                ..ProjectLoadOptions::default()
            },
        )?;
    }
    persist_config_and_lock(&raw, &candidate)?;

    match inspected.canonical_source() {
        Some(source) => println!("installed module {name} from {source}"),
        None => println!("installed module {name} by name"),
    }
    if !added.is_empty() {
        println!("enabled modules: {}", added.join(", "));
    }
    Ok(())
}

fn lock(root: &Path) -> Result<(), String> {
    let project = Project::load_with_options(
        root,
        &ProjectLoadOptions {
            allow_lock_update: true,
            ..ProjectLoadOptions::default()
        },
    )?;
    write_expected_lock(&project)?;
    verify_written_lock(&project.root)?;
    println!("wrote {}", lock_path(&project.root).display());
    Ok(())
}

fn verify(root: &Path, name: Option<&str>, _all: bool) -> Result<(), String> {
    let project = Project::load_with_options(
        root,
        &ProjectLoadOptions {
            locked: true,
            ..ProjectLoadOptions::default()
        },
    )?;
    let loaded = project
        .loaded_lock
        .as_ref()
        .ok_or_else(|| format!("{} is required", lock_path(&project.root).display()))?;
    let expected = project
        .expected_lock
        .as_ref()
        .ok_or_else(|| "resolved module lock identity is unavailable".to_owned())?;
    if let Some(name) = name {
        let locked = locked_module(loaded, name)
            .ok_or_else(|| format!("module `{name}` is not present in custom-os.lock"))?;
        let resolved = locked_module(expected, name)
            .ok_or_else(|| format!("module `{name}` is not active in the resolved graph"))?;
        if locked != resolved {
            return Err(format!(
                "module `{name}` does not match its locked identity"
            ));
        }
        println!("verified module {name}: {}", locked.content_hash);
    } else {
        println!("verified {} locked modules", loaded.modules.len());
    }
    Ok(())
}

fn fetch(root: &Path, offline: bool) -> Result<(), String> {
    let project = Project::load_with_options(
        root,
        &ProjectLoadOptions {
            locked: true,
            offline,
            ..ProjectLoadOptions::default()
        },
    )?;
    let lock = project
        .loaded_lock
        .as_ref()
        .ok_or_else(|| format!("{} is required", lock_path(&project.root).display()))?;
    let fetched = lock
        .modules
        .iter()
        .filter(|module| matches!(module.source, LockedModuleSource::Git { .. }))
        .count();
    println!("verified {fetched} locked Git module cache entries");
    Ok(())
}

fn update(root: &Path, requested_name: Option<&str>) -> Result<(), String> {
    let root = canonical_directory(root, "project")?;
    let old_lock = ModuleLock::load(&lock_path(&root))?;
    let raw = load_raw_config(&root)?;
    let refresh_modules = selected_git_modules(&raw, requested_name)?;
    let project = Project::load_with_options(
        &root,
        &ProjectLoadOptions {
            allow_lock_update: true,
            refresh_modules: refresh_modules.clone(),
            ..ProjectLoadOptions::default()
        },
    )?;
    let new_lock = project
        .expected_lock
        .as_ref()
        .ok_or_else(|| "resolved module lock identity is unavailable".to_owned())?;

    for name in &refresh_modules {
        let old = locked_module(&old_lock, name)
            .ok_or_else(|| format!("module `{name}` is missing from the existing lock"))?;
        let new = locked_module(new_lock, name)
            .ok_or_else(|| format!("module `{name}` is missing from the resolved lock"))?;
        print_update_summary(old, new);
    }
    if old_lock.graph_hash != new_lock.graph_hash {
        println!(
            "dependency graph: {} -> {}",
            old_lock.graph_hash, new_lock.graph_hash
        );
    }
    write_expected_lock(&project)?;
    verify_written_lock(&root)?;
    println!("updated {} Git module selector(s)", refresh_modules.len());
    Ok(())
}

fn check(root: &Path, source: &str, offline: bool) -> Result<(), String> {
    let root = canonical_directory(root, "project")?;
    let raw = load_raw_config(&root)?;
    let inspected = inspect_install_source(&root, source, &raw.modules.policy, offline)
        .map_err(|error| format!("module source validation failed: {error}"))?;
    match &inspected {
        InspectedInstallSource::BuiltIn(name) => {
            let project = Project::load_candidate(
                &root,
                &raw,
                &ProjectLoadOptions {
                    allow_lock_update: true,
                    offline,
                    ..ProjectLoadOptions::default()
                },
            )?;
            let loaded = project
                .modules
                .get(name)
                .ok_or_else(|| format!("unknown built-in or project module: {name}"))?;
            println!(
                "module {name} {} ({:?}) is valid",
                loaded.manifest.version, loaded.manifest.kind
            );
        }
        InspectedInstallSource::External {
            manifest,
            canonical_source,
            resolved,
        } => {
            println!(
                "module {} {} ({:?}) is valid",
                manifest.name, manifest.version, manifest.kind
            );
            println!("source: {canonical_source}");
            println!("content: {}", resolved.content_hash);
        }
    }
    Ok(())
}

fn add(root: &Path, name: &str) -> Result<(), String> {
    if !matches!(parse_install_source(name)?, InstallSource::BuiltIn(_)) {
        return Err(
            "module add accepts only a built-in or project-local module name; use `module install <source>` for path and Git sources"
                .into(),
        );
    }
    let project = Project::load(root)?;
    if !project.modules.contains(name) {
        return Err(format!("unknown module: {name}"));
    }
    if project.graph.contains(name) {
        println!("module {name} is already active");
        return Ok(());
    }

    let mut raw = OsConfig::load(project.config_path()).map_err(|error| error.to_string())?;
    raw.modules.enabled.push(name.to_owned());
    raw.validate().map_err(|error| error.to_string())?;
    let merged = raw
        .with_resolved_profile(&project.profiles)
        .map_err(|error| error.to_string())?;
    let candidate = project
        .modules
        .resolve(&merged.modules.enabled)
        .map_err(|error| error.to_string())?;

    let previous = project
        .graph
        .modules()
        .map(|(module, _)| module.to_owned())
        .collect::<BTreeSet<_>>();
    let added = candidate
        .init_order()
        .iter()
        .filter(|module| !previous.contains(*module))
        .cloned()
        .collect::<Vec<_>>();
    for module in &added {
        if !raw.modules.enabled.contains(module) {
            raw.modules.enabled.push(module.clone());
        }
    }
    let final_config = raw
        .with_resolved_profile(&project.profiles)
        .map_err(|error| error.to_string())?;
    project
        .modules
        .resolve_config(&final_config)
        .map_err(|error| error.to_string())?;
    if project.loaded_lock.is_some() {
        let candidate = Project::load_candidate(
            &project.root,
            &raw,
            &ProjectLoadOptions {
                allow_lock_update: true,
                ..ProjectLoadOptions::default()
            },
        )?;
        persist_config_and_lock(&raw, &candidate)?;
    } else {
        write_atomic(
            &project.config_path(),
            &raw.to_toml_string().map_err(|error| error.to_string())?,
        )?;
        Project::load(&project.root)?;
    }
    println!("enabled modules: {}", added.join(", "));
    Ok(())
}

fn remove(root: &Path, name: &str) -> Result<(), String> {
    let project = Project::load(root)?;
    if !project.graph.contains(name) {
        return Err(format!("module {name} is not active"));
    }
    let mut raw = OsConfig::load(project.config_path()).map_err(|error| error.to_string())?;
    if !raw.modules.enabled.iter().any(|module| module == name) {
        return Err(format!(
            "module {name} is supplied by profile {}; select another profile before removing it",
            raw.profile.name
        ));
    }
    raw.modules.enabled.retain(|module| module != name);
    raw.modules.sources.remove(name);
    raw.validate().map_err(|error| error.to_string())?;
    let merged = raw
        .with_resolved_profile(&project.profiles)
        .map_err(|error| error.to_string())?;
    let candidate = project
        .modules
        .resolve_config(&merged)
        .map_err(|error| error.to_string())?;
    if candidate.contains(name) {
        let explanation = candidate
            .explain_text(name)
            .unwrap_or_else(|| "it is still required".into());
        return Err(format!("cannot remove module {name}: {explanation}"));
    }
    if project.loaded_lock.is_some() {
        let candidate = Project::load_candidate(
            &project.root,
            &raw,
            &ProjectLoadOptions {
                allow_lock_update: true,
                ..ProjectLoadOptions::default()
            },
        )?;
        persist_config_and_lock(&raw, &candidate)?;
    } else {
        write_atomic(
            &project.config_path(),
            &raw.to_toml_string().map_err(|error| error.to_string())?,
        )?;
        Project::load(&project.root)?;
    }
    println!("removed module: {name}");
    Ok(())
}

fn load_raw_config(root: &Path) -> Result<OsConfig, String> {
    OsConfig::load(root.join(CONFIG_FILE)).map_err(|error| error.to_string())
}

fn persist_config_and_lock(raw: &OsConfig, candidate: &Project) -> Result<(), String> {
    let config = raw.to_toml_string().map_err(|error| error.to_string())?;
    let lock = expected_lock_source(candidate)?;
    write_atomic(&candidate.config_path(), &config)?;
    write_atomic(&lock_path(&candidate.root), &lock)?;
    verify_written_lock(&candidate.root)
}

fn write_expected_lock(project: &Project) -> Result<(), String> {
    let source = expected_lock_source(project)?;
    write_atomic(&lock_path(&project.root), &source)?;
    ModuleLock::load(&lock_path(&project.root)).map(|_| ())
}

fn expected_lock_source(project: &Project) -> Result<String, String> {
    project
        .expected_lock
        .as_ref()
        .ok_or_else(|| "resolved module lock identity is unavailable".to_owned())?
        .to_toml_string()
}

fn verify_written_lock(root: &Path) -> Result<(), String> {
    let verified = Project::load_with_options(
        root,
        &ProjectLoadOptions {
            locked: true,
            ..ProjectLoadOptions::default()
        },
    )?;
    if verified.loaded_lock != verified.expected_lock {
        return Err("written module lock does not match the resolved project".into());
    }
    Ok(())
}

fn locked_module<'a>(lock: &'a ModuleLock, name: &str) -> Option<&'a LockedModule> {
    lock.modules.iter().find(|module| module.name == name)
}

fn selected_git_modules(
    config: &OsConfig,
    requested_name: Option<&str>,
) -> Result<BTreeSet<String>, String> {
    if let Some(name) = requested_name {
        let source = config
            .modules
            .sources
            .get(name)
            .ok_or_else(|| format!("module `{name}` has no installed external source"))?;
        if !matches!(parse_install_source(source)?, InstallSource::Git(_)) {
            return Err(format!(
                "module `{name}` is not a Git source and cannot be updated"
            ));
        }
        return Ok(BTreeSet::from([name.to_owned()]));
    }

    let modules = config
        .modules
        .sources
        .iter()
        .map(|(name, source)| parse_install_source(source).map(|source| (name, source)))
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .filter_map(|(name, source)| matches!(source, InstallSource::Git(_)).then(|| name.clone()))
        .collect::<BTreeSet<_>>();
    if modules.is_empty() {
        return Err("the project has no installed Git modules to update".into());
    }
    Ok(modules)
}

fn print_update_summary(old: &LockedModule, new: &LockedModule) {
    let old_commit = match &old.source {
        LockedModuleSource::Git { commit, .. } => commit.as_str(),
        _ => "<not-git>",
    };
    let new_commit = match &new.source {
        LockedModuleSource::Git { commit, .. } => commit.as_str(),
        _ => "<not-git>",
    };
    println!("module {}:", old.name);
    println!("  version: {} -> {}", old.version, new.version);
    println!("  commit: {old_commit} -> {new_commit}");
    println!("  content: {} -> {}", old.content_hash, new.content_hash);
    if old.dependencies != new.dependencies {
        println!("  dependency graph inputs changed");
    }
    if old.capabilities_provided != new.capabilities_provided
        || old.capabilities_required != new.capabilities_required
    {
        println!("  capability contract changed");
    }
    if old.license != new.license {
        println!("  license: {} -> {}", old.license, new.license);
    }
    if old == new {
        println!("  identity unchanged");
    } else {
        println!("  warning: review this identity change before committing custom-os.lock");
    }
}
