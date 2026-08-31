# Security policy

custom-os is a research framework and does not provide a production operating
system security boundary. Supported reports concern the current `main` branch
and latest tagged release.

Please report a vulnerability privately through GitHub's security-advisory
feature. Include the affected commit, configuration/profile, reproduction steps,
impact, and whether the issue crosses a host filesystem, external module source,
cache/lock, package policy, generated-path, supply-chain evidence, memory,
capability, consent, or hardware-I/O boundary. Do not include live secrets or
publicly disclose an uncoordinated exploit.

The current threat-model limitations are documented in
[docs/SECURITY_MODEL.md](docs/SECURITY_MODEL.md).
External Rust source may be untrusted, but custom-os cannot execute it inside an
untrusted sandbox. Once selected, its host build inputs and kernel code join the
trusted computing base even when its source hash, lock, SBOM, and provenance
verify; see
[docs/EXTERNAL_MODULE_SECURITY.md](docs/EXTERNAL_MODULE_SECURITY.md).
