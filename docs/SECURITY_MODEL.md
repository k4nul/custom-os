# Security model

custom-os is a research kernel with one privileged address space. Kernel modules
are trusted code linked into the same binary. There is no user/kernel process
isolation, secure boot chain, sandbox, persistent identity, multi-user access
control, encrypted storage, network boundary, or production update mechanism.

The implemented safeguards are narrower:

- strict, bounded, deny-unknown-fields configuration and manifests;
- safe-relative-path checks for project writes, module packages, Git
  subdirectories, Cargo path dependencies, and firmware overrides;
- normalized HTTPS-only network Git identities, exact-commit locks,
  content-addressed cache verification, and offline lookup;
- rejection of source symlinks, submodules, LFS pointers, dirty path sources by
  default, package-metadata disagreement, and source hash changes around builds;
- default-deny policies for unlocked external builds, build scripts, proc
  macros, native links, generated code, and unsafe external code;
- deterministic graph validation before code generation;
- capability presence checks and initialization-order validation;
- bounded queues/stores/files with checked identifiers and arithmetic;
- RAMFS path normalization and no host/disk bridge;
- immutable explicit decisions bound to registered runtime plans before execution;
- fixed-capacity append-only audit records that fail closed instead of evicting;
- audit capacity reserved before an agent RAMFS effect or executing transition;
- unsafe code confined to documented boot, memory, framebuffer, and I/O ports;
- panic/allocation/init failures reported through serial.

Host configuration and every selected module source become trusted build
inputs. A third-party source may be untrusted before review, but external
modules are neither compile-time nor runtime sandboxed; custom-os cannot safely
execute them while keeping them outside the trusted computing base. Source
checks, locks, and rehashing reduce accidental substitution but cannot establish
code safety or eliminate a hostile mutable-path race. `qemu.extra_args` can
change emulator exposure and should receive code review; arguments are passed
directly, not interpreted by a shell.

Generated artifacts should be verified against their manifest hashes. A
checksum is byte-integrity evidence, an SBOM is an inventory, and an OIDC-backed
attestation binds a digest to a workflow/source identity; none substitutes for
the others or for source review. See [External-module security](EXTERNAL_MODULE_SECURITY.md)
and [Supply chain](SUPPLY_CHAIN.md).

Do not run unreviewed third-party kernel modules. Do not put secrets into RAMFS,
configuration, smoke scripts, or audit events. Report vulnerabilities according
to [SECURITY.md](../SECURITY.md).
