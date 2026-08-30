use std::fmt::Write as _;
use std::path::Path;

use custom_os_module_package::LockedModuleSource;
use serde_json::json;

use crate::cli::GraphFormat;
use crate::project::{Project, ProjectLoadOptions};

pub fn execute(root: &Path, format: GraphFormat) -> Result<(), String> {
    let project = Project::load_with_options(
        root,
        &ProjectLoadOptions {
            allow_lock_update: true,
            ..ProjectLoadOptions::default()
        },
    )?;
    let output = match format {
        GraphFormat::Text => render_text(&project)?,
        GraphFormat::Json => render_json(&project)?,
        GraphFormat::Dot => render_dot(&project)?,
    };
    print!("{output}");
    if !output.ends_with('\n') {
        println!();
    }
    Ok(())
}

fn render_text(project: &Project) -> Result<String, String> {
    let mut output = String::from("Initialization order:\n");
    for (index, name) in project.graph.init_order().iter().enumerate() {
        let manifest = project
            .graph
            .manifest(name)
            .ok_or_else(|| format!("resolved module `{name}` is absent from the graph"))?;
        let source = source_identity(project, name)?;
        let _ = writeln!(
            output,
            "{}. {} {} ({}; {}; framework {}; SDK {})",
            index + 1,
            name,
            manifest.version,
            manifest.init_phase,
            source_label(source),
            manifest.compatibility.framework,
            manifest.compatibility.sdk,
        );
    }
    output.push_str("Edges:\n");
    for edge in project.graph.edges() {
        let _ = writeln!(
            output,
            "- {} -> {} [{}]",
            edge.from,
            edge.to,
            edge_kind_label(&edge.kind),
        );
    }
    Ok(output)
}

fn render_json(project: &Project) -> Result<String, String> {
    let modules = project
        .graph
        .init_order()
        .iter()
        .map(|name| {
            let manifest = project
                .graph
                .manifest(name)
                .ok_or_else(|| format!("resolved module `{name}` is absent from the graph"))?;
            let resolved = resolved_source(project, name)?;
            Ok(json!({
                "name": name,
                "version": manifest.version,
                "description": manifest.description,
                "kind": manifest.kind,
                "initialization_phase": manifest.init_phase,
                "source": resolved.locked_source,
                "external": resolved.external,
                "framework_requirement": manifest.compatibility.framework,
                "sdk_requirement": manifest.compatibility.sdk,
                "dependencies": manifest.dependency_requirements,
                "optional_dependencies": manifest.optional_dependency_requirements,
                "capabilities_provided": manifest.provides,
                "capabilities_required": manifest.requires,
                "shell_commands": manifest.shell_commands,
                "reasons": project.graph.explain(name).unwrap_or(&[]),
            }))
        })
        .collect::<Result<Vec<_>, String>>()?;
    serde_json::to_string_pretty(&json!({
        "schema": 2,
        "profile": project.config.profile.name,
        "modules": modules,
        "edges": project.graph.edges(),
        "initialization_order": project.graph.init_order(),
    }))
    .map(|source| source + "\n")
    .map_err(|error| format!("cannot serialize module graph: {error}"))
}

fn render_dot(project: &Project) -> Result<String, String> {
    let mut output = String::from("digraph custom_os_modules {\n  rankdir=LR;\n");
    for name in project.graph.init_order() {
        let manifest = project
            .graph
            .manifest(name)
            .ok_or_else(|| format!("resolved module `{name}` is absent from the graph"))?;
        let source = source_label(source_identity(project, name)?);
        let _ = writeln!(
            output,
            "  \"{}\" [label=\"{}\\n{}\\n{}\\n{}\"];",
            dot_escape(name),
            dot_escape(name),
            dot_escape(&manifest.version),
            dot_escape(&manifest.init_phase.to_string()),
            dot_escape(&source),
        );
    }
    for edge in project.graph.edges() {
        let _ = writeln!(
            output,
            "  \"{}\" -> \"{}\" [label=\"{}\"];",
            dot_escape(&edge.from),
            dot_escape(&edge.to),
            dot_escape(edge_kind_label(&edge.kind)),
        );
    }
    output.push_str("}\n");
    Ok(output)
}

fn resolved_source<'a>(
    project: &'a Project,
    name: &str,
) -> Result<&'a crate::module_resolution::ResolvedModuleSource, String> {
    project
        .resolved_sources
        .get(name)
        .ok_or_else(|| format!("resolved source identity is missing for module `{name}`"))
}

fn source_identity<'a>(project: &'a Project, name: &str) -> Result<&'a LockedModuleSource, String> {
    resolved_source(project, name).map(|source| &source.locked_source)
}

fn source_label(source: &LockedModuleSource) -> String {
    match source {
        LockedModuleSource::BuiltIn { framework_revision } => {
            format!("built-in@{}", short_revision(framework_revision))
        }
        LockedModuleSource::Path { path } => format!("path:{}", path.display()),
        LockedModuleSource::Git {
            repository,
            commit,
            subdirectory,
        } => {
            let mut label = format!("git:{repository}@{}", short_revision(commit));
            if let Some(subdirectory) = subdirectory {
                label.push(':');
                label.push_str(&subdirectory.to_string_lossy());
            }
            label
        }
    }
}

fn short_revision(revision: &str) -> &str {
    revision.get(..12).unwrap_or(revision)
}

fn edge_kind_label(kind: &custom_os_config::GraphEdgeKind) -> &str {
    match kind {
        custom_os_config::GraphEdgeKind::Dependency => "dependency",
        custom_os_config::GraphEdgeKind::OptionalDependency => "optional-dependency",
        custom_os_config::GraphEdgeKind::Capability { capability } => capability,
    }
}

fn dot_escape(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

pub fn explain(root: &Path, module: &str) -> Result<(), String> {
    let project = Project::load(root)?;
    let explanation = project
        .graph
        .explain_text(module)
        .ok_or_else(|| format!("module `{module}` is not active"))?;
    print!("{explanation}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::NewArgs;

    fn fixture_project() -> (tempfile::TempDir, Project) {
        let temporary = tempfile::tempdir().unwrap();
        crate::commands::new::execute(
            temporary.path(),
            &NewArgs {
                name: "graph-fixture".into(),
                display_name: None,
                vendor: "custom-os-tests".into(),
                destination: Some(temporary.path().to_path_buf()),
            },
        )
        .unwrap();
        let project = Project::load_with_options(
            &temporary.path().join("graph-fixture"),
            &ProjectLoadOptions {
                allow_lock_update: true,
                ..ProjectLoadOptions::default()
            },
        )
        .unwrap();
        (temporary, project)
    }

    #[test]
    fn graph_formats_include_versions_sources_and_compatibility() {
        let (_temporary, project) = fixture_project();

        let text = render_text(&project).unwrap();
        assert!(text.contains("serial 0.2.0"));
        assert!(text.contains("built-in@"));
        assert!(text.contains("framework *; SDK *"));
        assert!(text.contains("shell.commands"));

        let json: serde_json::Value =
            serde_json::from_str(&render_json(&project).unwrap()).unwrap();
        let serial = json["modules"]
            .as_array()
            .unwrap()
            .iter()
            .find(|module| module["name"] == "serial")
            .unwrap();
        assert_eq!(serial["version"], "0.2.0");
        assert_eq!(serial["source"]["kind"], "built-in");
        assert_eq!(serial["external"], false);
        assert_eq!(serial["framework_requirement"], "*");

        let dot = render_dot(&project).unwrap();
        assert!(dot.contains("serial\\n0.2.0"));
        assert!(dot.contains("built-in@"));
    }

    #[test]
    fn git_source_labels_use_the_locked_commit_and_subdirectory() {
        let label = source_label(&LockedModuleSource::Git {
            repository: "https://example.com/owner/module".into(),
            commit: "0123456789abcdef0123456789abcdef01234567".into(),
            subdirectory: Some("module".into()),
        });
        assert_eq!(
            label,
            "git:https://example.com/owner/module@0123456789ab:module"
        );
    }
}
