#!/usr/bin/env python3
"""Strictly verify a downloaded custom-os v0.2 release asset directory."""

from __future__ import annotations

import argparse
import stat
import sys
from pathlib import Path
from typing import Mapping

from release_common import (
    PROFILE_NAMES,
    RELEASE_VERSION,
    REPOSITORY_URL,
    WORKFLOW_PATH,
    ArchiveInspection,
    ReleaseError,
    ReleaseIdentity,
    archive_root_for,
    expected_asset_names,
    inspect_deterministic_tar_gz,
    parse_checksums,
    parse_json_bytes,
    parse_toml_bytes,
    read_regular_file,
    require_exact_keys,
    require_int,
    require_list,
    require_mapping,
    require_sha256,
    require_string,
    sha256_bytes,
    strip_archive_root,
    tree_content_hash,
    validate_profile_files,
    validate_release_sbom,
)


SDK_FILES = {
    "Cargo.lock",
    "Cargo.toml",
    "LICENSE",
    "README.md",
    "rust-toolchain.toml",
    "crates/module-api/Cargo.toml",
    "crates/module-api/src/lib.rs",
    "crates/module-sdk/Cargo.toml",
    "crates/module-sdk/src/lib.rs",
    "crates/module-sdk/tests/registration.rs",
    "templates/external-module/.github/workflows/ci.yml",
    "templates/external-module/Cargo.lock",
    "templates/external-module/Cargo.toml",
    "templates/external-module/LICENSE",
    "templates/external-module/README.md",
    "templates/external-module/custom-os-module.toml",
    "templates/external-module/rust-toolchain.toml",
    "templates/external-module/src/lib.rs",
    "templates/external-module/tests/compatibility.rs",
}
EXTERNAL_FILES = {
    "greeting": {
        "Cargo.lock",
        "Cargo.toml",
        "LICENSE",
        "README.md",
        "custom-os-module.toml",
        "rust-toolchain.toml",
        "src/lib.rs",
        "tests/compatibility.rs",
    },
    "audit-stats": {
        "Cargo.lock",
        "Cargo.toml",
        "LICENSE",
        "README.md",
        "custom-os-module.toml",
        "rust-toolchain.toml",
        "src/lib.rs",
        "tests/compatibility.rs",
        "tests/source_contract.rs",
    },
}
SCHEMA_FILES = {"schemas/custom-os-lock.schema.json", "schemas/custom-os-module.schema.json"}


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Verify the exact deterministic custom-os v0.2.0 release asset contract."
    )
    parser.add_argument("--release-dir", type=Path, required=True)
    parser.add_argument("--version", default=RELEASE_VERSION)
    parser.add_argument("--tag", default=f"v{RELEASE_VERSION}")
    parser.add_argument("--source-commit", required=True)
    parser.add_argument("--source-epoch", required=True, type=int)
    parser.add_argument("--repository", default=REPOSITORY_URL)
    parser.add_argument("--workflow-path", default=WORKFLOW_PATH)
    return parser.parse_args()


def _release_directory(path: Path) -> Path:
    absolute = path.absolute()
    try:
        metadata = absolute.lstat()
    except OSError as error:
        raise ReleaseError(f"cannot inspect release directory {absolute}: {error}") from error
    if stat.S_ISLNK(metadata.st_mode) or not stat.S_ISDIR(metadata.st_mode):
        raise ReleaseError(f"release directory {absolute} must be a real directory, not a symlink")
    return absolute


def _read_release_files(release_dir: Path, expected: set[str]) -> dict[str, bytes]:
    try:
        entries = sorted(release_dir.iterdir(), key=lambda path: path.name)
    except OSError as error:
        raise ReleaseError(f"cannot enumerate release directory {release_dir}: {error}") from error
    actual = {path.name for path in entries}
    if actual != expected:
        raise ReleaseError(
            "release directory has the wrong asset set "
            f"(missing={sorted(expected - actual)}, extra={sorted(actual - expected)})"
        )
    files: dict[str, bytes] = {}
    for path in entries:
        data, _ = read_regular_file(path, release_dir, "release asset")
        files[path.name] = data
    return files


def _expected_members(root: str, relative_files: set[str]) -> set[str]:
    result = {root}
    for relative in relative_files:
        full = f"{root}/{relative}"
        result.add(full)
        parts = full.split("/")[:-1]
        for index in range(1, len(parts) + 1):
            result.add("/".join(parts[:index]))
    return result


def _require_archive_file_set(
    inspection: ArchiveInspection, expected_root: str, expected_files: set[str], label: str
) -> dict[str, bytes]:
    if inspection.root != expected_root:
        raise ReleaseError(f"{label} archive root must be {expected_root!r}")
    files = strip_archive_root(inspection)
    if set(files) != expected_files:
        raise ReleaseError(
            f"{label} archive has the wrong file set "
            f"(missing={sorted(expected_files - set(files))}, extra={sorted(set(files) - expected_files)})"
        )
    expected_members = _expected_members(expected_root, expected_files)
    if set(inspection.members) != expected_members:
        raise ReleaseError(f"{label} archive has missing or unexpected directory entries")
    return files


def _validate_sdk_archive(inspection: ArchiveInspection, expected_root: str, identity: ReleaseIdentity) -> None:
    files = _require_archive_file_set(inspection, expected_root, SDK_FILES, "module SDK")
    workspace = parse_toml_bytes(files["Cargo.toml"], "module SDK workspace Cargo.toml")
    if workspace.get("workspace", {}).get("members") != ["crates/module-api", "crates/module-sdk"]:
        raise ReleaseError("module SDK archive has the wrong workspace members")
    package = require_mapping(workspace.get("workspace", {}).get("package"), "module SDK workspace package")
    if package.get("version") != identity.version or package.get("license") != "MIT":
        raise ReleaseError("module SDK workspace has the wrong version or license")
    lock = parse_toml_bytes(files["Cargo.lock"], "module SDK Cargo.lock")
    if lock.get("version") != 4:
        raise ReleaseError("module SDK Cargo.lock must use format 4")
    lock_packages = require_list(lock.get("package"), "module SDK Cargo.lock packages")
    names = [require_mapping(item, "module SDK lock package").get("name") for item in lock_packages]
    if names != ["custom-os-module-api", "custom-os-module-sdk", "spin"]:
        raise ReleaseError("module SDK Cargo.lock does not exactly cover the SDK dependency graph")
    api = parse_toml_bytes(files["crates/module-api/Cargo.toml"], "module API Cargo.toml")
    sdk = parse_toml_bytes(files["crates/module-sdk/Cargo.toml"], "module SDK Cargo.toml")
    if api.get("package", {}).get("name") != "custom-os-module-api":
        raise ReleaseError("module API package identity is incorrect")
    if (
        sdk.get("package", {}).get("name") != "custom-os-module-sdk"
        or sdk.get("package", {}).get("version") != identity.version
    ):
        raise ReleaseError("module SDK package identity is incorrect")
    starter = parse_toml_bytes(
        files["templates/external-module/custom-os-module.toml"], "external module starter manifest"
    )
    if starter.get("schema_version") != 2 or starter.get("compatibility", {}).get("framework") != "^0.2.0":
        raise ReleaseError("external module starter has the wrong schema/framework compatibility")
    if not files["LICENSE"].strip() or not files["templates/external-module/LICENSE"].strip():
        raise ReleaseError("module SDK or starter license is empty")


def _validate_external_archive(
    module_name: str,
    inspection: ArchiveInspection,
    expected_root: str,
) -> dict[str, str]:
    files = _require_archive_file_set(
        inspection, expected_root, EXTERNAL_FILES[module_name], f"external module {module_name}"
    )
    manifest = parse_toml_bytes(files["custom-os-module.toml"], f"{module_name} module manifest")
    module = require_mapping(manifest.get("module"), f"{module_name} module identity")
    package = require_mapping(manifest.get("package"), f"{module_name} package identity")
    cargo = parse_toml_bytes(files["Cargo.toml"], f"{module_name} Cargo.toml")
    if (
        manifest.get("schema_version") != 2
        or module.get("name") != module_name
        or module.get("version") != "0.1.0"
        or package.get("license") != "MIT"
    ):
        raise ReleaseError(f"external module {module_name!r} has the wrong module identity")
    if (
        cargo.get("package", {}).get("name") != f"custom-os-module-{module_name}"
        or cargo.get("package", {}).get("version") != module.get("version")
        or cargo.get("package", {}).get("license") != package.get("license")
    ):
        raise ReleaseError(f"external module {module_name!r} Cargo/module identities differ")
    if not files["LICENSE"].strip():
        raise ReleaseError(f"external module {module_name!r} license is empty")
    return {
        "content": tree_content_hash(files),
        "manifest": sha256_bytes(files["custom-os-module.toml"]),
    }


def _validate_schema_archive(inspection: ArchiveInspection, expected_root: str) -> None:
    files = _require_archive_file_set(inspection, expected_root, SCHEMA_FILES, "public schemas")
    lock = require_mapping(parse_json_bytes(files["schemas/custom-os-lock.schema.json"], "lock schema"), "lock schema")
    module = require_mapping(
        parse_json_bytes(files["schemas/custom-os-module.schema.json"], "module schema"), "module schema"
    )
    if lock.get("properties", {}).get("schema", {}).get("const") != 1:
        raise ReleaseError("module lock schema does not declare schema 1")
    if module.get("properties", {}).get("schema_version", {}).get("const") != 2:
        raise ReleaseError("external module schema does not declare schema_version 2")


def _asset_record_by_name(manifest: Mapping[str, Any]) -> dict[str, dict[str, Any]]:
    assets = require_list(manifest.get("assets"), "release manifest assets")
    records: dict[str, dict[str, Any]] = {}
    ordered_names: list[str] = []
    for index, item in enumerate(assets):
        record = require_mapping(item, f"release manifest assets[{index}]")
        name = require_string(record.get("name"), f"release manifest assets[{index}].name")
        if name in records:
            raise ReleaseError(f"release manifest repeats asset {name!r}")
        records[name] = record
        ordered_names.append(name)
    if ordered_names != sorted(ordered_names):
        raise ReleaseError("release manifest assets must be sorted by name")
    return records


def _validate_identity_document(
    document: Mapping[str, Any], identity: ReleaseIdentity, label: str
) -> None:
    if document.get("release") != identity.release_json() or document.get("source") != identity.source_json():
        raise ReleaseError(f"{label} release/source identity is inconsistent")


def verify_release_assets(release_dir: Path, identity: ReleaseIdentity) -> list[str]:
    identity.validate()
    release_dir = _release_directory(release_dir)
    names = expected_asset_names(identity)
    expected_names = set(names.values())
    files = _read_release_files(release_dir, expected_names)

    checksums = parse_checksums(files[names["checksums"]], "top-level SHA256SUMS")
    checksum_assets = expected_names - {names["checksums"]}
    if set(checksums) != checksum_assets:
        raise ReleaseError("top-level SHA256SUMS does not cover the exact nonrecursive asset set")
    for name, expected in checksums.items():
        actual = sha256_bytes(files[name])
        if actual != expected:
            raise ReleaseError(f"top-level checksum mismatch for {name}")

    inspections: dict[str, ArchiveInspection] = {}
    for key, name in names.items():
        if name.endswith(".tar.gz"):
            inspection = inspect_deterministic_tar_gz(release_dir / name, identity.source_epoch)
            if inspection.root != archive_root_for(name):
                raise ReleaseError(f"archive {name} has the wrong deterministic root")
            inspections[key] = inspection

    profile_evidence: dict[str, dict[str, Any]] = {}
    for profile in PROFILE_NAMES:
        inspection = inspections[f"profile:{profile}"]
        relative = strip_archive_root(inspection)
        evidence = validate_profile_files(profile, relative, identity)
        expected_members = _expected_members(inspection.root, set(relative))
        if set(inspection.members) != expected_members:
            raise ReleaseError(f"profile {profile} archive has missing or unexpected directory entries")
        profile_evidence[profile] = evidence

    _validate_sdk_archive(inspections["sdk"], archive_root_for(names["sdk"]), identity)
    external_hashes = {
        module_name: _validate_external_archive(
            module_name, inspections[module_name], archive_root_for(names[module_name])
        )
        for module_name in ("greeting", "audit-stats")
    }
    _validate_schema_archive(inspections["schemas"], archive_root_for(names["schemas"]))

    sbom = require_mapping(parse_json_bytes(files[names["sbom"]], "release SBOM"), "release SBOM")
    validate_release_sbom(sbom, identity, external_hashes)

    provenance = require_mapping(
        parse_json_bytes(files[names["provenance"]], "provenance info"), "provenance info"
    )
    require_exact_keys(
        provenance,
        ("attestation", "builder", "kind", "notice", "release", "schema", "source", "subjects"),
        "provenance info",
    )
    if (
        provenance.get("schema") != 1
        or provenance.get("kind") != "custom-os-release-provenance-info"
        or provenance.get("attestation") is not False
    ):
        raise ReleaseError("provenance info has the wrong schema/kind/attestation status")
    _validate_identity_document(provenance, identity, "provenance info")
    builder = require_mapping(provenance.get("builder"), "provenance builder")
    require_exact_keys(builder, ("workflow_identity",), "provenance builder")
    if builder.get("workflow_identity") != identity.workflow_identity:
        raise ReleaseError("provenance workflow identity is inconsistent")

    payload_names = expected_names - {names["provenance"], names["manifest"], names["checksums"]}
    subjects = require_list(provenance.get("subjects"), "provenance subjects")
    subject_names: list[str] = []
    for index, item in enumerate(subjects):
        subject = require_mapping(item, f"provenance subjects[{index}]")
        require_exact_keys(subject, ("digest", "name", "size"), f"provenance subjects[{index}]")
        name = require_string(subject.get("name"), f"provenance subjects[{index}].name")
        digest = require_mapping(subject.get("digest"), f"provenance subject {name} digest")
        require_exact_keys(digest, ("sha256",), f"provenance subject {name} digest")
        if name not in payload_names:
            raise ReleaseError(f"provenance has unexpected subject {name!r}")
        if require_sha256(digest.get("sha256"), f"provenance subject {name} digest") != checksums[name]:
            raise ReleaseError(f"provenance subject digest differs for {name}")
        if require_int(subject.get("size"), f"provenance subject {name} size") != len(files[name]):
            raise ReleaseError(f"provenance subject size differs for {name}")
        subject_names.append(name)
    if subject_names != sorted(payload_names):
        raise ReleaseError("provenance subjects do not exactly and canonically cover payload assets")

    manifest = require_mapping(
        parse_json_bytes(files[names["manifest"]], "release artifact manifest"),
        "release artifact manifest",
    )
    require_exact_keys(
        manifest,
        ("assets", "kind", "provenance", "release", "schema", "source"),
        "release artifact manifest",
    )
    if manifest.get("schema") != 1 or manifest.get("kind") != "custom-os-release-artifact-manifest":
        raise ReleaseError("release artifact manifest has the wrong schema or kind")
    _validate_identity_document(manifest, identity, "release artifact manifest")
    records = _asset_record_by_name(manifest)
    manifested_names = expected_names - {names["manifest"], names["checksums"]}
    if set(records) != manifested_names:
        raise ReleaseError("release artifact manifest does not cover the exact nonrecursive asset set")
    provenance_pointer = require_mapping(manifest.get("provenance"), "release manifest provenance")
    require_exact_keys(provenance_pointer, ("name", "sha256"), "release manifest provenance")
    if provenance_pointer != {"name": names["provenance"], "sha256": checksums[names["provenance"]]}:
        raise ReleaseError("release manifest provenance pointer is inconsistent")

    kind_by_name = {
        **{names[f"profile:{profile}"]: "profile-evidence" for profile in PROFILE_NAMES},
        names["sdk"]: "module-sdk-and-starter",
        names["greeting"]: "external-module-source",
        names["audit-stats"]: "external-module-source",
        names["schemas"]: "public-schemas",
        names["sbom"]: "release-sbom",
        names["provenance"]: "provenance-info",
    }
    for name, record in records.items():
        common = {"kind", "name", "sha256", "size"}
        expected_keys = set(common)
        if name.endswith(".tar.gz"):
            expected_keys |= {"archive_root", "member_count"}
        if name in {names[f"profile:{profile}"] for profile in PROFILE_NAMES}:
            expected_keys.add("evidence")
        if name in {names["greeting"], names["audit-stats"]}:
            expected_keys |= {"module", "source_hashes"}
        require_exact_keys(record, expected_keys, f"release manifest record {name}")
        if record.get("kind") != kind_by_name[name]:
            raise ReleaseError(f"release manifest record {name} has the wrong kind")
        if require_sha256(record.get("sha256"), f"release manifest {name} hash") != checksums[name]:
            raise ReleaseError(f"release manifest hash differs for {name}")
        if require_int(record.get("size"), f"release manifest {name} size") != len(files[name]):
            raise ReleaseError(f"release manifest size differs for {name}")
        if name.endswith(".tar.gz"):
            key = next(key for key, value in names.items() if value == name)
            inspection = inspections[key]
            if record.get("archive_root") != inspection.root or record.get("member_count") != len(
                inspection.members
            ):
                raise ReleaseError(f"release manifest archive metadata differs for {name}")

    for profile in PROFILE_NAMES:
        record = records[names[f"profile:{profile}"]]
        if record.get("evidence") != profile_evidence[profile]:
            raise ReleaseError(f"release manifest profile evidence differs for {profile}")
    for module_name in ("greeting", "audit-stats"):
        record = records[names[module_name]]
        if record.get("module") != module_name or record.get("source_hashes") != external_hashes[module_name]:
            raise ReleaseError(f"release manifest external module evidence differs for {module_name}")

    return sorted(expected_names)


def main() -> int:
    arguments = parse_args()
    identity = ReleaseIdentity(
        version=arguments.version,
        tag=arguments.tag,
        source_commit=arguments.source_commit,
        source_epoch=arguments.source_epoch,
        repository=arguments.repository,
        workflow_path=arguments.workflow_path,
    )
    try:
        assets = verify_release_assets(arguments.release_dir, identity)
    except ReleaseError as error:
        print(f"error: {error}", file=sys.stderr)
        return 1
    print(f"verified {len(assets)} exact release assets")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
