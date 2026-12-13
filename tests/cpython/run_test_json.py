#!/usr/bin/env python3
"""Run CPython's own ``test_json`` suite against esjson.

Downloads ``Lib/test/support`` and ``Lib/test/test_json`` from the CPython tag matching the running interpreter (cached under ``.cache/``), rewires the suite's ``CTest`` base class so that ``self.json``/``self.loads``/``self.dumps`` are esjson, and runs it with unittest. The ``PyTest`` variants keep testing the pure-Python stdlib implementation.

Usage: python tests/cpython/run_test_json.py [-v] [--tag v3.14.10] [unittest args...]
"""

from __future__ import annotations

import argparse
import io
import os
import shutil
import subprocess
import sys
import tarfile
import urllib.request

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
CACHE = os.path.join(ROOT, ".cache")

PATCH_OLD = "cjson = import_helper.import_fresh_module('json', fresh=['_json'])"
PATCH_NEW = (
    "import esjson as cjson  # patched by tests/cpython/run_test_json.py\n"
    "assert cjson.NATIVE, cjson._native.load_error"
)


def fetch(tag: str) -> str:
    dest = os.path.join(CACHE, f"cpython-{tag}")
    if os.path.isdir(os.path.join(dest, "test", "test_json")):
        return dest
    url = f"https://codeload.github.com/python/cpython/tar.gz/refs/tags/{tag}"
    print(f"downloading {url}", file=sys.stderr)
    with urllib.request.urlopen(url, timeout=300) as r:
        data = r.read()
    tmp = dest + ".tmp"
    shutil.rmtree(tmp, ignore_errors=True)
    os.makedirs(os.path.join(tmp, "test"))
    with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as tf:
        for m in tf.getmembers():
            parts = m.name.split("/", 1)
            if len(parts) != 2 or not parts[1].startswith("Lib/test/"):
                continue
            rel = parts[1][len("Lib/test/"):]
            if not (rel.startswith(("support/", "test_json/")) or rel == "__init__.py") or not m.isfile():
                continue
            target = os.path.realpath(os.path.join(tmp, "test", rel))
            if not target.startswith(os.path.realpath(tmp) + os.sep):  # no path traversal
                continue
            os.makedirs(os.path.dirname(target), exist_ok=True)
            src = tf.extractfile(m)
            if src is not None:
                with open(target, "wb") as f:
                    f.write(src.read())
    os.replace(tmp, dest)
    return dest


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--tag", default="v{}.{}.{}".format(*sys.version_info[:3]))
    args, rest = ap.parse_known_args()

    src = fetch(args.tag)
    work = os.path.join(CACHE, f"run-{args.tag}")
    shutil.rmtree(work, ignore_errors=True)
    shutil.copytree(src, work)
    init = os.path.join(work, "test", "test_json", "__init__.py")
    with open(init, encoding="utf-8") as f:
        text = f.read()
    if PATCH_OLD not in text:
        print("unexpected test_json/__init__.py layout; cannot patch", file=sys.stderr)
        return 2
    with open(init, "w", encoding="utf-8") as f:
        f.write(text.replace(PATCH_OLD, PATCH_NEW))

    env = dict(os.environ)
    # ESJSON_TEST_INSTALLED=1: test the installed package instead of python/.
    paths = [work] if os.environ.get("ESJSON_TEST_INSTALLED") else [work, os.path.join(ROOT, "python")]
    env["PYTHONPATH"] = os.pathsep.join(paths)
    cmd = [sys.executable, "-m", "unittest", "test.test_json", *rest]
    return subprocess.call(cmd, cwd=work, env=env)


if __name__ == "__main__":
    sys.exit(main())
