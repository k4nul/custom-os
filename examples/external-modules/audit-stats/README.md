# Audit Stats external module

`audit-stats` is a standalone, `no_std` example module for custom-os. It uses
only the public `custom-os-module-sdk` and exports
`custom_os_module_audit_stats::REGISTRATION`.

The module requires the `audit.append` and `shell.commands` capabilities. Its
`audit-stats` command is deliberately read-only: it reports the audit module's
public initialization status and cannot inspect audit events or call the
framework's internal audit implementation. During initialization it logs the
marker `EXTERNAL MODULE READY: audit-stats` so an emulator smoke test can prove
that the external registration was linked and initialized.

## Verify locally

The SDK package is supplied by the consuming custom-os workspace. From this
directory, keep the published dependency contract unchanged and patch it to a
trusted local checkout only for the Cargo invocation:

```console
CARGO_TARGET_DIR=/tmp/custom-os-audit-stats-target \
  cargo test --all-targets --locked --offline \
  --config 'patch.crates-io.custom-os-module-sdk.path="../../../crates/module-sdk"'

CARGO_TARGET_DIR=/tmp/custom-os-audit-stats-target \
  cargo check --lib --locked --offline --target x86_64-unknown-none \
  --config 'patch.crates-io.custom-os-module-sdk.path="../../../crates/module-sdk"'
```

The package has its own `[workspace]` table, so Cargo treats it independently
from the framework workspace. `custom-os-module.toml` is the schema-2 package
manifest consumed by the custom-os module resolver.

## License

This example is available under the MIT license; see `LICENSE`.
