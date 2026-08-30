# Contributing

Keep changes focused and preserve the host/kernel/module boundaries described in
[Architecture](docs/ARCHITECTURE.md). Discuss changes to the public module API,
boot protocol, toolchain, dependencies, CI, or unsafe surface before opening a
large implementation.

For code changes, run formatting, Clippy with warnings denied, and the focused
tests first, followed by `cargo test --workspace --all-targets`. Configuration
or module changes must resolve and build all affected examples. A QEMU-related
claim requires the matching serial smoke test; state `BLOCKED` when the host
lacks QEMU/OVMF.

Commit messages use `type(scope): subject`, with a lowercase kebab-case scope.
Do not commit `.codex`, `.custom-os`, QEMU state, Cargo targets, logs, firmware,
or credentials. Add new unsafe operations only at a hardware/boot boundary with
an adjacent invariant and an update to the unsafe inventory.
