# Developer profile with external greeting

This fixture installs `../external-modules/greeting` as a local path module,
locks its content identity, statically links it into the generated kernel, and
checks its initialization and configured `greet` output during the QEMU smoke
test.

```sh
cargo run -p custom-os-cli -- --project examples/developer-external-greeting module lock
cargo run -p custom-os-cli -- --project examples/developer-external-greeting build --locked
cargo run -p custom-os-cli -- --project examples/developer-external-greeting test --boot-only --require-qemu
```
