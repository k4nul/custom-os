# Build system

`custom-os build` is the supported build boundary. It validates configuration,
framework/source/lock compatibility, package policy, the dependency/capability
graph, and external source hashes before generating or invoking Cargo.

The generated kernel manifest contains only resolved module crate roots and
features. When external modules are active, the public SDK dependency is patched
to the trusted selected framework checkout. Cargo builds the kernel for
`x86_64-unknown-none` with its generated Cargo lock, then the image builder
validates the ELF and creates a GPT UEFI image through `bootloader` 0.11.17.
Disk and partition GUIDs are derived from the kernel digest.

## Build modes

The v0.2 contract is:

```console
custom-os build --locked
custom-os build --locked --offline
SOURCE_DATE_EPOCH=1788048000 \
  custom-os build --locked --offline --reproducible
```

- `--locked` requires canonical `custom-os.lock` to match current config,
  framework, sources, graph, toolchain, and target.
- `--offline` disables network source resolution and Cargo network access; all
  Git-module and Cargo caches must already be populated.
- `--reproducible` requires deterministic release settings, fixed source epoch,
  path remapping, and disabled incremental compilation.
- `--debug` selects debug optimization; ordinary builds default to release
  optimization.

These modes are v0.2 release requirements. CLI help verifies only parsing;
focused negative tests and full builds must verify lock refusal, offline network
denial, and deterministic-mode behavior.

## Generated state

All generated files remain below project `.custom-os/`:

- `kernel/entry.rs`, generated `Cargo.toml`, and generated `Cargo.lock`;
- `active-config.toml` and `module-registry.json`;
- `artifacts/custom-os-kernel` and the profile UEFI image;
- `artifacts/generated-kernel-Cargo.lock`;
- `artifacts/custom-os.cdx.json` and `artifacts/SHA256SUMS`; and
- `artifact-manifest.json` schema 3.

The artifact manifest records framework/project Git state, all compatibility
versions, host/target/profile, module/source identities, graph/config/lock/Cargo
lock/kernel/image/SBOM hashes, reproducibility inputs, workflow identity when
available, and bounded relative paths. A null provenance reference in a local
build is normal and is not signed evidence.

External sources are hashed when resolved and rehashed before and after kernel
compilation. A mismatch aborts artifact publication. This narrows ordinary
time-of-check races but is not an atomic snapshot or a sandbox; see
[External-module security](EXTERNAL_MODULE_SECURITY.md).

`run --no-build` is permitted only when the existing manifest, config, graph,
lock, Cargo lock, kernel, image, and SBOM still verify. `clean` removes only the
bounded project `.custom-os` directory and never the global Git module cache.

`cargo xtask <ordinary-command>` routes to the same CLI implementation. The
additional `cargo xtask compare-builds [PROJECT]` builds two fresh, sanitized
copies of the supplied project bytes and two clean framework clones, moving
each in turn through the same stable staging paths before comparison. It does
not establish project Git cleanliness. That controls path variation rather
than proving arbitrary-path independence; see
[Reproducible builds](REPRODUCIBLE_BUILDS.md).
