# Module manifest

Independent packages use `custom-os-module.toml` with `schema_version = 2`.
Built-in and project-local modules retain framework `module.toml` schema 1 and
are normalized internally; schema 1 is not the public external-package format.

The schema-2 manifest has one required version key and five required tables;
`config_schema` may be an empty table but must be present:

| Section | Contract |
| --- | --- |
| `schema_version` | Exactly `2`. |
| `[package]` | Display name, authors, publisher, license, HTTPS repository/documentation, keywords. |
| `[compatibility]` | Framework and SDK SemVer requirements, supported architecture/boot sets, exact Rust toolchain. |
| `[module]` | Name/version/description, kind, phase, dependency maps, capabilities, commands, feature activation, conflicts. |
| `[build]` | Contained crate path, Cargo package, fully qualified registration, `no_std`, features, target features, and risk declarations. |
| `[config_schema.*]` | Typed, bounded configuration fields and defaults. |

A minimal shell-command package looks like:

```toml
schema_version = 2

[package]
display_name = "Greeting Module"
authors = ["Example Author"]
publisher = "example"
license = "MIT"
repository = "https://github.com/example/custom-os-module-greeting"
documentation = "https://github.com/example/custom-os-module-greeting#readme"
keywords = ["custom-os", "greeting"]

[compatibility]
framework = "^0.2.0"
sdk = "^1.0.0"
architectures = ["x86_64"]
boot_modes = ["uefi"]
rust_toolchain = "nightly-2026-07-20"

[module]
name = "greeting"
version = "0.1.0"
description = "A configurable greeting command."
kind = "shell-command"
phase = "user-interface-ready"
dependencies = {}
optional_dependencies = {}
provides = []
exclusive_provides = []
requires = ["shell.commands"]
commands = ["greet"]
features = {}
conflicts = []

[build]
crate_path = "."
package = "custom-os-module-greeting"
registration = "custom_os_module_greeting::REGISTRATION"
no_std = true
unsafe_allowed = false
default_features = false
features = []
target_features = []
build_rs = false
generated_code = false

[config_schema.salutation]
type = "string"
description = "Text printed by greet."
required = false
default = "hello from external module"
```

Manifest and Cargo `name`, `version`, `license`, and `repository` must match.
`crate_path` and all contained Cargo path dependencies must remain within the
verified source root. The crate root must begin with `#![no_std]`; when
`unsafe_allowed = false`, the next crate attribute must be
`#![forbid(unsafe_code)]`.

The machine-readable constraints and editor integration are in
[Manifest schema](MANIFEST_SCHEMA.md). Security declarations do not grant
permission by themselves; the OS source policy must separately allow each risky
capability. See [External-module security](EXTERNAL_MODULE_SECURITY.md).
