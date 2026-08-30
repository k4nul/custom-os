use std::collections::BTreeSet;
use std::path::PathBuf;

use custom_os_module_package::{
    LOCK_SCHEMA_VERSION, LockedDependency, LockedFramework, LockedModule, LockedModuleSource,
    ModuleLock,
};
use serde_json::{Value, json};

const SCHEMA: &str = include_str!("../../../schemas/custom-os-lock.schema.json");

fn keys(value: &Value) -> BTreeSet<&str> {
    value
        .as_object()
        .expect("JSON object")
        .keys()
        .map(String::as_str)
        .collect()
}

fn required(schema: &Value) -> BTreeSet<&str> {
    schema["required"]
        .as_array()
        .expect("required array")
        .iter()
        .map(|value| value.as_str().expect("required property name"))
        .collect()
}

fn digest(byte: char) -> String {
    std::iter::repeat_n(byte, 64).collect()
}

fn revision(byte: char) -> String {
    std::iter::repeat_n(byte, 40).collect()
}

fn module(source: LockedModuleSource) -> LockedModule {
    LockedModule {
        name: "example".into(),
        version: "1.2.3".into(),
        package: "custom-os-module-example".into(),
        registration: "example_module::REGISTRATION".into(),
        source,
        manifest_hash: digest('b'),
        content_hash: digest('c'),
        license: "MIT".into(),
        initialization_phase: "runtime-ready".into(),
        dependencies: vec![LockedDependency {
            name: "serial".into(),
            requirement: "^0.2".into(),
            optional: false,
        }],
        capabilities_provided: vec!["example.command".into()],
        capabilities_required: vec!["serial.output".into()],
        features: vec!["fast".into()],
    }
}

#[test]
fn published_lock_schema_has_the_complete_strict_wire_shape() {
    let schema: Value = serde_json::from_str(SCHEMA).expect("valid JSON schema syntax");

    assert_eq!(
        schema["$schema"],
        "https://json-schema.org/draft/2020-12/schema"
    );
    assert_eq!(schema["properties"]["schema"]["const"], LOCK_SCHEMA_VERSION);
    assert_eq!(schema["additionalProperties"], false);
    assert_eq!(required(&schema), keys(&schema["properties"]));

    for definition in ["framework", "module", "dependency"] {
        let object = &schema["$defs"][definition];
        assert_eq!(object["additionalProperties"], false, "{definition}");
        assert_eq!(
            required(object),
            keys(&object["properties"]),
            "{definition}"
        );
    }

    let sources = schema["$defs"]["source"]["oneOf"]
        .as_array()
        .expect("source variants");
    assert_eq!(sources.len(), 3);
    for source in sources {
        assert_eq!(source["additionalProperties"], false);
        assert!(required(source).is_subset(&keys(&source["properties"])));
    }
    assert_eq!(sources[0]["properties"]["kind"]["const"], "built-in");
    assert_eq!(sources[1]["properties"]["kind"]["const"], "path");
    assert_eq!(sources[2]["properties"]["kind"]["const"], "git");

    let description = schema["description"].as_str().expect("schema description");
    assert!(description.contains("ordering"));
    assert!(description.contains("cannot express"));
}

#[test]
fn serde_wire_fields_match_the_published_object_contracts() {
    let schema: Value = serde_json::from_str(SCHEMA).unwrap();
    let lock = ModuleLock {
        schema: LOCK_SCHEMA_VERSION,
        framework: LockedFramework {
            version: "0.2.0".into(),
            repository: "https://github.com/k4nul/custom-os".into(),
            revision: revision('a'),
            content_hash: digest('a'),
        },
        sdk_api: "1.0.0".into(),
        module_manifest_schema: 2,
        rust_toolchain: "nightly-2026-07-20".into(),
        target: "x86_64-unknown-none".into(),
        boot_mode: "uefi".into(),
        profile: "developer".into(),
        config_hash: digest('d'),
        graph_hash: digest('e'),
        initialization_order: vec!["example".into()],
        modules: vec![module(LockedModuleSource::Path {
            path: PathBuf::from("../example"),
        })],
    };
    let wire = serde_json::to_value(lock).unwrap();

    assert_eq!(keys(&wire), keys(&schema["properties"]));
    assert_eq!(
        keys(&wire["framework"]),
        keys(&schema["$defs"]["framework"]["properties"])
    );
    assert_eq!(
        keys(&wire["modules"][0]),
        keys(&schema["$defs"]["module"]["properties"])
    );
    assert_eq!(
        keys(&wire["modules"][0]["dependencies"][0]),
        keys(&schema["$defs"]["dependency"]["properties"])
    );

    let variants = [
        (
            LockedModuleSource::BuiltIn {
                framework_revision: revision('a'),
            },
            json!({"kind": "built-in", "framework_revision": revision('a')}),
        ),
        (
            LockedModuleSource::Path {
                path: PathBuf::from("../example"),
            },
            json!({"kind": "path", "path": "../example"}),
        ),
        (
            LockedModuleSource::Git {
                repository: "https://example.com/modules/example".into(),
                commit: revision('f'),
                subdirectory: Some(PathBuf::from("modules/example")),
            },
            json!({
                "kind": "git",
                "repository": "https://example.com/modules/example",
                "commit": revision('f'),
                "subdirectory": "modules/example"
            }),
        ),
    ];
    for (source, expected) in variants {
        assert_eq!(serde_json::to_value(source).unwrap(), expected);
    }
}

#[test]
fn strict_shapes_exclude_unknown_fields_and_git_subdirectory_is_optional() {
    let schema: Value = serde_json::from_str(SCHEMA).unwrap();
    let source_variants = schema["$defs"]["source"]["oneOf"].as_array().unwrap();
    let git = &source_variants[2];

    assert!(!required(git).contains("subdirectory"));
    assert!(keys(&git["properties"]).contains("subdirectory"));

    for object in [
        &schema,
        &schema["$defs"]["framework"],
        &schema["$defs"]["module"],
        &schema["$defs"]["dependency"],
        &source_variants[0],
        &source_variants[1],
        &source_variants[2],
    ] {
        assert_eq!(object["additionalProperties"], false);
        assert!(!keys(&object["properties"]).contains("unexpected"));
    }
}
