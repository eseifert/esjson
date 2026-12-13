#!/usr/bin/env python3
"""Prose style for docs and commit messages.

Rules: every paragraph, list item and block quote is a single line (no hard
wrapping); fenced code blocks, tables, headings, HTML and link reference
definitions are left alone.
CHANGELOG.md entries (list items) must be shorter than 200 characters.

    scripts/check_prose.py                 # check all tracked *.md files (CI)
    scripts/check_prose.py --fix [FILE...] # rewrite files in place
    scripts/check_prose.py --stdin         # unwrap a commit message (stdin -> stdout)
"""

from __future__ import annotations

import os
import re
import subprocess
import sys

MAX_CHANGELOG_ENTRY = 200
LIST_ITEM = re.compile(r"^(\s*)([-*+]|\d+[.)])\s+")
LINK_DEFINITION = re.compile(r"^\[[^\]]+\]:\s")  # [label]: url, one per line
VERBATIM = ("#", "|", "<", "---", "===")


def unwrap(text: str) -> str:
    out: list[str] = []
    buf: str | None = None
    fence: str | None = None

    def flush():
        nonlocal buf
        if buf is not None:
            out.append(buf)
            buf = None

    for line in text.split("\n"):
        stripped = line.strip()
        if fence is not None:
            out.append(line)
            if stripped.startswith(fence):
                fence = None
            continue
        if stripped.startswith(("```", "~~~")):
            flush()
            fence = stripped[:3]
            out.append(line)
            continue
        if not stripped:
            flush()
            out.append(line)
            continue
        if stripped.startswith(VERBATIM) or LINK_DEFINITION.match(stripped):
            flush()
            out.append(line)
            continue
        if LIST_ITEM.match(line):
            flush()
            buf = line.rstrip()
            continue
        if stripped.startswith(">"):
            content = stripped.lstrip(">").strip()
            if buf is not None and buf.lstrip().startswith(">"):
                buf += (" " + content) if content else ""
            else:
                flush()
                buf = line.rstrip()
            continue
        if buf is None:
            buf = line.rstrip()
        else:
            buf += " " + stripped
    flush()
    return "\n".join(out)


def tracked_markdown() -> list[str]:
    r = subprocess.run(["git", "ls-files", "*.md"], capture_output=True, text=True, check=True)
    return [f for f in r.stdout.splitlines() if f]


def changelog_problems(path: str, text: str) -> list[str]:
    problems = []
    for n, line in enumerate(text.split("\n"), 1):
        if LIST_ITEM.match(line) and len(line.strip()) >= MAX_CHANGELOG_ENTRY:
            problems.append(f"{path}:{n}: changelog entry has {len(line.strip())} chars (limit {MAX_CHANGELOG_ENTRY - 1})")
    return problems


def main(argv: list[str]) -> int:
    if "--stdin" in argv:
        sys.stdout.write(unwrap(sys.stdin.read()))
        return 0
    fix = "--fix" in argv
    files = [a for a in argv if not a.startswith("--")] or tracked_markdown()
    problems = []
    for path in files:
        with open(path, encoding="utf-8") as f:
            text = f.read()
        fixed = unwrap(text)
        if fixed != text:
            if fix:
                with open(path, "w", encoding="utf-8") as f:
                    f.write(fixed)
            else:
                problems.append(f"{path}: hard-wrapped paragraph(s); run scripts/check_prose.py --fix {path}")
        if os.path.basename(path) == "CHANGELOG.md":
            problems += changelog_problems(path, fixed)
    for p in problems:
        print(p, file=sys.stderr)
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
