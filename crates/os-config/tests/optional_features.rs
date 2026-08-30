use std::collections::BTreeMap;

use os_config::{Error, GraphEdgeKind, InitPhase, ModuleCatalog, ModuleManifest, OsConfig, Result};

const BASE_CONFIG: &str = r#"
schema = 1

[os]
name = "Feature Test OS"
version = "0.1.0"
vendor = "custom-os-test"

[target]
architecture = "x86_64"
boot = "uefi"
"#;

fn module(name: &str, phase: InitPhase) -> ModuleManifest {
    ModuleManifest::from_toml_str(&format!(
        r#"
schema_version = 1

[module]
name = "{name}"
version = "0.1.0"
description = "{name} test module"
kind = "kernel-service"
phase = "{phase}"
crate_path = "."
dependencies = []
optional_dependencies = []
provides = []
requires = []
shell_commands = []

[implementation]
crate = "{}"
package = "{name}"
registration = "{}::REGISTRATION"
no_std = true
unsafe_allowed = false
"#,
        name.replace('-', "_"),
        name.replace('-', "_")
    ))
    .unwrap()
}

fn catalog(additional: impl IntoIterator<Item = ModuleManifest>) -> ModuleCatalog {
    let bootstrap =
        ["serial", "logger", "memory", "console"].map(|name| module(name, InitPhase::EarlyBoot));
    ModuleCatalog::from_manifests(bootstrap.into_iter().chain(additional)).unwrap()
}

fn config(
    enabled: &[&str],
    features: impl IntoIterator<Item = (&'static str, Vec<&'static str>)>,
) -> OsConfig {
    let mut config = OsConfig::from_toml_str(BASE_CONFIG).unwrap();
    config
        .modules
        .enabled
        .extend(enabled.iter().map(|name| (*name).to_owned()));
    config.modules.features = features
        .into_iter()
        .map(|(module, features)| {
            (
                module.to_owned(),
                features.into_iter().map(str::to_owned).collect(),
            )
        })
        .collect();
    config
}

fn optional_consumer() -> ModuleManifest {
    let mut consumer = module("consumer", InitPhase::RuntimeReady);
    consumer.optional_dependencies.push("helper".into());
    consumer
        .optional_dependency_requirements
        .insert("helper".into(), "^0.1.0".into());
    consumer
        .feature_dependencies
        .insert("helper-support".into(), vec!["helper".into()]);
    consumer
}

#[test]
fn module_feature_mapping_is_backward_compatible_and_round_trips() {
    let legacy = OsConfig::from_toml_str(BASE_CONFIG).unwrap();
    assert!(legacy.modules.features.is_empty());

    let configured =
        format!("{BASE_CONFIG}\n[modules.features]\nconsumer = [\"helper-support\"]\n");
    let configured = OsConfig::from_toml_str(&configured).unwrap();
    assert_eq!(configured.modules.features["consumer"], ["helper-support"]);
    let encoded = configured.to_toml_string().unwrap();
    assert_eq!(OsConfig::from_toml_str(&encoded).unwrap(), configured);
}

#[test]
fn feature_activates_optional_dependency_and_edge() {
    let modules = catalog([
        optional_consumer(),
        module("helper", InitPhase::RuntimeReady),
    ]);
    let graph = modules
        .resolve_config(&config(
            &["consumer"],
            [("consumer", vec!["helper-support"])],
        ))
        .unwrap();

    assert!(graph.contains("helper"));
    assert!(graph.edges().iter().any(|edge| {
        edge.from == "helper"
            && edge.to == "consumer"
            && edge.kind == GraphEdgeKind::OptionalDependency
    }));
}

#[test]
fn absent_inactive_optional_dependency_is_allowed_but_active_one_is_required() {
    let modules = catalog([optional_consumer()]);
    assert!(
        modules
            .resolve_config(&config(&["consumer"], []))
            .unwrap()
            .contains("consumer")
    );

    assert!(matches!(
        modules.resolve_config(&config(
            &["consumer"],
            [("consumer", vec!["helper-support"])],
        )),
        Err(Error::UnknownDependency { module, dependency })
            if module == "consumer" && dependency == "helper"
    ));
}

#[test]
fn active_optional_dependency_enforces_version_and_phase() {
    let mut incompatible = module("helper", InitPhase::RuntimeReady);
    incompatible.version = "2.0.0".into();
    let modules = catalog([optional_consumer(), incompatible]);
    modules.resolve_config(&config(&["consumer"], [])).unwrap();
    assert!(matches!(
        modules.resolve_config(&config(
            &["consumer"],
            [("consumer", vec!["helper-support"])],
        )),
        Err(Error::IncompatibleDependencyVersion { dependency, .. }) if dependency == "helper"
    ));

    let mut early_consumer = optional_consumer();
    early_consumer.init_phase = InitPhase::EarlyBoot;
    let modules = catalog([early_consumer, module("helper", InitPhase::RuntimeReady)]);
    assert!(matches!(
        modules.resolve_config(&config(
            &["consumer"],
            [("consumer", vec!["helper-support"])],
        )),
        Err(Error::PhaseInversion { dependency, .. }) if dependency == "helper"
    ));
}

#[test]
fn rejects_feature_configuration_for_unknown_inactive_or_unsupported_module_feature() {
    let mut helper = module("helper", InitPhase::RuntimeReady);
    helper
        .feature_dependencies
        .insert("helper-mode".into(), Vec::new());
    let modules = catalog([optional_consumer(), helper]);

    assert_invalid_config(
        modules.resolve_config(&config(&["consumer"], [("ghost", vec!["anything"])])),
    );
    assert_invalid_config(
        modules.resolve_config(&config(&["consumer"], [("helper", vec!["helper-mode"])])),
    );
    assert_invalid_config(modules.resolve_config(&config(
        &["consumer"],
        [("consumer", vec!["unknown-feature"])],
    )));
}

#[test]
fn duplicate_commands_are_rejected_only_when_both_modules_are_active() {
    let mut first = module("first", InitPhase::RuntimeReady);
    first.shell_commands.push("shared".into());
    let mut second = module("second", InitPhase::RuntimeReady);
    second.shell_commands.push("shared".into());
    let modules = catalog([first, second]);

    modules.resolve_config(&config(&["first"], [])).unwrap();
    assert!(matches!(
        modules.resolve_config(&config(&["first", "second"], [])),
        Err(Error::DuplicateShellCommand { command, .. }) if command == "shared"
    ));
}

#[test]
fn capability_selection_skips_conflicting_provider_deterministically() {
    let blocker = module("blocker", InitPhase::RuntimeReady);
    let mut consumer = module("consumer", InitPhase::RuntimeReady);
    consumer.requires.push("service.output".into());
    let mut conflicting = module("alpha-provider", InitPhase::RuntimeReady);
    conflicting.provides.push("service.output".into());
    conflicting.conflicts.push("blocker".into());
    let mut compatible = module("beta-provider", InitPhase::RuntimeReady);
    compatible.provides.push("service.output".into());
    let modules = catalog([blocker, consumer, conflicting, compatible]);

    for _ in 0..2 {
        let graph = modules
            .resolve_config(&config(&["blocker", "consumer"], []))
            .unwrap();
        assert!(graph.contains("beta-provider"));
        assert!(!graph.contains("alpha-provider"));
    }
}

#[test]
fn capability_selection_skips_provider_with_conflicting_dependency_closure() {
    let blocker = module("blocker", InitPhase::RuntimeReady);
    let mut consumer = module("consumer", InitPhase::RuntimeReady);
    consumer.requires.push("service.output".into());

    let mut conflicting_dependency = module("alpha-helper", InitPhase::RuntimeReady);
    conflicting_dependency.conflicts.push("blocker".into());
    let mut conflicting_provider = module("alpha-provider", InitPhase::RuntimeReady);
    conflicting_provider.provides.push("service.output".into());
    conflicting_provider
        .dependencies
        .push("alpha-helper".into());
    conflicting_provider
        .dependency_requirements
        .insert("alpha-helper".into(), "*".into());

    let mut compatible_provider = module("beta-provider", InitPhase::RuntimeReady);
    compatible_provider.provides.push("service.output".into());
    let modules = catalog([
        blocker,
        consumer,
        conflicting_dependency,
        conflicting_provider,
        compatible_provider,
    ]);

    let graph = modules
        .resolve_config(&config(&["blocker", "consumer"], []))
        .unwrap();
    assert!(graph.contains("beta-provider"));
    assert!(!graph.contains("alpha-provider"));
    assert!(!graph.contains("alpha-helper"));
}

#[test]
fn capability_selection_reports_conflicting_provider_closures_deterministically() {
    let blocker = module("blocker", InitPhase::RuntimeReady);
    let mut consumer = module("consumer", InitPhase::RuntimeReady);
    consumer.requires.push("service.output".into());

    let mut alpha_helper = module("alpha-helper", InitPhase::RuntimeReady);
    alpha_helper.conflicts.push("blocker".into());
    let mut alpha_provider = module("alpha-provider", InitPhase::RuntimeReady);
    alpha_provider.provides.push("service.output".into());
    alpha_provider.dependencies.push("alpha-helper".into());
    alpha_provider
        .dependency_requirements
        .insert("alpha-helper".into(), "*".into());

    let mut beta_provider = module("beta-provider", InitPhase::RuntimeReady);
    beta_provider.provides.push("service.output".into());
    beta_provider.conflicts.push("blocker".into());
    let modules = catalog([
        blocker,
        consumer,
        alpha_helper,
        alpha_provider,
        beta_provider,
    ]);

    assert!(matches!(
        modules.resolve_config(&config(&["blocker", "consumer"], [])),
        Err(Error::NoCompatibleCapabilityProvider {
            module,
            capability,
            candidates,
        }) if module == "consumer"
            && capability == "service.output"
            && candidates == ["alpha-provider", "beta-provider"]
    ));
}

fn assert_invalid_config(result: Result<os_config::ResolvedGraph>) {
    assert!(matches!(result.unwrap_err(), Error::InvalidConfig(_)));
}

#[test]
fn config_validation_rejects_duplicate_or_malformed_feature_names() {
    let mut duplicate = config(
        &["consumer"],
        [("consumer", vec!["helper-support", "helper-support"])],
    );
    assert!(matches!(duplicate.validate(), Err(Error::InvalidConfig(_))));

    duplicate.modules.features = BTreeMap::from([("consumer".into(), vec!["bad feature".into()])]);
    assert!(matches!(duplicate.validate(), Err(Error::InvalidConfig(_))));
}
