#!/usr/bin/env python3
"""Create the deterministic, self-describing custom-os v0.2 release assets."""

from __future__ import annotations

import argparse
import datetime as dt
import hashlib
import json
import stat
import subprocess
import sys
import uuid
from pathlib import Path
from typing import Any, Mapping

from release_common import (
    PROFILE_NAMES,
    RELEASE_VERSION,
    REPOSITORY_URL,
    WORKFLOW_PATH,
    ReleaseError,
    ReleaseIdentity,
    archive_root_for,
    collect_tree_files,
    expected_asset_names,
    json_bytes,
    parse_checksums,
    parse_json_bytes,
    parse_toml_bytes,
    read_regular_file,
    render_checksums,
    require_list,
    require_mapping,
    require_sha256,
    require_string,
    safe_relative_name,
    sha256_bytes,
    sha256_file,
    tree_content_hash,
    validate_profile_files,
    validate_release_sbom,
    write_deterministic_tar_gz,
)


PROFILE_BASE_FILES = (
    "custom-os.toml",
    "framework.toml",
    "custom-os.lock",
    ".custom-os/active-config.toml",
    ".custom-os/module-registry.json",
    ".custom-os/artifact-manifest.json",
    ".custom-os/artifacts/SHA256SUMS",
)
SDK_SOURCE_DIRECTORIES = ("crates/module-api", "crates/module-sdk", "templates/external-module")
EXTERNAL_MODULES = {
    "greeting": "examples/external-modules/greeting",
    "audit-stats": "examples/external-modules/audit-stats",
}
SCHEMA_FILES = ("schemas/custom-os-lock.schema.json", "schemas/custom-os-module.schema.json")


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Package deterministic custom-os v0.2.0 release assets from staged profiles."
    )
    parser.add_argument(
        "--repository-root",
        type=Path,
        default=Path(__file__).resolve().parent.parent,
        help="clean framework checkout used for SDK/schema/SBOM inputs",
    )
    parser.add_argument(
        "--profiles-root",
        type=Path,
        required=True,
        help="directory containing staged minimal, developer, and agentic projects",
    )
    parser.add_argument("--output-dir", type=Path, required=True)
    parser.add_argument("--version", default=RELEASE_VERSION)
    parser.add_argument("--tag", default=f"v{RELEASE_VERSION}")
    parser.add_argument("--source-commit", required=True)
    parser.add_argument("--source-epoch", required=True, type=int)
    parser.add_argument("--repository", default=REPOSITORY_URL)
    parser.add_argument("--workflow-path", default=WORKFLOW_PATH)
    return parser.parse_args()


def _real_directory(path: Path, label: str) -> Path:
    absolute = path.absolute()
    try:
        metadata = absolute.lstat()
    except OSError as error:
        raise ReleaseError(f"cannot inspect {label} {absolute}: {error}") from error
    if stat.S_ISLNK(metadata.st_mode) or not stat.S_ISDIR(metadata.st_mode):
        raise ReleaseError(f"{label} {absolute} must be a real directory, not a symlink")
    return absolute


def _prepare_output_directory(path: Path) -> Path:
    absolute = path.absolute()
    if absolute.exists() or absolute.is_symlink():
        try:
            metadata = absolute.lstat()
        except OSError as error:
            raise ReleaseError(f"cannot inspect output directory {absolute}: {error}") from error
        if stat.S_ISLNK(metadata.st_mode) or not stat.S_ISDIR(metadata.st_mode):
            raise ReleaseError(f"output directory {absolute} must be a real directory")
        try:
            entries = list(absolute.iterdir())
        except OSError as error:
            raise ReleaseError(f"cannot enumerate output directory {absolute}: {error}") from error
        if entries:
            raise ReleaseError(f"output directory {absolute} must be empty")
    else:
        try:
            absolute.mkdir(parents=True)
        except OSError as error:
            raise ReleaseError(f"cannot create output directory {absolute}: {error}") from error
    return absolute


def _write_new(path: Path, data: bytes) -> None:
    try:
        with path.open("xb") as destination:
            destination.write(data)
    except OSError as error:
        raise ReleaseError(f"cannot write release asset {path}: {error}") from error


def _cargo_metadata(manifest: Path, repository_root: Path, *, no_deps: bool = False) -> dict[str, Any]:
    command = [
        "cargo",
        "metadata",
        "--locked",
        "--format-version",
        "1",
        "--manifest-path",
        str(manifest),
    ]
    if no_deps:
        command.append("--no-deps")
    try:
        result = subprocess.run(
            command,
            cwd=repository_root,
            check=False,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )
    except OSError as error:
        raise ReleaseError(f"cannot execute cargo metadata for {manifest}: {error}") from error
    if result.returncode != 0:
        detail = result.stderr.strip() or result.stdout.strip() or f"exit {result.returncode}"
        raise ReleaseError(f"cargo metadata --locked failed for {manifest}: {detail}")
    try:
        value = json.loads(result.stdout)
    except json.JSONDecodeError as error:
        raise ReleaseError(f"cargo metadata returned invalid JSON for {manifest}: {error}") from error
    return require_mapping(value, f"cargo metadata for {manifest}")


def _profile_files(
    profile_root: Path, profile: str, identity: ReleaseIdentity
) -> dict[str, tuple[bytes, int]]:
    project = _real_directory(profile_root / profile, f"staged {profile} project")
    files: dict[str, tuple[bytes, int]] = {}
    for relative in PROFILE_BASE_FILES:
        files[relative] = read_regular_file(project / relative, project, f"{profile} evidence")
    inner = parse_checksums(files[".custom-os/artifacts/SHA256SUMS"][0], f"{profile} SHA256SUMS")
    for name in inner:
        relative = f".custom-os/artifacts/{name}"
        files[relative] = read_regular_file(project / relative, project, f"{profile} artifact")
    validate_profile_files(profile, {name: value[0] for name, value in files.items()}, identity)
    return files


def _strip_prefix(
    files: Mapping[str, tuple[bytes, int]], prefix: str
) -> dict[str, tuple[bytes, int]]:
    expected = f"{prefix.rstrip('/')}/"
    result: dict[str, tuple[bytes, int]] = {}
    for name, value in files.items():
        if not name.startswith(expected):
            raise ReleaseError(f"source file {name!r} is not below {prefix!r}")
        relative = name[len(expected) :]
        if not safe_relative_name(relative):
            raise ReleaseError(f"source file {name!r} has an unsafe archive-relative name")
        result[relative] = value
    return result


def _sdk_workspace_manifest(version: str) -> bytes:
    return f'''[workspace]
members = ["crates/module-api", "crates/module-sdk"]
resolver = "3"

[workspace.package]
version = "{version}"
edition = "2024"
license = "MIT"
repository = "https://github.com/k4nul/custom-os"
rust-version = "1.95"

[workspace.lints.rust]
unsafe_op_in_unsafe_fn = "deny"

[workspace.lints.clippy]
all = "warn"
pedantic = "warn"
'''.encode()


def _render_sdk_lock(lock_bytes: bytes) -> bytes:
    document = parse_toml_bytes(lock_bytes, "workspace Cargo.lock")
    if document.get("version") != 4:
        raise ReleaseError("workspace Cargo.lock must use format 4")
    packages = [require_mapping(item, "workspace Cargo.lock package") for item in document.get("package", [])]
    by_name: dict[str, list[dict[str, Any]]] = {}
    for package in packages:
        by_name.setdefault(require_string(package.get("name"), "Cargo package name"), []).append(package)
    selected_names = {"custom-os-module-api", "custom-os-module-sdk", "spin"}
    selected: list[dict[str, Any]] = []
    for name in sorted(selected_names):
        candidates = by_name.get(name, [])
        if len(candidates) != 1:
            raise ReleaseError(f"workspace Cargo.lock must contain exactly one {name!r} package")
        selected.append(candidates[0])
    lines = ["# This file is automatically @generated by custom-os release packaging.\n", "version = 4\n"]
    allowed_fields = ("name", "version", "source", "checksum", "dependencies")
    for package in selected:
        unknown = set(package) - set(allowed_fields)
        if unknown:
            raise ReleaseError(f"SDK Cargo.lock package has unsupported fields: {sorted(unknown)}")
        lines.append("\n[[package]]\n")
        for field in ("name", "version", "source", "checksum"):
            if field in package:
                value = require_string(package[field], f"SDK Cargo.lock {field}")
                lines.append(f"{field} = {json.dumps(value)}\n")
        dependencies = package.get("dependencies")
        if dependencies is not None:
            dependencies = require_list(dependencies, "SDK Cargo.lock dependencies")
            if dependencies != sorted(set(dependencies)):
                raise ReleaseError("SDK Cargo.lock dependencies must be sorted and unique")
            lines.append("dependencies = [\n")
            for dependency in dependencies:
                name = require_string(dependency, "SDK Cargo.lock dependency")
                if name.split()[0] not in selected_names:
                    raise ReleaseError(f"SDK lock dependency {name!r} is outside the SDK graph")
                lines.append(f" {json.dumps(name)},\n")
            lines.append("]\n")
    return "".join(lines).encode()


def _sdk_files(
    repository_root: Path, workspace_lock: bytes, identity: ReleaseIdentity
) -> dict[str, tuple[bytes, int]]:
    files: dict[str, tuple[bytes, int]] = {
        "Cargo.toml": (_sdk_workspace_manifest(identity.version), 0o644),
        "Cargo.lock": (_render_sdk_lock(workspace_lock), 0o644),
        "README.md": (
            b"# custom-os module SDK\n\n"
            b"This v0.2.0 source bundle contains the public module API/SDK and the "
            b"independent external-module starter. See templates/external-module/README.md.\n",
            0o644,
        ),
    }
    for relative in ("LICENSE", "rust-toolchain.toml"):
        files[relative] = read_regular_file(
            repository_root / relative, repository_root, "SDK release metadata"
        )
    for directory in SDK_SOURCE_DIRECTORIES:
        files.update(collect_tree_files(repository_root / directory, repository_root))
    return files


def _schema_files(repository_root: Path) -> dict[str, tuple[bytes, int]]:
    files: dict[str, tuple[bytes, int]] = {}
    for relative in SCHEMA_FILES:
        data, mode = read_regular_file(repository_root / relative, repository_root, "release schema")
        parse_json_bytes(data, relative)
        files[relative] = (data, mode)
    return files


def _external_module_files(
    repository_root: Path, module_name: str
) -> tuple[dict[str, tuple[bytes, int]], dict[str, str], dict[str, Any]]:
    relative_root = EXTERNAL_MODULES[module_name]
    source = collect_tree_files(repository_root / relative_root, repository_root)
    files = _strip_prefix(source, relative_root)
    manifest_name = "custom-os-module.toml"
    cargo_name = "Cargo.toml"
    if manifest_name not in files or cargo_name not in files or "LICENSE" not in files:
        raise ReleaseError(f"external module {module_name!r} omits manifest, Cargo manifest, or license")
    manifest = parse_toml_bytes(files[manifest_name][0], f"{module_name} module manifest")
    module = require_mapping(manifest.get("module"), f"{module_name} module identity")
    package = require_mapping(manifest.get("package"), f"{module_name} package identity")
    if manifest.get("schema_version") != 2 or module.get("name") != module_name:
        raise ReleaseError(f"external module {module_name!r} has the wrong manifest identity")
    if package.get("license") != "MIT" or module.get("version") != "0.1.0":
        raise ReleaseError(f"external module {module_name!r} has the wrong version or license")
    content_files = {name: value[0] for name, value in files.items()}
    hashes = {
        "content": tree_content_hash(content_files),
        "manifest": sha256_bytes(files[manifest_name][0]),
    }
    metadata = _cargo_metadata(repository_root / relative_root / cargo_name, repository_root, no_deps=True)
    packages = require_list(metadata.get("packages"), f"{module_name} cargo metadata packages")
    if len(packages) != 1:
        raise ReleaseError(f"external module {module_name!r} cargo metadata must contain one package")
    cargo_package = require_mapping(packages[0], f"{module_name} cargo metadata package")
    expected_package = f"custom-os-module-{module_name}"
    if (
        cargo_package.get("name") != expected_package
        or cargo_package.get("version") != module.get("version")
        or cargo_package.get("license") != package.get("license")
    ):
        raise ReleaseError(f"external module {module_name!r} Cargo and module identities differ")
    return files, hashes, cargo_package


def _cargo_lock_checksums(lock_bytes: bytes) -> dict[tuple[str, str, str | None], str]:
    document = parse_toml_bytes(lock_bytes, "workspace Cargo.lock")
    if document.get("version") != 4:
        raise ReleaseError("workspace Cargo.lock must use format 4")
    result: dict[tuple[str, str, str | None], str] = {}
    for index, item in enumerate(require_list(document.get("package"), "workspace Cargo.lock packages")):
        package = require_mapping(item, f"workspace Cargo.lock packages[{index}]")
        key = (
            require_string(package.get("name"), "Cargo.lock package name"),
            require_string(package.get("version"), "Cargo.lock package version"),
            package.get("source"),
        )
        if key in result:
            raise ReleaseError(f"workspace Cargo.lock repeats package identity {key!r}")
        checksum = package.get("checksum")
        if checksum is not None:
            result[key] = require_sha256(checksum, f"Cargo.lock checksum for {key[0]}")
    return result


def _package_identity(package: Mapping[str, Any], repository_root: Path) -> str:
    name = require_string(package.get("name"), "cargo metadata package name")
    version = require_string(package.get("version"), f"cargo package {name} version")
    source = package.get("source")
    if source is not None:
        source = require_string(source, f"cargo package {name} source")
        return f"{name}\0{version}\0{source}"
    manifest = Path(require_string(package.get("manifest_path"), f"cargo package {name} manifest"))
    try:
        relative = manifest.relative_to(repository_root).as_posix()
    except ValueError as error:
        raise ReleaseError(f"path package {name!r} is outside the release repository") from error
    if not safe_relative_name(relative):
        raise ReleaseError(f"path package {name!r} has an unsafe manifest identity")
    return f"{name}\0{version}\0path:{relative}"


def _classification_sets(metadata: Mapping[str, Any], repository_root: Path) -> dict[str, set[str]]:
    packages = {
        require_string(item.get("id"), "cargo package id"): require_mapping(item, "cargo package")
        for item in require_list(metadata.get("packages"), "cargo metadata packages")
    }
    resolve = require_mapping(metadata.get("resolve"), "cargo metadata resolve graph")
    adjacency: dict[str, list[str]] = {}
    for item in require_list(resolve.get("nodes"), "cargo metadata resolve nodes"):
        node = require_mapping(item, "cargo metadata resolve node")
        identifier = require_string(node.get("id"), "cargo resolve node id")
        adjacency[identifier] = [
            require_string(dependency, f"cargo dependencies for {identifier}")
            for dependency in require_list(node.get("dependencies"), f"cargo dependencies for {identifier}")
        ]
    roots: dict[str, set[str]] = {"host": set(), "kernel": set(), "sdk": set()}
    for identifier, package in packages.items():
        manifest = Path(require_string(package.get("manifest_path"), "cargo package manifest path"))
        try:
            relative = manifest.relative_to(repository_root).as_posix()
        except ValueError:
            continue
        if relative.startswith(
            ("crates/custom-os-cli/", "crates/image-builder/", "crates/module-package/", "crates/os-config/", "xtask/")
        ):
            roots["host"].add(identifier)
        if relative.startswith(("crates/kernel-core/", "modules/")):
            roots["kernel"].add(identifier)
        if relative.startswith(("crates/module-api/", "crates/module-sdk/")):
            roots["sdk"].add(identifier)
    for category, reached in roots.items():
        if not reached:
            raise ReleaseError(f"cargo metadata has no {category} release roots")
        pending = list(reached)
        while pending:
            identifier = pending.pop()
            for dependency in adjacency.get(identifier, []):
                if dependency not in packages:
                    raise ReleaseError(f"cargo dependency {dependency!r} is absent from metadata packages")
                if dependency not in reached:
                    reached.add(dependency)
                    pending.append(dependency)
    if set(packages) != set().union(*roots.values()):
        missing = sorted(packages[identifier]["name"] for identifier in set(packages) - set().union(*roots.values()))
        raise ReleaseError(f"cargo metadata contains unclassified packages: {missing}")
    return roots


def _license_entry(expression: str) -> dict[str, str]:
    return {"expression": expression}


def _release_sbom(
    repository_root: Path,
    metadata: Mapping[str, Any],
    workspace_lock: bytes,
    external: Mapping[str, tuple[dict[str, str], Mapping[str, Any]]],
    identity: ReleaseIdentity,
) -> dict[str, Any]:
    packages = {
        require_string(item.get("id"), "cargo package id"): require_mapping(item, "cargo package")
        for item in require_list(metadata.get("packages"), "cargo metadata packages")
    }
    classifications = _classification_sets(metadata, repository_root)
    checksums = _cargo_lock_checksums(workspace_lock)
    references: dict[str, str] = {}
    components: list[dict[str, Any]] = []
    for identifier, package in packages.items():
        stable_identity = _package_identity(package, repository_root)
        reference = f"urn:custom-os:release:cargo:{hashlib.sha256(stable_identity.encode()).hexdigest()}"
        references[identifier] = reference
        name = require_string(package.get("name"), "cargo package name")
        version = require_string(package.get("version"), f"cargo package {name} version")
        source = package.get("source")
        if source is not None:
            source = require_string(source, f"cargo package {name} source")
        categories = sorted(category for category, reached in classifications.items() if identifier in reached)
        properties = [
            {"name": "custom-os:cargo-source-fingerprint", "value": hashlib.sha256(stable_identity.encode()).hexdigest()},
            {"name": "custom-os:inventory-kind", "value": "cargo-package"},
            {"name": "custom-os:release-classification", "value": ",".join(categories)},
        ]
        component: dict[str, Any] = {
            "bom-ref": reference,
            "licenses": [_license_entry(require_string(package.get("license"), f"cargo package {name} license"))],
            "name": name,
            "properties": properties,
            "purl": f"pkg:cargo/{name}@{version}",
            "type": "library",
            "version": version,
        }
        checksum = checksums.get((name, version, source))
        if source and source.startswith("registry+") and checksum is None:
            raise ReleaseError(f"registry package {name} {version} has no locked checksum")
        if checksum is not None:
            component["hashes"] = [{"alg": "SHA-256", "content": checksum}]
        repository = package.get("repository")
        if isinstance(repository, str) and repository.startswith("https://"):
            component["externalReferences"] = [{"type": "vcs", "url": repository}]
        components.append(component)

    sdk_ids = [identifier for identifier, package in packages.items() if package.get("name") == "custom-os-module-sdk"]
    if len(sdk_ids) != 1:
        raise ReleaseError("cargo metadata must contain exactly one custom-os-module-sdk package")
    sdk_ref = references[sdk_ids[0]]
    external_refs: dict[str, str] = {}
    for module_name, (hashes, package) in external.items():
        cargo_name = require_string(package.get("name"), f"{module_name} Cargo package name")
        version = require_string(package.get("version"), f"{module_name} Cargo package version")
        license_expression = require_string(package.get("license"), f"{module_name} Cargo package license")
        reference = f"urn:custom-os:release:external-module:{module_name}@{version}"
        external_refs[module_name] = reference
        components.append(
            {
                "bom-ref": reference,
                "hashes": [{"alg": "SHA-256", "content": hashes["content"]}],
                "licenses": [_license_entry(license_expression)],
                "name": cargo_name,
                "properties": [
                    {"name": "custom-os:external-module-name", "value": module_name},
                    {"name": "custom-os:inventory-kind", "value": "external-module"},
                    {"name": "custom-os:module-content-hash-algorithm", "value": "custom-os-release-tree-v1"},
                    {"name": "custom-os:module-content-sha256", "value": hashes["content"]},
                    {"name": "custom-os:module-manifest-sha256", "value": hashes["manifest"]},
                    {"name": "custom-os:release-classification", "value": "sdk"},
                ],
                "purl": f"pkg:cargo/{cargo_name}@{version}",
                "type": "library",
                "version": version,
            }
        )
    components.sort(key=lambda component: component["bom-ref"])

    resolve = require_mapping(metadata.get("resolve"), "cargo metadata resolve graph")
    dependencies: list[dict[str, Any]] = []
    for item in require_list(resolve.get("nodes"), "cargo metadata resolve nodes"):
        node = require_mapping(item, "cargo metadata resolve node")
        identifier = require_string(node.get("id"), "cargo resolve node id")
        if identifier not in references:
            raise ReleaseError(f"cargo resolve node {identifier!r} has no release component")
        depends_on = sorted(
            references[require_string(dependency, f"dependencies of {identifier}")]
            for dependency in require_list(node.get("dependencies"), f"dependencies of {identifier}")
        )
        dependencies.append({"dependsOn": sorted(set(depends_on)), "ref": references[identifier]})
    for reference in external_refs.values():
        dependencies.append({"dependsOn": [sdk_ref], "ref": reference})

    serial_seed = f"{identity.repository}\0{identity.tag}\0{identity.source_commit}"
    serial = uuid.uuid5(uuid.NAMESPACE_URL, serial_seed)
    root_ref = f"urn:custom-os:release:{identity.tag}:{identity.source_commit}"
    dependencies.append(
        {"dependsOn": sorted([*references.values(), *external_refs.values()]), "ref": root_ref}
    )
    dependencies.sort(key=lambda dependency: dependency["ref"])
    timestamp = dt.datetime.fromtimestamp(identity.source_epoch, tz=dt.timezone.utc).isoformat().replace(
        "+00:00", "Z"
    )
    document = {
        "$schema": "http://cyclonedx.org/schema/bom-1.5.schema.json",
        "bomFormat": "CycloneDX",
        "components": components,
        "dependencies": dependencies,
        "metadata": {
            "component": {
                "bom-ref": root_ref,
                "licenses": [{"expression": "MIT"}],
                "name": "custom-os-release",
                "properties": [
                    {"name": "custom-os:cargo-metadata-locked", "value": "true"},
                    {"name": "custom-os:repository", "value": identity.repository},
                    {"name": "custom-os:source-commit", "value": identity.source_commit},
                    {"name": "custom-os:source-date-epoch", "value": str(identity.source_epoch)},
                    {"name": "custom-os:source-ref", "value": f"refs/tags/{identity.tag}"},
                ],
                "type": "application",
                "version": identity.version,
            },
            "timestamp": timestamp,
            "tools": {
                "components": [
                    {
                        "name": "custom-os deterministic release packager",
                        "type": "application",
                        "version": identity.version,
                    }
                ]
            },
        },
        "serialNumber": f"urn:uuid:{serial}",
        "specVersion": "1.5",
        "version": 1,
    }
    validate_release_sbom(document, identity, {name: hashes for name, (hashes, _) in external.items()})
    return document


def _asset_record(path: Path, kind: str, **extra: Any) -> dict[str, Any]:
    return {
        "kind": kind,
        "name": path.name,
        "sha256": sha256_file(path),
        "size": path.stat().st_size,
        **extra,
    }


def package_release(
    repository_root: Path,
    profiles_root: Path,
    output_dir: Path,
    identity: ReleaseIdentity,
) -> list[str]:
    identity.validate()
    repository_root = _real_directory(repository_root, "repository root")
    profiles_root = _real_directory(profiles_root, "profiles root")
    if repository_root == profiles_root:
        raise ReleaseError("profiles root must be an explicit staging directory, not the framework checkout")
    output_dir = _prepare_output_directory(output_dir)
    if output_dir == repository_root or output_dir == profiles_root:
        raise ReleaseError("output directory must not replace an input root")
    names = expected_asset_names(identity)
    created: list[Path] = []
    records: list[dict[str, Any]] = []
    try:
        workspace_lock, _ = read_regular_file(repository_root / "Cargo.lock", repository_root, "workspace lock")
        metadata = _cargo_metadata(repository_root / "Cargo.toml", repository_root)
        workspace_packages = require_list(metadata.get("packages"), "workspace cargo metadata packages")
        custom_os_packages = [package for package in workspace_packages if package.get("name") == "custom-os-cli"]
        if len(custom_os_packages) != 1 or custom_os_packages[0].get("version") != identity.version:
            raise ReleaseError("cargo metadata does not identify custom-os-cli at the release version")

        for profile in PROFILE_NAMES:
            files = _profile_files(profiles_root, profile, identity)
            evidence = validate_profile_files(
                profile, {name: value[0] for name, value in files.items()}, identity
            )
            path = output_dir / names[f"profile:{profile}"]
            archive = write_deterministic_tar_gz(
                path, archive_root_for(path.name), files, identity.source_epoch
            )
            created.append(path)
            records.append(_asset_record(path, "profile-evidence", evidence=evidence, **archive))

        sdk_path = output_dir / names["sdk"]
        sdk_archive = write_deterministic_tar_gz(
            sdk_path,
            archive_root_for(sdk_path.name),
            _sdk_files(repository_root, workspace_lock, identity),
            identity.source_epoch,
        )
        created.append(sdk_path)
        records.append(_asset_record(sdk_path, "module-sdk-and-starter", **sdk_archive))

        external_data: dict[str, tuple[dict[str, str], Mapping[str, Any]]] = {}
        for module_name in ("greeting", "audit-stats"):
            files, hashes, cargo_package = _external_module_files(repository_root, module_name)
            external_data[module_name] = (hashes, cargo_package)
            path = output_dir / names[module_name]
            archive = write_deterministic_tar_gz(
                path, archive_root_for(path.name), files, identity.source_epoch
            )
            created.append(path)
            records.append(
                _asset_record(path, "external-module-source", module=module_name, source_hashes=hashes, **archive)
            )

        schemas_path = output_dir / names["schemas"]
        schemas_archive = write_deterministic_tar_gz(
            schemas_path,
            archive_root_for(schemas_path.name),
            _schema_files(repository_root),
            identity.source_epoch,
        )
        created.append(schemas_path)
        records.append(_asset_record(schemas_path, "public-schemas", **schemas_archive))

        sbom_path = output_dir / names["sbom"]
        sbom = _release_sbom(repository_root, metadata, workspace_lock, external_data, identity)
        _write_new(sbom_path, json_bytes(sbom))
        created.append(sbom_path)
        records.append(_asset_record(sbom_path, "release-sbom"))

        payload_records = sorted(records, key=lambda record: record["name"])
        provenance_path = output_dir / names["provenance"]
        provenance = {
            "attestation": False,
            "builder": {"workflow_identity": identity.workflow_identity},
            "kind": "custom-os-release-provenance-info",
            "notice": "Informational build identity only; verify the separate GitHub OIDC artifact attestation.",
            "release": identity.release_json(),
            "schema": 1,
            "source": identity.source_json(),
            "subjects": [
                {"digest": {"sha256": record["sha256"]}, "name": record["name"], "size": record["size"]}
                for record in payload_records
            ],
        }
        _write_new(provenance_path, json_bytes(provenance))
        created.append(provenance_path)
        records.append(_asset_record(provenance_path, "provenance-info"))

        manifest_path = output_dir / names["manifest"]
        manifest = {
            "assets": sorted(records, key=lambda record: record["name"]),
            "kind": "custom-os-release-artifact-manifest",
            "provenance": {
                "name": provenance_path.name,
                "sha256": sha256_file(provenance_path),
            },
            "release": identity.release_json(),
            "schema": 1,
            "source": identity.source_json(),
        }
        _write_new(manifest_path, json_bytes(manifest))
        created.append(manifest_path)

        checksums_path = output_dir / names["checksums"]
        digests = {path.name: sha256_file(path) for path in created}
        if set(digests) != set(names.values()) - {checksums_path.name}:
            raise ReleaseError("release packager did not produce the exact asset set")
        _write_new(checksums_path, render_checksums(digests))
        created.append(checksums_path)
        return sorted(path.name for path in created)
    except Exception:
        for path in reversed(created):
            try:
                path.unlink()
            except OSError:
                pass
        raise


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
        assets = package_release(
            arguments.repository_root,
            arguments.profiles_root,
            arguments.output_dir,
            identity,
        )
    except ReleaseError as error:
        print(f"error: {error}", file=sys.stderr)
        return 1
    print(f"packaged {len(assets)} deterministic release assets:")
    for asset in assets:
        print(f"  {asset}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
