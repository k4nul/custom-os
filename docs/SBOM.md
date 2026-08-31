# Software bill of materials

Each successful project build emits a deterministic CycloneDX 1.5 JSON document
at `.custom-os/artifacts/custom-os.cdx.json`. SBOM generation is part of the
build transaction: an empty, malformed, or unresolvable dependency inventory is
an error, not an optional warning.

## Contents

The document describes the OS as the root component and includes:

- every package in the generated kernel `Cargo.lock`, with name/version, Cargo
  source kind/fingerprint, registry checksum when available, and dependency
  edges;
- every resolved custom-os module as a separate component;
- built-in versus external identity;
- module version, license, manifest SHA-256, and source-content SHA-256;
- exact Git repository/commit/subdirectory for Git modules; and
- a reproducibility warning instead of a host path for mutable path modules.

Module dependency/capability edges and Cargo package dependencies are related
through deterministic CycloneDX references. The artifact manifest records the
SBOM hash and path, and the build's internal `SHA256SUMS` covers the SBOM bytes.

## Inspect

```console
jq '.bomFormat, .specVersion, (.components | length)' \
  .custom-os/artifacts/custom-os.cdx.json
jq '.components[] | select(.properties[]?.name == "custom-os:module-source-kind")' \
  .custom-os/artifacts/custom-os.cdx.json
(cd .custom-os/artifacts && sha256sum --check SHA256SUMS)
```

Do not accept only the filename or JSON parse success. Verify nonempty
components, the expected root, all locked modules, the generated Cargo package
set, dependency references, licenses, source commits/hashes, and agreement with
the artifact manifest and lock.

## Scope and release requirement

The per-project SBOM inventories the generated kernel dependency graph and
module sources. It does **not**, by itself, inventory host CLI build dependencies
that are absent from the kernel Cargo lock. If a release distributes a host CLI
or SDK/schema archive, its release SBOM/inventory must cover those shipped
components separately. That coverage and the downloaded release SBOM must be
validated as part of v0.2.0 release verification.

An SBOM is an inventory, not a checksum, vulnerability scan, safety review,
signature, or provenance attestation. See [Supply chain](SUPPLY_CHAIN.md) and
[Verifying releases](VERIFYING_RELEASES.md).
