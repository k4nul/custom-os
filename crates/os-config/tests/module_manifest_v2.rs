use os_config::{
    Error, MODULE_MANIFEST_SCHEMA_VERSION, MODULE_SDK_RUST_TOOLCHAIN, ModuleCatalog, ModuleManifest,
};

fn valid_manifest(name: &str) -> String {
    format!(
        r#"
schema_version = 2

[package]
display_name = "Metrics Module"
authors = ["Example Author"]
publisher = "example-labs"
license = "MIT"
repository = "https://example.com/custom-os-metrics"
documentation = "https://docs.example.com/custom-os-metrics"
keywords = ["metrics", "observability"]

[compatibility]
framework = "^0.1.0"
sdk = "^1.0.0"
architectures = ["x86_64"]
boot_modes = ["uefi"]
rust_toolchain = "{MODULE_SDK_RUST_TOOLCHAIN}"

[module]
name = "{name}"
version = "0.1.0"
description = "Exports deterministic kernel metrics"
kind = "diagnostics"
phase = "runtime-ready"
dependencies = {{}}
optional_dependencies = {{}}
provides = ["metrics.read"]
exclusive_provides = []
requires = []
commands = ["{name}"]
features = {{}}
conflicts = []

[build]
crate_path = "."
package = "example-custom-os-metrics"
registration = "example_custom_os_metrics::REGISTRATION"
no_std = true
unsafe_allowed = false
default_features = false
features = ["stable-output"]
target_features = ["sse2"]
build_rs = false
generated_code = false

[config_schema.format]
type = "string"
description = "Output format"
required = false
default = "text"
enum = ["text", "json"]
"#
    )
}

fn parse(source: &str) -> ModuleManifest {
    ModuleManifest::from_toml_str(source).unwrap()
}

#[test]
fn parses_and_normalizes_complete_schema_2_manifest() {
    let manifest = parse(&valid_manifest("metrics"));

    assert_eq!(manifest.schema_version, MODULE_MANIFEST_SCHEMA_VERSION);
    assert_eq!(manifest.package.publisher, "example-labs");
    assert_eq!(manifest.compatibility.architectures, ["x86_64"]);
    assert_eq!(manifest.shell_commands, ["metrics"]);
    assert_eq!(manifest.implementation.package, "example-custom-os-metrics");
    assert!(!manifest.implementation.default_features);
    assert_eq!(manifest.implementation.features, ["stable-output"]);
    assert_eq!(
        manifest.config_schema["format"]
            .default
            .as_ref()
            .unwrap()
            .as_str(),
        Some("text")
    );
}

#[test]
fn dispatches_schema_before_shape_and_preserves_schema_1_strictness() {
    let nested = r#"
schema_version = 1
[module]
name = "legacy"
version = "0.1.0"
description = "Legacy nested module"
kind = "kernel-service"
phase = "early-boot"
crate_path = "."
[implementation]
crate = "legacy"
package = "legacy"
registration = "legacy::REGISTRATION"
no_std = true
"#;
    let flat = r#"
schema = 1
name = "legacy-flat"
version = "0.1.0"
description = "Legacy flat module"
kind = "kernel-service"
init_phase = "early-boot"
implementation = "."
"#;
    let nested = parse(nested);
    let flat = parse(flat);
    assert_eq!(nested.schema_version, 1);
    assert_eq!(nested.compatibility.framework, "*");
    assert!(nested.implementation.default_features);
    assert_eq!(flat.implementation.registration, "legacy_flat::register");

    let unknown_legacy = r#"
schema_version = 1
[module]
name = "legacy"
version = "0.1.0"
description = "Legacy nested module"
kind = "kernel-service"
phase = "early-boot"
crate_path = "."
[implementation]
crate = "legacy"
package = "legacy"
registration = "legacy::REGISTRATION"
no_std = true
default_features = false
"#;
    assert!(matches!(
        ModuleManifest::from_toml_str(unknown_legacy),
        Err(Error::Toml { .. })
    ));

    let wrong_schema_key = valid_manifest("metrics").replacen("schema_version", "schema", 1);
    assert!(ModuleManifest::from_toml_str(&wrong_schema_key).is_err());
}

#[test]
fn rejects_unknown_fields_invalid_names_and_invalid_semver() {
    let unknown = valid_manifest("metrics")
        .replace("[compatibility]", "unexpected = true\n\n[compatibility]");
    assert!(matches!(
        ModuleManifest::from_toml_str(&unknown),
        Err(Error::Toml { .. })
    ));

    let invalid_name =
        valid_manifest("metrics").replace("name = \"metrics\"", "name = \"Invalid_Name\"");
    assert!(ModuleManifest::from_toml_str(&invalid_name).is_err());

    let invalid_version =
        valid_manifest("metrics").replace("version = \"0.1.0\"", "version = \"not-semver\"");
    assert!(ModuleManifest::from_toml_str(&invalid_version).is_err());
}

#[test]
fn requires_and_validates_package_metadata() {
    let missing_publisher = valid_manifest("metrics").replace("publisher = \"example-labs\"\n", "");
    assert!(matches!(
        ModuleManifest::from_toml_str(&missing_publisher),
        Err(Error::Toml { .. })
    ));

    for invalid in [
        valid_manifest("metrics").replace("license = \"MIT\"", "license = \"MIT; rm\""),
        valid_manifest("metrics").replace("license = \"MIT\"", "license = \"MIT OR\""),
        valid_manifest("metrics").replace(
            "repository = \"https://example.com/custom-os-metrics\"",
            "repository = \"http://example.com/custom-os-metrics\"",
        ),
        valid_manifest("metrics").replace(
            "repository = \"https://example.com/custom-os-metrics\"",
            "repository = \"https://example..com/custom-os-metrics\"",
        ),
        valid_manifest("metrics").replace(
            "authors = [\"Example Author\"]",
            "authors = [\"Example Author\", \"Example Author\"]",
        ),
    ] {
        assert!(ModuleManifest::from_toml_str(&invalid).is_err());
    }
}

#[test]
fn semantic_diagnostics_include_manifest_path_value_expectation_and_example() {
    let invalid =
        valid_manifest("metrics").replace("crate_path = \".\"", "crate_path = \"../escape\"");
    let error = ModuleManifest::from_toml_str(&invalid).unwrap_err();
    let rendered = error.to_string();
    assert!(rendered.contains("<inline module.toml>"));
    assert!(rendered.contains("build.crate_path `../escape`"));
    assert!(rendered.contains("expected a relative path"));
    assert!(rendered.contains("for example `.`"));
}

#[test]
fn rejects_incompatible_framework_sdk_target_and_toolchain() {
    for invalid in [
        valid_manifest("metrics").replace("framework = \"^0.1.0\"", "framework = \">=9.0.0\""),
        valid_manifest("metrics").replace("sdk = \"^1.0.0\"", "sdk = \">=9.0.0\""),
        valid_manifest("metrics").replace(
            "architectures = [\"x86_64\"]",
            "architectures = [\"aarch64\"]",
        ),
        valid_manifest("metrics").replace("boot_modes = [\"uefi\"]", "boot_modes = [\"bios\"]"),
        valid_manifest("metrics").replace(MODULE_SDK_RUST_TOOLCHAIN, "nightly-2099-01-01"),
    ] {
        assert!(ModuleManifest::from_toml_str(&invalid).is_err());
    }
}

#[test]
fn validates_dependency_requirements_and_catalog_versions() {
    let helper = parse(&valid_manifest("helper"));
    let consumer = parse(&valid_manifest("consumer").replace(
        "dependencies = {}\noptional_dependencies = {}",
        "dependencies = { helper = \"^0.1.0\" }\noptional_dependencies = {}",
    ));
    ModuleCatalog::from_manifests([helper.clone(), consumer]).unwrap();

    let incompatible = parse(&valid_manifest("consumer").replace(
        "dependencies = {}\noptional_dependencies = {}",
        "dependencies = { helper = \">=2.0.0\" }\noptional_dependencies = {}",
    ));
    assert!(matches!(
        ModuleCatalog::from_manifests([helper, incompatible]),
        Err(Error::IncompatibleDependencyVersion { dependency, .. }) if dependency == "helper"
    ));

    let invalid_requirement = valid_manifest("consumer").replace(
        "dependencies = {}\noptional_dependencies = {}",
        "dependencies = { helper = \"not-semver\" }\noptional_dependencies = {}",
    );
    assert!(ModuleManifest::from_toml_str(&invalid_requirement).is_err());
}

#[test]
fn rejects_wildcard_requirements_not_supported_by_the_json_schema() {
    for requirement in [
        "*", "x", "X", "1.*", "1.x", "1.X", "1.2.*", "=1.*", ">=1.x", "~1.2.X", " x ", " >= 1.* ",
    ] {
        let manifest = valid_manifest("consumer").replace(
            "dependencies = {}\noptional_dependencies = {}",
            &format!(
                "dependencies = {{ helper = \"{requirement}\" }}\noptional_dependencies = {{}}"
            ),
        );
        assert!(matches!(
            ModuleManifest::from_toml_str(&manifest),
            Err(Error::InvalidManifest { message, .. }) if message.contains("wildcard")
        ));
    }

    let prerelease = valid_manifest("consumer").replace(
        "dependencies = {}\noptional_dependencies = {}",
        "dependencies = { helper = \"1.2.3-x\" }\noptional_dependencies = {}",
    );
    assert!(ModuleManifest::from_toml_str(&prerelease).is_ok());
}

#[test]
fn validates_optional_dependency_feature_activation() {
    let valid = valid_manifest("metrics")
        .replace(
            "optional_dependencies = {}",
            "optional_dependencies = { helper = \"^0.1.0\" }",
        )
        .replace(
            "features = {}",
            "features = { helper-support = [\"helper\"] }",
        );
    parse(&valid);

    let missing_activation = valid_manifest("metrics").replace(
        "optional_dependencies = {}",
        "optional_dependencies = { helper = \"^0.1.0\" }",
    );
    assert!(ModuleManifest::from_toml_str(&missing_activation).is_err());

    let unknown_optional = valid_manifest("metrics").replace(
        "features = {}",
        "features = { helper-support = [\"helper\"] }",
    );
    assert!(ModuleManifest::from_toml_str(&unknown_optional).is_err());

    let invalid_build_feature = valid_manifest("metrics").replace(
        "features = [\"stable-output\"]",
        "features = [\"bad feature\"]",
    );
    assert!(ModuleManifest::from_toml_str(&invalid_build_feature).is_err());
}

#[test]
fn enforces_conflicts_and_exclusive_capabilities() {
    let self_conflict =
        valid_manifest("metrics").replace("conflicts = []", "conflicts = [\"metrics\"]");
    assert!(ModuleManifest::from_toml_str(&self_conflict).is_err());

    let alpha = parse(&valid_manifest("alpha").replace("conflicts = []", "conflicts = [\"beta\"]"));
    let beta = parse(&valid_manifest("beta"));
    let catalog = ModuleCatalog::from_manifests([alpha, beta]).unwrap();
    assert!(matches!(
        catalog.resolve(["alpha", "beta"]),
        Err(Error::ModuleConflict { .. })
    ));

    let exclusive = parse(
        &valid_manifest("alpha")
            .replace(
                "provides = [\"metrics.read\"]",
                "provides = [\"service.primary\"]",
            )
            .replace(
                "exclusive_provides = []",
                "exclusive_provides = [\"service.primary\"]",
            ),
    );
    let alternate = parse(&valid_manifest("beta").replace(
        "provides = [\"metrics.read\"]",
        "provides = [\"service.primary\"]",
    ));
    let catalog = ModuleCatalog::from_manifests([exclusive, alternate]).unwrap();
    assert!(matches!(
        catalog.resolve(["alpha", "beta"]),
        Err(Error::ExclusiveCapabilityConflict { capability, .. })
            if capability == "service.primary"
    ));
}

#[test]
fn rejects_unsafe_paths_and_invalid_exclusive_declarations() {
    let unsafe_path =
        valid_manifest("metrics").replace("crate_path = \".\"", "crate_path = \"../outside\"");
    assert!(matches!(
        ModuleManifest::from_toml_str(&unsafe_path),
        Err(Error::InvalidManifest { .. })
    ));

    let invalid_exclusive = valid_manifest("metrics").replace(
        "exclusive_provides = []",
        "exclusive_provides = [\"service.primary\"]",
    );
    assert!(ModuleManifest::from_toml_str(&invalid_exclusive).is_err());
}

#[test]
fn published_json_schema_is_schema_2_and_strict() {
    let schema: serde_json::Value = serde_json::from_str(include_str!(
        "../../../schemas/custom-os-module.schema.json"
    ))
    .unwrap();
    assert_eq!(schema["properties"]["schema_version"]["const"], 2);
    assert_eq!(schema["additionalProperties"], false);
    assert!(
        schema["required"]
            .as_array()
            .unwrap()
            .contains(&"build".into())
    );
}
