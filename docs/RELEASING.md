# Releasing

A tag is a statement about executable evidence, not repository completeness by
inspection. Before creating `v0.1.0`:

1. Confirm the worktree and submodules are clean and the intended commit is on
   `main`.
2. Run `scripts/validate.sh`.
3. Run `scripts/check-examples.sh --build` for all three profiles.
4. Run `scripts/check-examples.sh --boot` with QEMU and OVMF. Save the serial
   logs and verify minimal boot, developer RAMFS/shell, and agentic execution.
5. Review generated artifact manifests and SHA-256 files; confirm OS/profile,
   Git commit, module versions, generated Cargo.lock, all artifact hashes,
   target, and toolchain.
6. Update [CHANGELOG.md](../CHANGELOG.md) and replace `Unreleased` with the tag/date.
7. Create a signed or annotated `v0.1.0` tag and push only after CI passes.
8. Let the release workflow rebuild all profiles, package manifests/images, and
   publish their checksums. Compare workflow checksums with its uploaded files.

Build timestamps and environment paths may vary, so current releases do not
claim bit-for-bit reproducibility. Never reuse artifacts from a different commit
or publish a release when QEMU is merely unavailable.
