#!/usr/bin/env python3
"""Fail when a repository Markdown link targets a missing local path."""

from __future__ import annotations

import re
import sys
from pathlib import Path
from urllib.parse import unquote


ROOT = Path(__file__).resolve().parent.parent
LINK = re.compile(r"(?<!!)\[[^\]]*\]\(([^)]+)\)")
SKIP_PARTS = {"target", ".custom-os", ".codex"}


def markdown_files() -> list[Path]:
    return sorted(
        path
        for path in ROOT.rglob("*.md")
        if not SKIP_PARTS.intersection(path.relative_to(ROOT).parts)
    )


def main() -> int:
    failures: list[str] = []
    checked = 0
    for document in markdown_files():
        source = document.read_text(encoding="utf-8")
        for match in LINK.finditer(source):
            raw = match.group(1).strip()
            target = raw.split(maxsplit=1)[0].strip("<>")
            if target.startswith(("http://", "https://", "mailto:", "#")):
                continue
            path_text = unquote(target.split("#", 1)[0])
            if not path_text:
                continue
            checked += 1
            path = (document.parent / path_text).resolve()
            try:
                path.relative_to(ROOT)
            except ValueError:
                failures.append(
                    f"{document.relative_to(ROOT)}: link escapes repository: {target}"
                )
                continue
            if not path.exists():
                line = source.count("\n", 0, match.start()) + 1
                failures.append(
                    f"{document.relative_to(ROOT)}:{line}: missing link target {target}"
                )
    if failures:
        print("\n".join(failures), file=sys.stderr)
        return 1
    print(f"validated {checked} local links in {len(markdown_files())} Markdown files")
    return 0


if __name__ == "__main__":
    sys.exit(main())
