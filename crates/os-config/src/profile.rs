use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::OsConfig;
use crate::error::read_to_string;
use crate::names::{validate_feature_name, validate_slug};
use crate::{BOOTSTRAP_MODULES, Error, Result, validate_module_name, validate_profile_name};

const MAX_PROFILES: usize = 256;
const MAX_PROFILE_ITEMS: usize = 256;
const PROFILE_SCHEMA_VERSION: u32 = 1;

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileManifest {
    #[serde(alias = "schema_version")]
    pub schema: u32,
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub extends: Option<String>,
    #[serde(default)]
    pub modules: Vec<String>,
    #[serde(default)]
    pub kernel_features: Vec<String>,
    #[serde(default)]
    pub module_config: BTreeMap<String, toml::Value>,
}

impl ProfileManifest {
    /// Loads and validates one profile manifest.
    ///
    /// # Errors
    ///
    /// Returns an error when the file cannot be read, parsed, or validated.
    pub fn load(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let source = read_to_string(path)?;
        Self::parse(&source, path)
    }

    /// Parses and validates a profile from TOML text.
    ///
    /// # Errors
    ///
    /// Returns an error when the text or profile fields are invalid.
    pub fn from_toml_str(source: &str) -> Result<Self> {
        Self::parse(source, Path::new("<inline profile.toml>"))
    }

    fn parse(source: &str, path: &Path) -> Result<Self> {
        let profile: Self = toml::from_str(source).map_err(|source| Error::Toml {
            path: path.to_path_buf(),
            source,
        })?;
        profile.validate()?;
        Ok(profile)
    }

    /// Validates this profile's fields independently of its parent catalog.
    ///
    /// # Errors
    ///
    /// Returns an error describing the first invalid profile field.
    pub fn validate(&self) -> Result<()> {
        if self.schema != PROFILE_SCHEMA_VERSION {
            return self.invalid(format!(
                "unsupported schema {}; expected {PROFILE_SCHEMA_VERSION}",
                self.schema
            ));
        }
        validate_profile_name(&self.name).map_err(|error| self.invalid_error(error.to_string()))?;
        if let Some(parent) = &self.extends {
            validate_slug(parent, "parent profile")
                .map_err(|message| self.invalid_error(message))?;
            if parent == &self.name {
                return self.invalid("a profile cannot extend itself");
            }
        }
        validate_text(&self.description, 1, 1_024)
            .map_err(|message| self.invalid_error(message))?;
        validate_profile_list(self, "modules", &self.modules)?;
        validate_profile_list(self, "kernel_features", &self.kernel_features)?;
        for module in &self.modules {
            validate_module_name(module).map_err(|error| self.invalid_error(error.to_string()))?;
        }
        for feature in &self.kernel_features {
            validate_feature_name(feature).map_err(|message| self.invalid_error(message))?;
        }
        if self.module_config.len() > MAX_PROFILE_ITEMS {
            return self.invalid(format!(
                "module_config cannot contain more than {MAX_PROFILE_ITEMS} sections"
            ));
        }
        for (module, config) in &self.module_config {
            validate_module_name(module).map_err(|error| self.invalid_error(error.to_string()))?;
            if !config.is_table() {
                return self.invalid(format!("module_config for `{module}` must be a TOML table"));
            }
        }
        Ok(())
    }

    fn invalid<T>(&self, message: impl Into<String>) -> Result<T> {
        Err(self.invalid_error(message))
    }

    fn invalid_error(&self, message: impl Into<String>) -> Error {
        Error::InvalidProfile {
            profile: self.name.clone(),
            message: message.into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ResolvedProfile {
    pub name: String,
    pub description: String,
    /// Base profile first and selected profile last.
    pub lineage: Vec<String>,
    pub modules: Vec<String>,
    pub kernel_features: Vec<String>,
    pub module_config: BTreeMap<String, toml::Value>,
    pub module_sources: BTreeMap<String, String>,
}

impl ResolvedProfile {
    #[must_use]
    pub fn explain_module(&self, module: &str) -> Option<String> {
        self.module_sources
            .get(module)
            .map(|profile| format!("`{module}` is included by profile `{profile}`"))
    }
}

#[derive(Clone, Debug, Default)]
pub struct ProfileCatalog {
    profiles: BTreeMap<String, LoadedProfile>,
}

#[derive(Clone, Debug)]
struct LoadedProfile {
    profile: ProfileManifest,
    path: PathBuf,
}

impl ProfileCatalog {
    /// Recursively loads and validates profile TOML files from caller-provided roots.
    ///
    /// # Errors
    ///
    /// Returns an error for inaccessible roots, invalid profiles, duplicates,
    /// missing parents, or inheritance cycles.
    pub fn load<I, P>(roots: I) -> Result<Self>
    where
        I: IntoIterator<Item = P>,
        P: AsRef<Path>,
    {
        let mut files = Vec::new();
        for root in roots {
            collect_profile_files(root.as_ref(), 0, &mut files)?;
        }
        files.sort();
        files.dedup();
        if files.len() > MAX_PROFILES {
            return Err(Error::InvalidConfig(format!(
                "profile catalog cannot contain more than {MAX_PROFILES} profiles"
            )));
        }
        let mut profiles: BTreeMap<String, LoadedProfile> = BTreeMap::new();
        for path in files {
            let profile = ProfileManifest::load(&path)?;
            if let Some(previous) = profiles.get(&profile.name) {
                return Err(Error::DuplicateProfile {
                    name: profile.name,
                    first: previous.path.clone(),
                    second: path,
                });
            }
            profiles.insert(profile.name.clone(), LoadedProfile { profile, path });
        }
        let catalog = Self { profiles };
        catalog.validate()?;
        Ok(catalog)
    }

    /// Builds and validates a catalog from in-memory profiles.
    ///
    /// # Errors
    ///
    /// Returns an error for invalid, duplicate, or unresolvable profiles.
    pub fn from_profiles<I>(profiles: I) -> Result<Self>
    where
        I: IntoIterator<Item = ProfileManifest>,
    {
        let mut loaded = BTreeMap::new();
        for profile in profiles {
            profile.validate()?;
            if loaded.contains_key(&profile.name) {
                return Err(Error::DuplicateProfile {
                    name: profile.name.clone(),
                    first: PathBuf::from("<memory>"),
                    second: PathBuf::from("<memory>"),
                });
            }
            loaded.insert(
                profile.name.clone(),
                LoadedProfile {
                    profile,
                    path: PathBuf::from("<memory>"),
                },
            );
        }
        let catalog = Self { profiles: loaded };
        catalog.validate()?;
        Ok(catalog)
    }

    /// Validates profile fields and inheritance relationships.
    ///
    /// # Errors
    ///
    /// Returns an error for invalid profiles, missing parents, or cycles.
    pub fn validate(&self) -> Result<()> {
        for loaded in self.profiles.values() {
            loaded.profile.validate()?;
            if let Some(parent) = &loaded.profile.extends
                && !self.profiles.contains_key(parent)
            {
                return Err(Error::UnknownProfile(parent.clone()));
            }
        }
        for name in self.profiles.keys() {
            self.resolve(name)?;
        }
        Ok(())
    }

    #[must_use]
    pub fn get(&self, name: &str) -> Option<&ProfileManifest> {
        self.profiles.get(name).map(|loaded| &loaded.profile)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &ProfileManifest)> {
        self.profiles
            .iter()
            .map(|(name, loaded)| (name.as_str(), &loaded.profile))
    }

    /// Resolves a profile's complete inheritance chain.
    ///
    /// # Errors
    ///
    /// Returns an error for unknown profiles, cycles, invalid module settings,
    /// or missing mandatory bootstrap modules.
    pub fn resolve(&self, name: &str) -> Result<ResolvedProfile> {
        let resolved = self.resolve_internal(name, &mut Vec::new())?;
        for mandatory in BOOTSTRAP_MODULES {
            if !resolved.modules.iter().any(|module| module == mandatory) {
                return Err(Error::InvalidProfile {
                    profile: name.into(),
                    message: format!(
                        "resolved profile does not include mandatory bootstrap module `{mandatory}`"
                    ),
                });
            }
        }
        for module in resolved.module_config.keys() {
            if !resolved.modules.contains(module) {
                return Err(Error::InvalidProfile {
                    profile: name.into(),
                    message: format!(
                        "module_config references module `{module}` that the resolved profile does not include"
                    ),
                });
            }
        }
        Ok(resolved)
    }

    /// Merges the selected profile into a configuration. Profile values are
    /// applied first; explicit configuration modules, features, and module
    /// settings are retained and take precedence.
    ///
    /// # Errors
    ///
    /// Returns an error when profile resolution or merged validation fails.
    pub fn apply(&self, config: &OsConfig) -> Result<OsConfig> {
        let profile = self.resolve(&config.profile.name)?;
        let mut merged = config.clone();

        let mut modules = profile.modules;
        append_unique(&mut modules, &config.modules.enabled);
        merged.modules.enabled = modules;

        let mut features = profile.kernel_features;
        append_unique(&mut features, &config.kernel.features);
        merged.kernel.features = features;

        let mut module_config = profile.module_config;
        for (module, explicit) in &config.modules.config {
            match module_config.get_mut(module) {
                Some(existing) => merge_toml(existing, explicit),
                None => {
                    module_config.insert(module.clone(), explicit.clone());
                }
            }
        }
        merged.modules.config = module_config;
        merged.validate()?;
        Ok(merged)
    }

    fn resolve_internal(&self, name: &str, stack: &mut Vec<String>) -> Result<ResolvedProfile> {
        let loaded = self
            .profiles
            .get(name)
            .ok_or_else(|| Error::UnknownProfile(name.into()))?;
        if let Some(position) = stack.iter().position(|item| item == name) {
            let mut cycle = stack[position..].to_vec();
            cycle.push(name.into());
            return Err(Error::ProfileCycle(cycle));
        }
        stack.push(name.into());

        let mut resolved = if let Some(parent) = &loaded.profile.extends {
            self.resolve_internal(parent, stack)?
        } else {
            ResolvedProfile {
                name: name.into(),
                description: loaded.profile.description.clone(),
                lineage: Vec::new(),
                modules: Vec::new(),
                kernel_features: Vec::new(),
                module_config: BTreeMap::new(),
                module_sources: BTreeMap::new(),
            }
        };
        stack.pop();

        resolved.name = name.into();
        resolved.description.clone_from(&loaded.profile.description);
        resolved.lineage.push(name.into());
        for module in &loaded.profile.modules {
            if !resolved.modules.contains(module) {
                resolved.modules.push(module.clone());
            }
            resolved.module_sources.insert(module.clone(), name.into());
        }
        append_unique(
            &mut resolved.kernel_features,
            &loaded.profile.kernel_features,
        );
        for (module, value) in &loaded.profile.module_config {
            match resolved.module_config.get_mut(module) {
                Some(existing) => merge_toml(existing, value),
                None => {
                    resolved.module_config.insert(module.clone(), value.clone());
                }
            }
        }
        Ok(resolved)
    }
}

fn collect_profile_files(root: &Path, depth: usize, output: &mut Vec<PathBuf>) -> Result<()> {
    if depth > 8 {
        return Err(Error::InvalidConfig(format!(
            "profile search root `{}` exceeds the maximum directory depth",
            root.display()
        )));
    }
    let metadata = fs::metadata(root).map_err(|source| Error::Io {
        path: root.to_path_buf(),
        source,
    })?;
    if metadata.is_file() {
        if root
            .extension()
            .is_some_and(|extension| extension == "toml")
        {
            output.push(root.to_path_buf());
        }
        return Ok(());
    }
    if !metadata.is_dir() {
        return Ok(());
    }

    let entries = fs::read_dir(root).map_err(|source| Error::Io {
        path: root.to_path_buf(),
        source,
    })?;
    let mut paths = entries
        .map(|entry| {
            entry.map(|value| value.path()).map_err(|source| Error::Io {
                path: root.to_path_buf(),
                source,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    paths.sort();
    for path in paths {
        let file_type = fs::symlink_metadata(&path)
            .map_err(|source| Error::Io {
                path: path.clone(),
                source,
            })?
            .file_type();
        if file_type.is_symlink() {
            continue;
        }
        if file_type.is_dir() {
            collect_profile_files(&path, depth + 1, output)?;
        } else if file_type.is_file()
            && path
                .extension()
                .is_some_and(|extension| extension == "toml")
        {
            output.push(path);
        }
    }
    Ok(())
}

fn validate_profile_list(profile: &ProfileManifest, field: &str, values: &[String]) -> Result<()> {
    if values.len() > MAX_PROFILE_ITEMS {
        return profile.invalid(format!(
            "{field} cannot contain more than {MAX_PROFILE_ITEMS} entries"
        ));
    }
    let mut seen = BTreeSet::new();
    for value in values {
        if !seen.insert(value) {
            return profile.invalid(format!("duplicate {field} entry `{value}`"));
        }
    }
    Ok(())
}

fn append_unique(target: &mut Vec<String>, values: &[String]) {
    for value in values {
        if !target.contains(value) {
            target.push(value.clone());
        }
    }
}

fn merge_toml(target: &mut toml::Value, overlay: &toml::Value) {
    if let Some(overlay_table) = overlay.as_table()
        && let Some(target_table) = target.as_table_mut()
    {
        for (key, value) in overlay_table {
            match target_table.get_mut(key) {
                Some(existing) => merge_toml(existing, value),
                None => {
                    target_table.insert(key.clone(), value.clone());
                }
            }
        }
        return;
    }
    *target = overlay.clone();
}

fn validate_text(value: &str, minimum: usize, maximum: usize) -> std::result::Result<(), String> {
    if value.len() < minimum || value.len() > maximum {
        return Err(format!(
            "description must contain {minimum} to {maximum} bytes"
        ));
    }
    if value
        .chars()
        .any(|character| character.is_control() && !matches!(character, '\n' | '\r' | '\t'))
    {
        return Err("description contains a disallowed control character".into());
    }
    Ok(())
}
