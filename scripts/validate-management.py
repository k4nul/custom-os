#!/usr/bin/env python3
"""Validate custom-os management JSON and its repository references."""

from __future__ import annotations

import json
import re
import sys
from pathlib import Path, PurePosixPath
from typing import Any


ROOT = Path(__file__).resolve().parent.parent
MANAGEMENT = ROOT / "docs" / "management"
REQUIRED = {
    "INDEX.json": "management_index",
    "ARCHITECTURE.json": "project_architecture",
    "AUTOMATION.json": "automation_contract",
    "agent-instructions.json": "agent_instructions",
}


def fail(message: str) -> None:
    raise ValueError(message)


def load_json(path: Path) -> dict[str, Any]:
    try:
        value = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as error:
        fail(f"{path.relative_to(ROOT)}: invalid JSON: {error}")
    if not isinstance(value, dict):
        fail(f"{path.relative_to(ROOT)}: root must be an object")
    return value


def check_relative_path(raw: str, owner: str) -> Path:
    path = PurePosixPath(raw)
    if path.is_absolute() or ".." in path.parts or not path.parts:
        fail(f"{owner}: unsafe repository path {raw!r}")
    resolved = ROOT.joinpath(*path.parts)
    if not resolved.exists():
        fail(f"{owner}: referenced path does not exist: {raw}")
    return resolved


def collect_ids(value: Any, owner: str, seen: set[str]) -> None:
    if isinstance(value, dict):
        identifier = value.get("id")
        if identifier is not None:
            if not isinstance(identifier, str) or not identifier:
                fail(f"{owner}: every id must be a non-empty string")
            if identifier in seen:
                fail(f"{owner}: duplicate id {identifier!r}")
            seen.add(identifier)
        for child in value.values():
            collect_ids(child, owner, seen)
    elif isinstance(value, list):
        for child in value:
            collect_ids(child, owner, seen)


def module_names() -> set[str]:
    names: set[str] = set()
    for manifest in sorted((ROOT / "modules").glob("*/module.toml")):
        section = ""
        name = None
        for line in manifest.read_text(encoding="utf-8").splitlines():
            stripped = line.strip()
            if stripped.startswith("[") and stripped.endswith("]"):
                section = stripped[1:-1]
                continue
            match = re.fullmatch(r'name\s*=\s*"([a-z0-9][a-z0-9-]*)"', stripped)
            if section == "module" and match:
                name = match.group(1)
                break
        if name is None:
            fail(f"{manifest.relative_to(ROOT)}: missing module.name")
        if name in names:
            fail(f"duplicate module name {name!r}")
        names.add(name)
    return names


def main() -> int:
    documents: dict[str, dict[str, Any]] = {}
    for filename, kind in REQUIRED.items():
        path = MANAGEMENT / filename
        data = load_json(path)
        if data.get("schemaVersion") != "1.0.0":
            fail(f"{path.relative_to(ROOT)}: schemaVersion must be 1.0.0")
        if data.get("kind") != kind:
            fail(f"{path.relative_to(ROOT)}: kind must be {kind!r}")
        collect_ids(data, str(path.relative_to(ROOT)), set())
        documents[filename] = data

    agents = load_json(ROOT / "AGENTS.md")
    if agents.get("kind") != "agent_map":
        fail("AGENTS.md: kind must be 'agent_map'")
    for path in agents.get("map", {}).values():
        if not isinstance(path, str):
            fail("AGENTS.md: map values must be strings")
        check_relative_path(path, "AGENTS.md")

    index = documents["INDEX.json"]
    for field in ("documents", "humanDocumentation"):
        values = index.get(field)
        if not isinstance(values, list) or not values:
            fail(f"INDEX.json: {field} must be a non-empty array")
        if len(values) != len(set(values)):
            fail(f"INDEX.json: {field} contains duplicate paths")
        for path in values:
            if not isinstance(path, str):
                fail(f"INDEX.json: {field} entries must be strings")
            check_relative_path(path, f"INDEX.json {field}")

    architecture = documents["ARCHITECTURE.json"]
    references = architecture.get("moduleReferences")
    if not isinstance(references, list) or not all(
        isinstance(name, str) for name in references
    ):
        fail("ARCHITECTURE.json: moduleReferences must be an array of strings")
    if len(references) != len(set(references)):
        fail("ARCHITECTURE.json: duplicate module reference")
    known = module_names()
    missing = sorted(set(references) - known)
    unreferenced = sorted(known - set(references))
    if missing:
        fail(f"ARCHITECTURE.json: unknown modules: {', '.join(missing)}")
    if unreferenced:
        fail(f"ARCHITECTURE.json: unreferenced modules: {', '.join(unreferenced)}")
    for boundary in architecture.get("boundaries", []):
        for path in boundary.get("paths", []):
            check_relative_path(path, f"ARCHITECTURE.json boundary {boundary.get('id')}")

    print(f"validated {len(REQUIRED) + 1} management documents and {len(known)} modules")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except ValueError as error:
        print(f"management validation failed: {error}", file=sys.stderr)
        sys.exit(1)
