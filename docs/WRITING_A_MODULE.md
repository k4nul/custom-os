# Writing a module

Generate the smallest correct scaffold inside an OS project:

```console
custom-os module new greeting
custom-os module add greeting
custom-os graph
custom-os test --host-only
custom-os build
```

The scaffold contains `module.toml`, a Rust crate, metadata, an initializer, an
example shell command, a unit test, and a README. Keep the manifest and static
registration equivalent: dependencies, capabilities, phase, commands, version,
and kind must describe the same behavior.

## Design checklist

1. Choose the latest phase at which prerequisites are available.
2. Declare hard dependencies only when their concrete API is used; otherwise
   depend on a capability.
3. Bound all queues, strings, files, counters, and collections used in kernel
   space. Use checked arithmetic when exhaustion is reachable.
4. Return initialization and command failures; never silently skip them.
5. Register commands through `ShellCommand`; do not add a central shell match arm.
6. Keep ordinary modules in safe Rust with `#![forbid(unsafe_code)]`.
7. If hardware requires unsafe code, document each invariant in source and add
   the boundary to [UNSAFE_INVENTORY.md](UNSAFE_INVENTORY.md).
8. Add host-executable tests for parsing/state behavior before attempting QEMU.

The implementation crate must expose the registration path named by
`[implementation].registration`. `crate_path` is relative to the project for a
user module. The initial framework does not support downloading arbitrary
module code during a build.

After changing a manifest, run text and JSON graph output and inspect the full
initialization order. A successful parse alone is not completion evidence; the
module's tests and a kernel build must also pass.
