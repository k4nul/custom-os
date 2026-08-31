# Module SDK

`custom-os-module-sdk` is the supported author-facing facade for independent
modules. Framework 0.2 implements SDK API `1.0.0`; the Cargo package itself is
version `0.2.0`. Those version axes are intentionally separate.

The SDK is a **source-level Rust API** for statically linked `no_std` crates. It
does not define a stable binary ABI, dynamic loading, process isolation, syscall
ABI, or sandbox. An external package is recompiled with the generated kernel.

## Public surface

The facade re-exports the limited contracts needed by module authors:

- `ModuleMetadata`, `ModuleRegistration`, `ModuleKind`, and `InitPhase`;
- `InitializationContext`, `ModuleResult`, and typed module errors;
- `Capability` declarations;
- `ShellCommand`, command handlers, output, and typed command errors;
- read-only `module_configuration`, `runtime_info`, `system_metrics`, and
  `initialization_records` accessors; and
- `error!`, `warn!`, `info!`, `debug!`, and `trace!` logging macros that use the
  initialization context.

The `prelude` exports the same common authoring surface. Framework mutation
functions, logger/metrics installers, the mutable command registry, kernel
configuration, raw platform state, and constructors that could forge an
initialization context are intentionally not public through the SDK.

## Dependency contract

External packages use one exact dependency:

```toml
[dependencies]
custom-os-module-sdk = "=0.2.0"
```

In v0.2 the package is not promised on crates.io. The scaffold's local and CI
instructions supply it from a trusted custom-os checkout using a Cargo
`[patch.crates-io]`, while retaining the exact package requirement. Generated OS
manifests apply the trusted framework patch when an external module is active.

Do not depend directly on `custom-os-kernel-core`,
`custom-os-module-api`, registry-generation code, platform drivers, or another
framework-internal crate. Doing so bypasses the supported boundary and can also
be rejected by package policy.

## Compatibility

The package manifest must independently match:

```toml
[compatibility]
framework = "^0.2.0"
sdk = "^1.0.0"
architectures = ["x86_64"]
boot_modes = ["uefi"]
rust_toolchain = "nightly-2026-07-20"
```

SemVer requirements are checked against the current framework and SDK API.
Architecture, boot mode, and toolchain are exact supported sets in this release.
The generated kernel also checks that the linked registration matches the
resolved manifest contract before initialization.

SDK API 1.0.0 is the declared source contract for v0.2, but this does not make
the experimental kernel or every Rust implementation detail permanently stable.
Compatibility evidence must include compiling an independent crate against the
exact framework revision. See [Compatibility](COMPATIBILITY.md) and the
[external scaffold](../templates/external-module).
