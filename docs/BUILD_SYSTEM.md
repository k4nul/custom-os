# Build system

`custom-os build` is the supported build boundary. It performs configuration
and graph validation before writing generated state, then creates a standalone
generated kernel Cargo manifest whose dependencies match the resolved static
registry. Cargo builds the kernel for `x86_64-unknown-none`; the image builder
validates the output as a little-endian x86_64 ELF and creates a GPT UEFI image
with `bootloader` 0.11.17.

Generated files are isolated below the project's `.custom-os/` directory and
are ignored by Git. They include the generated registry/entry, a configuration
snapshot, kernel ELF, UEFI image, module registry, generated-kernel Cargo.lock,
artifact metadata, and SHA-256 hashes. The first build creates the generated
lock; unchanged generated manifests reuse it, and kernel compilation always uses
Cargo's `--locked` mode. Exact filenames are an implementation detail;
consumers should read the artifact manifest instead of guessing a path.

Build metadata records the OS identity, Git commit when available, pinned Rust
toolchain, target, resolved profile/modules and versions, hashes, and build time.
The Git value gains a `-dirty` suffix when tracked changes or untracked,
non-ignored source files are present; ignored `.custom-os` output does not make
the source provenance dirty.
The time and local absolute inputs can vary, so bit-for-bit reproducibility is
not claimed. Dependency versions, toolchain, ordered registry, configuration
hash, kernel hash, and image hash make two outputs auditable.
The artifact manifest also records and verifies the copied generated Cargo.lock
path and hash so dependency resolution is part of the build evidence.

`--debug` changes optimization settings but not graph resolution. `run
--no-build` is allowed only for an existing verified artifact. `clean` removes
the bounded `.custom-os` directory; it does not delete source, arbitrary target
paths, or parent directories.

The root Cargo alias makes `cargo xtask <command>` an exact wrapper around the
same CLI implementation. There is no second build pipeline.
