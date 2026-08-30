# Minimal OS example

This independent project selects the `minimal` profile: serial, logger,
memory, and framebuffer console. It has no interactive shell.

From the framework root:

```console
cargo run -p custom-os-cli -- --project examples/minimal graph
cargo run -p custom-os-cli -- --project examples/minimal build
cargo run -p custom-os-cli -- --project examples/minimal test --require-qemu
```

The strict test requires QEMU and OVMF and verifies the configured serial
markers and guest success exit.
