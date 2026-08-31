# Architecture

custom-os separates host policy from kernel mechanisms. Host crates use the
standard library to validate configuration and sources, resolve and lock a
module graph, generate Rust/Cargo inputs, compile, inventory, image, and launch
QEMU. Kernel crates are `no_std`; they receive a generated static registry and
validated configuration values.

## Build and evidence path

```text
custom-os.toml + framework.toml + custom-os.lock
  -> config/profile loader
  -> built-in, project, path, and Git source resolver + cache
  -> manifest/package/security/compatibility checks
  -> dependency + capability graph and deterministic init order
  -> generated Cargo dependencies, registry, config, and runtime expectations
  -> x86_64-unknown-none kernel build
  -> deterministic-identifier GPT/UEFI image
  -> CycloneDX SBOM + artifact manifest + SHA256SUMS
  -> QEMU/OVMF serial-marker and debug-exit validation
  -> release-only packaging, attestation, download, and verification gates
```

The final arrow is the tagged-release contract. A local build stops after local
artifacts/evidence, and the existence of release workflow source does not prove
that packaging, attestation, or fresh-download verification ran successfully.

The typed model in `crates/os-config` and package/source primitives in
`crates/module-package` are the host-side source of truth. All sources normalize
to one `ModuleManifest` model before resolution. Built-ins use the legacy
framework `module.toml` shape; independent packages use strict schema-2
`custom-os-module.toml` plus matching Cargo metadata.

The graph expands hard dependencies, feature-activated optional dependencies,
and capability providers. It rejects ambiguity and invalid phase edges, then
uses phase followed by lexical name as deterministic topological tie-breaking.
The generator emits direct references to each module's
`ModuleRegistration` and a parallel expected contract. Kernel core compares
the linked registrations with that expected contract before initialization.
There is no runtime manifest scan, download, binary ABI, or dynamic code load.

## Ownership boundaries

| Area | Responsibility |
| --- | --- |
| `crates/custom-os-cli` | Project/source/lock operations, generation, build/run/test/migration orchestration, SBOM and artifact metadata. |
| `crates/os-config` | Config schema 2, normalized manifests, profiles, SemVer dependencies, capabilities, features, conflicts, graph validation. |
| `crates/module-package` | Source grammar, path and Git validation, cache, package inspection, content hashes, policy, lock schema 1. |
| `crates/module-sdk` | Minimal author-facing source API (`custom-os-module-sdk`, API 1.0.0). |
| `crates/module-api` | Internal/runtime contracts used behind the SDK facade. |
| `crates/kernel-core` | Boot boundary, generated-contract validation, module initialization, command registry, event loop. |
| `crates/image-builder` | ELF validation and UEFI image creation with kernel-derived GPT identifiers. |
| `modules/` | Built-in kernel services, drivers, commands, security, and runtime modules. |
| `profiles/` | Inheritable module and kernel-feature defaults. |
| `templates/` | Standalone OS, project module, and independent external-module scaffolds. |
| `schemas/` | Draft 2020-12 external manifest and lock schemas. |
| `examples/` | Baseline OS profiles, external packages, and external-profile fixtures. |
| `.github/workflows/` | Ordinary CI and separately permissioned tagged-release automation. |

## Trust and time-of-check boundary

Third-party module source may be untrusted, but the framework has no untrusted
execution boundary for it. Selecting a module admits its Cargo/rustc inputs and
native kernel code into the trusted computing base. The host rejects many unsafe
source forms and rehashes an external tree before and after kernel compilation,
but it does not sandbox either phase. A mutable path source can theoretically
change and return to the same bytes between checks; use a clean exact-commit Git
source for release inputs. A Git source is built from its reverified immutable
entry in the content-addressed cache.

Hardware-facing unsafe code is restricted in framework code to the kernel and
driver boundary; see [Unsafe inventory](UNSAFE_INVENTORY.md). Allowing an
external module's unsafe-code policy expands the trusted boundary beyond that
inventory and requires independent review.

Related contracts: [Module system](MODULE_SYSTEM.md),
[Module SDK](MODULE_SDK.md), [Module sources](MODULE_SOURCES.md),
[Lock file](LOCKFILE.md), and [Supply chain](SUPPLY_CHAIN.md).
