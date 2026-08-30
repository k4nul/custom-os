# Security model

custom-os is a research kernel with one privileged address space. Kernel modules
are trusted code linked into the same binary. There is no user/kernel process
isolation, secure boot chain, sandbox, persistent identity, multi-user access
control, encrypted storage, network boundary, or production update mechanism.

The implemented safeguards are narrower:

- strict, bounded, deny-unknown-fields configuration and manifests;
- safe-relative-path checks for project writes and firmware overrides;
- deterministic graph validation before code generation;
- capability presence checks and initialization-order validation;
- bounded queues/stores/files with checked identifiers and arithmetic;
- RAMFS path normalization and no host/disk bridge;
- immutable explicit decisions bound to registered runtime plans before execution;
- fixed-capacity append-only audit records that fail closed instead of evicting;
- audit capacity reserved before an agent RAMFS effect or executing transition;
- unsafe code confined to documented boot, memory, framebuffer, and I/O ports;
- panic/allocation/init failures reported through serial.

Host configuration and module source are trusted build inputs. `qemu.extra_args`
can change emulator exposure and should receive code review; arguments are
passed directly, not interpreted by a shell. Generated artifacts should be
verified against their manifest hashes, but those hashes are integrity evidence,
not signatures or provenance attestation.

Do not run unreviewed third-party kernel modules. Do not put secrets into RAMFS,
configuration, smoke scripts, or audit events. Report vulnerabilities according
to [SECURITY.md](../SECURITY.md).
