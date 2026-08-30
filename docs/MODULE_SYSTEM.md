# Module system

A module consists of a `module.toml`, a `no_std` Rust crate, one public static
`ModuleRegistration`, and focused tests. Manifests declare identity, kind,
dependencies, optional dependencies, provided/required capabilities,
initialization phase, commands, configuration schema, crate location, and
whether unsafe code is allowed.

## Resolution

The host catalog validates every discovered manifest before building. Starting
from profile and explicitly enabled modules, it expands hard dependencies and
capability providers. It rejects unknown modules, duplicate names, duplicate
command ownership, cycles, missing providers, invalid configuration, and a
dependency whose initialization phase would run after its consumer.

Initialization phases are ordered:

1. `early-boot`
2. `memory-ready`
3. `interrupts-ready`
4. `device-ready`
5. `filesystem-ready`
6. `runtime-ready`
7. `user-interface-ready`

Within those constraints the result is deterministic. `custom-os graph` emits
text, JSON, or DOT; `custom-os explain <module>` identifies whether the module
came from explicit configuration, a profile, a named dependency, or a
capability edge.

## Runtime contract

The generated kernel holds a static slice of `&ModuleRegistration`. Kernel core
validates its order, installs immutable runtime metadata, calls every `init`
function, records results, and collects command slices into the command registry.
This provides runtime discovery of statically linked metadata, not dynamic
loading. Changing enabled modules requires rebuilding the kernel and image.

The shared API intentionally avoids global reflection and heap-allocated trait
objects for registration. See [Writing a module](WRITING_A_MODULE.md) and
[Capabilities](CAPABILITIES.md).
