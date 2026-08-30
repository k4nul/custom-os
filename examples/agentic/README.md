# Agentic OS example

This project adds `agent-runtime`, `consent`, and `audit` to the developer
profile. The deterministic runtime accepts only bounded RAMFS `write` intents.
It does not access a network, disk, credentials, or an AI API.

The smoke script creates plan `1`, displays it, records operator approval,
executes it, reads the resulting RAMFS file, and displays the audit log. Unit
tests separately prove that execution before approval and future-plan
preapproval are rejected, and that audit exhaustion prevents mutation.

```console
cargo run -p custom-os-cli -- --project examples/agentic graph
cargo run -p custom-os-cli -- --project examples/agentic build
cargo run -p custom-os-cli -- --project examples/agentic test --require-qemu
```
