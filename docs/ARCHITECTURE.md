# Architecture

custom-os separates host policy from kernel mechanisms. The host can use the
standard library, parse TOML, traverse manifests, generate source, launch Cargo,
assemble an image, and supervise QEMU. Kernel crates are `no_std`; they receive
only a generated static registry and configuration values.

## Build path

```text
custom-os.toml
  -> Host CLI
  -> Config Validator + Profile Merge
  -> Dependency/Capability Graph
  -> Static Module Registry Generator
  -> x86_64-unknown-none Kernel Build
  -> bootloader 0.11.17 UEFI Image
  -> QEMU + OVMF
  -> Captured Serial Test
```

The typed configuration in `crates/os-config` is the central model. Profile
inheritance and module discovery feed one deterministic graph. Dependency edges
and initialization phases produce a stable order; capability requirements must
have an active provider. The generator turns that result into direct references
to each module's `ModuleRegistration`. There is no runtime manifest scan and no
dynamic code loading.

## Ownership boundaries

| Area | Responsibility |
| --- | --- |
| `crates/custom-os-cli` | Safe project operations, generation, build/run/test orchestration. |
| `crates/os-config` | Schema, profiles, manifests, capabilities, graph validation. |
| `crates/module-api` | `no_std` metadata, registration, command, metrics contracts. |
| `crates/kernel-core` | Boot boundary, platform bootstrap, module initialization, event loop. |
| `crates/image-builder` | Validated ELF-to-UEFI-image conversion. |
| `modules/` | Independently registered kernel services, drivers, commands, and runtime. |
| `profiles/` | Inheritable module and kernel-feature defaults. |
| `templates/` | Standalone project and custom-module scaffolds. |

Hardware-facing unsafe code is restricted to the kernel boundary and platform
drivers; safe modules use `#![forbid(unsafe_code)]`. The exact boundary is in
[the unsafe inventory](UNSAFE_INVENTORY.md).
