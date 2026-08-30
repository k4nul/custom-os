use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::Command;

use custom_os_config::{ModuleManifest, validate_os_name};
use include_dir::{Dir, DirEntry, include_dir};

use crate::VERSION;
use crate::cli::NewArgs;
use crate::project::{Project, canonical_directory, framework_root};

static OS_TEMPLATE: Dir<'_> = include_dir!("$CARGO_MANIFEST_DIR/../../templates/os");
static MODULE_TEMPLATE: Dir<'_> = include_dir!("$CARGO_MANIFEST_DIR/../../templates/module");

pub fn execute(base: &Path, args: &NewArgs) -> Result<(), String> {
    validate_project_slug(&args.name)?;
    let display_name = args
        .display_name
        .clone()
        .unwrap_or_else(|| derive_display_name(&args.name));
    validate_os_name(&display_name).map_err(|error| error.to_string())?;
    validate_plain_text("vendor", &args.vendor)?;

    let base = args.destination.as_deref().unwrap_or(base);
    let base = canonical_directory(base, "destination")?;
    let target = base.join(&args.name);
    reject_new_target(&target)?;
    let staging = base.join(format!(
        ".{}.custom-os-new-{}",
        args.name,
        std::process::id()
    ));
    reject_new_target(&staging)?;
    fs::create_dir(&staging).map_err(|error| {
        format!(
            "cannot create staging directory {}: {error}",
            staging.display()
        )
    })?;

    let result = (|| {
        let framework = framework_root()?;
        let revision = git_revision(&framework);
        let replacements = BTreeMap::from([
            ("{{PROJECT_NAME}}", args.name.as_str()),
            ("{{DISPLAY_NAME}}", display_name.as_str()),
            ("{{VENDOR}}", args.vendor.as_str()),
            (
                "{{FRAMEWORK_ROOT}}",
                framework
                    .to_str()
                    .ok_or_else(|| "framework path must be valid UTF-8".to_owned())?,
            ),
            ("{{FRAMEWORK_VERSION}}", VERSION),
            ("{{FRAMEWORK_REVISION}}", revision.as_str()),
        ]);
        render_directory(&OS_TEMPLATE, &staging, &replacements)?;
        make_scripts_executable(&staging)?;
        Project::load(&staging)?.prepare_framework_link()?;
        fs::rename(&staging, &target).map_err(|error| {
            format!(
                "cannot finalize project {} from {}: {error}",
                target.display(),
                staging.display()
            )
        })
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&staging);
    }
    result?;

    println!("created OS project: {}", target.display());
    println!("next: custom-os --project {} doctor", target.display());
    Ok(())
}

pub fn scaffold_module(root: &Path, name: &str) -> Result<(), String> {
    validate_project_slug(name)?;
    let project = Project::load(root)?;
    if project.modules.contains(name) {
        return Err(format!("module {name} already exists"));
    }
    let target = project.root.join("modules").join(name);
    reject_new_target(&target)?;
    project.prepare_framework_link()?;
    let project_name = project
        .root
        .file_name()
        .and_then(|value| value.to_str())
        .ok_or_else(|| "project directory name must be valid UTF-8".to_owned())?;
    validate_project_slug(project_name)?;
    let module_crate_name = name.replace('-', "_");
    let replacements = BTreeMap::from([
        ("{{PROJECT_NAME}}", project_name),
        ("{{MODULE_NAME}}", name),
        ("{{MODULE_CRATE_NAME}}", module_crate_name.as_str()),
    ]);
    fs::create_dir_all(&target).map_err(|error| {
        format!(
            "cannot create module directory {}: {error}",
            target.display()
        )
    })?;
    let result = render_directory(&MODULE_TEMPLATE, &target, &replacements).and_then(|()| {
        ModuleManifest::load(target.join("module.toml"))
            .map(|_| ())
            .map_err(|error| error.to_string())
    });
    if let Err(error) = result {
        let _ = fs::remove_dir_all(&target);
        return Err(error);
    }
    println!("created module scaffold: {}", target.display());
    println!(
        "next: custom-os --project {} module add {name}",
        project.root.display()
    );
    Ok(())
}

fn render_directory(
    template: &Dir<'_>,
    target: &Path,
    replacements: &BTreeMap<&str, &str>,
) -> Result<(), String> {
    for entry in template.entries() {
        match entry {
            DirEntry::Dir(directory) => {
                let path = target.join(directory.path());
                fs::create_dir_all(&path)
                    .map_err(|error| format!("cannot create {}: {error}", path.display()))?;
                render_directory(directory, target, replacements)?;
            }
            DirEntry::File(file) => {
                let path = target.join(file.path());
                if let Some(parent) = path.parent() {
                    fs::create_dir_all(parent)
                        .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
                }
                let source = file
                    .contents_utf8()
                    .ok_or_else(|| format!("template {} is not UTF-8", file.path().display()))?;
                let rendered = render_text(source, replacements)?;
                fs::write(&path, rendered)
                    .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
            }
        }
    }
    Ok(())
}

fn render_text(source: &str, replacements: &BTreeMap<&str, &str>) -> Result<String, String> {
    let mut rendered = source.to_owned();
    for (token, value) in replacements {
        rendered = rendered.replace(token, value);
    }
    if rendered.contains("{{") || rendered.contains("}}") {
        return Err("template contains an unresolved replacement token".into());
    }
    Ok(rendered)
}

fn validate_project_slug(name: &str) -> Result<(), String> {
    if name.is_empty()
        || name.len() > 64
        || !name.as_bytes()[0].is_ascii_lowercase()
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    {
        return Err(
            "project and module names must start with a lowercase letter and contain only lowercase letters, numbers, and hyphens"
                .into(),
        );
    }
    Ok(())
}

fn validate_plain_text(label: &str, value: &str) -> Result<(), String> {
    if value.is_empty()
        || value.len() > 128
        || !value.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, ' ' | '-' | '_' | '.')
        })
    {
        return Err(format!(
            "{label} must contain only ASCII letters, numbers, spaces, hyphens, underscores, and periods"
        ));
    }
    Ok(())
}

fn derive_display_name(name: &str) -> String {
    name.split('-')
        .map(|word| {
            let mut characters = word.chars();
            characters.next().map_or_else(String::new, |first| {
                first.to_ascii_uppercase().to_string() + characters.as_str()
            })
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn reject_new_target(target: &Path) -> Result<(), String> {
    if fs::symlink_metadata(target).is_ok() {
        return Err(format!("target {} already exists", target.display()));
    }
    Ok(())
}

fn git_revision(framework: &Path) -> String {
    Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(framework)
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|revision| revision.trim().to_owned())
        .filter(|revision| !revision.is_empty())
        .unwrap_or_else(|| "unpublished".into())
}

#[cfg(unix)]
fn make_scripts_executable(root: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;

    for name in ["build.sh", "run.sh", "test.sh"] {
        let path = root.join("scripts").join(name);
        let mut permissions = fs::metadata(&path)
            .map_err(|error| format!("cannot inspect {}: {error}", path.display()))?
            .permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&path, permissions)
            .map_err(|error| format!("cannot set permissions on {}: {error}", path.display()))?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn make_scripts_executable(_root: &Path) -> Result<(), String> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derives_readable_display_name() {
        assert_eq!(derive_display_name("my-research-os"), "My Research Os");
    }

    #[test]
    fn rejects_unsafe_project_names() {
        for name in ["../escape", "Upper", "has space", "-leading"] {
            assert!(validate_project_slug(name).is_err(), "{name}");
        }
    }

    #[test]
    fn reports_unresolved_template_tokens() {
        let replacements = BTreeMap::from([("{{KNOWN}}", "value")]);
        assert!(render_text("{{UNKNOWN}}", &replacements).is_err());
    }
}
