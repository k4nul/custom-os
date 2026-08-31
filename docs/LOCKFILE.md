# Module lock file

`custom-os.lock` is canonical TOML schema 1. Commit it with an OS project when
the project's framework and module sources have stable identities. It locks the
resolved graph, not Cargo dependencies; the generated kernel has a separate
Cargo lock copied into build artifacts.

```console
custom-os module lock
custom-os module verify --all
custom-os build --locked
```

## Recorded identity

The lock contains:

- framework version, normalized repository, exact Git commit, and content
  identity;
- SDK API version, module manifest schema, exact Rust toolchain, target, boot
  mode, and profile;
- hashes of effective configuration and the capability/dependency graph;
- deterministic initialization order; and
- for every module: name, version, Cargo package, registration path, source,
  manifest/content hashes, license, phase, dependencies and requirements,
  provided/required capabilities, and selected features.

Built-ins carry the same framework revision. Path modules carry only a portable
project-relative path plus hashes; host absolute and cache paths are excluded.
Git modules carry normalized HTTPS repository, exact full commit, and optional
subdirectory. Timestamps are not stored.

Modules, named dependencies, capabilities, and features serialize in strict
lexical order. The topological initialization order is deterministic but is not
alphabetically resorted. Loading rejects unknown fields, malformed hashes,
noncanonical bytes/order, graph inconsistencies, dependency/version mismatch,
phase/order mismatch, and a built-in revision that differs from the framework.
The Draft 2020-12 structural schema is
[`schemas/custom-os-lock.schema.json`](../schemas/custom-os-lock.schema.json);
custom-os enforces the cross-field invariants JSON Schema cannot express.

## Command behavior

- `module lock` resolves current inputs and atomically writes canonical bytes.
- `module verify [name|--all]` requires the lock and compares current resolved
  identities with it; a source/config/framework mismatch fails.
- `module fetch` materializes locked Git sources without changing selectors.
- `module update [name]` re-resolves configured Git selectors, prints the old
  and new source/version/graph summary, and rewrites the lock. Review the Git
  diff; ordinary builds never perform this update implicitly.
- `build --locked` must fail on a missing or stale lock.
- `build --offline` requires a lock for Git sources and verified cache entries.

External sources require a lock by default because
`modules.policy.allow_unlocked_builds = false`. Relaxing that policy is intended
only for explicit local development and forfeits locked-build evidence.

A checksum proves only the bytes of this lock, not the safety of any code it
identifies. See [Module sources](MODULE_SOURCES.md),
[Offline builds](OFFLINE_BUILDS.md), and [Supply chain](SUPPLY_CHAIN.md).
