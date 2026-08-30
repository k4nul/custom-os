# custom-os

`custom-os` is a modular Rust framework for building small, bootable research
operating systems from a typed configuration, reusable profiles, and static
kernel modules. The first release targets `x86_64`, UEFI, and QEMU.

The framework deliberately has a narrow scope. It is not Linux-compatible,
POSIX-complete, a production security boundary, a general hardware platform,
or a dynamic kernel-module loader. Modules are selected and linked at build
time; the generated registry controls their validated initialization order.

## What is included

- A `custom-os` host CLI for project generation, validation, graph inspection,
  builds, QEMU runs, smoke tests, and configuration documentation.
- A `no_std` Rust kernel core with serial diagnostics, framebuffer text output,
  heap initialization, x86 interrupts, a PIT timer, and PS/2 keyboard input.
- RAMFS, modular shell, diagnostics, and a deterministic agent runtime with
  explicit consent and an append-only in-memory audit trail.
- Inheritable `minimal`, `developer`, and `agentic` profiles.
- Independent examples and a starter template for user-owned OS projects.

## Quick start

Prerequisites are Rustup, the pinned toolchain in `rust-toolchain.toml`, QEMU
for x86_64, and OVMF firmware. `doctor` reports QEMU as optional when it is not
available and never installs packages or invokes `sudo`.

```console
cargo xtask doctor
cargo xtask graph
cargo xtask build
cargo xtask test --require-qemu
```

Create a separate OS project after installing the CLI:

```console
cargo install --path crates/custom-os-cli --locked
custom-os new my-os
cd my-os
custom-os profile use developer
custom-os module add ramfs
custom-os graph
custom-os build
custom-os test --require-qemu
```

`custom-os test --host-only` is the explicit non-QEMU path. A normal
`custom-os test` attempts the boot check but may finish with
`OPTIONAL_MISSING` when QEMU/OVMF is absent. Use `--require-qemu` when missing
emulator evidence must fail the command. A completed boot check requires all
configured serial markers before the timeout and the expected guest exit.

## Command surface

| Command | Purpose |
| --- | --- |
| `new <name>` | Instantiate the starter project safely. |
| `doctor` | Check toolchain, targets, QEMU/OVMF, config, graph, and generated state. |
| `profile list`, `profile use <name>` | Inspect or select an inheritable profile. |
| `module list`, `module add/remove/new` | Manage compile-time modules. |
| `graph [--format text\|json\|dot]` | Resolve dependencies, capabilities, and init order. |
| `explain <module>` | Explain profile/dependency inclusion. |
| `build [--debug]` | Validate, generate a registry, compile, and build a UEFI image. |
| `run [--no-build]` | Run a verified image with serial attached to the terminal. |
| `test [--host-only|--boot-only] [--require-qemu]` | Run host and/or serial boot smoke checks. |
| `docs [--output <path>]` | Generate active-configuration Markdown. |
| `clean` | Remove only the project `.custom-os` generated directory. |

See [Quickstart](docs/QUICKSTART.md), [Architecture](docs/ARCHITECTURE.md),
[configuration reference](docs/CONFIGURATION.md), and
[module authoring guide](docs/WRITING_A_MODULE.md). Contributors should read
[CONTRIBUTING.md](CONTRIBUTING.md), [SECURITY.md](SECURITY.md), and the
[unsafe inventory](docs/UNSAFE_INVENTORY.md).

## Evidence and release status

Build artifacts and checksums are generated below `.custom-os/` and are never
source-of-truth for completion. Release readiness requires executable host
checks, all three example builds, and successful QEMU serial smoke tests as
documented in [Testing](docs/TESTING.md). This README does not claim a boot for
an image whose QEMU smoke result has not been recorded.

Licensed under the [MIT License](LICENSE).
