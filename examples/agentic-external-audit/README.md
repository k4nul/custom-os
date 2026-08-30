# Agentic profile with external audit statistics

This fixture installs `../external-modules/audit-stats` as a local path module,
locks its content identity, statically links it into the generated kernel, and
checks its read-only view of the built-in audit service during QEMU smoke.

```sh
cargo run -p custom-os-cli -- --project examples/agentic-external-audit module lock
cargo run -p custom-os-cli -- --project examples/agentic-external-audit build --locked
cargo run -p custom-os-cli -- --project examples/agentic-external-audit test --boot-only --require-qemu
```
