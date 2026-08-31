# Roadmap

No roadmap entry is complete because files exist or a status field says so.
Completion requires the behavior-level evidence named in [Testing](TESTING.md).

## v0.2 release stabilization

The development tree contains the source-level SDK, schema-2 packages, source
resolver/cache/lock, generated external registration, deterministic image work,
SBOM/artifact inventory, migration work, and representative external examples.
The version is not released until all of the following are independently
verified on the release commit:

1. the complete module CLI, including `module test`, and locked/offline/
   reproducible build flags;
2. path, Git selector, exact-commit, cache-only offline, and negative security
   integration behavior;
3. v0.1 tag-fixture migration, idempotence, build, Git diff, and QEMU boot;
4. normalized-staging equality for two fresh sanitized project copies and clean
   framework clones covering generated state, locks, kernel, image, SBOM,
   manifests, and checksums, plus a separate equality check for normalized
   release archives;
5. all baseline and external-module QEMU markers with expected exit `33`;
6. complete kernel/module and shipped host/SDK/schema SBOM coverage;
7. immutable release packaging, OIDC attestations, workflow-side verification,
   and fresh-download checksum/provenance verification; and
8. documentation/management validators and ordinary CI on the tag commit.

A missing or blocked required gate keeps v0.2 unreleased; it is not converted to
an optional check.

The unavoidable current release blockers are evidence gaps, even where source
code exists: the exact release commit still needs complete CI and required QEMU
results, both external-module harness results, the immutable v0.1 migration
build/boot result, normalized project and release-package comparisons, complete
inventories for every shipped component, per-asset OIDC attestations, and a
fresh-download verification. The last two cannot exist for `v0.2.0` before its
tagged workflow runs, so this development tree must not be described as released.

## Later work

Potential post-v0.2 work, ordered by risk reduction rather than OS feature count:

1. strengthen source isolation with immutable snapshots and constrained build
   environments beyond pre/post hashing;
2. add cache inspection/pruning UX without weakening locked/offline behavior;
3. automate API-diff/semver review for the source SDK;
4. replace legacy PIC/PIT/PS2 assumptions with a platform abstraction and APIC
   discovery while retaining deterministic QEMU coverage;
5. introduce a scheduler and isolated user tasks with an explicit syscall ABI;
6. add a read-only persistent block-device experiment behind capability and
   consent boundaries.

Networking, POSIX compatibility, real-disk writes, secure boot, production
authorization, dynamic kernel modules, and general hardware support are not
scheduled promises.
