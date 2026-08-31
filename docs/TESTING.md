# Testing

Evidence is layered. A higher layer does not become successful because a lower
layer passed, and declared status/file existence never substitutes for behavior.
This document defines gates; it does not make an individual commit, workflow,
or downloaded release pass them without the corresponding executable evidence.

## Host checks

```console
python3 scripts/validate-management.py
python3 scripts/check-doc-links.py
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo clippy -p custom-os-kernel-core --all-features \
  --target x86_64-unknown-none -- -D warnings
cargo test --workspace --all-targets
```

Host tests cover typed config/manifest/lock parsing, canonical serialization,
SemVer and graph behavior, source grammar/cache/hash/policy rejection, SDK
surface and external scaffold compilation, registry contracts, image
determinism, SBOM content, migration transactions, RAMFS/shell/driver pure
logic, consent, and audit state. They do not prove firmware boot, interrupt
delivery, offline network denial, normalized two-copy build equality, or release
attestation.

## External package checks

Keep Cargo targets outside package trees so source hashes remain stable:

```console
CARGO_TARGET_DIR=/tmp/custom-os-greeting-target \
  cargo test --manifest-path examples/external-modules/greeting/Cargo.toml \
  --locked --offline \
  --config 'patch.crates-io.custom-os-module-sdk.path="crates/module-sdk"'
CARGO_TARGET_DIR=/tmp/custom-os-audit-target \
  cargo test --manifest-path examples/external-modules/audit-stats/Cargo.toml \
  --locked --offline \
  --config 'patch.crates-io.custom-os-module-sdk.path="crates/module-sdk"'
```

For each source, run `module check`, install/lock/verify it in a temporary OS,
inspect all graph formats, compile the generated kernel, and exercise negative
cases for stale hashes, incompatible SDK/framework/toolchain, source escape,
symlink/submodule/LFS, oversized tree, dirty path, build script, proc macro,
native link, generated/unsafe code, dependency conflict, and missing license.

The v0.2 compatibility harness is exposed through:

```console
custom-os module test examples/external-modules/greeting --require-qemu
custom-os module test examples/external-modules/audit-stats --require-qemu
```

Do not mark the compatibility gate complete based on `module check`, help text,
or a `--host-only` harness run. Strict evidence requires compile, generated
registry/kernel, QEMU marker, and exit-status behavior for both examples.

## Configuration and image checks

Baseline profiles:

```console
scripts/check-examples.sh --graph
scripts/check-examples.sh --build
```

External path fixtures require current locks and separate checks:

```console
for project in developer-external-greeting agentic-external-audit; do
  cargo run --locked -p custom-os-cli -- \
    --project "examples/$project" module lock
  cargo run --locked -p custom-os-cli -- \
    --project "examples/$project" module verify --all
  cargo run --locked -p custom-os-cli -- \
    --project "examples/$project" build --locked
done
```

A build proves validation, deterministic graph/source generation, kernel
linking, ELF validation, image construction, SBOM generation, source rehash,
and artifact hashing. It does not prove that firmware executes the image. Git
source integration must additionally exercise an HTTPS fixture at a tag/branch
and exact revision, confirm the full locked commit is preserved, populate the
cache, and repeat with network denied/offline mode.

## Reproducibility

```console
cargo xtask compare-builds examples/minimal
```

This must use two fresh, sanitized copies of the supplied project bytes and two
clean framework clones, stage each build at the same fixed paths, and
byte-compare every required generated, kernel, image, SBOM, manifest, lock, and
checksum output. It does not establish that the supplied project was Git-clean.
Hashing one build or checking that `SOURCE_DATE_EPOCH` appears in metadata is
not equivalent proof. Because paths are normalized by staging, this gate does
not prove arbitrary-path or release-archive equality; release archives require
a separate normalized comparison.

## QEMU smoke checks

```console
scripts/check-examples.sh --boot
cargo run --locked -p custom-os-cli -- \
  --project examples/developer-external-greeting test --require-qemu
cargo run --locked -p custom-os-cli -- \
  --project examples/agentic-external-audit test --require-qemu
```

Each test builds the image, starts QEMU/OVMF headlessly, enforces the configured
timeout, captures serial output, requires every configured marker, and requires
host process exit `33` from the guest's success value through
`isa-debug-exit`. Minimal checks bootstrap/profile/modules; developer checks
shell and RAMFS; agentic checks plan-bound consent/audit behavior. External
fixtures additionally require their readiness marker and command output.

If QEMU or OVMF is absent, record `OPTIONAL_MISSING`/`BLOCKED` and use
`--host-only` only for the remaining layer. Never add `|| true`, weaken a marker,
or infer a boot from image existence. Serial logs plus exit `33` are the minimum
boot evidence.

## Release gates

Before tagging, also require a clean release commit, all ordinary CI jobs,
reproducible release packaging, nonempty and reconciled SBOMs, top-level and
internal checksum checks, QEMU tests on non-smoke release images, creation of
OIDC-backed attestations, workflow-side verification, publication from a draft,
fresh download of every asset, and independent checksum/attestation verification
constrained to the tag commit. See [Verifying releases](VERIFYING_RELEASES.md).
