# Product scope

custom-os turns a validated `custom-os.toml` into a statically composed Rust
kernel and UEFI disk image. Its audience is OS-development learners and
researchers who want to change a small system by selecting modules instead of
forking a monolithic kernel.

The product promise is deliberately testable:

1. A generated project owns its configuration, entry source, and custom modules.
2. Profiles provide editable defaults; explicit module selections are merged.
3. Unknown modules, dependency cycles, phase inversions, missing capabilities,
   invalid module configuration, and unsupported targets fail before compilation.
4. The build emits an ELF kernel, UEFI image, resolved registry/configuration,
   metadata, and hashes.
5. Boot tests require configured serial evidence from QEMU within a timeout.

Version 0.1 supports only x86_64, UEFI, QEMU, a single kernel address space,
compile-time modules, an in-memory filesystem, and in-kernel commands. It does
not promise POSIX, Linux ABI compatibility, user-process isolation, networking,
persistent storage, a dynamically growing heap, broad hardware support, dynamic
modules, or production security. See the [roadmap](ROADMAP.md) for possible
later work.
