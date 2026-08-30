use std::collections::BTreeSet;
use std::path::Path;

use custom_os_config::OsConfig;

use crate::cli::ModuleCommand;
use crate::commands::{
    io::write_atomic,
    new::{scaffold_external_module, scaffold_module},
};
use crate::project::Project;

pub fn execute(root: &Path, command: ModuleCommand) -> Result<(), String> {
    match command {
        ModuleCommand::List => list(root),
        ModuleCommand::Add { module } => add(root, &module),
        ModuleCommand::Remove { module } => remove(root, &module),
        ModuleCommand::New {
            name,
            external: false,
        } => scaffold_module(root, &name),
        ModuleCommand::New {
            name,
            external: true,
        } => scaffold_external_module(root, &name),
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

fn add(root: &Path, name: &str) -> Result<(), String> {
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
    write_atomic(
        &project.config_path(),
        &raw.to_toml_string().map_err(|error| error.to_string())?,
    )?;
    Project::load(&project.root)?;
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
    write_atomic(
        &project.config_path(),
        &raw.to_toml_string().map_err(|error| error.to_string())?,
    )?;
    Project::load(&project.root)?;
    println!("removed module: {name}");
    Ok(())
}
