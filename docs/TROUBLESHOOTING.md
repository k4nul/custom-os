# Troubleshooting

## Doctor reports `OPTIONAL_MISSING` for QEMU/OVMF

Install the distribution packages for `qemu-system-x86_64` and OVMF, then rerun
`custom-os doctor`. A project-relative OVMF CODE path may be set as
`qemu.firmware`; the matching VARS filename must exist. Do not mark a QEMU test
passed when only host tests ran.

## Toolchain or target mismatch

Use the repository `rust-toolchain.toml` rather than unpinned `nightly`. The
full UEFI image pipeline pins `nightly-2026-07-20`: a later 2026-08-30 nightly
was rejected during compatibility work because the nested bootloader build hit
a compiler-builtins `wcslen` incompatibility. Install the listed components and
both targets with Rustup, then rerun `doctor`.

## Graph fails before compilation

Read the named module/edge in the error. Typical causes are an unknown module,
missing hard dependency, missing capability provider, duplicate shell command,
inheritance/dependency cycle, phase inversion, or invalid module setting. Use
`custom-os graph` and `custom-os explain <module>`; do not hand-edit generated
registry files.

## Kernel builds but smoke test times out

Run without `--no-build`, confirm OVMF matches the platform, force
`accelerator = "tcg"` if KVM is unavailable, and inspect captured serial output.
An image file proves construction only. Missing `CUSTOM-OS BOOT OK` is a boot
failure; a later missing marker usually identifies initialization or smoke-script
failure.

## QEMU exits with a nonzero host status

The `isa-debug-exit` device encodes guest values in the process status. The CLI
interprets its configured success value; invoking QEMU manually may therefore
show a nonzero shell status even for guest success. Use `custom-os test` for the
authoritative interpretation.

## Stale generated state

Run `custom-os clean`, inspect the source configuration/graph again, and rebuild.
Never delete parent directories or source modules to repair `.custom-os` state.
