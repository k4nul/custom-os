# Compatibility

custom-os keeps seven version axes separate:

| Axis | v0.2 development value | Meaning |
| --- | --- | --- |
| Framework | `0.2.0` | Host/kernel implementation and generated-project contract. |
| SDK Cargo package | `custom-os-module-sdk = 0.2.0` | Exact Rust package supplied by the trusted checkout. |
| SDK API | `1.0.0` | Author-facing source API checked by external manifests. |
| External manifest | schema `2` | `custom-os-module.toml` structure and semantics. |
| Module lock | schema `1` | Canonical `custom-os.lock` representation. |
| Module | package-specific SemVer | One selected version per module name. |
| Toolchain/target | `nightly-2026-07-20`, `x86_64-unknown-none`, UEFI | Exact compilation/platform baseline. |

The SDK API is source-level only. Modules are rebuilt and statically linked;
there is no binary compatibility promise or dynamic module ABI.

## Manifest checks

An external module states its requirements explicitly:

```toml
[compatibility]
framework = "^0.2.0"
sdk = "^1.0.0"
architectures = ["x86_64"]
boot_modes = ["uefi"]
rust_toolchain = "nightly-2026-07-20"
```

Framework, SDK, and named dependency requirements use SemVer. Architecture,
boot mode, and toolchain must match the exact supported release set. Unsupported
kernel target features fail before Cargo; the current accepted baseline names
are `fxsr` and `x87`, and arbitrary manifest target features are not translated
into rustflags.

## Evidence

```console
custom-os module check <source>
custom-os module graph --format json
custom-os module verify --all
custom-os module test <source>
```

`module check` validates manifest/package/source compatibility without building
the OS. `module graph` displays the selected version/source and edge set;
canonical lock/repeated-render checks establish determinism. `module verify`
compares against the lock. `module test` supplies the compile,
generated-registry, and kernel harness; strict release evidence uses
`--require-qemu` and must pass `EXTERNAL MODULE READY: <module.name>`, the first
declared command's no-argument execution when applicable, and exit-status checks.
Help output or `--host-only` success does not fully prove compatibility.

Compile success does not prove runtime registration equivalence. The generated
expected contract is checked by kernel core before module initialization, and a
QEMU smoke test must observe the expected marker and exit `33`.

See [Module SDK](MODULE_SDK.md), [Manifest schema](MANIFEST_SCHEMA.md), and
[Dependency resolution](DEPENDENCY_RESOLUTION.md).
