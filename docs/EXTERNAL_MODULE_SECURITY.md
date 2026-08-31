# External-module security

External module source may arrive untrusted. Cargo/rustc may process its build
inputs on the host, and compiled code runs without isolation in the kernel.
custom-os does not sandbox either phase, so selecting a module admits it to the
trusted computing base rather than safely executing it as untrusted code.
Review the exact source even when every automated check passes.

## Default source policy

Schema-2 projects default to:

```toml
[modules.policy]
allow_network = true
allow_local_git = false
allow_dirty_paths = false
allow_unlocked_builds = false
allow_build_scripts = false
allow_proc_macros = false
allow_native_dependencies = false
allow_generated_code = false
allow_unsafe_code = false
allowed_licenses = []
denied_licenses = []
max_source_bytes = 16777216
max_source_files = 4096
```

Network access is allowed only for normalized HTTPS module repositories unless
disabled explicitly. An empty license allow-list permits any valid declared
license not in the deny-list; it is not a legal approval. Every other risky
switch above is default-deny. Any relaxation should be a reviewed project change
and release/CI policy should remain stricter.

`allow_local_git` exists for controlled resolver/cache fixtures; the public
`module install` grammar still rejects `file://` and other local Git protocols.
Use an ordinary path source for local development.

## Enforced checks

The source/package layers reject or validate:

- path traversal, platform prefixes, symlink roots/components/entries, and
  source-root escapes;
- credentials, non-HTTPS network Git, malformed refs/URLs/subdirectories, Git
  submodules, Git LFS pointer files, and cache corruption;
- selected-tree file/byte limits and unsupported filesystem/Git entry types;
- manifest/Cargo name, version, license, repository, crate-path, and build-script
  disagreement;
- external workspace inheritance and path dependencies outside the verified
  root;
- non-`no_std` crate roots and missing `forbid(unsafe_code)` when unsafe is
  disallowed;
- build scripts/build dependencies, proc-macro crates, native `links`, generated
  `OUT_DIR` includes, and unsafe declarations unless both manifest and policy
  allow them;
- external Cargo dependencies whose build/license/native/proc-macro behavior
  cannot be inspected. The canonical exact SDK dependency is the deliberate
  exception; other dependencies must be contained and inspected path packages;
- missing/denied licenses and exact allow-list mismatch; and
- lock, manifest, source, dependency graph, compatibility, and registration
  mismatches.

Path Git state includes modified, untracked, and ignored entries because those
files are part of the tree hash. External trees are rehashed around kernel
compilation to detect ordinary time-of-check/time-of-use changes.

## Remaining limitations

- A lock/checksum identifies bytes; it does not review logic, prevent malicious
  code, or prove the publisher's identity.
- Source pre/post hashing is not an atomic filesystem snapshot. A hostile path
  process could change and restore bytes between checks. Prefer immutable cached
  exact-commit Git inputs and an isolated build host for releases.
- Git `blob:limit` limits individual fetched blobs. Aggregate selected-tree
  limits are checked, but total network transfer can exceed them through many
  small or out-of-subdirectory objects.
- Rust compiler, Cargo, the trusted SDK/framework, bootloader, firmware, and CI
  runner remain supply-chain dependencies.
- `unsafe_allowed` plus OS policy expands the trusted unsafe boundary; framework
  [unsafe inventory](UNSAFE_INVENTORY.md) cannot inventory third-party code.
- The single-address-space kernel has no module/process isolation, memory
  protection boundary, secure boot, or production authorization model.

Checksums, SBOMs, and signed attestations are explained separately in
[Supply chain](SUPPLY_CHAIN.md).
