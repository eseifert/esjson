#!/usr/bin/env python3
"""Drop-in compatibility matrix: calls each library through the *stdlib*
``json`` API (``loads``/``dumps`` with stdlib keyword arguments) and checks
the result against the standard library itself.

    python bench/compat_matrix.py            # Markdown table on stdout
    python bench/compat_matrix.py --summary  # one row: checks passed per library
    python bench/compat_matrix.py --check    # esjson must pass every check (exit 1 otherwise)

With ``ESJSON_TEST_INSTALLED=1`` the installed esjson is checked instead of
the source tree (the release workflow does this for every wheel).

A library passes a check only if it accepts the call and produces exactly
what ``json`` produces (same output string, same Python objects, same
exception type).
"""

from __future__ import annotations

import decimal
import importlib
import importlib.metadata as md
import json
import math
import os
import sys
from collections import OrderedDict

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
if not os.environ.get("ESJSON_TEST_INSTALLED"):
    sys.path.insert(0, os.path.join(ROOT, "python"))

LIBS = {
    "json": "json",
    "esjson": "esjson",
    "orjson": "orjson",
    "ujson": "ujson",
    "simplejson": "simplejson",
    "rapidjson": "rapidjson",
    "fastsimdjson": "fastsimdjson",
    "ssrjson": "ssrjson",
    "yyjson": "yyjson",
    "pysimdjson": "simdjson",
    "pyrjson": "rjson",
    "yjson": "yjson",
}

SAMPLE = {"name": "esjson é€😀", "n": [1, -2, 3.5, 1e16, 0.1, 12345678901234], "ok": True, "none": None,
          "nested": {"b": [], "a": {}}, "esc": "q\"\\/\n\t\x01"}


class Point:
    def __init__(self, x):
        self.x = x


def default(o):
    if isinstance(o, Point):
        return {"x": o.x}
    raise TypeError(repr(o))


class Enc(json.JSONEncoder):
    def default(self, o):
        return default(o)


def same(a, b):
    if type(a) is not type(b):
        return False
    if isinstance(a, float):
        return (math.isnan(a) and math.isnan(b)) or a == b
    if isinstance(a, dict):
        return list(a) == list(b) and all(same(a[k], b[k]) for k in a)
    if isinstance(a, (list, tuple)):
        return len(a) == len(b) and all(same(x, y) for x, y in zip(a, b))
    return a == b


def outcome(fn):
    try:
        return ("ok", fn())
    except Exception as e:  # noqa: BLE001
        return ("err", type(e))


CHECKS = [
    ("`dumps()` output identical", lambda m: m.dumps(SAMPLE)),
    ("`indent=2`", lambda m: m.dumps(SAMPLE, indent=2)),
    ("`sort_keys=True`", lambda m: m.dumps(SAMPLE, sort_keys=True)),
    ("`ensure_ascii=False`", lambda m: m.dumps(SAMPLE, ensure_ascii=False)),
    ("`separators=(',', ':')`", lambda m: m.dumps(SAMPLE, separators=(",", ":"))),
    ("`default=`", lambda m: m.dumps({"p": Point(1)}, default=default)),
    ("`cls=` (JSONEncoder subclass)", lambda m: m.dumps({"p": Point(1)}, cls=Enc)),
    ("non-str keys (`{1: 2}`)", lambda m: m.dumps({1: 2, 2.5: 3, None: 4})),
    ("NaN/Infinity output", lambda m: m.dumps([float("nan"), float("inf")])),
    ("`allow_nan=False` raises ValueError", lambda m: m.dumps([float("nan")], allow_nan=False)),
    ("unsupported type raises TypeError", lambda m: m.dumps(object())),
    ("`loads()` result identical", lambda m: m.loads(json.dumps(SAMPLE))),
    ("`loads(bytes)`", lambda m: m.loads(json.dumps(SAMPLE).encode())),
    ("`loads` big int (> 64 bit)", lambda m: m.loads("[123456789012345678901234567890]")),
    ("`loads` NaN/Infinity", lambda m: m.loads("[NaN, -Infinity]")),
    ("`object_hook=`", lambda m: m.loads('{"a": {"b": 1}}', object_hook=lambda d: sorted(d))),
    ("`object_pairs_hook=`", lambda m: m.loads('{"b": 1, "a": 2}', object_pairs_hook=OrderedDict)),
    ("`parse_float=Decimal`", lambda m: m.loads("[1.10]", parse_float=decimal.Decimal)),
    ("`parse_int=`", lambda m: m.loads("[7]", parse_int=float)),
    ("invalid input raises `json.JSONDecodeError`", lambda m: m.loads("[1,]")),
    ("lone surrogate `\"\\ud800\"`", lambda m: m.loads('"\\ud800"')),
]


def run(lib_mod):
    m = importlib.import_module(lib_mod)
    row = []
    for _, fn in CHECKS:
        exp = outcome(lambda: fn(json))
        act = outcome(lambda: fn(m))
        if exp[0] == "ok":
            ok = act[0] == "ok" and same(exp[1], act[1])
        else:
            # The exception must be catchable like the stdlib's.
            ok = act[0] == "err" and issubclass(act[1], exp[1])
        row.append(ok)
    return row


def version(name, mod):
    if name == "json":
        return f"{sys.version_info.major}.{sys.version_info.minor}"
    if name == "esjson":
        return importlib.import_module(mod).__version__
    return md.version({"rapidjson": "python-rapidjson"}.get(name, name))


def check_esjson():
    """Exit status 1 unless esjson (native) passes every check."""
    esjson = importlib.import_module("esjson")
    row = run("esjson")
    failed = [label for (label, _), ok in zip(CHECKS, row, strict=True) if not ok]
    print(f"esjson {esjson.__version__} from {os.path.dirname(esjson.__file__)}, native: {esjson.NATIVE}")
    print(f"{sum(row)}/{len(CHECKS)} checks passed" + "".join(f"\n  failed: {label}" for label in failed))
    return 0 if esjson.NATIVE and not failed else 1


def main():
    args = sys.argv[1:]
    if "--check" in args:
        return check_esjson()
    rows = {}
    versions = {}
    for name, mod in LIBS.items():
        try:
            rows[name] = run(mod)
            versions[name] = version(name, mod)
        except ImportError:
            continue
    names = list(rows)
    if "--summary" in args:
        # One row, libraries sorted by the number of checks passed.
        names.sort(key=lambda n: (n not in ("json", "esjson"), -sum(rows[n])))
        print("| | " + " | ".join(f"{n} {versions[n]}" for n in names) + " |")
        print("|---|" + "---:|" * len(names))
        cells = [f"{sum(rows[n])}/{len(CHECKS)}" for n in names]
        cells = [f"**{c}**" if n == "esjson" else c for n, c in zip(names, cells, strict=True)]
        print("| stdlib checks passed | " + " | ".join(cells) + " |")
        return 0
    print("| check | " + " | ".join(f"{n} {versions[n]}" for n in names) + " |")
    print("|---|" + "---|" * len(names))
    for i, (label, _) in enumerate(CHECKS):
        print(f"| {label} | " + " | ".join("✅" if rows[n][i] else "❌" for n in names) + " |")
    print("| **passed** | " + " | ".join(f"**{sum(rows[n])}/{len(CHECKS)}**" for n in names) + " |")
    return 0


if __name__ == "__main__":
    sys.exit(main())
