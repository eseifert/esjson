#!/usr/bin/env python3
"""Release helpers (Python 3.11+).

    scripts/release.py check [--tag vX.Y.Z]  # all version strings agree (CI runs this on every push)
    scripts/release.py notes X.Y.Z           # print the CHANGELOG.md section of a release

`check` compares the Cargo workspace version, the version of the esjson-core
dependency of esjson-capi, both lock files (Cargo.lock, fuzz/Cargo.lock),
pyproject.toml, esjson.__version__, and the version README.md states (its
status line and its compatibility tables). It also checks the structure of
CHANGELOG.md: an [Unreleased] section first, the newest dated section for the
current version, a link reference for every version. With --tag it also
requires the tag to be "v" + that version, a non-empty dated section for it,
and the [Unreleased] link to compare from the tag, as a release needs all of
them.
"""

from __future__ import annotations

import argparse
import os
import re
import sys

import tomllib

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


def read(path: str) -> str:
    with open(os.path.join(ROOT, path), encoding="utf-8") as f:
        return f.read()


def versions() -> dict[str, str | None]:
    lock = tomllib.loads(read("Cargo.lock"))
    locked = {p["name"]: p["version"] for p in lock["package"]}
    fuzz_locked = {p["name"]: p["version"] for p in tomllib.loads(read("fuzz/Cargo.lock"))["package"]}
    capi = tomllib.loads(read("crates/esjson-capi/Cargo.toml"))
    init = re.search(r'^__version__ = "([^"]+)"', read("python/esjson/__init__.py"), re.MULTILINE)
    return {
        "Cargo.toml (workspace.package.version)": tomllib.loads(read("Cargo.toml"))["workspace"]["package"]["version"],
        "crates/esjson-capi/Cargo.toml (esjson-core dependency)": capi["dependencies"]["esjson-core"].get("version"),
        "Cargo.lock (esjson-core)": locked.get("esjson-core"),
        "Cargo.lock (esjson-capi)": locked.get("esjson-capi"),
        "pyproject.toml (project.version)": tomllib.loads(read("pyproject.toml"))["project"]["version"],
        "python/esjson/__init__.py (__version__)": init.group(1) if init else None,
        "fuzz/Cargo.lock (esjson-core)": fuzz_locked.get("esjson-core"),
        "fuzz/Cargo.lock (esjson-capi)": fuzz_locked.get("esjson-capi"),
        **readme_versions(),
    }


def readme_versions() -> dict[str, str | None]:
    """The versions README.md states: its status line and the esjson column
    of each compatibility table (regenerated with bench/compat_matrix.py)."""
    text = read("README.md")
    status = re.search(r"^> Status: .*\((\d+\.\d+\.\d+)\)", text, re.MULTILINE)
    found = {"README.md (status line)": status.group(1) if status else None}
    tables = re.findall(r"^\|[^\n]*\| esjson (\d+\.\d+\.\d+) \|", text, re.MULTILINE)
    if not tables:
        found["README.md (compatibility tables)"] = None
    for i, v in enumerate(tables, 1):
        found[f"README.md (compatibility table {i})"] = v
    return found


def changelog_problems(version: str) -> list[str]:
    """Structure of CHANGELOG.md: [Unreleased] first, the newest dated
    section for `version` (versions change only in release commits), a link
    reference for every section."""
    text = read("CHANGELOG.md")
    headings = re.findall(r"^## \[([^\]]+)\]( - \d{4}-\d{2}-\d{2})?\s*$", text, re.MULTILINE)
    problems = []
    if not headings or headings[0] != ("Unreleased", ""):
        problems.append("CHANGELOG.md: the first section must be '## [Unreleased]'")
    dated = [name for name, date in headings if date]
    if not dated or dated[0] != version:
        problems.append(f"CHANGELOG.md: the newest dated section is {dated[0] if dated else None!r}, not {version}")
    for name, _ in headings:
        if not re.search(rf"^\[{re.escape(name)}\]: https://", text, re.MULTILINE):
            problems.append(f"CHANGELOG.md: no link reference [{name}]: ...")
    return problems


def changelog_section(version: str) -> tuple[str | None, str | None]:
    """(heading, body) of the section of `version` in CHANGELOG.md."""
    text = read("CHANGELOG.md")
    m = re.search(rf"^## \[{re.escape(version)}\][^\n]*$", text, re.MULTILINE)
    if not m:
        return None, None
    rest = text[m.end() :]
    end = re.search(r"^## |^\[[^\]]+\]: ", rest, re.MULTILINE)
    return m.group(0), rest[: end.start() if end else len(rest)].strip()


def check(tag: str | None) -> int:
    found = versions()
    errors = [f"{where}: {v!r}" for where, v in found.items() if v is None]
    distinct = {v for v in found.values() if v is not None}
    if len(distinct) > 1:
        errors.append("versions differ:\n" + "\n".join(f"  {v:<10} {where}" for where, v in found.items()))
    version = next(iter(distinct)) if len(distinct) == 1 else None
    if version is not None:
        errors += changelog_problems(version)
    if tag is not None and version is not None:
        if tag != "v" + version:
            errors.append(f"tag {tag} does not match version {version}")
        heading, body = changelog_section(version)
        if heading is None or not re.fullmatch(rf"## \[{re.escape(version)}\] - \d{{4}}-\d{{2}}-\d{{2}}", heading):
            errors.append(f"CHANGELOG.md: no '## [{version}] - YYYY-MM-DD' section")
        elif not body:
            errors.append(f"CHANGELOG.md: the section of {version} is empty")
        unreleased = rf"^\[Unreleased\]: \S+/compare/{re.escape(tag)}\.\.\.HEAD$"
        if not re.search(unreleased, read("CHANGELOG.md"), re.MULTILINE):
            errors.append(f"CHANGELOG.md: the [Unreleased] link must compare {tag}...HEAD")
    for e in errors:
        print(e, file=sys.stderr)
    if not errors:
        print(f"version {version}" + (f", tag {tag}" if tag else "") + ": ok")
    return 1 if errors else 0


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    p = sub.add_parser("check", help="check that all version strings agree")
    p.add_argument("--tag", help="release tag, e.g. v0.1.0")
    p = sub.add_parser("notes", help="print the changelog section of a version")
    p.add_argument("version")
    args = ap.parse_args()
    if args.cmd == "check":
        return check(args.tag)
    _, body = changelog_section(args.version)
    if not body:
        print(f"CHANGELOG.md has no section for {args.version}", file=sys.stderr)
        return 1
    print(body)
    return 0


if __name__ == "__main__":
    sys.exit(main())
