# Manifest schema

[`schemas/custom-os-module.schema.json`](../schemas/custom-os-module.schema.json)
is the Draft 2020-12 JSON Schema for external module manifest schema 2. The
runtime parser also enforces semantic and cross-file invariants that JSON Schema
cannot express, so editor validation is helpful but not authoritative.

## Editor use

Point a TOML editor's schema association for `custom-os-module.toml` at the
checked-out schema file or its raw repository URL. Keep the checkout/tag pinned
when validating a released package; the `main` URL can change during
development.

| Association input | Value |
| --- | --- |
| File pattern | `**/custom-os-module.toml` |
| Local schema | `schemas/custom-os-module.schema.json` from the selected checkout |
| Repository schema | `https://github.com/k4nul/custom-os/raw/<tag-or-commit>/schemas/custom-os-module.schema.json` |

The exact editor setting name varies. The portable authoritative command-line
validation is:

```console
custom-os module check ./path-to-module
```

## Key lexical rules

- Module names are 1–64 lowercase ASCII letters, digits, or hyphens and start
  with a lowercase letter in schema 2.
- Capability names contain at least one dot and use lowercase hyphenated
  segments, for example `shell.commands`.
- Versions are SemVer. Dependency, framework, and SDK requirements accept exact,
  caret, tilde, comparison, and comma-separated constraints supported by the
  Rust `semver` parser.
- `crate_path` and Git package subdirectories are relative, non-traversing,
  portable paths.
- Commands are unique lowercase slugs; configuration keys are lowercase
  snake_case.
- Unknown fields are rejected rather than ignored.

## Semantic validation beyond JSON Schema

The loader additionally verifies compatibility with framework `0.2.x`, SDK API
`1.0.0`, `x86_64`, UEFI, and `nightly-2026-07-20`; dependency and feature
relationships; conflicts; exclusive capabilities; phase ordering; configuration
default types and bounds; and registration/build declarations.

Package inspection compares Cargo metadata, checks `no_std`/unsafe attributes,
resolves contained path dependencies, and applies the OS source policy. Kernel
startup then compares the linked registration with the resolved manifest. None
of these layers should be replaced by a simple schema-file match.

For lock files, use the separate
[`custom-os-lock.schema.json`](../schemas/custom-os-lock.schema.json) and see
[Lock file](LOCKFILE.md).
