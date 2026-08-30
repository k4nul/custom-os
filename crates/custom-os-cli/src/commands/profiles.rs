use std::collections::BTreeSet;
use std::path::Path;

use custom_os_config::OsConfig;

use crate::cli::ProfileCommand;
use crate::commands::io::write_atomic;
use crate::project::Project;

pub fn execute(root: &Path, command: ProfileCommand) -> Result<(), String> {
    match command {
        ProfileCommand::List => list(root),
        ProfileCommand::Use { profile } => select(root, &profile),
    }
}

fn list(root: &Path) -> Result<(), String> {
    let project = Project::load(root)?;
    for (name, profile) in project.profiles.iter() {
        let state = if name == project.config.profile.name {
            "active"
        } else {
            "available"
        };
        println!("{name:<12} {state:<9} {}", profile.description);
    }
    Ok(())
}

fn select(root: &Path, name: &str) -> Result<(), String> {
    let project = Project::load(root)?;
    let mut config = OsConfig::load(project.config_path()).map_err(|error| error.to_string())?;
    let old = project
        .profiles
        .resolve(&config.profile.name)
        .map_err(|error| error.to_string())?;
    let new = project
        .profiles
        .resolve(name)
        .map_err(|error| error.to_string())?;

    let old_modules = old.modules.iter().collect::<BTreeSet<_>>();
    let explicit_modules = config
        .modules
        .enabled
        .iter()
        .filter(|module| !old_modules.contains(module))
        .cloned()
        .collect::<Vec<_>>();
    let old_features = old.kernel_features.iter().collect::<BTreeSet<_>>();
    let explicit_features = config
        .kernel
        .features
        .iter()
        .filter(|feature| !old_features.contains(feature))
        .cloned()
        .collect::<Vec<_>>();

    let previous = config
        .modules
        .enabled
        .iter()
        .cloned()
        .collect::<BTreeSet<_>>();
    name.clone_into(&mut config.profile.name);
    config.modules.enabled = new.modules;
    append_unique(&mut config.modules.enabled, explicit_modules);
    config.kernel.features = new.kernel_features;
    append_unique(&mut config.kernel.features, explicit_features);
    config.validate().map_err(|error| error.to_string())?;
    project
        .modules
        .resolve_config(&config)
        .map_err(|error| error.to_string())?;

    let current = config
        .modules
        .enabled
        .iter()
        .cloned()
        .collect::<BTreeSet<_>>();
    let added = current.difference(&previous).cloned().collect::<Vec<_>>();
    let removed = previous.difference(&current).cloned().collect::<Vec<_>>();
    println!("profile change: {} -> {name}", old.name);
    println!("modules added: {}", display_change(&added));
    println!("modules removed: {}", display_change(&removed));

    write_atomic(
        &project.config_path(),
        &config.to_toml_string().map_err(|error| error.to_string())?,
    )?;
    Project::load(&project.root)?;
    println!("profile applied and dependency graph verified");
    Ok(())
}

fn append_unique<I>(target: &mut Vec<String>, values: I)
where
    I: IntoIterator<Item = String>,
{
    for value in values {
        if !target.contains(&value) {
            target.push(value);
        }
    }
}

fn display_change(values: &[String]) -> String {
    if values.is_empty() {
        "none".into()
    } else {
        values.join(", ")
    }
}
