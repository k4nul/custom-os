# Dependency resolution

Each schema-2 module declares required and optional named dependencies as maps
from module name to a Rust SemVer requirement:

```toml
[module]
dependencies = { shell = "^0.2.0" }
optional_dependencies = { diagnostics = "~0.2.0" }
features = { reports = ["diagnostics"] }
```

Exact (`=1.2.3`), caret, tilde, comparisons/ranges, and comma-separated
requirements accepted by the Rust `semver` parser are supported. The selected
catalog has one manifest for each module name, so one final graph cannot contain
two versions or sources for the same name. A requirement that does not match
the selected module version is an error; custom-os does not implement or pretend
to be a general package SAT solver.

## Algorithm

The resolver:

1. deduplicates the profile and explicit request set in lexical order;
2. adds every hard dependency;
3. adds optional dependencies activated by `[modules.features.<name>]`;
4. adds compatible providers for required capabilities;
5. rejects conflicts, duplicate commands, exclusive-provider collisions,
   missing/incompatible versions, and invalid configuration;
6. validates every dependency/provider phase edge; and
7. performs a stable topological sort using initialization phase and module name
   as tie-breakers.

Feature configuration for an unknown or inactive module fails. Every schema-2
optional dependency must be reachable from at least one declared feature.
Legacy internal manifests without feature mappings activate an optional edge
when both modules are already active.

Named and capability edges point from the earlier provider/dependency to the
consumer. Required and activated optional dependencies must initialize no later
than their consumer. Cycles and phase inversions fail before Cargo is invoked.

## Inspection and lock evidence

```console
custom-os module graph --format text
custom-os module graph --format json
custom-os module graph --format dot
custom-os explain <module>
custom-os module lock
```

Graph JSON identifies dependency, optional-dependency, and capability edges,
module versions/sources, and the final order. `custom-os.lock` records each
dependency requirement and optional bit, plus a graph hash. Reordering source
files or TOML tables must not change a semantically identical result.

See [Capability resolution](CAPABILITY_RESOLUTION.md) and
[Lock file](LOCKFILE.md).
