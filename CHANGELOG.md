# Changelog

All notable release changes are recorded here. The framework, public module SDK
API, module manifest schema, lock schema, and individual modules have separate
compatibility identities; see [Compatibility](docs/COMPATIBILITY.md).

## [Unreleased]

### Added

- Add the source-level `custom-os-module-sdk` facade (SDK API `1.0.0`) and a
  strict schema-2 `custom-os-module.toml` contract for independently developed
  `no_std` modules.
- Add local path and HTTPS Git module sources, exact-commit Git locks, a
  content-addressed cache, deterministic `custom-os.lock`, source-aware module
  commands, and default-deny policies for high-risk build inputs.
- Add generated external Cargo dependencies and static runtime-contract checks
  covering identity, order, dependencies, capabilities, commands, kind, and
  initialization phase.
- Add standalone `greeting` and read-only `audit-stats` packages plus external
  developer and agentic OS fixtures.
- Add deterministic GPT identifiers, CycloneDX 1.5 SBOMs, expanded artifact
  manifests, external-source rehashing around kernel compilation, and a
  two-fresh-sanitized-project-copy comparison with clean framework clones
  through normalized staging paths.
- Add a previewable, backed-up migration path for supported v0.1 generated
  projects.

### Changed

- Move `custom-os.toml` to schema 2 and framework/module package versions to
  0.2.0 while retaining compile-time static composition.
- Extend graph output with module versions, source identities, compatibility,
  dependency/capability edges, and deterministic initialization order.

### Security

- Reject unsafe paths, symlink escapes, Git submodules and LFS pointer files,
  mismatched package metadata, dirty path modules by default, and undeclared or
  disallowed build scripts, generated code, unsafe code, proc macros, native
  links, licenses, and external dependencies.
- Clarify that source hashes and locks provide identity, not review or
  sandboxing, and that checksums, SBOMs, and signed provenance prove different
  properties.

The v0.2.0 date and release link will be added only after all host, external
module, reproducibility, QEMU, packaging, checksum, and attestation verification
gates pass. This section does not assert that a v0.2.0 release exists.

## [0.1.0] - 2026-08-30

- Add a typed host CLI for project generation, profiles, module graphs, builds,
  QEMU runs, smoke tests, diagnostics, and configuration documentation.
- Add a statically composed `no_std` x86_64 UEFI kernel with serial/framebuffer
  output, memory, interrupts, timer, keyboard, RAMFS, shell, and diagnostics.
- Add deterministic consent-bound RAMFS agent execution with fail-closed audit
  recording.
- Add minimal, developer, and agentic examples plus generated-project,
  host/kernel, artifact-integrity, and QEMU boot coverage.

[0.1.0]: https://github.com/k4nul/custom-os/releases/tag/v0.1.0
[Unreleased]: https://github.com/k4nul/custom-os/compare/v0.1.0...HEAD
