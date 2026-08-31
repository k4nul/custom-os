# Quickstart

This guide targets the unreleased v0.2 command surface. A command appearing in
help or source is not evidence that its strict integration gate passed; any
missing, failed, or blocked required check keeps v0.2 unreleased.

## 1. Prepare the host

Install Rustup, Git, QEMU for x86_64, and OVMF through your operating system.
The repository pins `nightly-2026-07-20`, `rust-src`, `rustfmt`, Clippy, LLVM
tools, and the `x86_64-unknown-none` and `x86_64-unknown-uefi` targets.

```console
export CUSTOM_OS_FRAMEWORK_ROOT="$(pwd)"
cargo install --path crates/custom-os-cli --locked
cargo xtask doctor
```

`OPTIONAL_MISSING` for QEMU/OVMF permits host-only development; it does not
prove a boot. `doctor` never installs packages or invokes `sudo`.

## 2. Create and inspect an OS

```console
mkdir ../custom-os-work && cd ../custom-os-work
custom-os new my-os --display-name MyOS --vendor example-org
cd my-os
custom-os profile use developer
custom-os graph --format text
custom-os doctor
```

The generator refuses an existing target and stages the new directory before
renaming it into place. Source configuration and project modules stay outside
`.custom-os/`; generated build state stays inside it.

## 3. Create an independent module

Create the package beside the OS project, not inside `.custom-os/`:

```console
custom-os --project .. module new greeting --external
```

The scaffold has `custom-os-module.toml`, `Cargo.toml`, `Cargo.lock`, `src/`, a
compatibility test, README, license, pinned toolchain, and a revision-pinned CI
example. It depends only on `custom-os-module-sdk = "=0.2.0"`. The SDK package
is supplied from a trusted framework checkout in v0.2; it is not a stable binary
ABI and is not promised as a crates.io package.

Edit both package manifests together, keep the crate `#![no_std]`, and keep
`#![forbid(unsafe_code)]` unless the manifest and OS policy explicitly allow
unsafe code. See [Writing a module](WRITING_A_MODULE.md).

## 4. Install a path source

```console
custom-os module check ../greeting
custom-os module install ../greeting
custom-os module lock
custom-os module verify greeting
custom-os module graph --format json
```

Installation validates the source and updates configuration; `module lock`
resolves and writes the canonical lock. Path identities are stored relative to
the project, but the layout is still machine-dependent. A path source can change
after locking, so verification and the build-time source rehash are meaningful.

## 5. Install a Git source

Only normalized HTTPS repositories are accepted for network Git sources. Use
one selector (`tag`, `branch`, or an exact 40-character `rev`) and optionally a
safe `subdir`. This is an alternative source for the same `greeting` name used
above, so remove the path installation before selecting it:

```console
custom-os module remove greeting
custom-os module install \
  'git+https://github.com/example/custom-os-modules?tag=v0.1.0&subdir=greeting'
custom-os module lock
custom-os module verify --all
```

A tag or branch is resolved online, but `custom-os.lock` always stores the full
commit and source content hash. `module update [name]` is the explicit operation
that re-resolves configured Git selectors; an ordinary locked build does not
follow a moved tag or branch.

## 6. Fetch once, then build offline

```console
custom-os module fetch
custom-os module fetch --offline
custom-os build --locked --offline
```

Offline mode must not resolve symbolic Git selectors or contact a remote. It
requires the lock and a verified cache entry keyed by normalized repository,
commit, and subdirectory. A missing entry fails with the absent commit instead
of silently going online. See [Offline builds](OFFLINE_BUILDS.md).

## 7. Build reproducibly

The v0.2 build contract exposes locked, offline, and reproducible modes:

```console
SOURCE_DATE_EPOCH=1788048000 \
  custom-os build --locked --offline --reproducible
(cd "$CUSTOM_OS_FRAMEWORK_ROOT" && cargo xtask compare-builds examples/minimal)
```

`compare-builds` creates two independent project copies and framework clones,
then moves each in turn through the same stable project/framework staging paths
before building. It byte-compares the generated configuration, registry, module
lock, kernel, UEFI image, artifact manifest, CycloneDX SBOM, and checksums. This
is normalized-staging evidence, not proof of arbitrary build-path, cross-host,
or release-archive reproducibility. See
[Reproducible builds](REPRODUCIBLE_BUILDS.md).

## 8. Test a module and boot the OS

The external compatibility harness combines source checks, host compilation,
registry generation, a test OS build, and an optional or required QEMU marker
check:

```console
custom-os module test ../greeting --require-qemu
custom-os test --require-qemu
```

A successful OS boot requires all configured serial markers and QEMU host exit
`33`. `module test --host-only` and `custom-os test --host-only` are useful
compile/host evidence but are not equivalent boot evidence. The v0.2 release is
blocked until the strict harness behavior passes for both shipped external
examples.

## 9. Migrate a generated v0.1 project

```console
custom-os --project old-os migrate --check
custom-os --project old-os migrate
custom-os --project old-os build --locked
custom-os --project old-os test --require-qemu
```

Review the preview first. The supported migration preserves
`custom-os.toml.v0.1.bak`, updates schema/framework identity, creates a lock for
the preserved built-ins and the project-local path `hello` module, and upgrades
only the recognized generated hello-module shape.
Unknown custom module source requires manual action instead of a guessed
rewrite. See [Migrating from v0.1](MIGRATING_FROM_V0_1.md).

## 10. Run interactively

```console
custom-os run
```

Serial input/output uses the current terminal. The developer shell supports
`help`, RAMFS commands, diagnostics, external commands, and `shutdown`.
Framebuffer output is mirrored to serial diagnostics where applicable.

## 11. Verify a release

Do this only after the named tag and release exist. Download into an empty
directory, verify every SHA-256 entry, then verify attestations while pinning
repository, workflow, tag ref, and tag commit:

```console
gh release download v0.2.0 --repo k4nul/custom-os --dir custom-os-v0.2.0
(cd custom-os-v0.2.0 && sha256sum --check SHA256SUMS)
git fetch origin tag v0.2.0
TAG_COMMIT="$(git rev-list -n 1 v0.2.0)"
for asset in custom-os-v0.2.0/*; do
  gh attestation verify "$asset" \
    --repo k4nul/custom-os \
    --signer-workflow k4nul/custom-os/.github/workflows/release.yml \
    --source-ref refs/tags/v0.2.0 \
    --source-digest "$TAG_COMMIT"
done
```

`SHA256SUMS` lists the other release assets (it cannot recursively list itself)
and proves their downloaded bytes match that list. The SBOM inventories
components. Each asset, including `SHA256SUMS`, requires its own attestation to
bind its digest to the GitHub workflow/source identity. These are complementary,
not interchangeable. Full guidance is in
[Verifying releases](VERIFYING_RELEASES.md).
