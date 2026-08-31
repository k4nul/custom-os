# Product scope

custom-os turns a validated `custom-os.toml` into a statically composed Rust
kernel and UEFI disk image. Its audience is OS-development learners and
researchers who want to change a small system by selecting modules instead of
forking a monolithic kernel.

The product promise is deliberately testable:

1. A generated project owns its configuration and project modules; generated
   entry/build state remains isolated below `.custom-os/`.
2. Profiles provide editable defaults; explicit module selections are merged.
3. Unknown modules, dependency cycles, phase inversions, missing capabilities,
   invalid module configuration, and unsupported targets fail before compilation.
4. The build consumes a verified module lock when policy or `--locked` requires
   one, and emits an ELF kernel, deterministic-identifier UEFI image, resolved
   registry/configuration, generated Cargo lock, CycloneDX SBOM, metadata, and
   hashes. `module lock`/source installation, not an ordinary build, writes
   `custom-os.lock`.
5. Boot tests require configured serial evidence from QEMU within a timeout.
6. Independent `no_std` modules can be inspected, installed from path or HTTPS
   Git, locked by commit/content, cached for offline use, and statically linked.

Version 0.2 is under development and still supports only x86_64, UEFI, QEMU, a
single kernel address space, compile-time modules, an in-memory filesystem, and
in-kernel commands. The external SDK is source-level, not a binary ABI.
Third-party code may be untrusted before review, but selecting it admits
unsandboxed build and kernel code into the trusted computing base. custom-os
does not promise POSIX, Linux
ABI compatibility, user-process isolation, networking, persistent storage, a
dynamically growing heap, broad hardware support, dynamic modules, or production
security. See the [roadmap](ROADMAP.md) for release gates and possible later work.
