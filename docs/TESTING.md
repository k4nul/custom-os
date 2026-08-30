# Testing

Evidence is layered. A higher layer does not become successful because a lower
layer passed.

## Host checks

```console
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --all-targets
python3 scripts/validate-management.py
python3 scripts/check-doc-links.py
```

Host tests cover configuration/profile/manifest parsing, graph cycles and
ordering, capabilities, CLI path handling, registry contracts, image input
validation, RAMFS, shell parsing/registry, drivers' pure logic, plan-bound
consent, audit ordering, and fail-closed audit capacity. They do not prove
firmware boot or device interrupt behavior.

## Configuration and build checks

Resolve every example independently:

```console
for profile in minimal developer agentic; do
  cargo run -p custom-os-cli -- --project "examples/$profile" graph --format json
  cargo run -p custom-os-cli -- --project "examples/$profile" build
done
```

A successful build proves configuration/graph generation, kernel linking, ELF
validation, and image construction. It does not prove that firmware executes
the image.

## QEMU smoke checks

```console
cargo run -p custom-os-cli -- --project examples/minimal test --require-qemu
cargo run -p custom-os-cli -- --project examples/developer test --require-qemu
cargo run -p custom-os-cli -- --project examples/agentic test --require-qemu
```

Each test builds an image, then starts QEMU/OVMF headlessly and starts the
configured timeout. It captures serial output, requires every configured marker
before the timeout, and requires the expected debug-exit success code. Minimal
checks boot/profile/modules; developer also
checks shell and a RAMFS write/read; agentic checks runtime readiness and an
approved plan execution. Consent-before-execution rejection, future-plan
preapproval, and audit-capacity failure are covered by focused state-machine
tests because a deliberately failing shell command correctly aborts a smoke
script.

If QEMU or OVMF is absent, report the boot check as `OPTIONAL_MISSING` or
`BLOCKED`; use `--host-only` explicitly for the remaining checks. Never add
`|| true`, weaken marker matching, or infer boot success from image existence.
