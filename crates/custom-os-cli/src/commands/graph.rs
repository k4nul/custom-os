use std::path::Path;

use crate::cli::GraphFormat;
use crate::project::Project;

pub fn execute(root: &Path, format: GraphFormat) -> Result<(), String> {
    let project = Project::load(root)?;
    let output = match format {
        GraphFormat::Text => project.graph.to_text(),
        GraphFormat::Json => project
            .graph
            .to_json_pretty()
            .map_err(|error| error.to_string())?,
        GraphFormat::Dot => project.graph.to_dot(),
    };
    print!("{output}");
    if !output.ends_with('\n') {
        println!();
    }
    Ok(())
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
