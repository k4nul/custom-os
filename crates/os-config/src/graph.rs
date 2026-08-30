use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use serde::Serialize;

use crate::{Error, InitPhase, ModuleCatalog, ModuleKind, ModuleManifest, Result};

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum InclusionReason {
    Requested,
    Dependency {
        required_by: String,
    },
    CapabilityProvider {
        capability: String,
        required_by: String,
    },
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum GraphEdgeKind {
    Dependency,
    OptionalDependency,
    Capability { capability: String },
}

impl GraphEdgeKind {
    fn label(&self) -> &str {
        match self {
            Self::Dependency => "dependency",
            Self::OptionalDependency => "optional-dependency",
            Self::Capability { capability } => capability,
        }
    }
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub struct GraphEdge {
    /// Provider or dependency that must initialize first.
    pub from: String,
    /// Consumer or dependent that initializes afterward.
    pub to: String,
    pub kind: GraphEdgeKind,
}

#[derive(Clone, Debug)]
pub struct ResolvedGraph {
    modules: BTreeMap<String, ModuleManifest>,
    init_order: Vec<String>,
    edges: Vec<GraphEdge>,
    reasons: BTreeMap<String, Vec<InclusionReason>>,
}

impl ResolvedGraph {
    #[must_use]
    pub fn init_order(&self) -> &[String] {
        &self.init_order
    }

    #[must_use]
    pub fn edges(&self) -> &[GraphEdge] {
        &self.edges
    }

    #[must_use]
    pub fn manifest(&self, name: &str) -> Option<&ModuleManifest> {
        self.modules.get(name)
    }

    pub fn modules(&self) -> impl Iterator<Item = (&str, &ModuleManifest)> {
        self.modules
            .iter()
            .map(|(name, manifest)| (name.as_str(), manifest))
    }

    #[must_use]
    pub fn contains(&self, name: &str) -> bool {
        self.modules.contains_key(name)
    }

    pub fn explain(&self, name: &str) -> Option<&[InclusionReason]> {
        self.reasons.get(name).map(Vec::as_slice)
    }

    #[must_use]
    pub fn explain_text(&self, name: &str) -> Option<String> {
        let reasons = self.explain(name)?;
        let mut output = format!("{name} is included because:\n");
        for reason in reasons {
            match reason {
                InclusionReason::Requested => {
                    let _ = writeln!(output, "- it was explicitly requested");
                }
                InclusionReason::Dependency { required_by } => {
                    let _ = writeln!(output, "- `{required_by}` depends on it");
                }
                InclusionReason::CapabilityProvider {
                    capability,
                    required_by,
                } => {
                    let _ = writeln!(
                        output,
                        "- it provides `{capability}` required by `{required_by}`"
                    );
                }
            }
        }
        Some(output)
    }

    /// Validates active modules' supplied configuration against manifest schemas.
    ///
    /// # Errors
    ///
    /// Returns an error for inactive sections, missing or unknown fields, and
    /// values that violate a field's type or constraints.
    pub fn validate_module_config(&self, config: &BTreeMap<String, toml::Value>) -> Result<()> {
        self.materialize_module_config(config).map(|_| ())
    }

    /// Merges declared defaults into supplied configuration for active modules.
    ///
    /// Explicit values take precedence over defaults. Modules without supplied
    /// values or declared defaults are omitted from the returned map.
    ///
    /// # Errors
    ///
    /// Returns an error for inactive sections, missing or unknown fields, and
    /// values that violate a field's type or constraints.
    pub fn materialize_module_config(
        &self,
        config: &BTreeMap<String, toml::Value>,
    ) -> Result<BTreeMap<String, toml::Value>> {
        for (module, value) in config {
            if !self.modules.contains_key(module) {
                return Err(Error::InvalidModuleConfig {
                    module: module.clone(),
                    field: "<section>".into(),
                    message: "configuration was supplied for a module that is not active".into(),
                });
            }
            if !value.is_table() {
                return Err(Error::InvalidModuleConfig {
                    module: module.clone(),
                    field: "<section>".into(),
                    message: "module configuration must be a TOML table".into(),
                });
            }
        }
        let mut materialized = BTreeMap::new();
        for (name, manifest) in &self.modules {
            let supplied = config.get(name).and_then(toml::Value::as_table);
            let mut effective = toml::Table::new();
            for (field_name, field_schema) in &manifest.config_schema {
                let value = supplied
                    .and_then(|table| table.get(field_name))
                    .or(field_schema.default.as_ref());
                if field_schema.required && value.is_none() {
                    return Err(Error::InvalidModuleConfig {
                        module: name.clone(),
                        field: field_name.clone(),
                        message: "required value is missing".into(),
                    });
                }
                if let Some(value) = value {
                    field_schema.validate_value(value).map_err(|message| {
                        Error::InvalidModuleConfig {
                            module: name.clone(),
                            field: field_name.clone(),
                            message,
                        }
                    })?;
                    effective.insert(field_name.clone(), value.clone());
                }
            }
            if let Some(supplied) = supplied {
                for field_name in supplied.keys() {
                    if !manifest.config_schema.contains_key(field_name) {
                        return Err(Error::InvalidModuleConfig {
                            module: name.clone(),
                            field: field_name.clone(),
                            message: "field is not declared by the module manifest".into(),
                        });
                    }
                }
            }
            if !effective.is_empty() {
                materialized.insert(name.clone(), toml::Value::Table(effective));
            }
        }
        Ok(materialized)
    }

    #[must_use]
    pub fn model(&self) -> GraphModel {
        let modules = self
            .modules
            .values()
            .map(|manifest| GraphNode {
                name: manifest.name.clone(),
                version: manifest.version.clone(),
                description: manifest.description.clone(),
                kind: manifest.kind.clone(),
                init_phase: manifest.init_phase,
                provides: manifest.provides.clone(),
                requires: manifest.requires.clone(),
                shell_commands: manifest.shell_commands.clone(),
                reasons: self
                    .reasons
                    .get(&manifest.name)
                    .cloned()
                    .unwrap_or_default(),
            })
            .collect();
        GraphModel {
            modules,
            edges: self.edges.clone(),
            init_order: self.init_order.clone(),
        }
    }

    #[must_use]
    pub fn to_text(&self) -> String {
        let mut output = String::from("Initialization order:\n");
        for (index, name) in self.init_order.iter().enumerate() {
            let manifest = &self.modules[name];
            let _ = writeln!(output, "{}. {} ({})", index + 1, name, manifest.init_phase);
        }
        output.push_str("Edges:\n");
        for edge in &self.edges {
            let _ = writeln!(
                output,
                "- {} -> {} [{}]",
                edge.from,
                edge.to,
                edge.kind.label()
            );
        }
        output
    }

    /// Serializes the stable graph model as pretty JSON.
    ///
    /// # Errors
    ///
    /// Returns an error if JSON serialization fails.
    pub fn to_json_pretty(&self) -> Result<String> {
        Ok(serde_json::to_string_pretty(&self.model())?)
    }

    #[must_use]
    pub fn to_dot(&self) -> String {
        let mut output = String::from("digraph custom_os_modules {\n");
        output.push_str("  rankdir=LR;\n");
        for (name, manifest) in &self.modules {
            let _ = writeln!(
                output,
                "  \"{}\" [label=\"{}\\n{}\"];",
                dot_escape(name),
                dot_escape(name),
                manifest.init_phase
            );
        }
        for edge in &self.edges {
            let _ = writeln!(
                output,
                "  \"{}\" -> \"{}\" [label=\"{}\"];",
                dot_escape(&edge.from),
                dot_escape(&edge.to),
                dot_escape(edge.kind.label())
            );
        }
        output.push_str("}\n");
        output
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct GraphModel {
    pub modules: Vec<GraphNode>,
    pub edges: Vec<GraphEdge>,
    pub init_order: Vec<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct GraphNode {
    pub name: String,
    pub version: String,
    pub description: String,
    pub kind: ModuleKind,
    pub init_phase: InitPhase,
    pub provides: Vec<String>,
    pub requires: Vec<String>,
    pub shell_commands: Vec<String>,
    pub reasons: Vec<InclusionReason>,
}

pub(crate) fn validate_catalog_graph(catalog: &ModuleCatalog) -> Result<()> {
    let mut commands: BTreeMap<&str, &str> = BTreeMap::new();
    for (name, loaded) in catalog.iter() {
        for command in &loaded.manifest.shell_commands {
            if let Some(first) = commands.insert(command, name) {
                return Err(Error::DuplicateShellCommand {
                    command: command.clone(),
                    first: first.into(),
                    second: name.into(),
                });
            }
        }
        for dependency in loaded
            .manifest
            .dependencies
            .iter()
            .chain(&loaded.manifest.optional_dependencies)
        {
            let dependency_manifest = &catalog
                .get(dependency)
                .expect("catalog dependency presence was validated")
                .manifest;
            validate_phase_edge(&loaded.manifest, dependency_manifest)?;
        }
    }

    let names = catalog
        .iter()
        .map(|(name, _)| name.to_owned())
        .collect::<BTreeSet<_>>();
    let edges = catalog
        .iter()
        .flat_map(|(name, loaded)| {
            loaded
                .manifest
                .dependencies
                .iter()
                .map(move |dependency| (dependency.clone(), name.to_owned()))
        })
        .collect::<Vec<_>>();
    let phases = catalog
        .iter()
        .map(|(name, loaded)| (name.to_owned(), loaded.manifest.init_phase))
        .collect();
    ensure_acyclic(&names, &edges, &phases).map(|_| ())
}

#[allow(clippy::too_many_lines)]
pub(crate) fn resolve_modules<I, S>(catalog: &ModuleCatalog, enabled: I) -> Result<ResolvedGraph>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let requested = enabled
        .into_iter()
        .map(|value| value.as_ref().to_owned())
        .collect::<BTreeSet<_>>();
    let mut active = requested.clone();
    let mut reasons: BTreeMap<String, BTreeSet<InclusionReason>> = BTreeMap::new();
    for name in &requested {
        if !catalog.contains(name) {
            return Err(Error::UnknownModule(name.clone()));
        }
        reasons
            .entry(name.clone())
            .or_default()
            .insert(InclusionReason::Requested);
    }

    loop {
        let mut changed = false;
        let snapshot = active.iter().cloned().collect::<Vec<_>>();
        for name in &snapshot {
            let manifest = &catalog
                .get(name)
                .ok_or_else(|| Error::UnknownModule(name.clone()))?
                .manifest;
            for dependency in &manifest.dependencies {
                reasons.entry(dependency.clone()).or_default().insert(
                    InclusionReason::Dependency {
                        required_by: name.clone(),
                    },
                );
                changed |= active.insert(dependency.clone());
            }
        }
        if changed {
            continue;
        }

        for name in &snapshot {
            let manifest = &catalog.get(name).expect("active module is known").manifest;
            for capability in &manifest.requires {
                let provider = active
                    .iter()
                    .find(|candidate| {
                        catalog
                            .get(candidate.as_str())
                            .is_some_and(|loaded| loaded.manifest.provides.contains(capability))
                    })
                    .cloned()
                    .or_else(|| {
                        catalog
                            .providers(capability)
                            .next()
                            .map(|loaded| loaded.manifest.name.clone())
                    })
                    .ok_or_else(|| Error::MissingCapabilityProvider {
                        module: name.clone(),
                        capability: capability.clone(),
                    })?;
                if provider != *name {
                    reasons.entry(provider.clone()).or_default().insert(
                        InclusionReason::CapabilityProvider {
                            capability: capability.clone(),
                            required_by: name.clone(),
                        },
                    );
                    changed |= active.insert(provider);
                }
            }
        }
        if !changed {
            break;
        }
    }

    let mut graph_edges = BTreeSet::new();
    for name in &active {
        let manifest = &catalog.get(name).expect("active module is known").manifest;
        for dependency in &manifest.dependencies {
            graph_edges.insert(GraphEdge {
                from: dependency.clone(),
                to: name.clone(),
                kind: GraphEdgeKind::Dependency,
            });
        }
        for dependency in &manifest.optional_dependencies {
            if active.contains(dependency) {
                graph_edges.insert(GraphEdge {
                    from: dependency.clone(),
                    to: name.clone(),
                    kind: GraphEdgeKind::OptionalDependency,
                });
            }
        }
        for capability in &manifest.requires {
            if let Some(provider) = active.iter().find(|candidate| {
                catalog
                    .get(candidate.as_str())
                    .is_some_and(|loaded| loaded.manifest.provides.contains(capability))
            }) && provider != name
            {
                graph_edges.insert(GraphEdge {
                    from: provider.clone(),
                    to: name.clone(),
                    kind: GraphEdgeKind::Capability {
                        capability: capability.clone(),
                    },
                });
            }
        }
    }

    for edge in &graph_edges {
        let dependent = &catalog
            .get(&edge.to)
            .expect("edge module is known")
            .manifest;
        let dependency = &catalog
            .get(&edge.from)
            .expect("edge dependency is known")
            .manifest;
        validate_phase_edge(dependent, dependency)?;
    }

    let simple_edges = graph_edges
        .iter()
        .map(|edge| (edge.from.clone(), edge.to.clone()))
        .collect::<Vec<_>>();
    let phases = active
        .iter()
        .map(|name| {
            (
                name.clone(),
                catalog
                    .get(name)
                    .expect("active module is known")
                    .manifest
                    .init_phase,
            )
        })
        .collect();
    let init_order = ensure_acyclic(&active, &simple_edges, &phases)?;
    let modules = active
        .iter()
        .map(|name| {
            (
                name.clone(),
                catalog
                    .get(name)
                    .expect("active module is known")
                    .manifest
                    .clone(),
            )
        })
        .collect();
    let reasons = reasons
        .into_iter()
        .map(|(name, items)| (name, items.into_iter().collect()))
        .collect();
    Ok(ResolvedGraph {
        modules,
        init_order,
        edges: graph_edges.into_iter().collect(),
        reasons,
    })
}

fn validate_phase_edge(dependent: &ModuleManifest, dependency: &ModuleManifest) -> Result<()> {
    if dependency.init_phase > dependent.init_phase {
        return Err(Error::PhaseInversion {
            module: dependent.name.clone(),
            module_phase: dependent.init_phase.to_string(),
            dependency: dependency.name.clone(),
            dependency_phase: dependency.init_phase.to_string(),
        });
    }
    Ok(())
}

fn ensure_acyclic(
    names: &BTreeSet<String>,
    edges: &[(String, String)],
    phases: &BTreeMap<String, InitPhase>,
) -> Result<Vec<String>> {
    let mut indegree = names
        .iter()
        .map(|name| (name.clone(), 0_usize))
        .collect::<BTreeMap<_, _>>();
    let mut outgoing: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (from, to) in edges {
        if outgoing.entry(from.clone()).or_default().insert(to.clone()) {
            *indegree.get_mut(to).expect("edge target is a graph node") += 1;
        }
    }

    let mut ready = indegree
        .iter()
        .filter(|(_, count)| **count == 0)
        .map(|(name, _)| (phases[name], name.clone()))
        .collect::<BTreeSet<_>>();
    let mut order = Vec::with_capacity(names.len());
    while let Some(item) = ready.pop_first() {
        let name = item.1;
        order.push(name.clone());
        if let Some(consumers) = outgoing.get(&name) {
            for consumer in consumers {
                let count = indegree
                    .get_mut(consumer)
                    .expect("consumer is a graph node");
                *count -= 1;
                if *count == 0 {
                    ready.insert((phases[consumer], consumer.clone()));
                }
            }
        }
    }
    if order.len() != names.len() {
        return Err(Error::DependencyCycle(find_cycle(names, &outgoing)));
    }
    Ok(order)
}

fn find_cycle(
    names: &BTreeSet<String>,
    outgoing: &BTreeMap<String, BTreeSet<String>>,
) -> Vec<String> {
    fn visit(
        name: &str,
        outgoing: &BTreeMap<String, BTreeSet<String>>,
        visited: &mut BTreeSet<String>,
        active: &mut BTreeSet<String>,
        stack: &mut Vec<String>,
    ) -> Option<Vec<String>> {
        visited.insert(name.to_owned());
        active.insert(name.to_owned());
        stack.push(name.to_owned());
        if let Some(consumers) = outgoing.get(name) {
            for consumer in consumers {
                if !visited.contains(consumer) {
                    if let Some(cycle) = visit(consumer, outgoing, visited, active, stack) {
                        return Some(cycle);
                    }
                } else if active.contains(consumer) {
                    let start = stack
                        .iter()
                        .position(|item| item == consumer)
                        .expect("active node is in DFS stack");
                    let mut cycle = stack[start..].to_vec();
                    cycle.push(consumer.clone());
                    return Some(cycle);
                }
            }
        }
        stack.pop();
        active.remove(name);
        None
    }

    let mut visited = BTreeSet::new();
    for name in names {
        if !visited.contains(name)
            && let Some(cycle) = visit(
                name,
                outgoing,
                &mut visited,
                &mut BTreeSet::new(),
                &mut Vec::new(),
            )
        {
            return cycle;
        }
    }
    vec!["unknown cycle".into()]
}

fn dot_escape(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}
