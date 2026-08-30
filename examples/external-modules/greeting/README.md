# Greeting external module

This standalone `no_std` package demonstrates the public custom-os module SDK.
It exports `custom_os_module_greeting::REGISTRATION`, logs
`EXTERNAL MODULE READY: greeting` during initialization, and provides the
read-only `greet` shell command. Both initialization and the command exercise
the SDK's read-only access to host-validated module configuration.

The package deliberately declares only
`custom-os-module-sdk = "=0.2.0"` as its framework dependency. Because the SDK
is not published for custom-os v0.2.0, local verification supplies it without
changing `Cargo.toml`:

```console
CARGO_TARGET_DIR=/tmp/custom-os-greeting-target \
  cargo test --locked --offline \
  --config 'patch.crates-io.custom-os-module-sdk.path="../../../crates/module-sdk"'
```

The same patch can be used with `cargo clippy` and with:

```console
CARGO_TARGET_DIR=/tmp/custom-os-greeting-target \
  cargo check --locked --offline --target x86_64-unknown-none \
  --config 'patch.crates-io.custom-os-module-sdk.path="../../../crates/module-sdk"'
```

An OS project may configure the module through its validated configuration:

```toml
[modules.config.greeting]
salutation = "hello from a configured external module"
```

The example intentionally treats this configuration as read-only and does not
depend on host internals.
