# Writing a module

Choose the package shape first. A project-local module is convenient for one OS;
an external module is independently versioned and installable by path or Git.

## Project-local module

```console
custom-os module new greeting
custom-os module add greeting
custom-os graph
custom-os test --host-only
custom-os build
```

This creates `modules/greeting/module.toml` and uses the project's generated
framework link. It is not an external package and uses the internal manifest
shape.

## Independent external module

Run this with `--project` set to the directory that should receive the new
package:

```console
custom-os --project .. module new greeting --external
custom-os module check ../greeting
custom-os module install ../greeting
custom-os module lock
```

The standalone scaffold contains:

```text
greeting/
  .github/workflows/ci.yml
  Cargo.lock
  Cargo.toml
  LICENSE
  README.md
  custom-os-module.toml
  rust-toolchain.toml
  src/lib.rs
  tests/compatibility.rs
```

The scaffold pins its CI example to the framework `HEAD` used for generation.
That checkout must have the official custom-os origin and the commit must be
reachable from a published origin branch or matching release tag; set
`CUSTOM_OS_FRAMEWORK_ROOT` to such a checkout when the CLI was built elsewhere.
This prevents a generated module workflow from silently tracking `main` or an
unpublished local commit.

Its only direct external dependency should be the author-facing
`custom-os-module-sdk = "=0.2.0"`. The package version (`0.2.0`) and SDK API
version (`1.0.0`) are distinct. v0.2 supplies the SDK from a trusted custom-os
checkout through a Cargo patch; the SDK is a source-level Rust API, not a stable
binary ABI or dynamic-loading interface.

## Registration

Use the SDK or its prelude, export the exact registration path declared by
`build.registration`, and keep metadata byte-for-byte equivalent where the
runtime contract compares it:

```rust
#![no_std]
#![forbid(unsafe_code)]

use custom_os_module_sdk::prelude::*;

fn initialize(context: &InitializationContext) -> ModuleResult {
    custom_os_module_sdk::info!(context, "EXTERNAL MODULE READY: greeting");
    Ok(())
}

pub const REGISTRATION: ModuleRegistration = ModuleRegistration {
    metadata: ModuleMetadata {
        name: "greeting",
        version: "0.1.0",
        description: "A configurable greeting command.",
        kind: ModuleKind::ShellCommand,
        dependencies: &[],
        optional_dependencies: &[],
        provides: &[],
        requires: &[Capability::ShellCommands],
        phase: InitPhase::UserInterfaceReady,
        configuration_schema: "salutation:string",
    },
    init: initialize,
    commands,
};
```

Use the working [greeting example](../examples/external-modules/greeting) for
the complete command handler and configuration lookup. Use
[audit-stats](../examples/external-modules/audit-stats) for a read-only module
that consumes `audit.append` and `shell.commands` without reaching through the
SDK into internal audit state.

## Design checklist

1. Choose the latest initialization phase at which prerequisites are available.
2. Declare a named dependency only when the concrete module contract matters;
   otherwise require a capability.
3. Give every dependency a SemVer requirement and activate every optional
   dependency through a declared feature.
4. Keep `custom-os-module.toml`, `Cargo.toml`, and `REGISTRATION` identity in
   sync. The loader and kernel both check different parts of this contract.
5. Bound queues, strings, files, counters, and collections used in kernel space;
   use checked arithmetic where exhaustion is reachable.
6. Return initialization and command failures. Register commands through
   `ShellCommand`; do not add a central shell match arm.
7. Keep ordinary modules safe with `#![forbid(unsafe_code)]`. If unsafe code is
   essential, declare it, require an explicit OS policy exception, document each
   invariant, and treat the module as an expanded trusted boundary.
8. Avoid build scripts, proc macros, native links, generated code, and external
   Cargo dependencies. They are denied or uninspectable under the default policy.
9. Keep build targets outside the source tree because every in-tree file except
   root Git administration data participates in the content identity.
10. Add host-executable tests, a `x86_64-unknown-none` check, and a unique serial
    readiness marker before relying on QEMU evidence.

`module test` derives that marker as
`EXTERNAL MODULE READY: <module.name>`. If the manifest declares shell commands,
the harness also invokes the first command without arguments. Emit the exact
marker during initialization and make that first-command behavior deterministic
and safe to run in the compatibility harness; neither rule is a manifest field.

## Verification

From the module directory, point Cargo at the trusted SDK checkout and keep the
target outside the source tree:

```console
export CUSTOM_OS_FRAMEWORK_ROOT=/path/to/custom-os
CARGO_TARGET_DIR=../.custom-os-target-greeting \
  cargo test --locked --offline \
  --config "patch.crates-io.custom-os-module-sdk.path=\"$CUSTOM_OS_FRAMEWORK_ROOT/crates/module-sdk\""
CARGO_TARGET_DIR=../.custom-os-target-greeting \
  cargo check --locked --offline --target x86_64-unknown-none \
  --config "patch.crates-io.custom-os-module-sdk.path=\"$CUSTOM_OS_FRAMEWORK_ROOT/crates/module-sdk\""
```

Then address the module from its OS project (the example layout has both below
one parent directory):

```console
custom-os --project ../my-os module check ../greeting
custom-os --project ../my-os module verify greeting
custom-os --project ../my-os module test ../greeting --require-qemu
custom-os --project ../my-os test --require-qemu
```

`module test` is part of the v0.2 release contract. A strict run must compile,
generate, build, boot, match the marker, and observe QEMU exit `33`. A successful
parse, help invocation, file-presence check, or `--host-only` run is not
equivalent.

See [Module SDK](MODULE_SDK.md), [Manifest schema](MANIFEST_SCHEMA.md),
[Compatibility](COMPATIBILITY.md), and
[External-module security](EXTERNAL_MODULE_SECURITY.md).
