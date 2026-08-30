use std::path::PathBuf;

use thiserror::Error;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Error)]
#[non_exhaustive]
pub enum Error {
    #[error("failed to read {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("invalid TOML in {path}: {source}")]
    Toml {
        path: PathBuf,
        #[source]
        source: toml::de::Error,
    },

    #[error("could not serialize configuration as TOML: {0}")]
    TomlSerialize(#[from] toml::ser::Error),

    #[error("invalid configuration: {0}")]
    InvalidConfig(String),

    #[error("invalid module manifest {path} for `{module}`: {message}", path = .path.display())]
    InvalidManifest {
        path: PathBuf,
        module: String,
        message: String,
    },

    #[error("invalid profile `{profile}`: {message}")]
    InvalidProfile { profile: String, message: String },

    #[error("unsafe {field} path `{path}`: {reason}")]
    UnsafePath {
        field: &'static str,
        path: PathBuf,
        reason: String,
    },

    #[error("duplicate module `{name}` in {first} and {second}")]
    DuplicateModule {
        name: String,
        first: PathBuf,
        second: PathBuf,
    },

    #[error("module `{module}` depends on unknown module `{dependency}`")]
    UnknownDependency { module: String, dependency: String },

    #[error(
        "module `{module}` requires `{dependency}` version `{requirement}`, but catalog contains `{actual}`"
    )]
    IncompatibleDependencyVersion {
        module: String,
        dependency: String,
        requirement: String,
        actual: String,
    },

    #[error("unknown enabled module `{0}`")]
    UnknownModule(String),

    #[error("invalid configuration for module `{module}` field `{field}`: {message}")]
    InvalidModuleConfig {
        module: String,
        field: String,
        message: String,
    },

    #[error("module dependency cycle: {cycle}", cycle = .0.join(" -> "))]
    DependencyCycle(Vec<String>),

    #[error("module `{module}` requires capability `{capability}`, but no module provides it")]
    MissingCapabilityProvider { module: String, capability: String },

    #[error(
        "module `{module}` requires capability `{capability}`, but no provider's dependency closure is compatible with the active modules (candidates: {candidates})",
        candidates = .candidates.join(", ")
    )]
    NoCompatibleCapabilityProvider {
        module: String,
        capability: String,
        candidates: Vec<String>,
    },

    #[error(
        "initialization phase inversion: `{module}` ({module_phase}) requires `{dependency}` ({dependency_phase})"
    )]
    PhaseInversion {
        module: String,
        module_phase: String,
        dependency: String,
        dependency_phase: String,
    },

    #[error("shell command `{command}` is provided by both `{first}` and `{second}`")]
    DuplicateShellCommand {
        command: String,
        first: String,
        second: String,
    },

    #[error("active modules `{first}` and `{second}` conflict")]
    ModuleConflict { first: String, second: String },

    #[error(
        "capability `{capability}` is exclusive but is provided by active modules `{first}` and `{second}`"
    )]
    ExclusiveCapabilityConflict {
        capability: String,
        first: String,
        second: String,
    },

    #[error("duplicate profile `{name}` in {first} and {second}")]
    DuplicateProfile {
        name: String,
        first: PathBuf,
        second: PathBuf,
    },

    #[error("unknown profile `{0}`")]
    UnknownProfile(String),

    #[error("profile inheritance cycle: {cycle}", cycle = .0.join(" -> "))]
    ProfileCycle(Vec<String>),

    #[error("could not serialize module graph as JSON: {0}")]
    Json(#[from] serde_json::Error),
}

pub(crate) fn read_to_string(path: &std::path::Path) -> Result<String> {
    std::fs::read_to_string(path).map_err(|source| Error::Io {
        path: path.to_path_buf(),
        source,
    })
}
