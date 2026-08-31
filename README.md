# custom-os

`custom-os` is a modular Rust framework for building small, bootable research
operating systems from a typed configuration, reusable profiles, and a static
module graph. Version 0.2 is under development and adds source-verified external
modules, deterministic locks, offline caching, reproducibility checks, and
supply-chain evidence. No v0.2 release or attestation should be assumed until a
tagged release and its verification workflow complete.

The target remains deliberately narrow: `x86_64-unknown-none`, UEFI, and QEMU.
This is not Linux-compatible, POSIX-complete, a general hardware platform, or a
dynamic module loader. Every module is linked into one privileged kernel image.

> **Trust boundary:** third-party module source may be untrusted, but custom-os
> does not provide a sandbox in which to handle it as untrusted code. Selecting
> a module admits its build inputs and kernel code into the trusted computing
> base. A lock, checksum, SBOM, or signed provenance record improves identity
> and auditability; none proves that the code is safe.

## What is included

- A `custom-os` CLI for project creation, migration, source installation,
  deterministic locking, graph inspection, builds, QEMU runs, smoke tests, and
  generated documentation.
- A `no_std` kernel core with serial and framebuffer output, memory,
  x86 interrupts, a PIT timer, PS/2 keyboard input, RAMFS, a modular shell, and
  an optional consent-bound agent runtime.
- A source-level external module SDK, a strict schema-2 package manifest, path
  and HTTPS Git sources, a content-addressed Git cache, and static registration.
- CycloneDX SBOM and artifact-manifest generation, deterministic UEFI image
  identifiers, and a normalized two-copy build comparison command.
- `minimal`, `developer`, and `agentic` profiles plus standalone `greeting` and
  read-only `audit-stats` external-module examples.

## Quick workflow

Install from an exact custom-os checkout, then create an OS and an independent
external module beside it:

```console
export CUSTOM_OS_FRAMEWORK_ROOT="$(pwd)"
cargo install --path crates/custom-os-cli --locked
mkdir ../custom-os-work && cd ../custom-os-work
custom-os new my-os
custom-os --project . module new greeting --external
cd my-os
custom-os module install ../greeting
custom-os module lock
custom-os module verify --all
custom-os module graph --format text
custom-os build --locked
custom-os test --require-qemu
```

`module new --external` creates a standalone package and does not install it.
Path sources are useful for development but are not portable to another
filesystem layout. To use an HTTPS Git package instead, select a tag, branch, or
exact 40-character commit; the lock always records the resolved commit:

```console
custom-os module remove greeting
custom-os module install \
  'git+https://github.com/example/custom-os-modules?tag=v0.1.0&subdir=greeting'
custom-os module lock
custom-os module fetch
custom-os build --locked --offline
```

For module authors, `custom-os module check <source>` performs host-side source
and compatibility inspection. `custom-os module test <source>` is the v0.2
compatibility harness for compile, registry, image, and optional/required QEMU
marker evidence. Its presence in help is not a passing compatibility result. A
v0.1 generated project is inspected without writes using
`custom-os migrate --check`, then migrated with `custom-os migrate` after the
preview is reviewed.

The `--locked`, `--offline`, and `--reproducible` build modes are v0.2 release
requirements. Help output proves only that an option parses; negative and
end-to-end tests must prove its behavior. The repository-level comparison is:

```console
(cd "$CUSTOM_OS_FRAMEWORK_ROOT" && cargo xtask compare-builds examples/minimal)
```

## Command surface

| Command | Purpose |
| --- | --- |
| `new <name>` | Instantiate the OS starter safely. |
| `doctor` | Check toolchain, target, QEMU/OVMF, config, graph, and generated state. |
| `profile list`, `profile use <name>` | Inspect or select an inheritable profile. |
| `module add/remove/new` | Manage built-in/project modules or scaffold one. |
| `module install/lock/fetch/update/check/verify` | Manage external source and lock lifecycles. |
| `module graph [--format text\|json\|dot]` | Show versioned sources, edges, and initialization order. |
| `module test <source> [--offline] [--host-only\|--require-qemu]` | Exercise the external-module compatibility harness. |
| `graph`, `explain <module>` | Inspect the resolved static graph and inclusion reasons. |
| `build [--locked] [--offline] [--reproducible]` | Generate, compile, inventory, and image the OS. |
| `run [--no-build]` | Run a verified image with serial attached. |
| `test [--host-only\|--boot-only] [--require-qemu]` | Run host and/or QEMU smoke evidence. |
| `migrate [--check]` | Preview or apply the supported v0.1 generated-project migration. |
| `docs [--output <path>]` | Render the active configuration. |
| `clean` | Remove only the project `.custom-os` directory, not the global module cache. |

## Evidence and releases

A completed QEMU smoke test requires every configured serial marker and host
exit status `33`; an image file alone is not boot evidence. See
[Testing](docs/TESTING.md) for the strict gates.

Keep compatibility and supply-chain claims separate:

- SDK API `1.0.0` is a Rust **source API** used when modules are rebuilt and
  statically linked. It is not a stable binary ABI or dynamic module interface.
- A checksum establishes byte equality with a checksum list; it does not name
  the producer or inventory the contents.
- An SBOM inventories components and relationships; it is not a signature,
  safety review, or provenance record.
- A GitHub OIDC attestation binds an artifact digest to a workflow/source
  identity; it does not prove reproducibility or code safety.
- `cargo xtask compare-builds` makes two fresh, sanitized copies of the supplied
  project bytes and two clean framework clones, then places each build at the
  same normalized staging paths. It does not establish project Git cleanliness,
  arbitrary-path, cross-host, or release-archive reproducibility.

After `v0.2.0` is actually published, download assets into an empty directory,
check `SHA256SUMS`, then verify each attestation against this repository, the
release workflow, the tag ref, and the tag commit:

```console
gh release download v0.2.0 --repo k4nul/custom-os --dir custom-os-v0.2.0
(cd custom-os-v0.2.0 && sha256sum --check SHA256SUMS)
git fetch origin tag v0.2.0
TAG_COMMIT="$(git rev-list -n 1 v0.2.0)"
for asset in custom-os-v0.2.0/*; do
  gh attestation verify "$asset" \
    --repo k4nul/custom-os \
    --signer-workflow k4nul/custom-os/.github/workflows/release.yml \
    --source-ref refs/tags/v0.2.0 \
    --source-digest "$TAG_COMMIT"
done
```

These commands describe the release-verification contract; they are not a
claim that a v0.2.0 release or its attestations already exist. See
[Verifying releases](docs/VERIFYING_RELEASES.md) and
[Supply chain](docs/SUPPLY_CHAIN.md) for the distinction between checksums,
SBOMs, and provenance.

Start with the [Quickstart](docs/QUICKSTART.md) and
[external-module guide](docs/EXTERNAL_MODULES.md). Contributors should also
read [Architecture](docs/ARCHITECTURE.md), [Testing](docs/TESTING.md),
[SECURITY.md](SECURITY.md), and the [unsafe inventory](docs/UNSAFE_INVENTORY.md).

Licensed under the [MIT License](LICENSE).
