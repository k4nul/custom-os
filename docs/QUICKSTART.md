# Quickstart

## 1. Prepare the host

Install Rustup, QEMU for x86_64, and OVMF through your operating system. Do not
copy a firmware path from another distribution; `custom-os doctor` searches
known locations and accepts a project-relative `[qemu].firmware` override.

The repository pins `nightly-2026-07-20`, `rust-src`, `rustfmt`, Clippy,
LLVM tools, and the `x86_64-unknown-none` and `x86_64-unknown-uefi` targets in
`rust-toolchain.toml`.

```console
cargo xtask doctor
```

`OPTIONAL_MISSING` for QEMU/OVMF permits host-only work, but does not prove a
boot. Any `FAIL` must be corrected before a build.

## 2. Inspect and build the reference project

```console
cargo xtask graph
cargo xtask explain shell
cargo xtask build
cargo xtask test --require-qemu
```

Use `cargo xtask test --host-only` only when intentionally skipping QEMU. Without
either flag, unavailable QEMU/OVMF is reported as `OPTIONAL_MISSING`; it is not
boot evidence. See [Testing](TESTING.md) for the evidence each mode provides.

## 3. Generate your project

```console
cargo install --path crates/custom-os-cli --locked
custom-os new my-os --display-name MyOS --vendor example-org
cd my-os
custom-os profile use developer
custom-os module new greeting
custom-os module add greeting
custom-os graph --format dot
custom-os build
```

The generator refuses an existing target and stages files before renaming the
new directory into place. Generated build state lives in `.custom-os/`; source
configuration and custom modules remain outside it.

## 4. Run interactively

```console
custom-os run
```

Serial input/output uses the current terminal. The developer shell supports
`help`, RAMFS commands, diagnostics, and `shutdown`. If graphical display is
disabled, framebuffer output is still mirrored through serial diagnostics.
