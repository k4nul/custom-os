use os_config::{Error, ModuleSourcePolicy, OsConfig, SCHEMA_VERSION};

const MINIMAL_CONFIG: &str = r#"
schema = 2

[os]
name = "Source Test OS"
version = "0.1.0"
vendor = "custom-os-test"

[target]
architecture = "x86_64"
boot = "uefi"

[modules]
enabled = ["serial", "logger", "memory", "console", "greeting", "metrics"]
"#;

const CONFIGURED_SOURCES: &str = r#"
[modules.sources]
greeting = "../external/greeting"
metrics = "git+https://example.com/modules.git?tag=v0.1.0&subdir=metrics"

[modules.policy]
allow_network = false
allow_local_git = true
allow_dirty_paths = true
allow_unlocked_builds = true
allow_build_scripts = true
allow_proc_macros = true
allow_native_dependencies = true
allow_generated_code = true
allow_unsafe_code = true
allowed_licenses = ["MIT", "Apache-2.0"]
denied_licenses = ["GPL-3.0-only"]
max_source_bytes = 1048576
max_source_files = 100
"#;

#[test]
fn parses_schema_2_sources_and_policy_deterministically() {
    let config = OsConfig::from_toml_str(&format!("{MINIMAL_CONFIG}{CONFIGURED_SOURCES}"))
        .expect("schema-2 source configuration");

    assert_eq!(config.schema, SCHEMA_VERSION);
    assert_eq!(config.modules.sources["greeting"], "../external/greeting");
    assert!(!config.modules.policy.allow_network);
    assert!(config.modules.policy.allow_local_git);
    assert!(config.modules.policy.allow_dirty_paths);
    assert!(config.modules.policy.allow_unlocked_builds);
    assert!(config.modules.policy.allow_build_scripts);
    assert!(config.modules.policy.allow_proc_macros);
    assert!(config.modules.policy.allow_native_dependencies);
    assert!(config.modules.policy.allow_generated_code);
    assert!(config.modules.policy.allow_unsafe_code);
    assert_eq!(config.modules.policy.max_source_bytes, 1_048_576);
    assert_eq!(config.modules.policy.max_source_files, 100);

    let encoded = config.to_toml_string().expect("deterministic TOML");
    assert!(encoded.find("greeting =").unwrap() < encoded.find("metrics =").unwrap());
    assert!(encoded.find("Apache-2.0").unwrap() < encoded.find("MIT").unwrap());
    assert_eq!(OsConfig::from_toml_str(&encoded).unwrap(), config);
}

#[test]
fn source_policy_defaults_match_the_package_boundary() {
    let config = OsConfig::from_toml_str(MINIMAL_CONFIG).unwrap();
    assert_eq!(config.modules.policy, ModuleSourcePolicy::default());

    let policy = &config.modules.policy;
    assert!(policy.allow_network);
    assert!(!policy.allow_local_git);
    assert!(!policy.allow_dirty_paths);
    assert!(!policy.allow_unlocked_builds);
    assert!(!policy.allow_build_scripts);
    assert!(!policy.allow_proc_macros);
    assert!(!policy.allow_native_dependencies);
    assert!(!policy.allow_generated_code);
    assert!(!policy.allow_unsafe_code);
    assert!(policy.allowed_licenses.is_empty());
    assert!(policy.denied_licenses.is_empty());
    assert_eq!(policy.max_source_bytes, 16 * 1024 * 1024);
    assert_eq!(policy.max_source_files, 4_096);
}

#[test]
fn legacy_schema_requires_the_explicit_migration_parser() {
    let legacy = MINIMAL_CONFIG.replacen("schema = 2", "schema = 1", 1);
    assert!(matches!(
        OsConfig::from_toml_str(&legacy),
        Err(Error::InvalidConfig(message)) if message.contains("unsupported schema 1")
    ));

    let migrated = OsConfig::from_legacy_toml_str_for_migration(&legacy).unwrap();
    assert_eq!(migrated.schema, SCHEMA_VERSION);
    assert!(migrated.modules.sources.is_empty());
    assert_eq!(migrated.modules.policy, ModuleSourcePolicy::default());

    let schema_2 = OsConfig::from_legacy_toml_str_for_migration(MINIMAL_CONFIG);
    assert!(matches!(
        schema_2,
        Err(Error::InvalidConfig(message)) if message.contains("requires schema 1")
    ));

    let legacy_with_sources = format!("{legacy}{CONFIGURED_SOURCES}");
    assert!(matches!(
        OsConfig::from_legacy_toml_str_for_migration(&legacy_with_sources),
        Err(Error::InvalidConfig(message)) if message.contains("schema 1 cannot declare")
    ));
}

#[test]
fn accepts_a_source_for_a_transitive_dependency() {
    let source = format!("{MINIMAL_CONFIG}\n[modules.sources]\nhelper = \"../external/helper\"\n");
    let config = OsConfig::from_toml_str(&source).unwrap();
    assert_eq!(config.modules.sources["helper"], "../external/helper");
}

#[test]
fn rejects_invalid_source_declarations() {
    assert_invalid_config(
        &format!("{MINIMAL_CONFIG}\n[modules.sources]\nBadName = \"../module\"\n"),
        "module name",
    );
    assert_invalid_config(
        &format!("{MINIMAL_CONFIG}\n[modules.sources]\ngreeting = \"\"\n"),
        "must contain 1 to 2048 bytes",
    );
    assert_invalid_config(
        &format!("{MINIMAL_CONFIG}\n[modules.sources]\ngreeting = \" ../module\"\n"),
        "surrounding whitespace",
    );
    assert_invalid_config(
        &format!("{MINIMAL_CONFIG}\n[modules.sources]\ngreeting = \"git+file:///tmp/module\"\n"),
        "only https",
    );
    assert_invalid_config(
        &format!("{MINIMAL_CONFIG}\n[modules.sources]\ngreeting = \"serial\"\n"),
        "external path or Git source",
    );
    assert_invalid_config(
        &format!("{MINIMAL_CONFIG}\n[modules.sources]\ngreeting = \"git+https://example.com\"\n"),
        "repository path",
    );
    assert_invalid_config(
        &format!(
            "{MINIMAL_CONFIG}\n[modules.sources]\ngreeting = \"../same\"\nmetrics = \"../same\"\n"
        ),
        "declare the same source",
    );
}

#[test]
fn rejects_sources_rejected_by_the_package_parser() {
    let invalid = [
        (
            "git+https://example.com/module?rev=abc",
            "full 40-character hexadecimal commit ID",
        ),
        (
            "git+https://example.com/module?branch=main&tag=v1",
            "exactly one tag, branch, revision, or fragment",
        ),
        (
            "git+https://example.com/module?version=v1",
            "unsupported Git source parameter",
        ),
        (
            "git+https://example.com/module?subdir=one&subdir=two",
            "cannot repeat `subdir`",
        ),
        (
            "git+https://example.com/module?subdir=../escape",
            "non-empty relative path",
        ),
        (
            "git+https://example.com/module#v1#v2",
            "cannot contain more than one fragment",
        ),
        ("git+https://example..com/module#v1", "repository authority"),
    ];

    for (source, expected) in invalid {
        assert_invalid_config(
            &format!("{MINIMAL_CONFIG}\n[modules.sources]\ngreeting = \"{source}\"\n"),
            expected,
        );
    }
}

#[test]
fn rejects_normalized_duplicate_git_source_identities() {
    let source = format!(
        "{MINIMAL_CONFIG}\n[modules.sources]\ngreeting = \"git+https://EXAMPLE.COM/org/modules.git?tag=v1.0.0&subdir=greeting\"\nmetrics = \"git+https://example.com/org/modules?subdir=greeting&tag=v1.0.0\"\n"
    );
    assert_invalid_config(&source, "declare the same source identity");
}

#[test]
fn rejects_unknown_or_contradictory_policy_settings() {
    assert_toml_error(
        &format!("{MINIMAL_CONFIG}\n[modules.policy]\nallow_magic = true\n"),
        "unknown field",
    );
    assert_toml_error(
        &format!("{MINIMAL_CONFIG}\n[modules.policy]\nallowed_licenses = [\"MIT\", \"MIT\"]\n"),
        "duplicate value",
    );
    assert_invalid_config(
        &format!(
            "{MINIMAL_CONFIG}\n[modules.policy]\nallowed_licenses = [\"MIT\"]\ndenied_licenses = [\"MIT\"]\n"
        ),
        "both allowed and denied",
    );
    assert_invalid_config(
        &format!("{MINIMAL_CONFIG}\n[modules.policy]\nallowed_licenses = [\"\"]\n"),
        "module policy license",
    );
    assert_invalid_config(
        &format!("{MINIMAL_CONFIG}\n[modules.policy]\nallowed_licenses = [\"MIT OR\"]\n"),
        "ended before a license identifier",
    );
    assert_invalid_config(
        &format!("{MINIMAL_CONFIG}\n[modules.policy]\nmax_source_bytes = 0\n"),
        "max_source_bytes",
    );
    assert_invalid_config(
        &format!("{MINIMAL_CONFIG}\n[modules.policy]\nmax_source_files = 100001\n"),
        "max_source_files",
    );
}

fn assert_invalid_config(source: &str, expected: &str) {
    assert!(matches!(
        OsConfig::from_toml_str(source),
        Err(Error::InvalidConfig(message)) if message.contains(expected)
    ));
}

fn assert_toml_error(source: &str, expected: &str) {
    assert!(matches!(
        OsConfig::from_toml_str(source),
        Err(Error::Toml { source, .. }) if source.to_string().contains(expected)
    ));
}
