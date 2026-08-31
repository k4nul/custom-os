# Module system

A custom-os module is a `no_std` Rust crate, one declarative manifest, one
public static `ModuleRegistration`, and focused tests. Modules are resolved on
the host and statically linked into the kernel; installing a source does not
create a runtime plugin boundary.

## Package classes

- **Built-in:** framework-owned `modules/<name>/module.toml`, fixed by the
  framework Git revision.
- **Project-local:** an OS-owned `modules/<name>/module.toml`, identified by its
  project-relative path and source content hash.
- **External path:** independent `custom-os-module.toml` and Cargo package,
  referenced by a portable project-relative path and content hash.
- **External Git:** the same independent package, selected from normalized HTTPS
  Git, cached by exact commit/subdirectory, and locked by content hash.

All classes normalize to the same graph model. An external package must use
manifest schema 2 and declare framework, SDK, target, boot mode, and toolchain
compatibility. Built-in schema 1 remains an internal framework format; module
authors must not treat it as the public package contract.

An independently sourced package may be untrusted before review. Because build
inputs and linked code are not sandboxed, selecting it admits it to the trusted
computing base; source validation does not turn it into safely isolated code.

## Resolution

Starting from profile and explicit modules, the resolver repeatedly expands:

1. hard named dependencies;
2. optional dependencies activated by configured features; and
3. deterministic compatible providers for required capabilities.

It validates SemVer requirements, unknown names, duplicate identities and shell
commands, conflicts, missing or incompatible providers, exclusive-provider
collisions, dependency cycles, module configuration, and initialization-phase
inversions. One module name resolves to one source and one version. It never
silently selects between incompatible versions.

Initialization phases are:

1. `early-boot`
2. `memory-ready`
3. `interrupts-ready`
4. `device-ready`
5. `filesystem-ready`
6. `runtime-ready`
7. `user-interface-ready`

Edges point from provider/dependency to consumer. A provider cannot initialize
after its consumer. Among otherwise ready nodes, phase and lexical module name
produce stable ordering. Inspect the result with either command:

```console
custom-os graph --format text
custom-os module graph --format json
custom-os module graph --format dot
custom-os explain greeting
```

Graph output includes version, built-in/external source identity, compatibility,
named and capability edges, and initialization order.

## Build and runtime contract

The generated kernel Cargo manifest names the resolved crate roots, requested
features, and the trusted framework SDK patch. The generated entry contains:

- a static slice of linked `ModuleRegistration` values;
- a parallel expected manifest contract;
- materialized module configuration; and
- smoke commands and kernel settings.

Before any module initializer runs, kernel core compares count, order, name,
version, kind, phase, dependencies, optional dependencies, capabilities, and
command names. It then installs immutable runtime metadata, calls each `init`,
records the result, and builds the command registry. This detects a package whose
linked registration diverges from its manifest; it does not isolate malicious
code.

See [Dependency resolution](DEPENDENCY_RESOLUTION.md),
[Capability resolution](CAPABILITY_RESOLUTION.md),
[External modules](EXTERNAL_MODULES.md), and
[Writing a module](WRITING_A_MODULE.md).
