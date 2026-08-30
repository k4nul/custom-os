# Roadmap

Potential work is ordered by risk reduction, not by claims of general-purpose
OS completeness:

1. Replace legacy PIC/PIT/PS2 assumptions with a platform abstraction and APIC
   discovery while retaining deterministic QEMU coverage.
2. Add stronger reproducible-build controls and signed artifact provenance.
3. Introduce a scheduler and isolated user tasks with an explicit syscall ABI.
4. Add a read-only persistent block-device experiment behind a capability and
   consent boundary; retain RAMFS as the default.
5. Stabilize a versioned external module SDK and compatibility test suite.

Networking, POSIX compatibility, real-disk writes, secure boot, and production
authorization are not scheduled promises. Each roadmap item needs behavior-level
acceptance criteria, focused tests, and QEMU or hardware evidence before status
can change to complete.
