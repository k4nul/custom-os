use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use custom_os_config::{LEGACY_OS_CONFIG_SCHEMA_VERSION, OsConfig, SCHEMA_VERSION};
use custom_os_module_package::{LOCK_FILE, LockedModuleSource, ModuleLock};
use serde::{Deserialize, Serialize};

use super::io::{reject_symlink, write_atomic};
use crate::VERSION;
use crate::cli::MigrateArgs;
use crate::project::{
    CONFIG_FILE, Project, ProjectLoadOptions, canonical_directory, framework_root,
};

const FRAMEWORK_PIN_FILE: &str = "framework.toml";
const CONFIG_BACKUP_FILE: &str = "custom-os.toml.v0.1.bak";
const FRAMEWORK_REPOSITORY: &str = "https://github.com/k4nul/custom-os";
const LEGACY_FRAMEWORK_VERSION: &str = "0.1.0";
const HELLO_MODULE: &str = "modules/hello";
const HELLO_CARGO: &str = "modules/hello/Cargo.toml";
const HELLO_MANIFEST: &str = "modules/hello/module.toml";
const HELLO_SOURCE: &str = "modules/hello/src/lib.rs";

const CURRENT_HELLO_CARGO_TEMPLATE: &str =
    include_str!("../../../../templates/os/modules/hello/Cargo.toml");
const CURRENT_HELLO_MANIFEST_TEMPLATE: &str =
    include_str!("../../../../templates/os/modules/hello/module.toml");
const CURRENT_HELLO_SOURCE_TEMPLATE: &str =
    include_str!("../../../../templates/os/modules/hello/src/lib.rs");

const LEGACY_HELLO_CARGO_TEMPLATE: &str = r#"[package]
name = "{{PROJECT_NAME}}-module-hello"
version = "0.1.0"
edition = "2024"
publish = false

[lib]
name = "custom_os_user_module_hello"
path = "src/lib.rs"

[dependencies]
custom-os-module-api = { path = "../../.custom-os/framework/crates/module-api" }
"#;

const LEGACY_HELLO_MANIFEST_TEMPLATE: &str = r#"schema_version = 1

[module]
name = "hello"
version = "0.1.0"
description = "Example user-defined shell command."
kind = "shell-command"
phase = "user-interface-ready"
crate_path = "."
dependencies = ["shell"]
optional_dependencies = []
provides = []
requires = ["shell.commands"]
shell_commands = ["hello"]

[implementation]
crate = "custom_os_user_module_hello"
package = "{{PROJECT_NAME}}-module-hello"
registration = "REGISTRATION"
no_std = true
unsafe_allowed = false

"#;

const LEGACY_HELLO_SOURCE_TEMPLATE: &str = r#"#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

use alloc::string::String;
use module_api::{
    CommandOutput, CommandResult, InitPhase, ModuleKind, ModuleMetadata, ModuleRegistration,
    ModuleResult, ShellCommand,
};

fn init() -> ModuleResult {
    Ok(())
}

fn hello(arguments: &[&str], output: &mut dyn CommandOutput) -> CommandResult {
    if arguments.is_empty() {
        output.write_line("hello from {{DISPLAY_NAME}}");
    } else {
        let mut message = String::new();
        for (index, argument) in arguments.iter().enumerate() {
            if index > 0 {
                message.push(' ');
            }
            message.push_str(argument);
        }
        output.write_line(&message);
    }
    Ok(())
}

static COMMANDS: [ShellCommand; 1] = [ShellCommand {
    name: "hello",
    usage: "hello [text...]",
    description: "Print the generated project's example greeting.",
    handler: hello,
}];

fn commands() -> &'static [ShellCommand] {
    &COMMANDS
}

pub const REGISTRATION: ModuleRegistration = ModuleRegistration {
    metadata: ModuleMetadata {
        name: "hello",
        version: "0.1.0",
        description: "Example user-defined shell command.",
        kind: ModuleKind::ShellCommand,
        dependencies: &["shell"],
        optional_dependencies: &[],
        provides: &[],
        requires: &[module_api::Capability::ShellCommands],
        phase: InitPhase::UserInterfaceReady,
        configuration_schema: "none",
    },
    init,
    commands,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Output(String);

    impl CommandOutput for Output {
        fn write_str(&mut self, text: &str) {
            self.0.push_str(text);
        }

        fn clear(&mut self) {
            self.0.clear();
        }
    }

    #[test]
    fn greeting_is_registered_and_executable() {
        let mut output = Output::default();
        (COMMANDS[0].handler)(&[], &mut output).unwrap();
        assert!(output.0.contains("hello from"));
    }
}

"#;

static CANDIDATE_SEQUENCE: AtomicU64 = AtomicU64::new(0);

pub fn execute(root: &Path, args: &MigrateArgs) -> Result<(), String> {
    let root = canonical_directory(root, "project")?;
    let config_path = root.join(CONFIG_FILE);
    let config_source = read_regular_file(&config_path, "OS configuration")?;
    match declared_schema(&config_source, &config_path)? {
        SCHEMA_VERSION => return report_already_current(&root, args.check),
        LEGACY_OS_CONFIG_SCHEMA_VERSION => {}
        schema => {
            return Err(format!(
                "cannot migrate configuration schema {schema}; only generated v0.1 schema {LEGACY_OS_CONFIG_SCHEMA_VERSION} projects are supported"
            ));
        }
    }

    let plan = MigrationPlan::prepare(root, config_source)?;
    println!("{}", plan.report.render(args.check));
    if args.check {
        return Ok(());
    }
    plan.apply()?;
    println!("migration applied; the project now uses the locked v0.2 format");
    Ok(())
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct PlannedRewrite {
    path: PathBuf,
    backup: Option<PathBuf>,
    before: String,
    after: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct HelloUpgrade {
    cargo_before: String,
    cargo_after: String,
    manifest: String,
    source_before: String,
    source_after: String,
    rewrites: Vec<PlannedRewrite>,
}

#[derive(Debug)]
struct MigrationPlan {
    root: PathBuf,
    config: OsConfig,
    framework_root: PathBuf,
    framework_revision: String,
    rewrites: Vec<PlannedRewrite>,
    lock_path: PathBuf,
    lock_source: String,
    hello: Option<HelloUpgrade>,
    report: MigrationReport,
}

impl MigrationPlan {
    #[allow(
        clippy::too_many_lines,
        reason = "migration preparation validates every input before constructing one write transaction"
    )]
    fn prepare(root: PathBuf, config_source: String) -> Result<Self, String> {
        let config_path = root.join(CONFIG_FILE);
        let config = OsConfig::load_legacy_for_migration(&config_path).map_err(|error| {
            format!(
                "cannot migrate {}: {error}; manual action is required and no files were changed",
                config_path.display()
            )
        })?;
        if !config.modules.sources.is_empty() {
            return Err(
                "schema-1 projects with external module sources require manual migration; no files were changed"
                    .into(),
            );
        }

        let pin_path = root.join(FRAMEWORK_PIN_FILE);
        let pin_source = read_regular_file(&pin_path, "framework pin")?;
        let legacy_pin = parse_legacy_pin(&pin_path, &pin_source)?;
        let current_framework = framework_root()?;
        let current_revision = framework_revision(&current_framework)?;
        let current_pin = CurrentFrameworkPin {
            schema: 1,
            version: VERSION.to_owned(),
            source: "path".into(),
            path: portable_path(&current_framework, "framework path")?,
            git: FRAMEWORK_REPOSITORY.into(),
            revision: current_revision.clone(),
        };
        let current_pin_source = toml::to_string_pretty(&current_pin)
            .map_err(|error| format!("cannot serialize the current framework pin: {error}"))?;

        reject_project_profiles(&root)?;
        let hello = inspect_legacy_modules(&root, &config)?;
        let config_after = config.to_toml_string().map_err(|error| error.to_string())?;
        let lock_path = root.join(LOCK_FILE);
        require_missing(&lock_path, "module lock")?;

        let mut rewrites = vec![
            PlannedRewrite {
                path: config_path,
                backup: Some(root.join(CONFIG_BACKUP_FILE)),
                before: config_source,
                after: config_after,
            },
            PlannedRewrite {
                path: pin_path,
                backup: None,
                before: pin_source,
                after: current_pin_source,
            },
        ];
        if let Some(hello) = &hello {
            rewrites.extend(hello.rewrites.iter().cloned());
        }
        for rewrite in &rewrites {
            if let Some(backup) = &rewrite.backup {
                require_missing(backup, "migration backup")?;
            }
        }

        let candidate = CandidateWorkspace::new(hello.as_ref())?;
        let project = Project::load_candidate(
            &candidate.root,
            &config,
            &ProjectLoadOptions {
                allow_lock_update: true,
                framework_root_override: Some(current_framework.clone()),
                ..ProjectLoadOptions::default()
            },
        )
        .map_err(|error| {
            format!(
                "migration candidate is not valid: {error}; manual action is required and no files were changed"
            )
        })?;
        let lock = project
            .expected_lock
            .as_ref()
            .ok_or_else(|| "migration candidate did not produce a module lock".to_owned())?;
        validate_migrated_sources(lock)?;
        let lock_source = lock.to_toml_string()?;
        validate_lock_source(&lock_source)?;
        let report = MigrationReport {
            root: root.clone(),
            profile: config.profile.name.clone(),
            explicit_modules: config.modules.enabled.clone(),
            initialization_order: lock.initialization_order.clone(),
            legacy_framework_path: legacy_pin.path,
            current_framework_path: current_framework.clone(),
            legacy_framework_revision: legacy_pin.revision,
            current_framework_revision: current_revision.clone(),
            source_rewrites: hello.as_ref().map_or_else(Vec::new, |hello| {
                hello
                    .rewrites
                    .iter()
                    .map(|rewrite| rewrite.path.clone())
                    .collect()
            }),
            backup_paths: rewrites
                .iter()
                .filter_map(|rewrite| rewrite.backup.clone())
                .collect(),
        };

        Ok(Self {
            root,
            config,
            framework_root: current_framework,
            framework_revision: current_revision,
            rewrites,
            lock_path,
            lock_source,
            hello,
            report,
        })
    }

    fn apply(self) -> Result<(), String> {
        self.verify_inputs_unchanged()?;
        let mut backups = Vec::new();
        for rewrite in &self.rewrites {
            let Some(backup) = &rewrite.backup else {
                continue;
            };
            if let Err(error) = write_new_file(backup, &rewrite.before) {
                cleanup_new_files(&backups);
                return Err(format!(
                    "migration did not start because a backup could not be created: {error}"
                ));
            }
            backups.push(backup.clone());
        }

        let mut applied_rewrites = 0;
        let mut lock_written = false;
        let result = self.apply_and_verify(&mut applied_rewrites, &mut lock_written);
        if let Err(error) = result {
            let rollback = self.rollback(&backups, applied_rewrites, lock_written);
            return match rollback {
                Ok(()) => Err(format!("migration failed and was rolled back: {error}")),
                Err(rollback_error) => Err(format!(
                    "migration failed: {error}; rollback also failed: {rollback_error}"
                )),
            };
        }
        Ok(())
    }

    fn verify_inputs_unchanged(&self) -> Result<(), String> {
        if framework_revision(&self.framework_root)? != self.framework_revision {
            return Err(
                "the framework HEAD changed while migration was being prepared; retry the migration"
                    .into(),
            );
        }
        reject_project_profiles(&self.root)?;
        require_missing(&self.lock_path, "module lock")?;
        for rewrite in &self.rewrites {
            let current = read_regular_file(&rewrite.path, "migration input")?;
            if current != rewrite.before {
                return Err(format!(
                    "{} changed while migration was being prepared; retry without modifying the project",
                    rewrite.path.display()
                ));
            }
            if let Some(backup) = &rewrite.backup {
                require_missing(backup, "migration backup")?;
            }
        }
        let current_hello = inspect_legacy_modules(&self.root, &self.config)?;
        if current_hello != self.hello {
            return Err(
                "project-local modules changed while migration was being prepared; retry without modifying the project"
                    .into(),
            );
        }
        Ok(())
    }

    fn apply_and_verify(
        &self,
        applied_rewrites: &mut usize,
        lock_written: &mut bool,
    ) -> Result<(), String> {
        for rewrite in &self.rewrites {
            write_atomic(&rewrite.path, &rewrite.after)?;
            *applied_rewrites += 1;
        }
        write_new_file(&self.lock_path, &self.lock_source)?;
        *lock_written = true;

        let verified = Project::load_with_options(
            &self.root,
            &ProjectLoadOptions {
                locked: true,
                ..ProjectLoadOptions::default()
            },
        )?;
        let loaded = verified
            .loaded_lock
            .as_ref()
            .ok_or_else(|| "migrated project did not load custom-os.lock".to_owned())?;
        let expected = verified
            .expected_lock
            .as_ref()
            .ok_or_else(|| "migrated project did not resolve a lock identity".to_owned())?;
        if loaded != expected || loaded.to_toml_string()? != self.lock_source {
            return Err("migrated module lock does not match the validated candidate".into());
        }
        for rewrite in &self.rewrites {
            if read_regular_file(&rewrite.path, "migrated file")? != rewrite.after {
                return Err(format!(
                    "migrated file {} does not match its validated candidate",
                    rewrite.path.display()
                ));
            }
            if let Some(backup) = &rewrite.backup
                && read_regular_file(backup, "migration backup")? != rewrite.before
            {
                return Err(format!(
                    "migration backup {} does not preserve the original bytes",
                    backup.display()
                ));
            }
        }
        Ok(())
    }

    fn rollback(
        &self,
        backups: &[PathBuf],
        applied_rewrites: usize,
        lock_written: bool,
    ) -> Result<(), String> {
        let mut errors = Vec::new();
        for rewrite in self.rewrites[..applied_rewrites].iter().rev() {
            if let Err(error) = write_atomic(&rewrite.path, &rewrite.before) {
                errors.push(error);
            }
        }
        if lock_written {
            match fs::remove_file(&self.lock_path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => errors.push(format!(
                    "cannot remove incomplete module lock {}: {error}",
                    self.lock_path.display()
                )),
            }
        }
        for backup in backups {
            if let Err(error) = fs::remove_file(backup) {
                errors.push(format!(
                    "cannot remove incomplete migration backup {}: {error}",
                    backup.display()
                ));
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("; "))
        }
    }
}

#[derive(Debug)]
struct MigrationReport {
    root: PathBuf,
    profile: String,
    explicit_modules: Vec<String>,
    initialization_order: Vec<String>,
    legacy_framework_path: String,
    current_framework_path: PathBuf,
    legacy_framework_revision: String,
    current_framework_revision: String,
    source_rewrites: Vec<PathBuf>,
    backup_paths: Vec<PathBuf>,
}

impl MigrationReport {
    fn render(&self, check: bool) -> String {
        let mut lines = vec![
            "custom-os v0.1 -> v0.2 migration preview".to_owned(),
            format!("  project: {}", self.root.display()),
            format!(
                "  {CONFIG_FILE}: schema {LEGACY_OS_CONFIG_SCHEMA_VERSION} -> {SCHEMA_VERSION}"
            ),
            format!("  preserved profile: {}", self.profile),
            format!(
                "  preserved explicit modules: {}",
                joined_or_none(&self.explicit_modules)
            ),
            format!(
                "  {FRAMEWORK_PIN_FILE}: {LEGACY_FRAMEWORK_VERSION}@{} -> {VERSION}@{}",
                self.legacy_framework_revision, self.current_framework_revision
            ),
            format!(
                "  framework path: {} -> {}",
                self.legacy_framework_path,
                self.current_framework_path.display()
            ),
            format!("  framework repository: {FRAMEWORK_REPOSITORY}"),
            format!(
                "  {LOCK_FILE}: create {} entries in order [{}]",
                self.initialization_order.len(),
                self.initialization_order.join(", ")
            ),
        ];
        if self.source_rewrites.is_empty() {
            lines.push("  generated module source upgrades: none".into());
        } else {
            lines.push(format!(
                "  generated module source upgrades: {}",
                self.source_rewrites
                    .iter()
                    .map(|path| relative_display(&self.root, path))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        lines.push(format!(
            "  backups: {}",
            self.backup_paths
                .iter()
                .map(|path| relative_display(&self.root, path))
                .collect::<Vec<_>>()
                .join(", ")
        ));
        if check {
            lines.push("  result: valid; no files changed (--check)".into());
            lines.push("  next: run `custom-os migrate` to apply these exact changes".into());
        } else {
            lines.push("  result: validated; applying these exact changes".into());
        }
        lines.join("\n")
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct LegacyFrameworkPin {
    schema: u32,
    version: String,
    source: String,
    path: String,
    git: String,
    revision: String,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct CurrentFrameworkPin {
    schema: u32,
    version: String,
    source: String,
    path: String,
    git: String,
    revision: String,
}

fn parse_legacy_pin(path: &Path, source: &str) -> Result<LegacyFrameworkPin, String> {
    let pin: LegacyFrameworkPin = toml::from_str(source).map_err(|error| {
        format!(
            "cannot migrate malformed framework pin {}: {error}; manual action is required and no files were changed",
            path.display()
        )
    })?;
    if pin.schema != 1
        || pin.version != LEGACY_FRAMEWORK_VERSION
        || pin.source != "path"
        || pin.git != FRAMEWORK_REPOSITORY
        || pin.path.is_empty()
        || !valid_legacy_revision(&pin.revision)
    {
        return Err(format!(
            "framework pin {} is not a recognized generated v0.1 path source; manual action is required and no files were changed",
            path.display()
        ));
    }
    Ok(pin)
}

fn valid_legacy_revision(revision: &str) -> bool {
    matches!(revision, "workspace" | "unpublished")
        || (revision.len() == 40 && revision.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

#[allow(
    clippy::too_many_lines,
    reason = "the stock v0.1 module fingerprint is intentionally checked in one fail-closed pass"
)]
fn inspect_legacy_modules(root: &Path, config: &OsConfig) -> Result<Option<HelloUpgrade>, String> {
    let modules = root.join("modules");
    match fs::symlink_metadata(&modules) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("cannot inspect {}: {error}", modules.display())),
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
            return Err(manual_module_error(&[modules]));
        }
        Ok(_) => {}
    }

    let entries = fs::read_dir(&modules)
        .map_err(|error| format!("cannot read {}: {error}", modules.display()))?;
    let mut unsupported = Vec::new();
    let mut hello_present = false;
    for entry in entries {
        let entry = entry.map_err(|error| format!("cannot read {}: {error}", modules.display()))?;
        if entry.file_name() == "hello" {
            hello_present = true;
        } else {
            unsupported.push(entry.path());
        }
    }
    if !unsupported.is_empty() {
        return Err(manual_module_error(&unsupported));
    }
    if !hello_present {
        return Ok(None);
    }

    let hello_root = root.join(HELLO_MODULE);
    let expected_entries = BTreeMap::from([
        (PathBuf::from("Cargo.toml"), false),
        (PathBuf::from("module.toml"), false),
        (PathBuf::from("src"), true),
        (PathBuf::from("src/lib.rs"), false),
    ]);
    let actual_entries = collect_tree_entries(&hello_root)?;
    let differing_paths = expected_entries
        .iter()
        .filter(|(path, directory)| actual_entries.get(*path) != Some(*directory))
        .map(|(path, _)| hello_root.join(path))
        .chain(
            actual_entries
                .keys()
                .filter(|path| !expected_entries.contains_key(*path))
                .map(|path| hello_root.join(path)),
        )
        .collect::<Vec<_>>();
    if !differing_paths.is_empty() {
        return Err(manual_module_error(&differing_paths));
    }

    let cargo_path = root.join(HELLO_CARGO);
    let manifest_path = root.join(HELLO_MANIFEST);
    let source_path = root.join(HELLO_SOURCE);
    let cargo = read_regular_file(&cargo_path, "legacy hello Cargo manifest")?;
    let manifest = read_regular_file(&manifest_path, "legacy hello module manifest")?;
    let source = read_regular_file(&source_path, "legacy hello source")?;
    let project_name = legacy_hello_project_name(&cargo)
        .ok_or_else(|| manual_module_error(std::slice::from_ref(&cargo_path)))?;
    let replacements = [
        ("{{PROJECT_NAME}}", project_name.as_str()),
        ("{{DISPLAY_NAME}}", config.os.name.as_str()),
    ];
    let expected_cargo = render(LEGACY_HELLO_CARGO_TEMPLATE, &replacements);
    let expected_manifest = render(LEGACY_HELLO_MANIFEST_TEMPLATE, &replacements);
    let expected_source = render(LEGACY_HELLO_SOURCE_TEMPLATE, &replacements);
    let mut modified = Vec::new();
    if cargo != expected_cargo {
        modified.push(cargo_path.clone());
    }
    if manifest != expected_manifest {
        modified.push(manifest_path.clone());
    }
    if source != expected_source {
        modified.push(source_path.clone());
    }
    if !modified.is_empty() {
        return Err(manual_module_error(&modified));
    }

    let cargo_after = render(CURRENT_HELLO_CARGO_TEMPLATE, &replacements);
    let source_after = render(CURRENT_HELLO_SOURCE_TEMPLATE, &replacements);
    let current_manifest = render(CURRENT_HELLO_MANIFEST_TEMPLATE, &replacements);
    if current_manifest != manifest {
        return Err(
            "the current stock hello manifest no longer has a byte-preserving v0.1 migration; manual action is required"
                .into(),
        );
    }
    Ok(Some(HelloUpgrade {
        cargo_before: cargo.clone(),
        cargo_after: cargo_after.clone(),
        manifest,
        source_before: source.clone(),
        source_after: source_after.clone(),
        rewrites: vec![
            PlannedRewrite {
                path: cargo_path.clone(),
                backup: Some(versioned_backup_path(&cargo_path)?),
                before: cargo,
                after: cargo_after,
            },
            PlannedRewrite {
                path: source_path.clone(),
                backup: Some(versioned_backup_path(&source_path)?),
                before: source,
                after: source_after,
            },
        ],
    }))
}

fn reject_project_profiles(root: &Path) -> Result<(), String> {
    let profiles = root.join("profiles");
    let metadata = match fs::symlink_metadata(&profiles) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(format!("cannot inspect {}: {error}", profiles.display())),
        Ok(metadata) => metadata,
    };
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(format!(
            "project-local profile path {} requires manual migration; no files were changed",
            profiles.display()
        ));
    }
    let paths = fs::read_dir(&profiles)
        .map_err(|error| format!("cannot read {}: {error}", profiles.display()))?
        .map(|entry| {
            entry
                .map(|entry| entry.path())
                .map_err(|error| format!("cannot read {}: {error}", profiles.display()))
        })
        .collect::<Result<Vec<_>, _>>()?;
    if paths.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "project-local profiles require manual migration: {}; no files were changed",
            paths
                .iter()
                .map(|path| path.display().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        ))
    }
}

fn validate_migrated_sources(lock: &ModuleLock) -> Result<(), String> {
    let unsupported = lock
        .modules
        .iter()
        .filter_map(|module| match &module.source {
            LockedModuleSource::BuiltIn { .. } => None,
            LockedModuleSource::Path { path }
                if module.name == "hello" && path == Path::new(HELLO_MODULE) =>
            {
                None
            }
            LockedModuleSource::Path { path } => {
                Some(format!("{} ({})", module.name, path.display()))
            }
            LockedModuleSource::Git { repository, .. } => {
                Some(format!("{} ({repository})", module.name))
            }
        })
        .collect::<Vec<_>>();
    if unsupported.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "migration cannot infer v0.2 identities for custom module sources: {}; manual action is required and no files were changed",
            unsupported.join(", ")
        ))
    }
}

fn report_already_current(root: &Path, check: bool) -> Result<(), String> {
    OsConfig::load(root.join(CONFIG_FILE)).map_err(|error| error.to_string())?;
    let project = Project::load_with_options(
        root,
        &ProjectLoadOptions {
            locked: true,
            ..ProjectLoadOptions::default()
        },
    )?;
    if project.loaded_lock != project.expected_lock {
        return Err("schema-2 project lock does not match its resolved module graph".into());
    }
    if check {
        println!("migration check: project already uses schema 2; no files changed");
    } else {
        println!("project already uses schema 2; migration made no changes");
    }
    Ok(())
}

fn declared_schema(source: &str, path: &Path) -> Result<u32, String> {
    let value: toml::Value = toml::from_str(source)
        .map_err(|error| format!("invalid OS configuration {}: {error}", path.display()))?;
    let schema = value
        .as_table()
        .and_then(|table| table.get("schema"))
        .and_then(toml::Value::as_integer)
        .ok_or_else(|| {
            format!(
                "OS configuration {} must declare an integer schema",
                path.display()
            )
        })?;
    u32::try_from(schema).map_err(|_| {
        format!(
            "OS configuration {} declares invalid schema {schema}",
            path.display()
        )
    })
}

fn framework_revision(framework: &Path) -> Result<String, String> {
    let output = Command::new("git")
        .args(["rev-parse", "--verify", "HEAD"])
        .current_dir(framework)
        .output()
        .map_err(|error| format!("cannot inspect current framework revision: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "cannot inspect current framework revision: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let revision = String::from_utf8(output.stdout)
        .map_err(|_| "current framework revision is not UTF-8".to_owned())?
        .trim()
        .to_ascii_lowercase();
    if revision.len() != 40
        || !revision
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err("current framework revision is not a full Git object ID".into());
    }
    Ok(revision)
}

fn validate_lock_source(source: &str) -> Result<(), String> {
    let lock: ModuleLock = toml::from_str(source)
        .map_err(|error| format!("cannot parse generated migration lock: {error}"))?;
    lock.validate()?;
    if lock.to_toml_string()? != source {
        return Err("generated migration lock is not canonically serialized".into());
    }
    Ok(())
}

fn read_regular_file(path: &Path, label: &str) -> Result<String, String> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| format!("cannot inspect {label} {}: {error}", path.display()))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(format!(
            "{label} {} must be a regular non-symlink file",
            path.display()
        ));
    }
    fs::read_to_string(path)
        .map_err(|error| format!("cannot read {label} {}: {error}", path.display()))
}

fn require_missing(path: &Path, label: &str) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!(
            "cannot inspect {label} {}: {error}",
            path.display()
        )),
        Ok(_) => Err(format!(
            "refusing to overwrite existing {label} {}; move it aside and retry",
            path.display()
        )),
    }
}

fn write_new_file(path: &Path, source: &str) -> Result<(), String> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    reject_symlink(parent)?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|error| format!("cannot create {}: {error}", path.display()))?;
    let result = file
        .write_all(source.as_bytes())
        .and_then(|()| file.sync_all())
        .map_err(|error| format!("cannot write {}: {error}", path.display()));
    if result.is_err() {
        let _ = fs::remove_file(path);
    }
    result
}

fn cleanup_new_files(paths: &[PathBuf]) {
    for path in paths {
        let _ = fs::remove_file(path);
    }
}

fn portable_path(path: &Path, label: &str) -> Result<String, String> {
    path.to_str()
        .map(str::to_owned)
        .ok_or_else(|| format!("{label} must be valid UTF-8"))
}

fn versioned_backup_path(path: &Path) -> Result<PathBuf, String> {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| format!("migration path {} is not valid UTF-8", path.display()))?;
    Ok(path.with_file_name(format!("{name}.v0.1.bak")))
}

fn collect_tree_entries(root: &Path) -> Result<BTreeMap<PathBuf, bool>, String> {
    let metadata = fs::symlink_metadata(root)
        .map_err(|error| format!("cannot inspect {}: {error}", root.display()))?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(manual_module_error(&[root.to_path_buf()]));
    }
    let mut entries = BTreeMap::new();
    collect_tree_entries_from(root, root, &mut entries)?;
    Ok(entries)
}

fn collect_tree_entries_from(
    root: &Path,
    directory: &Path,
    entries: &mut BTreeMap<PathBuf, bool>,
) -> Result<(), String> {
    for entry in fs::read_dir(directory)
        .map_err(|error| format!("cannot read {}: {error}", directory.display()))?
    {
        let entry =
            entry.map_err(|error| format!("cannot read {}: {error}", directory.display()))?;
        let path = entry.path();
        let relative = path
            .strip_prefix(root)
            .map_err(|_| format!("module path {} escaped its root", path.display()))?
            .to_path_buf();
        let file_type = entry
            .file_type()
            .map_err(|error| format!("cannot inspect {}: {error}", path.display()))?;
        if file_type.is_symlink() || (!file_type.is_file() && !file_type.is_dir()) {
            return Err(manual_module_error(&[path]));
        }
        entries.insert(relative, file_type.is_dir());
        if file_type.is_dir() {
            collect_tree_entries_from(root, &path, entries)?;
        }
    }
    Ok(())
}

fn legacy_hello_project_name(cargo: &str) -> Option<String> {
    let value: toml::Value = toml::from_str(cargo).ok()?;
    let name = value.get("package")?.get("name")?.as_str()?;
    let project = name.strip_suffix("-module-hello")?;
    if project.is_empty()
        || !project.as_bytes()[0].is_ascii_lowercase()
        || !project
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    {
        return None;
    }
    Some(project.to_owned())
}

fn render(template: &str, replacements: &[(&str, &str)]) -> String {
    replacements
        .iter()
        .fold(template.to_owned(), |rendered, (token, value)| {
            rendered.replace(token, value)
        })
}

fn manual_module_error(paths: &[PathBuf]) -> String {
    let mut paths = paths
        .iter()
        .map(|path| path.display().to_string())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    paths.sort();
    format!(
        "project-local module files are not the exact generated v0.1 hello template: {}; migrate these paths manually; no files were changed",
        paths.join(", ")
    )
}

fn joined_or_none(values: &[String]) -> String {
    if values.is_empty() {
        "none".into()
    } else {
        values.join(", ")
    }
}

fn relative_display(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .display()
        .to_string()
}

struct CandidateWorkspace {
    root: PathBuf,
}

impl CandidateWorkspace {
    fn new(hello: Option<&HelloUpgrade>) -> Result<Self, String> {
        let base = std::env::temp_dir();
        let mut root = None;
        for _ in 0..128 {
            let sequence = CANDIDATE_SEQUENCE.fetch_add(1, Ordering::Relaxed);
            let candidate = base.join(format!(
                "custom-os-migration-candidate-{}-{sequence}",
                std::process::id()
            ));
            match fs::create_dir(&candidate) {
                Ok(()) => {
                    root = Some(candidate);
                    break;
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => {
                    return Err(format!(
                        "cannot create migration validation workspace {}: {error}",
                        candidate.display()
                    ));
                }
            }
        }
        let root = root.ok_or_else(|| {
            "cannot allocate a unique migration validation workspace after 128 attempts".to_owned()
        })?;
        let workspace = Self { root };
        if let Some(hello) = hello {
            let module = workspace.root.join(HELLO_MODULE);
            fs::create_dir_all(module.join("src")).map_err(|error| {
                format!(
                    "cannot create migration validation module {}: {error}",
                    module.display()
                )
            })?;
            fs::write(module.join("Cargo.toml"), &hello.cargo_after)
                .map_err(|error| format!("cannot stage migrated hello Cargo manifest: {error}"))?;
            fs::write(module.join("Cargo.toml.v0.1.bak"), &hello.cargo_before)
                .map_err(|error| format!("cannot stage legacy hello Cargo backup: {error}"))?;
            fs::write(module.join("module.toml"), &hello.manifest)
                .map_err(|error| format!("cannot stage migrated hello manifest: {error}"))?;
            fs::write(module.join("src/lib.rs"), &hello.source_after)
                .map_err(|error| format!("cannot stage migrated hello source: {error}"))?;
            fs::write(module.join("src/lib.rs.v0.1.bak"), &hello.source_before)
                .map_err(|error| format!("cannot stage legacy hello source backup: {error}"))?;
        }
        Ok(workspace)
    }
}

impl Drop for CandidateWorkspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    const CONFIG_TEMPLATE: &str = include_str!("../../../../templates/os/custom-os.toml");

    struct Fixture {
        _temporary: tempfile::TempDir,
        root: PathBuf,
    }

    impl Fixture {
        fn stock() -> Self {
            let temporary = tempfile::tempdir().unwrap();
            let root = temporary.path().join("legacy-os");
            fs::create_dir(&root).unwrap();
            let replacements = [
                ("{{PROJECT_NAME}}", "legacy-os"),
                ("{{DISPLAY_NAME}}", "Legacy OS"),
                ("{{VENDOR}}", "legacy-vendor"),
            ];
            let config = render(
                &CONFIG_TEMPLATE.replacen("schema = 2", "schema = 1", 1),
                &replacements,
            );
            fs::write(root.join(CONFIG_FILE), config).unwrap();
            let framework = framework_root().unwrap();
            let pin = format!(
                "schema = 1\nversion = \"0.1.0\"\nsource = \"path\"\npath = \"{}\"\ngit = \"{FRAMEWORK_REPOSITORY}\"\nrevision = \"{}\"\n",
                framework.display(),
                framework_revision(&framework).unwrap()
            );
            fs::write(root.join(FRAMEWORK_PIN_FILE), pin).unwrap();
            let module = root.join(HELLO_MODULE);
            fs::create_dir_all(module.join("src")).unwrap();
            fs::write(
                module.join("Cargo.toml"),
                render(LEGACY_HELLO_CARGO_TEMPLATE, &replacements),
            )
            .unwrap();
            fs::write(
                module.join("module.toml"),
                render(LEGACY_HELLO_MANIFEST_TEMPLATE, &replacements),
            )
            .unwrap();
            fs::write(
                module.join("src/lib.rs"),
                render(LEGACY_HELLO_SOURCE_TEMPLATE, &replacements),
            )
            .unwrap();
            Self {
                _temporary: temporary,
                root,
            }
        }

        fn run(&self, check: bool) -> Result<(), String> {
            let mut arguments = vec![
                OsString::from("--project"),
                self.root.as_os_str().to_owned(),
                OsString::from("migrate"),
            ];
            if check {
                arguments.push(OsString::from("--check"));
            }
            crate::run_from(arguments)
        }
    }

    #[test]
    fn check_is_read_only_and_reports_concrete_changes() {
        let fixture = Fixture::stock();
        let before = snapshot(&fixture.root);
        let source = fs::read_to_string(fixture.root.join(CONFIG_FILE)).unwrap();
        let plan = MigrationPlan::prepare(fixture.root.canonicalize().unwrap(), source).unwrap();
        let report = plan.report.render(true);
        assert!(report.contains("schema 1 -> 2"), "{report}");
        assert!(report.contains("framework.toml: 0.1.0@"), "{report}");
        assert!(report.contains("custom-os.lock: create"), "{report}");
        assert!(report.contains("modules/hello/Cargo.toml"), "{report}");
        assert!(report.contains("custom-os.toml.v0.1.bak"), "{report}");
        drop(plan);

        fixture.run(true).unwrap();
        assert_eq!(snapshot(&fixture.root), before);
    }

    #[test]
    fn apply_preserves_config_backs_up_sources_and_writes_a_valid_lock() {
        let fixture = Fixture::stock();
        let config_path = fixture.root.join(CONFIG_FILE);
        let legacy_config = OsConfig::load_legacy_for_migration(&config_path).unwrap();
        let config_before = fs::read_to_string(&config_path).unwrap();
        let cargo_path = fixture.root.join(HELLO_CARGO);
        let cargo_before = fs::read_to_string(&cargo_path).unwrap();
        let source_path = fixture.root.join(HELLO_SOURCE);
        let source_before = fs::read_to_string(&source_path).unwrap();

        fixture.run(false).unwrap();

        assert_eq!(OsConfig::load(&config_path).unwrap(), legacy_config);
        assert_eq!(
            fs::read_to_string(fixture.root.join(CONFIG_BACKUP_FILE)).unwrap(),
            config_before
        );
        assert_eq!(
            fs::read_to_string(versioned_backup_path(&cargo_path).unwrap()).unwrap(),
            cargo_before
        );
        assert_eq!(
            fs::read_to_string(versioned_backup_path(&source_path).unwrap()).unwrap(),
            source_before
        );
        assert!(
            fs::read_to_string(&cargo_path)
                .unwrap()
                .contains("custom-os-module-sdk")
        );
        let migrated_source = fs::read_to_string(&source_path).unwrap();
        assert!(migrated_source.contains("InitializationContext"));
        assert!(migrated_source.contains("fn init(_context: &InitializationContext)"));

        let lock = ModuleLock::load(&fixture.root.join(LOCK_FILE)).unwrap();
        assert!(lock.modules.iter().any(|module| module.name == "hello"));
        assert!(
            lock.initialization_order
                .iter()
                .any(|module| module == "hello")
        );
        let project = Project::load_with_options(
            &fixture.root,
            &ProjectLoadOptions {
                locked: true,
                ..ProjectLoadOptions::default()
            },
        )
        .unwrap();
        assert_eq!(project.loaded_lock, project.expected_lock);

        let pin: CurrentFrameworkPin =
            toml::from_str(&fs::read_to_string(fixture.root.join(FRAMEWORK_PIN_FILE)).unwrap())
                .unwrap();
        assert_eq!(pin.version, VERSION);
        assert_eq!(pin.git, FRAMEWORK_REPOSITORY);
        assert_eq!(pin.path, framework_root().unwrap().display().to_string());
        assert_eq!(
            pin.revision,
            framework_revision(&framework_root().unwrap()).unwrap()
        );
    }

    #[test]
    fn repeated_migration_is_byte_for_byte_idempotent() {
        let fixture = Fixture::stock();
        fixture.run(false).unwrap();
        let once = snapshot(&fixture.root);
        fixture.run(false).unwrap();
        assert_eq!(snapshot(&fixture.root), once);
    }

    #[test]
    fn equivalent_projects_receive_identical_locks() {
        let first = Fixture::stock();
        let second = Fixture::stock();
        first.run(false).unwrap();
        second.run(false).unwrap();
        assert_eq!(
            fs::read(first.root.join(LOCK_FILE)).unwrap(),
            fs::read(second.root.join(LOCK_FILE)).unwrap()
        );
    }

    #[test]
    fn customized_or_additional_modules_require_manual_action_without_writes() {
        let customized = Fixture::stock();
        let source_path = customized.root.join(HELLO_SOURCE);
        fs::OpenOptions::new()
            .append(true)
            .open(&source_path)
            .unwrap()
            .write_all(b"// customized\n")
            .unwrap();
        let before = snapshot(&customized.root);
        let error = customized.run(false).unwrap_err();
        assert!(
            error.contains(&source_path.display().to_string()),
            "{error}"
        );
        assert!(error.contains("manual"), "{error}");
        assert_eq!(snapshot(&customized.root), before);

        let additional = Fixture::stock();
        let custom_path = additional.root.join("modules/metrics/module.toml");
        fs::create_dir_all(custom_path.parent().unwrap()).unwrap();
        fs::write(&custom_path, "custom").unwrap();
        let before = snapshot(&additional.root);
        let error = additional.run(true).unwrap_err();
        assert!(error.contains("modules/metrics"), "{error}");
        assert_eq!(snapshot(&additional.root), before);

        let custom_profile = Fixture::stock();
        let profile_path = custom_profile.root.join("profiles/custom.toml");
        fs::create_dir_all(profile_path.parent().unwrap()).unwrap();
        fs::write(&profile_path, "schema = 1\n").unwrap();
        let before = snapshot(&custom_profile.root);
        let error = custom_profile.run(true).unwrap_err();
        assert!(
            error.contains(&profile_path.display().to_string()),
            "{error}"
        );
        assert_eq!(snapshot(&custom_profile.root), before);
    }

    #[test]
    fn malformed_or_unknown_sources_fail_before_writes() {
        let external = Fixture::stock();
        let config_path = external.root.join(CONFIG_FILE);
        let config = fs::read_to_string(&config_path).unwrap().replace(
            "[modules.config]",
            "[modules.sources]\nhello = \"../hello\"\n\n[modules.config]",
        );
        fs::write(&config_path, config).unwrap();
        let before = snapshot(&external.root);
        let error = external.run(false).unwrap_err();
        assert!(error.contains("modules.sources"), "{error}");
        assert_eq!(snapshot(&external.root), before);

        let unknown_pin = Fixture::stock();
        let pin_path = unknown_pin.root.join(FRAMEWORK_PIN_FILE);
        let pin = fs::read_to_string(&pin_path)
            .unwrap()
            .replace("source = \"path\"", "source = \"git\"");
        fs::write(&pin_path, pin).unwrap();
        let before = snapshot(&unknown_pin.root);
        let error = unknown_pin.run(true).unwrap_err();
        assert!(error.contains("not a recognized"), "{error}");
        assert_eq!(snapshot(&unknown_pin.root), before);
    }

    #[test]
    fn existing_backup_or_lock_is_never_overwritten() {
        let backup = Fixture::stock();
        let backup_path = backup.root.join(CONFIG_BACKUP_FILE);
        fs::write(&backup_path, "keep me").unwrap();
        let before = snapshot(&backup.root);
        let error = backup.run(false).unwrap_err();
        assert!(error.contains("refusing to overwrite"), "{error}");
        assert_eq!(fs::read_to_string(backup_path).unwrap(), "keep me");
        assert_eq!(snapshot(&backup.root), before);

        let lock = Fixture::stock();
        let lock_path = lock.root.join(LOCK_FILE);
        fs::write(&lock_path, "keep lock").unwrap();
        let before = snapshot(&lock.root);
        let error = lock.run(true).unwrap_err();
        assert!(error.contains("refusing to overwrite"), "{error}");
        assert_eq!(fs::read_to_string(lock_path).unwrap(), "keep lock");
        assert_eq!(snapshot(&lock.root), before);
    }

    #[test]
    fn verification_failure_rolls_back_every_project_write() {
        let fixture = Fixture::stock();
        let before = snapshot(&fixture.root);
        let config_source = fs::read_to_string(fixture.root.join(CONFIG_FILE)).unwrap();
        let mut plan =
            MigrationPlan::prepare(fixture.root.canonicalize().unwrap(), config_source).unwrap();
        plan.lock_source.push_str("not canonical\n");

        let error = plan.apply().unwrap_err();
        assert!(error.contains("rolled back"), "{error}");
        assert_eq!(snapshot(&fixture.root), before);
    }

    fn snapshot(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
        fn visit(root: &Path, current: &Path, files: &mut BTreeMap<PathBuf, Vec<u8>>) {
            let mut entries = fs::read_dir(current)
                .unwrap()
                .map(Result::unwrap)
                .collect::<Vec<_>>();
            entries.sort_by_key(std::fs::DirEntry::file_name);
            for entry in entries {
                let path = entry.path();
                if entry.file_type().unwrap().is_dir() {
                    visit(root, &path, files);
                } else {
                    files.insert(
                        path.strip_prefix(root).unwrap().to_path_buf(),
                        fs::read(path).unwrap(),
                    );
                }
            }
        }
        let mut files = BTreeMap::new();
        visit(root, root, &mut files);
        files
    }
}
