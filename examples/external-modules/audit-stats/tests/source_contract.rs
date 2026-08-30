const CARGO_MANIFEST: &str = include_str!("../Cargo.toml");
const MODULE_MANIFEST: &str = include_str!("../custom-os-module.toml");
const MODULE_SOURCE: &str = include_str!("../src/lib.rs");

#[test]
fn package_is_standalone_and_uses_only_the_public_sdk_dependency() {
    assert!(CARGO_MANIFEST.contains("\n[workspace]\n"));
    let dependencies = CARGO_MANIFEST.split("[dependencies]").nth(1).unwrap();
    assert_eq!(dependencies.trim(), "custom-os-module-sdk = \"=0.2.0\"");
}

#[test]
fn source_stays_on_the_read_only_sdk_boundary() {
    assert!(MODULE_SOURCE.contains("#![no_std]"));
    assert!(MODULE_SOURCE.contains("EXTERNAL MODULE READY: audit-stats"));
    assert!(MODULE_SOURCE.contains("initialization_records"));
    assert!(MODULE_SOURCE.contains("pub static REGISTRATION"));

    for forbidden in [
        "module_api",
        "audit_module",
        "custom_os_module_audit",
        "install_runtime_catalog",
        "record_init_result",
    ] {
        assert!(
            !MODULE_SOURCE.contains(forbidden),
            "source crossed the public SDK boundary with {forbidden}"
        );
    }
}

#[test]
fn schema_two_manifest_declares_the_registration_contract() {
    assert!(MODULE_MANIFEST.contains("schema_version = 2"));
    assert!(MODULE_MANIFEST.contains("requires = [\"audit.append\", \"shell.commands\"]"));
    assert!(MODULE_MANIFEST.contains("commands = [\"audit-stats\"]"));
    assert!(
        MODULE_MANIFEST.contains("registration = \"custom_os_module_audit_stats::REGISTRATION\"")
    );
}
