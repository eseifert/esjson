#!/usr/bin/env python3
"""Compare the instruction counts of two esjson builds (Cachegrind).

Instruction counts under Valgrind's Cachegrind are exact and do not depend on
the machine, its load or the code layout, so they show whether a change adds
work even on shared CI runners. They cannot show effects of caches, the
branch predictor or the micro-op cache: for those, use bench/layouts.py on
real hardware (docs/benchmarks.md).

    python bench/instructions.py BASE.so HEAD.so
    python bench/instructions.py BASE.so HEAD.so --base-python ../base/python --threshold 2

For each case, both libraries run the same calls under
``valgrind --tool=cachegrind --cache-sim=no``, once with N calls and once with
none; the difference divided by N is the count per call (interpreter start-up,
imports and loading the dataset cancel out). Hash randomization is fixed
(PYTHONHASHSEED=0) and no .pyc files are written, so that the counts repeat
exactly. The exit status is 1 if
any case needs more than ``--threshold`` percent more instructions than the
base.
"""

from __future__ import annotations

import argparse
import os
import re
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)

import datasets  # noqa: E402
from layouts import CASES  # noqa: E402

# Bytes of JSON per counted run: enough calls to dwarf the noise of one call,
# few enough for Valgrind (about 50 times slower than native).
TARGET_BYTES = 5e6


def instructions(lib: str, python_dir: str, op: str, dataset: str, n: int) -> int:
    cmd = [
        "valgrind",
        "--tool=cachegrind",
        "--cache-sim=no",
        "--cachegrind-out-file=/dev/null",
        sys.executable,
        os.path.join(HERE, "layouts.py"),
        "loop",
        lib,
        op,
        dataset,
        str(n),
    ]
    if python_dir:
        cmd += ["--python-dir", python_dir]
    # Fixed hash seed; no .pyc files written, so that a first run that
    # compiles the package costs the same as every other.
    env = dict(os.environ, PYTHONHASHSEED="0", PYTHONDONTWRITEBYTECODE="1", LC_ALL="C")
    # Fixed command (valgrind and this checkout's script) with library paths
    # from the command line.
    r = subprocess.run(cmd, capture_output=True, text=True, env=env, check=False)  # noqa: S603
    m = re.search(r"I\s+refs:\s+([\d,]+)", r.stderr)
    if r.returncode != 0 or not m:
        sys.exit(f"cachegrind failed for {lib} {op} {dataset}:\n{r.stderr[-2000:]}")
    return int(m.group(1).replace(",", ""))


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("base", help="library of the base version")
    ap.add_argument("head", help="library of the version to check")
    ap.add_argument("--base-python", default="", help="esjson package of the base version (default: this checkout's)")
    ap.add_argument(
        "--head-python", default="", help="esjson package of the checked version (default: this checkout's)"
    )
    ap.add_argument("--cases", default="", help='e.g. "loads_str canada.json;dumps_str twitter.json"')
    ap.add_argument("--threshold", type=float, default=2.0, help="largest accepted increase in percent")
    ap.add_argument("--summary", default="", help="append a Markdown table to this file (e.g. $GITHUB_STEP_SUMMARY)")
    args = ap.parse_args()

    cases = [c.split() for c in (args.cases.split(";") if args.cases else CASES)]
    sizes = {d: os.path.getsize(p) for d, p in datasets.ensure(verbose=False).items()}
    libs = ((args.base, args.base_python), (args.head, args.head_python))
    for lib, py in libs:  # warm-up, not counted
        instructions(lib, py, cases[0][0], cases[0][1], 0)
    rows, worse = [], []
    for op, ds in cases:
        n = max(1, int(TARGET_BYTES / sizes[ds]))
        per_call = []
        for lib, py in libs:
            total = instructions(lib, py, op, ds, n) - instructions(lib, py, op, ds, 0)
            per_call.append(total / n)
        change = 100 * (per_call[1] / per_call[0] - 1)
        rows.append((op, ds, per_call[0], per_call[1], change))
        print(f"{op:12} {ds:18} base {per_call[0]:14,.0f}  head {per_call[1]:14,.0f}  {change:+6.2f}%", flush=True)
        if change > args.threshold:
            worse.append(f"{op} {ds}")

    table = ["| operation | dataset | base | head | change |", "|---|---|---:|---:|---:|"]
    table += [f"| `{op}` | {ds} | {b:,.0f} | {h:,.0f} | {c:+.2f}% |" for op, ds, b, h, c in rows]
    verdict = (
        f"More than {args.threshold}% more instructions: {', '.join(worse)}."
        if worse
        else f"No case needs more than {args.threshold}% more instructions."
    )
    if args.summary:
        with open(args.summary, "a") as f:
            f.write("### Instructions per call (Cachegrind)\n\n" + "\n".join(table) + f"\n\n{verdict}\n")
    print(verdict)
    return 1 if worse else 0


if __name__ == "__main__":
    sys.exit(main())
