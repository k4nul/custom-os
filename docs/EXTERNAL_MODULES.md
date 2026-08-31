# External modules

An external module is an independently packaged `no_std` Rust crate described
by `custom-os-module.toml`. custom-os validates, resolves, locks, and statically
links it into the same privileged kernel image as built-in modules.

> Third-party source may be untrusted, but custom-os has no sandbox in which to
> execute it as untrusted code. Enabling a module admits its rustc/Cargo inputs
> and kernel code into the trusted computing base. Review the exact locked
> source and its dependencies first.

## Lifecycle

Create a standalone package in a destination directory:

```console
custom-os --project .. module new greeting --external
```

Inspect and install a development path source:

```console
custom-os module check ../greeting
custom-os module install ../greeting
custom-os module lock
custom-os module verify greeting
custom-os module graph --format text
```

Or install one HTTPS Git package. A fragment is a tag; query syntax is clearer
when a subdirectory is also present:

```console
custom-os module install \
  'git+https://github.com/example/custom-os-modules?tag=v0.1.0&subdir=greeting'
custom-os module fetch
custom-os module verify --all
```

Supported selector parameters are exactly one of `tag`, `branch`, or `rev`,
plus optional `subdir`. A bare repository means `HEAD`; a bare `#v0.1.0`
fragment means tag `v0.1.0`. Regardless of selector, `custom-os.lock` records a
full commit and content hash. Re-resolution happens only through
`custom-os module update [name]` or another explicit lock-changing operation.

`module add <name>` remains the built-in/project-local name operation.
`module install <source>` is source-aware and is required for path and Git
packages. Installation updates the typed source map and lock after validating
the resulting graph; it does not edit the external package.

## Configuration

Installed sources are named in schema-2 `custom-os.toml`:

```toml
[modules]
enabled = ["serial", "logger", "memory", "console", "greeting"]

[modules.sources]
greeting = "../greeting"

[modules.config.greeting]
salutation = "hello from configuration"
```

The table key must match `module.name` in the external manifest. Source paths
must remain portable relative identities. They may point outside the project
for development, but another checkout must recreate the same layout; prefer an
exact-commit Git source for distributed/release inputs.

## Examples

- [`greeting`](../examples/external-modules/greeting) logs
  `EXTERNAL MODULE READY: greeting`, reads validated `salutation` configuration,
  and registers `greet`.
- [`audit-stats`](../examples/external-modules/audit-stats) consumes
  `audit.append` and `shell.commands` through the public SDK, exposes only
  read-only initialization state, and registers `audit-stats`.
- [`developer-external-greeting`](../examples/developer-external-greeting) and
  [`agentic-external-audit`](../examples/agentic-external-audit) are OS fixtures
  that attach those packages by path and declare exact serial smoke markers.

These examples are not built-in modules. Their presence in this repository is
test-fixture placement, not a change in source kind.

## Compatibility harness

The v0.2 command is:

```console
custom-os module test ../greeting --require-qemu
```

The command performs host inspection, compilation, registry generation, test OS
construction, and QEMU boot when required. It requires the exact initialization
marker `EXTERNAL MODULE READY: <module.name>` and invokes the first declared
shell command without arguments when one exists. Those are harness conventions,
not manifest fields. A passing `--host-only` run proves no boot; strict release
evidence requires that marker, successful command execution where applicable,
and QEMU exit `33`. Until that behavior passes for both shipped examples, it remains a release
blocker; `module check` alone is not equivalent.

See [Module sources](MODULE_SOURCES.md), [Lock file](LOCKFILE.md),
[Module SDK](MODULE_SDK.md), and
[External-module security](EXTERNAL_MODULE_SECURITY.md).
