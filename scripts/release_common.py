#!/usr/bin/env python3
"""Shared deterministic release-package and verification primitives."""

from __future__ import annotations

import gzip
import hashlib
import io
import json
import os
import re
import stat
import tarfile
import tomllib
import uuid
from datetime import datetime, timezone
from dataclasses import dataclass
from pathlib import Path, PurePosixPath
from typing import Any, Iterable, Mapping
from urllib.parse import urlsplit


RELEASE_VERSION = "0.2.0"
PROFILE_NAMES = ("minimal", "developer", "agentic")
REPOSITORY_URL = "https://github.com/k4nul/custom-os"
WORKFLOW_PATH = ".github/workflows/release.yml"
SHA256_RE = re.compile(r"^[0-9a-f]{64}$")
COMMIT_RE = re.compile(r"^[0-9a-f]{40}$")
VERSION_RE = re.compile(r"^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$")
CHECKSUM_LINE_RE = re.compile(r"^([0-9a-f]{64})  ([A-Za-z0-9][A-Za-z0-9._-]*)$")
MAX_ARCHIVE_MEMBERS = 4096
MAX_ARCHIVE_MEMBER_BYTES = 512 * 1024 * 1024
MAX_ARCHIVE_TOTAL_BYTES = 2 * 1024 * 1024 * 1024


class ReleaseError(RuntimeError):
    """A release input or artifact violated the release contract."""


@dataclass(frozen=True)
class ReleaseIdentity:
    version: str
    tag: str
    source_commit: str
    source_epoch: int
    repository: str = REPOSITORY_URL
    workflow_path: str = WORKFLOW_PATH

    def validate(self) -> None:
        if self.version != RELEASE_VERSION or not VERSION_RE.fullmatch(self.version):
            raise ReleaseError(f"release version must be exactly {RELEASE_VERSION}")
        if self.tag != f"v{self.version}":
            raise ReleaseError(f"release tag must be v{self.version}")
        if not COMMIT_RE.fullmatch(self.source_commit):
            raise ReleaseError("source commit must be a lowercase 40-character Git commit")
        if not isinstance(self.source_epoch, int) or isinstance(self.source_epoch, bool):
            raise ReleaseError("source epoch must be an integer")
        if not 0 <= self.source_epoch <= 0xFFFFFFFF:
            raise ReleaseError("source epoch must fit the deterministic gzip timestamp field")
        parsed = urlsplit(self.repository)
        if (
            parsed.scheme != "https"
            or not parsed.netloc
            or parsed.username is not None
            or parsed.password is not None
            or parsed.query
            or parsed.fragment
        ):
            raise ReleaseError("repository must be a credential-free HTTPS URL")
        if not safe_relative_name(self.workflow_path):
            raise ReleaseError("workflow path must be a safe repository-relative path")

    @property
    def repository_slug(self) -> str:
        path = urlsplit(self.repository).path.strip("/")
        if path.endswith(".git"):
            path = path[:-4]
        if path.count("/") != 1 or not path:
            raise ReleaseError("repository URL must identify an owner/repository pair")
        return path

    @property
    def workflow_identity(self) -> str:
        return f"{self.repository_slug}/{self.workflow_path}@refs/tags/{self.tag}"

    def release_json(self) -> dict[str, Any]:
        return {"name": "custom-os", "tag": self.tag, "version": self.version}

    def source_json(self) -> dict[str, Any]:
        return {
            "commit": self.source_commit,
            "ref": f"refs/tags/{self.tag}",
            "repository": self.repository,
            "source_date_epoch": self.source_epoch,
        }


@dataclass(frozen=True)
class ArchiveInspection:
    root: str
    files: dict[str, bytes]
    directories: tuple[str, ...]
    members: tuple[str, ...]


def sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    try:
        with path.open("rb") as source:
            for chunk in iter(lambda: source.read(1024 * 1024), b""):
                digest.update(chunk)
    except OSError as error:
        raise ReleaseError(f"cannot hash {path}: {error}") from error
    return digest.hexdigest()


def json_bytes(value: Any) -> bytes:
    return (json.dumps(value, indent=2, sort_keys=True, ensure_ascii=False) + "\n").encode()


def _reject_duplicate_json_pairs(pairs: list[tuple[str, Any]]) -> dict[str, Any]:
    result: dict[str, Any] = {}
    for key, value in pairs:
        if key in result:
            raise ReleaseError(f"JSON object repeats key {key!r}")
        result[key] = value
    return result


def parse_json_bytes(data: bytes, label: str) -> Any:
    try:
        source = data.decode("utf-8")
    except UnicodeDecodeError as error:
        raise ReleaseError(f"{label} is not UTF-8: {error}") from error
    try:
        return json.loads(source, object_pairs_hook=_reject_duplicate_json_pairs)
    except (json.JSONDecodeError, ReleaseError) as error:
        raise ReleaseError(f"cannot parse {label}: {error}") from error


def parse_toml_bytes(data: bytes, label: str) -> dict[str, Any]:
    try:
        source = data.decode("utf-8")
    except UnicodeDecodeError as error:
        raise ReleaseError(f"{label} is not UTF-8: {error}") from error
    try:
        value = tomllib.loads(source)
    except tomllib.TOMLDecodeError as error:
        raise ReleaseError(f"cannot parse {label}: {error}") from error
    if not isinstance(value, dict):
        raise ReleaseError(f"{label} must contain a TOML table")
    return value


def require_mapping(value: Any, label: str) -> dict[str, Any]:
    if not isinstance(value, dict):
        raise ReleaseError(f"{label} must be an object")
    return value


def require_list(value: Any, label: str) -> list[Any]:
    if not isinstance(value, list):
        raise ReleaseError(f"{label} must be an array")
    return value


def require_string(value: Any, label: str) -> str:
    if not isinstance(value, str) or not value:
        raise ReleaseError(f"{label} must be a nonempty string")
    return value


def require_int(value: Any, label: str) -> int:
    if not isinstance(value, int) or isinstance(value, bool):
        raise ReleaseError(f"{label} must be an integer")
    return value


def require_sha256(value: Any, label: str) -> str:
    text = require_string(value, label)
    if not SHA256_RE.fullmatch(text):
        raise ReleaseError(f"{label} must be a lowercase SHA-256 digest")
    return text


def require_exact_keys(value: Mapping[str, Any], keys: Iterable[str], label: str) -> None:
    expected = set(keys)
    actual = set(value)
    if actual != expected:
        missing = sorted(expected - actual)
        extra = sorted(actual - expected)
        raise ReleaseError(f"{label} keys differ (missing={missing}, extra={extra})")


def safe_relative_name(name: str) -> bool:
    if not name or "\\" in name or "\x00" in name or name.startswith("/"):
        return False
    raw_parts = name.split("/")
    if any(part in {"", ".", ".."} for part in raw_parts):
        return False
    path = PurePosixPath(name)
    return not path.is_absolute() and tuple(path.parts) == tuple(raw_parts)


def parse_checksums(data: bytes, label: str) -> dict[str, str]:
    try:
        source = data.decode("ascii")
    except UnicodeDecodeError as error:
        raise ReleaseError(f"{label} is not ASCII: {error}") from error
    if not source.endswith("\n"):
        raise ReleaseError(f"{label} must end with a newline")
    lines = source.splitlines()
    if not lines:
        raise ReleaseError(f"{label} must not be empty")
    result: dict[str, str] = {}
    for line in lines:
        match = CHECKSUM_LINE_RE.fullmatch(line)
        if match is None:
            raise ReleaseError(f"{label} contains a noncanonical checksum line: {line!r}")
        digest, name = match.groups()
        if not safe_relative_name(name) or "/" in name:
            raise ReleaseError(f"{label} contains unsafe checksum name {name!r}")
        if name in result:
            raise ReleaseError(f"{label} repeats {name!r}")
        result[name] = digest
    if list(result) != sorted(result):
        raise ReleaseError(f"{label} entries must be lexically sorted")
    return result


def render_checksums(digests: Mapping[str, str]) -> bytes:
    if not digests:
        raise ReleaseError("cannot render an empty checksum list")
    lines = []
    for name in sorted(digests):
        if not safe_relative_name(name) or "/" in name:
            raise ReleaseError(f"unsafe checksum asset name {name!r}")
        digest = require_sha256(digests[name], f"checksum for {name}")
        lines.append(f"{digest}  {name}\n")
    return "".join(lines).encode("ascii")


def expected_asset_names(identity: ReleaseIdentity) -> dict[str, str]:
    suffix = identity.tag
    names = {
        **{
            f"profile:{profile}": f"custom-os-{profile}-{suffix}.tar.gz"
            for profile in PROFILE_NAMES
        },
        "sdk": f"custom-os-module-sdk-{suffix}.tar.gz",
        "greeting": f"custom-os-external-greeting-{suffix}.tar.gz",
        "audit-stats": f"custom-os-external-audit-stats-{suffix}.tar.gz",
        "schemas": f"custom-os-schemas-{suffix}.tar.gz",
        "sbom": f"custom-os-{suffix}.cdx.json",
        "provenance": f"custom-os-{suffix}-provenance-info.json",
        "manifest": f"custom-os-{suffix}-release-manifest.json",
        "checksums": "SHA256SUMS",
    }
    if len(set(names.values())) != len(names):
        raise ReleaseError("release asset naming produced a collision")
    return names


def archive_root_for(asset_name: str) -> str:
    suffix = ".tar.gz"
    if not asset_name.endswith(suffix):
        raise ReleaseError(f"archive asset {asset_name!r} does not end in {suffix}")
    return asset_name[: -len(suffix)]


def _check_regular_path(path: Path, boundary: Path, label: str) -> os.stat_result:
    try:
        boundary_stat = boundary.lstat()
    except OSError as error:
        raise ReleaseError(f"cannot inspect {boundary}: {error}") from error
    if stat.S_ISLNK(boundary_stat.st_mode) or not stat.S_ISDIR(boundary_stat.st_mode):
        raise ReleaseError(f"{boundary} must be a real directory, not a symlink")
    try:
        relative = path.relative_to(boundary)
    except ValueError as error:
        raise ReleaseError(f"{label} escapes {boundary}") from error
    cursor = boundary
    for part in relative.parts:
        if part in {"", ".", ".."}:
            raise ReleaseError(f"{label} has an unsafe path component")
        cursor = cursor / part
        try:
            metadata = cursor.lstat()
        except OSError as error:
            raise ReleaseError(f"cannot inspect {label} {cursor}: {error}") from error
        if stat.S_ISLNK(metadata.st_mode):
            raise ReleaseError(f"{label} {cursor} must not be a symlink")
    if not stat.S_ISREG(metadata.st_mode):
        raise ReleaseError(f"{label} {path} must be a regular file")
    return metadata


def read_regular_file(path: Path, boundary: Path, label: str) -> tuple[bytes, int]:
    metadata = _check_regular_path(path, boundary, label)
    try:
        data = path.read_bytes()
    except OSError as error:
        raise ReleaseError(f"cannot read {label} {path}: {error}") from error
    return data, 0o755 if metadata.st_mode & 0o111 else 0o644


def collect_tree_files(
    directory: Path,
    boundary: Path,
    *,
    excluded_directories: frozenset[str] = frozenset({".git", ".custom-os", "target", "__pycache__"}),
) -> dict[str, tuple[bytes, int]]:
    try:
        relative_root = directory.relative_to(boundary)
    except ValueError as error:
        raise ReleaseError(f"source directory {directory} escapes {boundary}") from error
    if any(part in {"", ".", ".."} for part in relative_root.parts):
        raise ReleaseError(f"source directory {directory} has an unsafe path")
    try:
        root_metadata = directory.lstat()
    except OSError as error:
        raise ReleaseError(f"cannot inspect source directory {directory}: {error}") from error
    if stat.S_ISLNK(root_metadata.st_mode) or not stat.S_ISDIR(root_metadata.st_mode):
        raise ReleaseError(f"source directory {directory} must be a real directory")

    result: dict[str, tuple[bytes, int]] = {}

    def visit(current: Path, prefix: PurePosixPath) -> None:
        try:
            children = sorted(os.scandir(current), key=lambda entry: entry.name)
        except OSError as error:
            raise ReleaseError(f"cannot enumerate source directory {current}: {error}") from error
        for child in children:
            child_path = Path(child.path)
            archive_path = prefix / child.name
            try:
                metadata = child.stat(follow_symlinks=False)
            except OSError as error:
                raise ReleaseError(f"cannot inspect source entry {child_path}: {error}") from error
            if stat.S_ISLNK(metadata.st_mode):
                raise ReleaseError(f"source entry {child_path} must not be a symlink")
            if stat.S_ISDIR(metadata.st_mode):
                if child.name not in excluded_directories:
                    visit(child_path, archive_path)
                continue
            if not stat.S_ISREG(metadata.st_mode):
                raise ReleaseError(f"source entry {child_path} must be a regular file or directory")
            data, mode = read_regular_file(child_path, boundary, "source file")
            name = archive_path.as_posix()
            if not safe_relative_name(name):
                raise ReleaseError(f"source entry produced unsafe archive path {name!r}")
            result[name] = (data, mode)

    visit(directory, PurePosixPath(relative_root.as_posix()))
    if not result:
        raise ReleaseError(f"source directory {directory} contains no distributable files")
    return result


def write_deterministic_tar_gz(
    destination: Path,
    archive_root: str,
    files: Mapping[str, tuple[bytes, int]],
    source_epoch: int,
) -> dict[str, Any]:
    if not safe_relative_name(archive_root) or "/" in archive_root:
        raise ReleaseError(f"unsafe archive root {archive_root!r}")
    if not files:
        raise ReleaseError(f"archive {destination.name} has no files")
    normalized: dict[str, tuple[bytes, int]] = {}
    directories = {archive_root}
    for relative, (data, mode) in files.items():
        if not safe_relative_name(relative):
            raise ReleaseError(f"unsafe archive member {relative!r}")
        if mode not in {0o644, 0o755}:
            raise ReleaseError(f"archive member {relative!r} has unsupported mode {mode:o}")
        full_name = f"{archive_root}/{relative}"
        if full_name in normalized:
            raise ReleaseError(f"archive repeats member {full_name!r}")
        normalized[full_name] = (bytes(data), mode)
        parts = full_name.split("/")[:-1]
        for index in range(1, len(parts) + 1):
            directories.add("/".join(parts[:index]))

    entries: list[tuple[str, bool]] = [(name, True) for name in directories]
    entries.extend((name, False) for name in normalized)
    entries.sort(key=lambda item: item[0])

    try:
        with destination.open("xb") as raw:
            with gzip.GzipFile(filename="", mode="wb", fileobj=raw, compresslevel=9, mtime=source_epoch) as compressed:
                with tarfile.open(fileobj=compressed, mode="w", format=tarfile.USTAR_FORMAT) as archive:
                    for name, is_directory in entries:
                        info = tarfile.TarInfo(name)
                        info.uid = 0
                        info.gid = 0
                        info.uname = ""
                        info.gname = ""
                        info.mtime = source_epoch
                        if is_directory:
                            info.type = tarfile.DIRTYPE
                            info.mode = 0o755
                            info.size = 0
                            archive.addfile(info)
                        else:
                            data, mode = normalized[name]
                            info.type = tarfile.REGTYPE
                            info.mode = mode
                            info.size = len(data)
                            archive.addfile(info, io.BytesIO(data))
    except (OSError, tarfile.TarError, ValueError) as error:
        raise ReleaseError(f"cannot create deterministic archive {destination}: {error}") from error

    return {
        "archive_root": archive_root,
        "member_count": len(entries),
        "sha256": sha256_file(destination),
        "size": destination.stat().st_size,
    }


def inspect_deterministic_tar_gz(path: Path, expected_epoch: int) -> ArchiveInspection:
    try:
        header = path.read_bytes()[:10]
    except OSError as error:
        raise ReleaseError(f"cannot read archive {path}: {error}") from error
    if len(header) != 10 or header[:3] != b"\x1f\x8b\x08":
        raise ReleaseError(f"archive {path.name} is not a gzip stream")
    if header[3] != 0:
        raise ReleaseError(f"archive {path.name} gzip header contains optional nondeterministic fields")
    if int.from_bytes(header[4:8], "little") != expected_epoch:
        raise ReleaseError(f"archive {path.name} gzip timestamp does not equal source epoch")

    files: dict[str, bytes] = {}
    directories: list[str] = []
    members: list[str] = []
    total_size = 0
    try:
        with tarfile.open(path, mode="r:gz") as archive:
            for member in archive:
                if len(members) >= MAX_ARCHIVE_MEMBERS:
                    raise ReleaseError(f"archive {path.name} has too many members")
                name = member.name.rstrip("/") if member.isdir() else member.name
                if not safe_relative_name(name):
                    raise ReleaseError(f"archive {path.name} contains unsafe member {member.name!r}")
                if name in members:
                    raise ReleaseError(f"archive {path.name} repeats member {name!r}")
                if members and name <= members[-1]:
                    raise ReleaseError(f"archive {path.name} members are not strictly sorted")
                members.append(name)
                if member.uid != 0 or member.gid != 0 or member.uname or member.gname:
                    raise ReleaseError(f"archive member {name!r} has non-normalized ownership")
                if member.mtime != expected_epoch:
                    raise ReleaseError(f"archive member {name!r} has a non-normalized timestamp")
                if member.pax_headers:
                    raise ReleaseError(f"archive member {name!r} contains extended metadata")
                mode = member.mode & 0o7777
                if member.isdir():
                    if mode != 0o755 or member.size != 0:
                        raise ReleaseError(f"archive directory {name!r} has non-normalized metadata")
                    directories.append(name)
                    continue
                if not member.isfile():
                    raise ReleaseError(f"archive member {name!r} is not a regular file or directory")
                if mode not in {0o644, 0o755}:
                    raise ReleaseError(f"archive file {name!r} has non-normalized mode {mode:o}")
                if member.size > MAX_ARCHIVE_MEMBER_BYTES:
                    raise ReleaseError(f"archive member {name!r} is too large")
                total_size += member.size
                if total_size > MAX_ARCHIVE_TOTAL_BYTES:
                    raise ReleaseError(f"archive {path.name} expands beyond the verification limit")
                source = archive.extractfile(member)
                if source is None:
                    raise ReleaseError(f"cannot read archive member {name!r}")
                data = source.read(member.size + 1)
                if len(data) != member.size:
                    raise ReleaseError(f"archive member {name!r} has inconsistent size")
                files[name] = data
    except (OSError, tarfile.TarError, EOFError) as error:
        raise ReleaseError(f"cannot inspect archive {path}: {error}") from error

    if not members or not directories or not files:
        raise ReleaseError(f"archive {path.name} must contain a root directory and files")
    roots = {name.split("/", 1)[0] for name in members}
    if len(roots) != 1:
        raise ReleaseError(f"archive {path.name} must have exactly one top-level directory")
    root = roots.pop()
    if root not in directories:
        raise ReleaseError(f"archive {path.name} omits its explicit top-level directory")
    if any(name == root for name in files):
        raise ReleaseError(f"archive {path.name} top-level entry must be a directory")
    return ArchiveInspection(root, files, tuple(directories), tuple(members))


def strip_archive_root(inspection: ArchiveInspection) -> dict[str, bytes]:
    prefix = f"{inspection.root}/"
    result: dict[str, bytes] = {}
    for name, data in inspection.files.items():
        if not name.startswith(prefix):
            raise ReleaseError(f"archive member {name!r} is outside root {inspection.root!r}")
        relative = name[len(prefix) :]
        if not safe_relative_name(relative):
            raise ReleaseError(f"archive member {name!r} has an unsafe relative name")
        result[relative] = data
    return result


def tree_content_hash(files: Mapping[str, bytes]) -> str:
    digest = hashlib.sha256()
    digest.update(b"custom-os-release-tree-v1\0")
    for name in sorted(files):
        if not safe_relative_name(name):
            raise ReleaseError(f"cannot hash unsafe tree path {name!r}")
        encoded = name.encode("utf-8")
        data_digest = hashlib.sha256(files[name]).digest()
        digest.update(len(encoded).to_bytes(8, "big"))
        digest.update(encoded)
        digest.update(data_digest)
    return digest.hexdigest()


def _artifact_basename(path_value: Any, label: str) -> str:
    path = require_string(path_value, label)
    prefix = ".custom-os/artifacts/"
    if not path.startswith(prefix):
        raise ReleaseError(f"{label} must be below {prefix}")
    name = path[len(prefix) :]
    if not safe_relative_name(name) or "/" in name:
        raise ReleaseError(f"{label} must name one direct artifact file")
    return name


def _component_properties(component: Mapping[str, Any], label: str) -> dict[str, str]:
    properties: dict[str, str] = {}
    for index, item in enumerate(require_list(component.get("properties"), f"{label}.properties")):
        item = require_mapping(item, f"{label}.properties[{index}]")
        require_exact_keys(item, ("name", "value"), f"{label}.properties[{index}]")
        name = require_string(item["name"], f"{label}.properties[{index}].name")
        value = require_string(item["value"], f"{label}.properties[{index}].value")
        if name in properties:
            raise ReleaseError(f"{label} repeats property {name!r}")
        properties[name] = value
    return properties


def _validate_component_licenses(component: Mapping[str, Any], label: str) -> None:
    licenses = require_list(component.get("licenses"), f"{label}.licenses")
    if not licenses:
        raise ReleaseError(f"{label} omits its license")
    for index, item in enumerate(licenses):
        license_entry = require_mapping(item, f"{label}.licenses[{index}]")
        if set(license_entry) == {"expression"}:
            require_string(license_entry["expression"], f"{label}.licenses[{index}].expression")
        elif set(license_entry) == {"license"}:
            license_identity = require_mapping(
                license_entry["license"], f"{label}.licenses[{index}].license"
            )
            if set(license_identity) not in ({"id"}, {"name"}):
                raise ReleaseError(f"{label}.licenses[{index}] has an invalid license identity")
            require_string(next(iter(license_identity.values())), f"{label}.licenses[{index}] identity")
        else:
            raise ReleaseError(f"{label}.licenses[{index}] has an invalid CycloneDX license shape")


def _validate_dependency_graph(document: Mapping[str, Any], component_refs: set[str], root_ref: str, label: str) -> None:
    records = require_list(document.get("dependencies"), f"{label}.dependencies")
    expected_refs = component_refs | {root_ref}
    seen: set[str] = set()
    for index, item in enumerate(records):
        item = require_mapping(item, f"{label}.dependencies[{index}]")
        require_exact_keys(item, ("ref", "dependsOn"), f"{label}.dependencies[{index}]")
        reference = require_string(item["ref"], f"{label}.dependencies[{index}].ref")
        if reference not in expected_refs or reference in seen:
            raise ReleaseError(f"{label} has unknown or duplicate dependency ref {reference!r}")
        seen.add(reference)
        dependencies = require_list(item["dependsOn"], f"{label}.dependencies[{index}].dependsOn")
        if dependencies != sorted(set(dependencies)):
            raise ReleaseError(f"{label} dependency targets for {reference!r} are not sorted and unique")
        for dependency in dependencies:
            if dependency not in component_refs:
                raise ReleaseError(f"{label} dependency {dependency!r} does not identify a component")
    if seen != expected_refs:
        raise ReleaseError(f"{label} dependency graph does not cover every component and root")


def validate_profile_files(
    profile: str,
    files: Mapping[str, bytes],
    identity: ReleaseIdentity,
) -> dict[str, Any]:
    if profile not in PROFILE_NAMES:
        raise ReleaseError(f"unsupported release profile {profile!r}")
    base_files = {
        "custom-os.toml",
        "framework.toml",
        "custom-os.lock",
        ".custom-os/active-config.toml",
        ".custom-os/module-registry.json",
        ".custom-os/artifact-manifest.json",
        ".custom-os/artifacts/SHA256SUMS",
    }
    missing = sorted(base_files - set(files))
    if missing:
        raise ReleaseError(f"profile {profile} is missing release evidence files: {missing}")

    config = parse_toml_bytes(files["custom-os.toml"], f"{profile} custom-os.toml")
    active_config = parse_toml_bytes(
        files[".custom-os/active-config.toml"], f"{profile} active configuration"
    )
    for label, document in (("project", config), ("active", active_config)):
        tests = require_mapping(document.get("tests"), f"{profile} {label} tests")
        if tests.get("exit_after_smoke") is not False:
            raise ReleaseError(f"profile {profile} {label} config must set exit_after_smoke = false")
        selected = require_mapping(document.get("profile"), f"{profile} {label} profile")
        if selected.get("name") != profile:
            raise ReleaseError(f"profile {profile} {label} config selects a different profile")

    lock = parse_toml_bytes(files["custom-os.lock"], f"{profile} custom-os.lock")
    if lock.get("schema") != 1 or lock.get("profile") != profile:
        raise ReleaseError(f"profile {profile} module lock has the wrong schema or profile")
    if lock.get("sdk_api") != "1.0.0" or lock.get("module_manifest_schema") != 2:
        raise ReleaseError(f"profile {profile} module lock has incompatible SDK/schema identity")
    framework = require_mapping(lock.get("framework"), f"{profile} lock framework")
    if framework.get("version") != identity.version:
        raise ReleaseError(f"profile {profile} lock has the wrong framework version")
    if framework.get("repository") != identity.repository:
        raise ReleaseError(f"profile {profile} lock has the wrong framework repository")
    if framework.get("revision") != identity.source_commit:
        raise ReleaseError(f"profile {profile} lock has the wrong framework revision")
    require_sha256(framework.get("content_hash"), f"{profile} lock framework content hash")
    lock_modules = require_list(lock.get("modules"), f"{profile} lock modules")
    if not lock_modules:
        raise ReleaseError(f"profile {profile} module lock has no modules")
    module_names: list[str] = []
    locked_by_name: dict[str, dict[str, Any]] = {}
    for index, item in enumerate(lock_modules):
        module = require_mapping(item, f"{profile} lock modules[{index}]")
        name = require_string(module.get("name"), f"{profile} lock modules[{index}].name")
        if name in locked_by_name:
            raise ReleaseError(f"profile {profile} lock repeats module {name!r}")
        require_string(module.get("version"), f"{profile} lock module {name} version")
        require_string(module.get("license"), f"{profile} lock module {name} license")
        require_sha256(module.get("manifest_hash"), f"{profile} lock module {name} manifest hash")
        require_sha256(module.get("content_hash"), f"{profile} lock module {name} content hash")
        locked_by_name[name] = module
        module_names.append(name)
    if module_names != sorted(module_names):
        raise ReleaseError(f"profile {profile} lock modules are not sorted")
    order = require_list(lock.get("initialization_order"), f"{profile} initialization order")
    if len(order) != len(set(order)) or set(order) != set(module_names):
        raise ReleaseError(f"profile {profile} initialization order does not cover locked modules")

    lock_digest = sha256_bytes(files["custom-os.lock"])
    manifest = require_mapping(
        parse_json_bytes(files[".custom-os/artifact-manifest.json"], f"{profile} artifact manifest"),
        f"{profile} artifact manifest",
    )
    if manifest.get("schema") != 3:
        raise ReleaseError(f"profile {profile} artifact manifest must use schema 3")
    fixed_values = {
        "custom_os_version": identity.version,
        "framework_version": identity.version,
        "framework_repository": identity.repository,
        "framework_git_commit": identity.source_commit,
        "sdk_api_version": "1.0.0",
        "module_manifest_schema": 2,
        "module_lock_schema": 1,
        "target": "x86_64-unknown-none",
        "boot_mode": "uefi",
        "profile": profile,
        "build_source_epoch": identity.source_epoch,
        "build_time_unix": identity.source_epoch,
        "build_workflow_identity": identity.workflow_identity,
    }
    for field, expected in fixed_values.items():
        if manifest.get(field) != expected:
            raise ReleaseError(
                f"profile {profile} artifact manifest field {field!r} does not equal {expected!r}"
            )
    if manifest.get("framework_dirty") is not False:
        raise ReleaseError(f"profile {profile} artifact manifest does not prove a clean framework")
    if manifest.get("reproducible_build") is not True:
        raise ReleaseError(f"profile {profile} artifact manifest is not a reproducible build")
    if manifest.get("provenance_reference") is not None:
        raise ReleaseError(f"profile {profile} artifact manifest must not claim local attestation provenance")
    if manifest.get("module_lock_path") != "custom-os.lock":
        raise ReleaseError(f"profile {profile} artifact manifest has the wrong module lock path")
    for field in ("module_lock_hash", "resolved_module_lock_hash"):
        if manifest.get(field) != lock_digest:
            raise ReleaseError(f"profile {profile} artifact manifest {field} does not match custom-os.lock")
    if manifest.get("framework_content_hash") != framework.get("content_hash"):
        raise ReleaseError(f"profile {profile} framework content hashes do not agree")
    if manifest.get("config_hash") != lock.get("config_hash"):
        raise ReleaseError(f"profile {profile} config hashes do not agree")

    inner_checksums = parse_checksums(
        files[".custom-os/artifacts/SHA256SUMS"], f"{profile} inner SHA256SUMS"
    )
    artifact_fields = {
        "cargo_lock": ("cargo_lock_path", "cargo_lock_hash"),
        "kernel": ("kernel_path", "kernel_hash"),
        "image": ("image_path", "image_hash"),
        "sbom": ("sbom_path", "sbom_hash"),
    }
    artifact_names: dict[str, str] = {}
    for kind, (path_field, hash_field) in artifact_fields.items():
        name = _artifact_basename(manifest.get(path_field), f"{profile} manifest {path_field}")
        artifact_names[kind] = name
        key = f".custom-os/artifacts/{name}"
        if key not in files:
            raise ReleaseError(f"profile {profile} archive omits {key}")
        actual = sha256_bytes(files[key])
        expected = require_sha256(manifest.get(hash_field), f"{profile} manifest {hash_field}")
        if actual != expected or inner_checksums.get(name) != actual:
            raise ReleaseError(f"profile {profile} {kind} hash does not reconcile")
    if set(inner_checksums) != set(artifact_names.values()):
        raise ReleaseError(f"profile {profile} inner SHA256SUMS has an unexpected asset set")
    expected_files = base_files | {f".custom-os/artifacts/{name}" for name in artifact_names.values()}
    if set(files) != expected_files:
        raise ReleaseError(
            f"profile {profile} evidence file set differs "
            f"(missing={sorted(expected_files - set(files))}, extra={sorted(set(files) - expected_files)})"
        )
    if artifact_names["cargo_lock"] != "generated-kernel-Cargo.lock":
        raise ReleaseError(f"profile {profile} generated Cargo lock has the wrong name")
    if artifact_names["kernel"] != "custom-os-kernel":
        raise ReleaseError(f"profile {profile} kernel has the wrong name")
    if artifact_names["sbom"] != "custom-os.cdx.json":
        raise ReleaseError(f"profile {profile} SBOM has the wrong name")
    if not artifact_names["image"].endswith(f"-{profile}.img"):
        raise ReleaseError(f"profile {profile} image name does not identify its profile")

    manifest_modules = require_list(manifest.get("module_sources"), f"{profile} manifest module sources")
    manifest_by_name: dict[str, dict[str, Any]] = {}
    for index, item in enumerate(manifest_modules):
        module = require_mapping(item, f"{profile} manifest module_sources[{index}]")
        name = require_string(module.get("name"), f"{profile} manifest module source name")
        if name in manifest_by_name:
            raise ReleaseError(f"profile {profile} manifest repeats module {name!r}")
        manifest_by_name[name] = module
    if set(manifest_by_name) != set(locked_by_name):
        raise ReleaseError(f"profile {profile} manifest module identities differ from the lock")
    for name, locked in locked_by_name.items():
        recorded = manifest_by_name[name]
        for field in ("version", "license", "manifest_hash", "content_hash"):
            if recorded.get(field) != locked.get(field):
                raise ReleaseError(f"profile {profile} module {name!r} differs in {field}")
        source = require_mapping(locked.get("source"), f"{profile} lock module {name} source")
        expected_external = source.get("kind") != "built-in"
        if recorded.get("external") is not expected_external:
            raise ReleaseError(f"profile {profile} module {name!r} has the wrong external identity")
    if manifest.get("active_modules") != order:
        raise ReleaseError(f"profile {profile} manifest active modules differ from lock order")
    if sorted(manifest.get("built_in_modules", [])) != sorted(
        name for name, module in locked_by_name.items() if module["source"].get("kind") == "built-in"
    ):
        raise ReleaseError(f"profile {profile} built-in module inventory differs from the lock")
    if sorted(manifest.get("external_modules", [])) != sorted(
        name for name, module in locked_by_name.items() if module["source"].get("kind") != "built-in"
    ):
        raise ReleaseError(f"profile {profile} external module inventory differs from the lock")

    parse_json_bytes(files[".custom-os/module-registry.json"], f"{profile} module registry")
    sbom = require_mapping(
        parse_json_bytes(
            files[f".custom-os/artifacts/{artifact_names['sbom']}"], f"{profile} project SBOM"
        ),
        f"{profile} project SBOM",
    )
    if sbom.get("bomFormat") != "CycloneDX" or sbom.get("specVersion") != "1.5":
        raise ReleaseError(f"profile {profile} project SBOM is not CycloneDX 1.5")
    components = require_list(sbom.get("components"), f"{profile} project SBOM components")
    if len(components) <= len(locked_by_name):
        raise ReleaseError(f"profile {profile} project SBOM has no substantive Cargo inventory")
    component_refs: set[str] = set()
    module_components: dict[str, dict[str, Any]] = {}
    cargo_components = 0
    for index, item in enumerate(components):
        component = require_mapping(item, f"{profile} project SBOM components[{index}]")
        reference = require_string(component.get("bom-ref"), f"{profile} component bom-ref")
        if reference in component_refs:
            raise ReleaseError(f"profile {profile} project SBOM repeats bom-ref {reference!r}")
        component_refs.add(reference)
        properties = _component_properties(component, f"{profile} component {reference}")
        if properties.get("custom-os:inventory-kind") == "cargo-package":
            cargo_components += 1
        elif properties.get("custom-os:inventory-kind") == "module":
            module_components[require_string(component.get("name"), "module component name")] = component
    if cargo_components == 0 or set(module_components) != set(locked_by_name):
        raise ReleaseError(f"profile {profile} project SBOM does not reconcile Cargo/module inventory")
    metadata = require_mapping(sbom.get("metadata"), f"{profile} project SBOM metadata")
    root_component = require_mapping(metadata.get("component"), f"{profile} project SBOM root component")
    root_ref = require_string(root_component.get("bom-ref"), f"{profile} project SBOM root ref")
    _validate_dependency_graph(sbom, component_refs, root_ref, f"{profile} project SBOM")

    return {
        "artifact_manifest_sha256": sha256_bytes(files[".custom-os/artifact-manifest.json"]),
        "inner_checksums_sha256": sha256_bytes(files[".custom-os/artifacts/SHA256SUMS"]),
        "module_count": len(locked_by_name),
        "module_lock_sha256": lock_digest,
        "profile": profile,
    }


def validate_release_sbom(
    document: Mapping[str, Any],
    identity: ReleaseIdentity,
    external_hashes: Mapping[str, Mapping[str, str]] | None = None,
) -> None:
    if document.get("$schema") != "http://cyclonedx.org/schema/bom-1.5.schema.json":
        raise ReleaseError("release SBOM does not identify the canonical CycloneDX 1.5 schema")
    if document.get("bomFormat") != "CycloneDX" or document.get("specVersion") != "1.5":
        raise ReleaseError("release SBOM must be CycloneDX 1.5")
    if document.get("version") != 1:
        raise ReleaseError("release SBOM document version must be 1")
    serial_seed = f"{identity.repository}\0{identity.tag}\0{identity.source_commit}"
    expected_serial = f"urn:uuid:{uuid.uuid5(uuid.NAMESPACE_URL, serial_seed)}"
    if document.get("serialNumber") != expected_serial:
        raise ReleaseError("release SBOM serial number is not deterministic for the source identity")
    metadata = require_mapping(document.get("metadata"), "release SBOM metadata")
    expected_timestamp = datetime.fromtimestamp(identity.source_epoch, tz=timezone.utc).isoformat().replace(
        "+00:00", "Z"
    )
    if metadata.get("timestamp") != expected_timestamp:
        raise ReleaseError("release SBOM timestamp does not equal the source epoch")
    root = require_mapping(metadata.get("component"), "release SBOM root component")
    if root.get("name") != "custom-os-release" or root.get("version") != identity.version:
        raise ReleaseError("release SBOM root identity is incorrect")
    root_ref = require_string(root.get("bom-ref"), "release SBOM root bom-ref")
    _validate_component_licenses(root, "release SBOM root")
    root_properties = _component_properties(root, "release SBOM root")
    expected_root_properties = {
        "custom-os:cargo-metadata-locked": "true",
        "custom-os:repository": identity.repository,
        "custom-os:source-commit": identity.source_commit,
        "custom-os:source-date-epoch": str(identity.source_epoch),
        "custom-os:source-ref": f"refs/tags/{identity.tag}",
    }
    for name, expected in expected_root_properties.items():
        if root_properties.get(name) != expected:
            raise ReleaseError(f"release SBOM root property {name!r} is inconsistent")

    components = require_list(document.get("components"), "release SBOM components")
    if len(components) < 20:
        raise ReleaseError("release SBOM is not substantive enough for the v0.2 component set")
    references: set[str] = set()
    classifications = {"host": 0, "kernel": 0, "sdk": 0}
    names: dict[str, list[dict[str, Any]]] = {}
    external_components: dict[str, tuple[dict[str, Any], dict[str, str]]] = {}
    cargo_component_count = 0
    for index, item in enumerate(components):
        component = require_mapping(item, f"release SBOM components[{index}]")
        reference = require_string(component.get("bom-ref"), f"release component {index} bom-ref")
        if reference in references:
            raise ReleaseError(f"release SBOM repeats component ref {reference!r}")
        references.add(reference)
        name = require_string(component.get("name"), f"release component {reference} name")
        require_string(component.get("version"), f"release component {reference} version")
        _validate_component_licenses(component, f"release component {reference}")
        properties = _component_properties(component, f"release component {reference}")
        categories = properties.get("custom-os:release-classification", "").split(",")
        categories = [category for category in categories if category]
        if not categories or categories != sorted(set(categories)):
            raise ReleaseError(f"release component {reference!r} has invalid classifications")
        for category in categories:
            if category not in classifications:
                raise ReleaseError(f"release component {reference!r} has unknown classification {category!r}")
            classifications[category] += 1
        names.setdefault(name, []).append(component)
        external_name = properties.get("custom-os:external-module-name")
        if external_name:
            external_components[external_name] = (component, properties)
            if properties.get("custom-os:inventory-kind") != "external-module":
                raise ReleaseError(f"external component {reference!r} has the wrong inventory kind")
        elif properties.get("custom-os:inventory-kind") == "cargo-package":
            cargo_component_count += 1
        else:
            raise ReleaseError(f"release component {reference!r} has no recognized inventory kind")
        if properties.get("custom-os:inventory-kind") == "cargo-package" and component.get("purl") is None:
            raise ReleaseError(f"Cargo component {reference!r} omits its purl")
    if cargo_component_count < 18:
        raise ReleaseError("release SBOM has too few Cargo components for the v0.2 dependency graph")
    if any(count == 0 for count in classifications.values()):
        raise ReleaseError("release SBOM must classify host, kernel, and SDK dependency sets")
    for required in ("custom-os-cli", "custom-os-kernel-core", "custom-os-module-sdk"):
        if required not in names:
            raise ReleaseError(f"release SBOM omits required package {required!r}")
    if set(external_components) != {"greeting", "audit-stats"}:
        raise ReleaseError("release SBOM must contain exactly the greeting and audit-stats external identities")
    for module_name, (component, properties) in external_components.items():
        if properties.get("custom-os:inventory-kind") != "external-module":
            raise ReleaseError(f"external module {module_name!r} has the wrong inventory kind")
        if properties.get("custom-os:release-classification") != "sdk":
            raise ReleaseError(f"external module {module_name!r} must be classified as SDK")
        expected_package_name = f"custom-os-module-{module_name}"
        if component.get("name") != expected_package_name or component.get("version") != "0.1.0":
            raise ReleaseError(f"external module {module_name!r} has the wrong package identity")
        if component.get("licenses") != [{"expression": "MIT"}]:
            raise ReleaseError(f"external module {module_name!r} has the wrong license identity")
        manifest_hash = require_sha256(
            properties.get("custom-os:module-manifest-sha256"),
            f"external module {module_name} manifest hash",
        )
        content_hash = require_sha256(
            properties.get("custom-os:module-content-sha256"),
            f"external module {module_name} content hash",
        )
        hashes = require_list(component.get("hashes"), f"external module {module_name} hashes")
        if hashes != [{"alg": "SHA-256", "content": content_hash}]:
            raise ReleaseError(f"external module {module_name!r} does not expose its content hash")
        if external_hashes is not None:
            expected = external_hashes.get(module_name)
            if expected is None or expected.get("manifest") != manifest_hash or expected.get("content") != content_hash:
                raise ReleaseError(f"external module {module_name!r} SBOM hashes differ from its archive")
    _validate_dependency_graph(document, references, root_ref, "release SBOM")
