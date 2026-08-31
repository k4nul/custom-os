# Troubleshooting

## Doctor reports `OPTIONAL_MISSING` for QEMU/OVMF

Install your distribution's `qemu-system-x86_64` and OVMF packages, then rerun
`custom-os doctor`. A project-relative OVMF CODE path may be set as
`qemu.firmware`; the matching VARS image must exist. Do not report a QEMU pass
when only host checks ran.

## Toolchain or target mismatch

Use `nightly-2026-07-20` from `rust-toolchain.toml`, including `rust-src`, LLVM
tools, and both x86_64 targets. External manifest compatibility requires that
exact toolchain. A later nightly is not interchangeable merely because it can
parse the source.

## `custom-os.lock` is missing, stale, or noncanonical

Inspect the source/config change, then deliberately regenerate and review:

```console
custom-os module graph --format text
custom-os module lock
custom-os module verify --all
git status --short
git diff -- custom-os.toml custom-os.lock
```

Do not hand-sort/edit hashes or enable unlocked builds to silence the error.
Changes to framework revision, config, source bytes, features, dependencies,
capabilities, profile, target, or toolchain legitimately change the lock.

## A path module is dirty

All modified, untracked, and ignored files below the module root participate in
the source boundary; a local `target/` inside the package is a common cause.
Move `CARGO_TARGET_DIR` outside the source and clean the package intentionally.
`allow_dirty_paths = true` is an explicit development exception, not a release
fix. Path layouts are nonportable even when clean.

## A Git source will not resolve

Use `git+https://`, no embedded credentials, and exactly one selector:

```text
?tag=v0.1.0
?branch=stable
?rev=0123456789abcdef0123456789abcdef01234567
```

Add `&subdir=module` only for a nonempty, non-traversing path. Local/file/SSH
protocols, short revisions, unsafe refs, submodules, symlinks, and LFS pointer
files are rejected by design.

## Offline mode reports a missing cache entry

While online, run `custom-os module lock` and `custom-os module fetch`. Then
repeat `custom-os module fetch --offline` before the offline build. Offline mode
cannot resolve a tag/branch/HEAD and never falls back to the network. Cargo's
registry cache must separately contain the generated kernel dependencies.

## Package policy rejects Cargo metadata

Compare `custom-os-module.toml` with `Cargo.toml`: name/package, version,
license, repository, crate path, build script, and generated/unsafe declarations
must agree. The default policy denies build scripts/build dependencies, proc
macros, native `links`, generated `OUT_DIR` code, unsafe code, dirty paths, and
unlocked external builds. Non-SDK dependencies must be contained inspectable
path dependencies. See [External-module security](EXTERNAL_MODULE_SECURITY.md).

## Graph fails before compilation

Read the named module and edge. Typical causes are an unknown or incompatible
dependency, feature that does not activate an optional dependency, missing or
conflicting capability provider, duplicate shell command, declared conflict,
cycle, phase inversion, or invalid config. Use `module graph` and
`explain <module>`; do not edit generated registry files.

## Kernel builds but smoke test times out

Run without `--no-build`, confirm OVMF matches the platform, use `accelerator =
"tcg"` if KVM is unavailable, and inspect captured serial output. Missing
`CUSTOM-OS BOOT OK` is a bootstrap failure; a later missing marker identifies a
module or smoke-command failure. An image file is not boot evidence.

## QEMU exits with status 33

With the configured `isa-debug-exit` device, host status `33` is the expected
guest success result. The CLI treats it as success only when all serial markers
also appeared. Another status, timeout, or missing marker fails the smoke test.

## Reproducibility comparison fails

Retain the two roots for diagnosis:

```console
CUSTOM_OS_KEEP_COMPARE_BUILDS=1 cargo xtask compare-builds examples/minimal
```

Compare the first mismatched bytes and inspect dirty/mutable sources,
`SOURCE_DATE_EPOCH`, path remapping, incremental state, host platform, generated
ordering, image identifiers, and archive metadata. Do not update expected hashes
without explaining the nondeterministic input.

The command intentionally moves two fresh, sanitized copies of the supplied
project bytes and two clean framework clones through one stable build slot. It
does not prove that the supplied project was Git-clean. A stale slot reports an
acquisition error and should be inspected before removal; passing after fixed
staging does not prove arbitrary source-path or release-archive independence.

## SBOM/checksum/attestation verification fails

Treat these as different failures. Rebuild a missing/empty SBOM from the exact
lock; re-download a checksum mismatch into a new directory; and verify an
attestation with repository, workflow, tag ref, and tag commit constraints. Do
not replace a failed attestation with a successful `sha256sum` check.

## Migration requires manual action

`migrate` rewrites only a recognized generated v0.1 project and exact stock
hello module. Extra or modified project-module files are intentionally rejected.
Preserve them, port them manually to the v0.2 contract, rerun `migrate --check`,
and review the generated backups and lock. See
[Migrating from v0.1](MIGRATING_FROM_V0_1.md).

## Stale generated state

Run `custom-os clean`, inspect source config/lock/graph again, and rebuild. The
command removes only project `.custom-os`; it does not delete source modules,
parent directories, or the global Git cache.
