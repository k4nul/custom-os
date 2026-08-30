# Developer OS example

This project extends `minimal` with interrupts, timer, keyboard, RAMFS, the
modular shell, and diagnostics. Its smoke script writes and reads a RAMFS file.

```console
cargo run -p custom-os-cli -- --project examples/developer graph
cargo run -p custom-os-cli -- --project examples/developer build
cargo run -p custom-os-cli -- --project examples/developer test --require-qemu
```

`custom-os run` exposes the serial shell in the current terminal. Use
`shutdown` for the QEMU debug-exit path.
