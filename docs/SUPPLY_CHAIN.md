# Supply chain

custom-os produces several complementary evidence types. Do not collapse them
into a single claim:

| Evidence | What it establishes | What it does not establish |
| --- | --- | --- |
| `custom-os.lock` | Intended framework/module versions, exact Git commits, source hashes, graph and compatibility identity. | Source safety, publisher identity, or built bytes. |
| Artifact manifest | Build inputs/versions and hashes/paths for kernel, image, generated Cargo lock, module lock, graph, and SBOM. | A signature or independent builder identity. |
| `SHA256SUMS` | Downloaded/local bytes match the listed digests. | Who produced the list or whether content is safe. |
| CycloneDX SBOM | Component/source/license/dependency inventory. | Integrity, signature, vulnerability absence, or runtime behavior. |
| GitHub artifact attestation | An artifact digest is bound by GitHub OIDC to a repository/workflow/ref/source commit. | Code safety, reproducibility, or correctness of the workflow. |
| QEMU smoke evidence | Firmware executed the image, markers appeared, and the guest produced expected exit `33`. | Broad hardware support or module isolation. |

## Build evidence

`.custom-os/artifact-manifest.json` schema 3 records framework/project revisions
and dirty state, SDK/manifest/lock versions, toolchain, host/target/boot/profile,
built-in/external module identities, source and graph/config/lock hashes, Cargo
lock/kernel/image/SBOM hashes, source epoch, workflow identity when available,
and bounded relative artifact paths. Secrets, usernames, home/cache paths, and
temporary directories must not be present.

The local `.custom-os/artifacts/SHA256SUMS` covers the copied generated Cargo
lock, kernel, UEFI image, and SBOM. The artifact manifest cannot safely include
its own checksum. Release packaging therefore creates a separate top-level
`SHA256SUMS` over every other exact upload asset. That top-level list cannot
recursively list itself, so its own integrity/publisher identity comes from its
separate OIDC attestation.

## Release provenance contract

The tagged-release workflow must use GitHub OIDC-backed artifact attestations
with narrowly scoped `id-token`, `attestations`, and artifact-metadata
permissions, while ordinary CI remains read-only. It must attest every published
profile bundle/image, SDK/template bundle, schema bundle, SBOM, and checksum
asset, including the top-level checksum list, then verify the attestations before
publishing the draft release.

The repository does not rely on a stored long-term signing key for this
contract. A `provenance_reference` field that is null in a local artifact
manifest is not evidence of an attestation. Likewise, a workflow file mentioning
an attestation action is not proof that a particular asset was attested.

Release completion requires re-downloading the published bytes, checking the
top-level checksums, and running `gh attestation verify` while constraining the
repository, release workflow, tag ref, and source commit. See
[Verifying releases](VERIFYING_RELEASES.md).
