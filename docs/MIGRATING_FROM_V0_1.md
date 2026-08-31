# Migrating from v0.1

`custom-os migrate` is a fail-closed migration for recognized projects generated
by v0.1. It is not a general Rust source rewriter.

## Preview first

Use a clean worktree or separate copy and select the intended v0.2 framework
checkout:

```console
CUSTOM_OS_FRAMEWORK_ROOT=/path/to/custom-os \
  custom-os --project old-os migrate --check
```

`--check` parses the legacy schema and framework pin, validates every planned
replacement in a temporary candidate, resolves the resulting graph/lock, and
prints the preserved profile, explicit modules, framework revision change,
initialization order, source rewrites, and backup paths. It must not write files.

## Apply and verify

```console
CUSTOM_OS_FRAMEWORK_ROOT=/path/to/custom-os \
  custom-os --project old-os migrate
custom-os --project old-os module verify --all
custom-os --project old-os build --locked
custom-os --project old-os test --require-qemu
git -C old-os status --short
git -C old-os diff -- custom-os.toml framework.toml modules
```

`git status --short` is required because the new lock and backup files are
normally untracked and therefore absent from a plain `git diff`. Inspect those
new files and compare each backup byte-for-byte with its original baseline.

For the supported generated shape, migration:

- writes schema-2 `custom-os.toml` and preserves the original bytes as
  `custom-os.toml.v0.1.bak`;
- updates the path `framework.toml` version and exact current revision;
- creates canonical `custom-os.lock` for the preserved built-ins and the
  project-local path `hello` module;
- upgrades only an exact stock generated `modules/hello` Cargo/source contract,
  with versioned backups for rewritten files; and
- loads the result in locked mode before reporting success.

Inputs are rechecked before writes. Existing backup/lock targets are not
overwritten, and a failed apply attempts to restore the original files and
remove incomplete new files.

## Manual-action boundary

Migration refuses malformed or unrecognized framework pins, schema versions
other than 1/2, schema-1 external source declarations, extra project modules,
or a modified generated hello tree. It reports the paths requiring manual work
and makes no guessed source conversion. Preserve custom code, port it to the
v0.2 SDK/manifest deliberately, then install and lock it as an external or
project module.

Running `migrate` again on a valid schema-2 project is idempotent: it verifies
the current lock and reports no changes. Release evidence must exercise an
immutable v0.1-tag fixture, byte-stable repetition, backup/lock inspection,
build, status/diff review, and QEMU exit `33` on the release commit.
