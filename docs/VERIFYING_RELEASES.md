# Verifying releases

The commands below apply only after the named release actually exists. This
document defines the v0.2 verification contract; it does not claim that
`v0.2.0`, its assets, or attestations have already been published or verified.

Use GitHub CLI with attestation support and a clean destination:

```console
REPOSITORY=k4nul/custom-os
TAG=v0.2.0
release_download_dir="$(mktemp -d)"
gh release download "$TAG" --repo "$REPOSITORY" \
  --dir "$release_download_dir"
```

Keep that shell and directory for the remaining commands. Using a fresh
directory avoids accidental mixing or overwrite of assets from another release.

## 1. Inspect the release identity

```console
gh release view "$TAG" --repo "$REPOSITORY"
git fetch origin tag "$TAG"
TAG_COMMIT="$(git rev-list -n 1 "$TAG")"
git show --no-patch --format=fuller "$TAG_COMMIT"
```

Confirm the tag is `v0.2.0`, resolves to the intended commit on `main`, and the
asset list is complete. Do not move a tag or reuse a v0.1 asset.

## 2. Verify checksums

```console
(cd "$release_download_dir" && sha256sum --check SHA256SUMS)
```

Every listed asset must report `OK`; every expected release asset other than
`SHA256SUMS` itself must be listed exactly once. A checksum list cannot include
its own digest without recursion. The later attestation step independently
authenticates `SHA256SUMS`. Also inspect each profile bundle's internal
`.custom-os/artifacts/SHA256SUMS` and artifact manifest after safe extraction.
A successful checksum proves byte equality with the list only.

## 3. Verify provenance

Verify each downloaded asset against all four identities: repository, release
workflow, tag ref, and exact source digest.

```console
for asset in "$release_download_dir"/*; do
  gh attestation verify "$asset" \
    --repo "$REPOSITORY" \
    --signer-workflow "$REPOSITORY/.github/workflows/release.yml" \
    --source-ref "refs/tags/$TAG" \
    --source-digest "$TAG_COMMIT"
done
```

Do not drop a constraint merely to make verification pass. A missing
attestation, digest mismatch, unexpected workflow, branch ref instead of tag,
or different source commit is a release failure. GitHub CLI obtains and checks
the OIDC-backed attestation; `SHA256SUMS` is not a substitute signature.

## 4. Inspect inventory and runtime evidence

Validate the downloaded CycloneDX SBOM is nonempty and agrees with the lock and
artifact manifest. Confirm it covers the shipped component set it claims; a
per-project kernel SBOM does not automatically inventory a distributed host CLI,
SDK/template, or schema bundle. Confirm release images use ordinary runtime
configuration, not a test-only `exit_after_smoke` build. Release CI must already
have required all baseline and external-module QEMU markers plus host exit `33`;
a consumer can repeat the documented boot checks from the exact tagged checkout
in an isolated environment.

If any required check is unavailable or fails, report the release as unverified.
See [SBOM](SBOM.md), [Supply chain](SUPPLY_CHAIN.md), and
[Reproducible builds](REPRODUCIBLE_BUILDS.md).
