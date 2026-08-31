# {{MODULE_DISPLAY_NAME}} custom-os module

This is an independent, `no_std` custom-os module. It exports the
`custom_os_module_{{MODULE_CRATE_NAME}}::REGISTRATION` static and one sample
`{{MODULE_NAME}}` shell command.

## Supply the SDK source

The crate deliberately has one direct dependency: the public
`custom-os-module-sdk = "=0.2.0"` API. That SDK package is not published to
crates.io in v0.2.0, so consumers and build tooling must supply it from a
trusted custom-os checkout. For local development, keep the dependency contract
unchanged and use a Cargo source patch:

```console
export CUSTOM_OS_FRAMEWORK_ROOT=/path/to/custom-os
CARGO_TARGET_DIR="../.custom-os-target-{{MODULE_NAME}}" \
  cargo test --locked \
  --config "patch.crates-io.custom-os-module-sdk.path=\"$CUSTOM_OS_FRAMEWORK_ROOT/crates/module-sdk\""
```

The included CI example checks out the exact framework revision used to create
this scaffold and applies the same patch.

## Customize and verify

Replace the example author, publisher, repository, and documentation values in
`custom-os-module.toml` and `Cargo.toml`. Keep the manifest and `REGISTRATION`
metadata equivalent whenever the module behavior changes.

The committed `Cargo.lock` pins the SDK's transitive dependencies. Keep Cargo's
generated target directory outside this source tree: module source hashing
intentionally covers every in-tree file. Run the host tests and compatibility
test, then check the `no_std` target:

```console
CARGO_TARGET_DIR="../.custom-os-target-{{MODULE_NAME}}" \
  cargo test --locked \
  --config "patch.crates-io.custom-os-module-sdk.path=\"$CUSTOM_OS_FRAMEWORK_ROOT/crates/module-sdk\""
CARGO_TARGET_DIR="../.custom-os-target-{{MODULE_NAME}}" \
  cargo check --locked --target x86_64-unknown-none \
  --config "patch.crates-io.custom-os-module-sdk.path=\"$CUSTOM_OS_FRAMEWORK_ROOT/crates/module-sdk\""
```

The scaffold is not installed into an OS project automatically. Package and
installation workflows are separate from `custom-os module new --external`.

## License

The scaffold includes the MIT license. Replace `Module Author` and the year in
`LICENSE` with the real copyright holder, or choose another license and update
the SPDX `license` fields in both manifests before publishing. Remove
`publish = false` from `Cargo.toml` only after the package metadata and license
are ready.
