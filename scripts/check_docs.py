#!/usr/bin/env python3
"""Check local file links in maintained documentation, without network access.

This checks file targets in single-line Markdown links and reference definitions.
Historical reports, private data, heading fragments, and external URLs are excluded.
"""
from __future__ import annotations

from collections.abc import Iterator
from pathlib import Path
import re
import sys
from urllib.parse import unquote, urlsplit

ROOT = Path(__file__).resolve().parents[1]
MAINTAINED_DOCS = (
    "README.md", "README.ko.md", "CONTRIBUTING.md",
    "docs/README.md", "docs/CURRENT_STATUS.md", "docs/RESEARCH_INDEX.md",
    "docs/CAPABILITIES.md", "docs/CLI.md", "docs/SCHEMA.md",
    "docs/LIMITS.md", "docs/TABLES.md", "docs/DEVELOPMENT.md",
    "docs/ARCHITECTURE.md", "docs/FIXTURES.md", "docs/FORMULA_CONTEXT.md", "docs/RETRIEVAL.md",
    "scripts/README.md",
)
FENCE = re.compile(r"^\s*(`{3,}|~{3,})")
CODE_SPAN = re.compile(r"(?<!`)(`+)(?!`).*?(?<!`)\1(?!`)")
INLINE_LINK = re.compile(r"\[[^\]]*\]\(")
REFERENCE_DEFINITION = re.compile(r"^ {0,3}\[[^\]]+\]:")
LINK_SUFFIX = r'(?:\s+"[^"]*")?\s*'
INLINE_END = re.compile(LINK_SUFFIX + r"\)")
REFERENCE_END = re.compile(LINK_SUFFIX)


def read_destination(line: str, start: int) -> tuple[str, int] | None:
    while start < len(line) and line[start].isspace():
        start += 1
    if start == len(line):
        return None

    if line[start] == "<":
        end = line.find(">", start + 1)
        if end > start + 1:
            return line[start + 1:end], end + 1
        return None

    end = start
    depth = 0
    while end < len(line) and not line[end].isspace():
        if line[end] == "(":
            depth += 1
        elif line[end] == ")":
            if depth == 0:
                break
            depth -= 1
        end += 1
    if end == start or depth:
        return None
    return line[start:end], end


def link_targets(line: str) -> Iterator[str]:
    # Keep offsets into the original line while hiding link syntax in code spans.
    masked = CODE_SPAN.sub(lambda match: "x" * len(match[0]), line)
    reference = REFERENCE_DEFINITION.match(masked)
    if reference and (destination := read_destination(line, reference.end())):
        target, end = destination
        if REFERENCE_END.fullmatch(line, end):
            yield target
            return

    position = 0
    while match := INLINE_LINK.search(masked, position):
        position = match.end()
        destination = read_destination(line, position)
        if destination is None:
            continue
        target, end = destination
        closing = INLINE_END.match(line, end)
        if closing:
            yield target
            position = closing.end()


def local_links(text: str) -> Iterator[tuple[int, str]]:
    fence = None
    for number, line in enumerate(text.splitlines(), 1):
        marker = FENCE.match(line)
        if marker:
            current = marker.group(1)
            if fence is None:
                fence = current
            elif current[0] == fence[0] and len(current) >= len(fence):
                fence = None
            continue
        if fence is not None:
            continue
        for target in link_targets(line):
            parsed = urlsplit(target)
            if not parsed.scheme and not parsed.netloc and parsed.path:
                yield number, unquote(parsed.path)


def check_document(path: Path, root: Path) -> list[str]:
    if not path.is_file():
        return [f"Missing maintained document: {path.relative_to(root)}"]
    errors = []
    for line, target in local_links(path.read_text(encoding="utf-8")):
        resolved = (path.parent / target).resolve()
        # Historical research links can require ignored originals/artifacts.
        if resolved.is_relative_to(root / "data") or resolved.is_relative_to(root / "artifacts"):
            continue
        if not resolved.exists():
            errors.append(f"{path.relative_to(root)}:{line}: missing link target {target}")
    return errors


def main() -> int:
    errors = [error for name in MAINTAINED_DOCS
              for error in check_document(ROOT / name, ROOT)]
    if errors:
        print("\n".join(errors), file=sys.stderr)
        return 1
    print(f"Local file links passed in {len(MAINTAINED_DOCS)} maintained documents.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
