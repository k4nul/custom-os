# Releasing

A tag is a statement about executable evidence, not repository completeness by
inspection. Workspace packages saying `0.2.0` do not create a release; do not
tag or publish while a required gate is failed or blocked. Never move/force-push
the tag, alter `v0.1.0`, or overwrite published assets.

## Release-commit gates

1. Confirm a clean worktree/submodule state, exact intended commit on `main`,
   changelog, versions, schemas, templates, and framework pins.
2. Run `scripts/validate.sh` plus focused external source/cache/lock/security,
   SDK compile, migration, artifact, and negative tests.
3. Build and require QEMU smoke for `minimal`, `developer`, `agentic`,
   `developer-external-greeting`, and `agentic-external-audit`. Save all markers
   and require host exit `33`.
4. Exercise a real HTTPS Git source through tag/branch/exact revision, verify the
   lock keeps one commit, populate the cache, deny network, and build offline.
5. Run `cargo xtask compare-builds` over two fresh, sanitized copies of the
   supplied project bytes and two clean framework clones through its fixed
   staging paths, then compare every required project artifact. This does not
   prove project Git cleanliness or arbitrary-path independence. Separately
   produce and compare normalized release archives.
6. Migrate a project generated from the immutable v0.1 tag: preview, apply,
   idempotence, exact diff/backups/lock, build, and QEMU smoke.
7. Inspect artifact manifests and nonempty SBOMs against locks/Cargo locks,
   including shipped host CLI/SDK/schema inventories where applicable.
8. Confirm release images use ordinary runtime settings and do not retain
   test-only `exit_after_smoke` behavior.
9. Require all ordinary CI jobs on the exact commit before creating the annotated
   `v0.2.0` tag.

## Workflow contract

The tagged `.github/workflows/release.yml` must pin third-party actions by full
commit SHA. Ordinary CI stays `contents: read`; only the release job receives
the minimal `contents`, `id-token`, `attestations`, and artifact-metadata
permissions needed for draft publication and GitHub OIDC attestations.

The workflow must:

1. re-run source, host, external, reproducibility, and QEMU gates;
2. rebuild ordinary non-smoke profile assets from the tag;
3. package deterministic minimal/developer/agentic bundles, external SDK/template
   and schema bundles, complete SBOM/inventory, and top-level `SHA256SUMS` over
   every other upload asset (the checksum list cannot contain itself);
4. create a draft release without `--clobber` or asset replacement;
5. attest every published asset with the official GitHub artifact-attestation
   action;
6. verify checksum and attestation constraints immediately after generation;
7. upload, download into a fresh directory, and verify the exact uploaded bytes;
   and
8. publish the draft only after every required check succeeds.

A failed run may leave a draft for diagnosis but must not leave a published
release. Mentioning attestations in YAML, setting a provenance field, or creating
`SHA256SUMS` is not proof.

## Independent post-publication verification

Repeat the commands in [Verifying releases](VERIFYING_RELEASES.md): inspect tag
commit and asset list, run `sha256sum --check`, verify each attestation with
repository/workflow/tag/source-digest constraints, reconcile SBOM/manifest/lock,
and repeat representative QEMU boot evidence. Record the release URL, tag commit,
asset list, checksum results, and attestation verification output only after
those commands succeed.

No workflow file, draft, checksum list, or local dry run alone clears the
release gate. A v0.2.0 candidate remains unpublished until the exact tag commit
completes this workflow, and it remains unverified for a consumer until the
published assets are independently downloaded and checked.
