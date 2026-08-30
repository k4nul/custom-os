use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use os_config::{Error, MODULE_SDK_RUST_TOOLCHAIN, ModuleCatalog};

#[test]
fn loads_mixed_catalog_and_validates_external_graph_contracts() {
    let temporary = TestDirectory::new();
    let built_in = temporary.path.join("built-in/module.toml");
    let helper = temporary.path.join("helper/custom-os-module.toml");
    let consumer = temporary.path.join("consumer/custom-os-module.toml");
    write(&built_in, &legacy_manifest("builtin"));
    write(
        &helper,
        &external_manifest(
            "helper",
            r#"{ builtin = "^0.1.0" }"#,
            r#"["helper.service"]"#,
            "[]",
        ),
    );
    write(
        &consumer,
        &external_manifest(
            "consumer",
            r#"{ helper = "^0.1.0" }"#,
            "[]",
            r#"["helper.service"]"#,
        ),
    );

    let catalog = ModuleCatalog::load_with_manifest_files(
        [temporary.path.clone()],
        [consumer.clone(), helper.clone()],
    )
    .unwrap();
    assert_eq!(catalog.len(), 3);
    assert_eq!(catalog.get("helper").unwrap().manifest_path, helper);
    assert_eq!(
        catalog.get("helper").unwrap().manifest.manifest_path,
        catalog.get("helper").unwrap().manifest_path
    );
    assert_eq!(
        catalog.resolve(["consumer"]).unwrap().init_order(),
        ["builtin", "helper", "consumer"]
    );
}

#[test]
fn rejects_duplicate_identity_across_recursive_and_explicit_manifests() {
    let temporary = TestDirectory::new();
    let built_in = temporary.path.join("built-in/module.toml");
    let external = temporary.path.join("external/custom-os-module.toml");
    write(&built_in, &legacy_manifest("shared"));
    write(&external, &external_manifest("shared", "{}", "[]", "[]"));

    assert!(matches!(
        ModuleCatalog::load_with_manifest_files([temporary.path.clone()], [external]),
        Err(Error::DuplicateModule { name, .. }) if name == "shared"
    ));
}

#[test]
fn loads_only_the_explicit_external_manifest() {
    let temporary = TestDirectory::new();
    let selected = temporary.path.join("selected/custom-os-module.toml");
    let unrelated = temporary.path.join("unrelated/custom-os-module.toml");
    write(&selected, &external_manifest("selected", "{}", "[]", "[]"));
    write(
        &unrelated,
        &external_manifest("unrelated", "{}", "[]", "[]"),
    );

    let catalog = ModuleCatalog::load_with_manifest_files(
        [temporary.path.clone()],
        [selected.clone(), selected.clone()],
    )
    .unwrap();
    assert_eq!(catalog.len(), 1);
    assert_eq!(catalog.get("selected").unwrap().manifest_path, selected);
    assert!(!catalog.contains("unrelated"));
}

#[test]
fn enforces_the_manifest_limit_across_combined_inputs() {
    let temporary = TestDirectory::new();
    write(
        &temporary.path.join("built-in/module.toml"),
        &legacy_manifest("builtin"),
    );
    let mut explicit = Vec::new();
    for index in 0..1_024 {
        let path = temporary
            .path
            .join(format!("external/{index}/custom-os-module.toml"));
        write(&path, "");
        explicit.push(path);
    }

    assert!(matches!(
        ModuleCatalog::load_with_manifest_files([temporary.path.clone()], explicit),
        Err(Error::InvalidConfig(message)) if message.contains("more than 1024 manifests")
    ));
}

#[test]
fn rejects_a_non_regular_explicit_manifest() {
    let temporary = TestDirectory::new();
    let directory = temporary.path.join("custom-os-module.toml");
    std::fs::create_dir(&directory).unwrap();

    assert!(matches!(
        ModuleCatalog::load_with_manifest_files(
            std::iter::empty::<PathBuf>(),
            [directory]
        ),
        Err(Error::InvalidConfig(message)) if message.contains("regular non-symlink file")
    ));
}

#[cfg(unix)]
#[test]
fn rejects_a_symlink_explicit_manifest() {
    use std::os::unix::fs::symlink;

    let temporary = TestDirectory::new();
    let target = temporary.path.join("target/custom-os-module.toml");
    let link = temporary.path.join("linked-custom-os-module.toml");
    write(&target, &external_manifest("linked", "{}", "[]", "[]"));
    symlink(&target, &link).unwrap();

    assert!(matches!(
        ModuleCatalog::load_with_manifest_files(std::iter::empty::<PathBuf>(), [link]),
        Err(Error::InvalidConfig(message)) if message.contains("regular non-symlink file")
    ));
}

fn legacy_manifest(name: &str) -> String {
    format!(
        r#"
schema_version = 1

[module]
name = "{name}"
version = "0.1.0"
description = "Built-in fixture"
kind = "kernel-service"
phase = "runtime-ready"
crate_path = "."
dependencies = []
optional_dependencies = []
provides = []
requires = []
shell_commands = []

[implementation]
crate = "{name}"
package = "{name}"
registration = "{name}::REGISTRATION"
no_std = true
unsafe_allowed = false
"#
    )
}

fn external_manifest(name: &str, dependencies: &str, provides: &str, requires: &str) -> String {
    let crate_name = name.replace('-', "_");
    format!(
        r#"
schema_version = 2

[package]
display_name = "{name} fixture"
authors = ["Fixture Author"]
publisher = "fixture-labs"
license = "MIT"
repository = "https://example.com/{name}"
documentation = "https://docs.example.com/{name}"
keywords = ["fixture"]

[compatibility]
framework = "^0.2.0"
sdk = "^1.0.0"
architectures = ["x86_64"]
boot_modes = ["uefi"]
rust_toolchain = "{MODULE_SDK_RUST_TOOLCHAIN}"

[module]
name = "{name}"
version = "0.1.0"
description = "External fixture"
kind = "diagnostics"
phase = "runtime-ready"
dependencies = {dependencies}
optional_dependencies = {{}}
provides = {provides}
exclusive_provides = []
requires = {requires}
commands = ["{name}"]
features = {{}}
conflicts = []

[build]
crate_path = "."
package = "fixture-{name}"
registration = "{crate_name}::REGISTRATION"
no_std = true
unsafe_allowed = false
default_features = false
features = []
target_features = []
build_rs = false
generated_code = false

[config_schema]
"#
    )
}

fn write(path: &Path, contents: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, contents).unwrap();
}

struct TestDirectory {
    path: PathBuf,
}

impl TestDirectory {
    fn new() -> Self {
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "custom-os-external-catalog-test-{}-{}",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        Self { path }
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}
