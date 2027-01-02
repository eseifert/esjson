#!/usr/bin/env python3
"""Compare two versions of esjson over several code layouts.

The speed of the same code can differ by several percent between builds that
only place functions differently (micro-op cache, branch predictor and fetch
alignment effects; see docs/benchmarks.md). One build per version can
therefore show a change that is not there, or hide one. This script builds
each version several times with a different, random function order (lld's
``--shuffle-sections``) and compares the versions over all of these layouts.

    # build HEAD and the working tree, 5 layouts each (needs ld.lld)
    python bench/layouts.py build
    python bench/layouts.py build --revs 0f82d35,HEAD --seeds 1,2,3
    # measure them (needs perf; may run on another machine of the same
    # platform: copy the directory and run from a checkout there)
    python bench/layouts.py measure bench/layouts --cpu 5

``measure`` prints, per case and version, the median, minimum and maximum
cycles per call over the layouts and the median instruction count, and the
change of the second version against the first. Instruction counts hardly
depend on the layout; cycles do, so a cycle change smaller than the spread
between layouts is not a result.
"""

from __future__ import annotations

import argparse
import json
import os
import platform
import shutil
import statistics
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
sys.path.insert(0, HERE)

import datasets  # noqa: E402

WORKTREE = "WORKTREE"
# Representative cases: number-, string- and container-heavy documents, small
# documents (per-call overhead), both directions.
CASES = [
    "loads_str canada.json",
    "loads_bytes twitter.json",
    "loads_bytes records.json",
    "loads_str citm_catalog.json",
    "loads_str small.json",
    "dumps_str twitter.json",
    "dumps_str unicode.json",
    "dumps_bytes canada.json",
    "dumps_str citm_catalog.json",
    "dumps_str small.json",
]
# Bytes of JSON processed per measured run (about 1 s per run).
TARGET_BYTES = 150e6


def run(cmd: list[str], **kw) -> subprocess.CompletedProcess:
    # Fixed commands (git, cargo, perf, this script) with arguments from the
    # command line of the person running it.
    return subprocess.run(cmd, check=True, text=True, capture_output=True, **kw)  # noqa: S603


def rev_name(rev: str) -> str:
    if rev == WORKTREE:
        dirty = run(["git", "-C", ROOT, "status", "--porcelain", "--untracked-files=no"]).stdout.strip()
        head = run(["git", "-C", ROOT, "rev-parse", "--short", "HEAD"]).stdout.strip()
        return head + ("-dirty" if dirty else "")
    # The commit, also for annotated tags (whose own object has another hash).
    return run(["git", "-C", ROOT, "rev-parse", "--short", f"{rev}^{{commit}}"]).stdout.strip()


def build(args) -> int:
    if not shutil.which("ld.lld"):
        sys.exit("ld.lld not found: the layouts are made with lld's --shuffle-sections")
    revs = [r for r in args.revs.split(",") if r]
    seeds = [int(s) for s in args.seeds.split(",") if s]
    os.makedirs(args.out, exist_ok=True)
    manifest = {"platform": f"{platform.system()}-{platform.machine()}", "seeds": seeds, "versions": []}
    for rev in revs:
        name = rev_name(rev)
        with tempfile.TemporaryDirectory() as tmp:
            if rev == WORKTREE:
                src = ROOT
            else:
                src = os.path.join(tmp, "src")
                run(["git", "-C", ROOT, "worktree", "add", "--detach", src, rev])
            try:
                for seed in seeds:
                    # Rust puts every function into a section of its own; lld
                    # shuffles them with the seed (a new RUSTFLAGS value means
                    # a full release build each time).
                    env = dict(
                        os.environ,
                        CARGO_TARGET_DIR=os.path.join(tmp, "target"),
                        RUSTFLAGS=f"-C link-arg=-fuse-ld=lld -C link-arg=-Wl,--shuffle-sections=.text*={seed}",
                    )
                    print(f"building {name} layout {seed}", file=sys.stderr)
                    run(["cargo", "build", "--release", "--locked", "-p", "esjson-capi"], cwd=src, env=env)
                    shutil.copy(
                        os.path.join(tmp, "target", "release", "libesjson.so"),
                        os.path.join(args.out, f"{name}-{seed}.so"),
                    )
                # The version's own Python package: it must match the
                # library's ABI version, which may change between versions.
                shutil.copytree(os.path.join(src, "python", "esjson"),
                                os.path.join(args.out, f"{name}-python", "esjson"), dirs_exist_ok=True,
                                ignore=shutil.ignore_patterns("__pycache__", "*.so", "*.dylib", "*.dll"))
            finally:
                if rev != WORKTREE:
                    run(["git", "-C", ROOT, "worktree", "remove", "--force", src])
        manifest["versions"].append(name)
    manifest["rustc"] = run(["rustc", "--version"]).stdout.strip()
    with open(os.path.join(args.out, "manifest.json"), "w") as f:
        json.dump(manifest, f, indent=1)
    print(args.out)
    return 0


def loop(lib: str, op: str, dataset: str, n: int, python_dir: str = "", shift: int = 0) -> None:
    """The measured process: n calls on the same input (layout effects are
    compared, so caches inside the inputs do not matter here)."""
    # The input is made before esjson is imported, so that its objects have
    # the same addresses for every version in runs without address
    # randomization (bench/instructions.py): the encoder's key cache is
    # indexed by them. `shift` moves them, by objects of every small size.
    hold = [bytes(size) for size in range(1, 256, 8) for _ in range(37 * shift)]
    with open(datasets.ensure(verbose=False)[dataset], "rb") as f:
        raw = f.read()
    arg = raw.decode() if op == "loads_str" else raw if op == "loads_bytes" else json.loads(raw)
    del hold

    os.environ["ESJSON_LIBRARY"] = lib
    # The esjson package that goes with the library (the library checks the
    # package's ABI version).
    sys.path.insert(0, python_dir or os.path.join(ROOT, "python"))
    import esjson

    if not esjson.NATIVE:
        sys.exit(f"{lib} was not loaded")
    fn = esjson.loads if op.startswith("loads") else esjson.dumps if op == "dumps_str" else esjson.dumpb
    for _ in range(n):
        fn(arg)


def perf_counts(cmd: list[str], repeat: int) -> dict[str, float]:
    out = run(
        ["perf", "stat", "-x,", "-r", str(repeat), "-e", "instructions:u,cycles:u", *cmd],
        env=dict(os.environ, LC_ALL="C"),
    ).stderr
    counts = {}
    for line in out.splitlines():
        fields = line.split(",")
        if len(fields) > 2 and fields[2] in ("instructions:u", "cycles:u") and fields[0].replace(".", "").isdigit():
            counts[fields[2].split(":")[0]] = float(fields[0])
    return counts


def measure(args) -> int:
    with open(os.path.join(args.dir, "manifest.json")) as f:
        manifest = json.load(f)
    versions, seeds = manifest["versions"], manifest["seeds"]
    cases = [c.split() for c in (args.cases.split(";") if args.cases else CASES)]
    sizes = {d: os.path.getsize(p) for d, p in datasets.ensure(verbose=False).items()}
    pin = ["taskset", "-c", str(args.cpu)] if args.cpu is not None else []
    results = []
    for op, ds in cases:
        n = max(1, int(TARGET_BYTES / sizes[ds]))
        per = {v: {"cycles": [], "instructions": []} for v in versions}
        # Interleaved: layout by layout, each version in turn.
        for seed in seeds:
            for v in versions:
                lib = os.path.join(os.path.abspath(args.dir), f"{v}-{seed}.so")
                pkg = os.path.join(os.path.abspath(args.dir), f"{v}-python")
                # (Older directories have no package: this checkout's.)
                extra = ["--python-dir", pkg] if os.path.isdir(pkg) else []

                cmd = pin + [sys.executable, os.path.abspath(__file__), "loop", lib, op, ds]
                c = perf_counts([*cmd, str(n), *extra], args.repeat)
                # The same process without the calls (interpreter start-up,
                # imports, reading and checking the input), subtracted: it
                # was up to 40% of the counts per call (citm_catalog).
                c0 = perf_counts([*cmd, "0", *extra], args.repeat)
                per[v]["cycles"].append((c["cycles"] - c0["cycles"]) / n)
                per[v]["instructions"].append((c["instructions"] - c0["instructions"]) / n)
        results.append({"op": op, "dataset": ds, "calls": n, "versions": per})
        print_case(op, ds, versions, per)
    out = os.path.join(args.dir, f"measure-{platform.node()}.json")
    with open(out, "w") as f:
        json.dump({"cpu": cpu_model(), "seeds": seeds, "results": results}, f, indent=1)
    print(out)
    return 0


def print_case(op: str, ds: str, versions: list[str], per: dict) -> None:
    base = None
    for v in versions:
        cyc, ins = per[v]["cycles"], statistics.median(per[v]["instructions"])
        med = statistics.median(cyc)
        line = (
            f"{op:12} {ds:18} {v:16} cycles {med:14,.0f} ({min(cyc):,.0f}–{max(cyc):,.0f}, "
            f"spread {100 * (max(cyc) / min(cyc) - 1):4.1f}%)  instructions {ins:14,.0f}"
        )
        if base is None:
            base = (med, ins)
        else:
            change_cyc, change_ins = 100 * (med / base[0] - 1), 100 * (ins / base[1] - 1)
            line += f"  change: cycles {change_cyc:+5.1f}%, instructions {change_ins:+5.1f}%"
        print(line)


def cpu_model() -> str:
    try:
        with open("/proc/cpuinfo") as f:
            for line in f:
                if line.startswith("model name"):
                    return line.split(":", 1)[1].strip()
    except OSError:
        pass
    return platform.processor() or "?"


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    b = sub.add_parser("build", help="build each version in several layouts")
    b.add_argument(
        "--revs",
        default=f"HEAD,{WORKTREE}",
        help=f"commits to compare, first is the base ({WORKTREE}: the working tree)",
    )
    b.add_argument("--seeds", default="1,2,3,4,5", help="one layout per seed")
    b.add_argument("--out", default=os.path.join(HERE, "layouts"))
    m = sub.add_parser("measure", help="measure the layouts of each version")
    m.add_argument("dir")
    m.add_argument("--cases", default="", help='e.g. "loads_str canada.json;dumps_str twitter.json"')
    m.add_argument("--cpu", type=int, default=None, help="pin to this CPU (taskset)")
    m.add_argument("--repeat", type=int, default=3, help="perf stat repetitions per layout")
    lp = sub.add_parser("loop")
    lp.add_argument("lib")
    lp.add_argument("op")
    lp.add_argument("dataset")
    lp.add_argument("n", type=int)
    lp.add_argument("--python-dir", default="", help="esjson package matching the library (default: this checkout's)")
    lp.add_argument("--shift", type=int, default=0, help="move the input's objects in memory")
    args = ap.parse_args()
    if args.cmd == "build":
        return build(args)
    if args.cmd == "measure":
        return measure(args)
    loop(args.lib, args.op, args.dataset, args.n, args.python_dir, args.shift)
    return 0


if __name__ == "__main__":
    sys.exit(main())
