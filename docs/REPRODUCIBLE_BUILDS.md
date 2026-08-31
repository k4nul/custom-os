# Reproducible builds

Reproducibility is an executable comparison, not a flag or metadata field. The
v0.2 target is byte-identical generated configuration, registry, module lock,
kernel, UEFI image, artifact manifest, CycloneDX SBOM, and checksums for the same
clean revision/config/lock/toolchain on the same supported host environment.

## Project build mode

The v0.2 command contract is:

```console
SOURCE_DATE_EPOCH=1788048000 \
  custom-os build --locked --offline --reproducible
```

Locked inputs and an exact source epoch are required. Reproducible mode disables
incremental compilation, uses release optimization, propagates Cargo offline
mode when requested, and remaps project/framework source paths. A manifest field
such as `reproducible_build: true` records requested build conditions; it does
not by itself prove two outputs are equal.

Because v0.2 is still under development, verify these flags with
`custom-os build --help` and behavior-level tests. Missing flags or a build that
still reads mutable/unlocked/network inputs blocks the release.

## Normalized-staging two-build evidence

```console
cargo xtask compare-builds examples/minimal
```

The command derives `SOURCE_DATE_EPOCH` from Git when it is not set, makes two
fresh sanitized copies of the supplied project bytes, and creates two clean
framework clones. It does not check that the supplied project tree is a clean
Git revision. It then moves each copy, one at a time, to the same stable
project/framework staging paths before building and byte-comparing every
required output. It reports size and SHA-256 for each identical artifact and
fails on a missing file or mismatch. Set
`CUSTOM_OS_KEEP_COMPARE_BUILDS=1` only when retaining the temporary roots for
diagnosis.

This deliberately normalizes the active filesystem paths. A pass proves repeat
fresh-copy build equality under that staging contract; it does not prove source
Git cleanliness or that arbitrary checkout paths, different hosts, or final
release archives yield the same bytes. Those are separate claims and need
separate comparisons.

The command must succeed on the intended release commit. Unit tests that compare
two image-builder calls are useful but do not replace this full pipeline proof.

## Determinism controls and scope

- Registry, lock, dependency/capability records, SBOM components, and checksums
  are explicitly sorted.
- Build timestamps use `SOURCE_DATE_EPOCH` when present.
- Rust paths are remapped, both runs use fixed staging paths, and Cargo
  incremental state is disabled for comparison.
- GPT disk and partition identifiers are derived from the kernel SHA-256 rather
  than random UUIDs.
- External source hashes are checked around compilation.
- Absolute path/cache identities are excluded from lock, SBOM module identity,
  and artifact paths.

Host platform remains recorded in the artifact manifest, so cross-OS equality
is not currently promised. A mutable path source, dirty framework/project,
different compiler/linker/firmware tooling, locale/environment leakage, or an
un-normalized release archive can still break equality. The comparison covers
project build artifacts under normalized staging, not automatically arbitrary
checkout paths or any final release archive. Release packaging must separately
normalize entry order, owner/group, mode, and mtime and then compare/checksum the
uploaded bytes.

Never describe a release as reproducible if comparison was skipped, blocked, or
limited to source/generated text while kernel/image bytes differed. See
[Testing](TESTING.md) and [Supply chain](SUPPLY_CHAIN.md).
