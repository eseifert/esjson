#!/usr/bin/env python3
"""Reproducible throughput and memory benchmark for Python JSON libraries.

Every (library, operation, dataset) case runs in ``--processes`` fresh
interpreters (default 3) so that measurements cannot influence each other and
effects of one process' memory layout (address randomization, heap state)
average out. The libraries take turns: per dataset and operation, each round
starts one process per library, in an order that rotates from round to round,
so slow drift (temperature, background load) spreads over all of them. Each
worker process

1. measures **peak memory** before anything else touches the library: the
   increase of the process' peak RSS (VmHWM, reset through
   ``/proc/self/clear_refs``) during the first call, and the RSS still held
   afterwards (the result);
2. checks the result for equivalence with the standard library;
3. measures **throughput**: calibrates the loop count to >= ``--min-time``
   seconds per sample, then takes ``--samples`` samples (default 5) and
   reports their median time per call. A case's result is the median of its
   processes' medians (min and spread are kept), and MB/s of JSON text. By default
   every timed call gets fresh input objects (``dumps``: newly built objects;
   ``loads(str)``: new str objects), so caches that libraries keep inside the
   caller's objects cannot flatter repeated calls; ``--warm`` reuses one input.

Results are written as JSON (raw data + environment description) and as a
Markdown report under ``bench/results/``.

    python bench/run.py                      # everything
    python bench/run.py --libs esjson,orjson --datasets canada.json --ops loads_str
    python bench/run.py --cpu 3              # pin the workers to CPU 3

See docs/benchmarks.md for the methodology and how to reproduce published
numbers.
"""

from __future__ import annotations

import argparse
import datetime as _dt
import gc
import importlib
import importlib.metadata as md
import json
import math
import os
import platform
import statistics
import subprocess
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
sys.path.insert(0, HERE)

import datasets  # noqa: E402

# --------------------------------------------------------------------------
# Library adapters
# --------------------------------------------------------------------------
# op names:
#   loads_str   parse a str          -> Python objects
#   loads_bytes parse UTF-8 bytes    -> Python objects
#   dumps_str   serialize            -> str   (what json.dumps returns)
#   dumps_bytes serialize            -> bytes (what orjson/msgspec return)
# Each adapter returns a callable or None if the library lacks the op.


def _esjson(name):
    sys.path.insert(0, os.path.join(ROOT, "python"))
    m = importlib.import_module("esjson")
    if not m.NATIVE:
        raise RuntimeError(f"esjson native backend unavailable: {m._native.load_error}")
    return m


class _ascii_false:
    """`f(x, ensure_ascii=False)`: the worker's loops call `f` directly with
    the keyword (``call``), as a program would."""

    def __init__(self, f):
        self.f = f

    def __call__(self, x):
        return self.f(x, ensure_ascii=False)


def adapter(lib: str, op: str):
    if lib == "json":
        m = importlib.import_module("json")
        return {"loads_str": m.loads, "loads_bytes": m.loads, "dumps_str": m.dumps,
                "dumps_bytes": lambda o: m.dumps(o).encode()}.get(op)
    if lib == "esjson":
        m = _esjson(lib)
        return {"loads_str": m.loads, "loads_bytes": m.loads, "dumps_str": m.dumps, "dumps_bytes": m.dumpb}.get(op)
    if lib == "esjson-utf8":  # ensure_ascii=False: same output contract as orjson & co.
        m = _esjson(lib)
        f = {"dumps_str": m.dumps, "dumps_bytes": m.dumpb}.get(op)
        # Called with the keyword argument directly (see `_ascii_false`), not
        # through a Python function, whose call would be measured too.
        return f and _ascii_false(f)
    if lib == "orjson":
        m = importlib.import_module("orjson")
        return {"loads_str": m.loads, "loads_bytes": m.loads, "dumps_bytes": m.dumps}.get(op)
    if lib == "msgspec":
        m = importlib.import_module("msgspec.json")
        dec, enc = m.Decoder(), m.Encoder()
        return {"loads_str": dec.decode, "loads_bytes": dec.decode, "dumps_bytes": enc.encode}.get(op)
    if lib == "ujson":
        m = importlib.import_module("ujson")
        return {"loads_str": m.loads, "loads_bytes": m.loads, "dumps_str": m.dumps}.get(op)
    if lib == "simplejson":
        m = importlib.import_module("simplejson")
        return {"loads_str": m.loads, "loads_bytes": m.loads, "dumps_str": m.dumps}.get(op)
    if lib == "rapidjson":
        m = importlib.import_module("rapidjson")
        return {"loads_str": m.loads, "loads_bytes": m.loads, "dumps_str": m.dumps}.get(op)
    if lib == "pysimdjson":
        m = importlib.import_module("simdjson")
        return {"loads_str": m.loads, "loads_bytes": m.loads}.get(op)
    if lib == "fastsimdjson":
        m = importlib.import_module("fastsimdjson")
        return {"loads_str": m.loads, "loads_bytes": m.loads, "dumps_str": m.dumps, "dumps_bytes": m.dumpb}.get(op)
    if lib == "ssrjson":
        m = importlib.import_module("ssrjson")
        return {"loads_str": m.loads, "loads_bytes": m.loads, "dumps_str": m.dumps,
                "dumps_bytes": m.dumps_to_bytes}.get(op)
    if lib == "yyjson":
        m = importlib.import_module("yyjson")
        return {"loads_str": m.loads, "loads_bytes": m.loads, "dumps_str": m.dumps}.get(op)
    if lib == "pyrjson":  # imported as rjson
        m = importlib.import_module("rjson")
        return {"loads_str": m.loads, "loads_bytes": m.loads, "dumps_str": m.dumps_str,
                "dumps_bytes": m.dumps}.get(op)
    if lib == "yjson":
        m = importlib.import_module("yjson")
        return {"loads_str": m.loads, "loads_bytes": m.loads, "dumps_bytes": m.dumps}.get(op)
    raise KeyError(lib)


LIBS = ["json", "esjson", "esjson-utf8", "orjson", "msgspec", "ujson", "simplejson", "rapidjson",
        "pysimdjson", "fastsimdjson", "ssrjson", "yyjson", "pyrjson", "yjson"]
DIST = {"json": None, "esjson": None, "esjson-utf8": None, "rapidjson": "python-rapidjson",
        "pysimdjson": "pysimdjson"}
OPS = ["loads_str", "loads_bytes", "dumps_str", "dumps_bytes"]
# How reports name the variants that are not separate libraries: esjson-utf8
# is esjson itself, called with ensure_ascii=False (the output convention of
# orjson & co.).
LABELS = {"esjson-utf8": "esjson (ensure_ascii=False)"}


def label(lib: str) -> str:
    return LABELS.get(lib, lib)


def lib_version(lib: str) -> str:
    if lib in ("json",):
        return platform.python_version()
    if lib.startswith("esjson"):
        sys.path.insert(0, os.path.join(ROOT, "python"))
        return importlib.import_module("esjson").__version__ + "+" + git_rev()
    try:
        return md.version(DIST.get(lib) or lib)
    except md.PackageNotFoundError:
        return "?"


# --------------------------------------------------------------------------
# Worker
# --------------------------------------------------------------------------

def _status_kb(field: str) -> int:
    with open("/proc/self/status") as f:
        for line in f:
            if line.startswith(field + ":"):
                return int(line.split()[1])
    return 0


def governors() -> str:
    """Governor of every CPU, condensed (e.g. "performance" or
    "ondemand: 0-7, performance: 8-15")."""
    by_gov: dict[str, list[int]] = {}
    for cpu in range(os.cpu_count() or 1):
        try:
            with open(f"/sys/devices/system/cpu/cpu{cpu}/cpufreq/scaling_governor") as f:
                by_gov.setdefault(f.read().strip(), []).append(cpu)
        except OSError:
            continue
    if not by_gov:
        return "?"
    if len(by_gov) == 1:
        return next(iter(by_gov))
    return ", ".join(f"{g}: {','.join(map(str, cpus))}" for g, cpus in sorted(by_gov.items()))


def boost_state() -> str:
    """CPU boost/turbo: "on", "off" or "?" (unknown driver)."""
    for path, on_value in (("/sys/devices/system/cpu/cpufreq/boost", "1"),
                           ("/sys/devices/system/cpu/intel_pstate/no_turbo", "0")):
        try:
            with open(path) as f:
                return "on" if f.read().strip() == on_value else "off"
        except OSError:
            continue
    return "?"


def _own_governor() -> str:
    try:
        cpu = min(os.sched_getaffinity(0))
        with open(f"/sys/devices/system/cpu/cpu{cpu}/cpufreq/scaling_governor") as f:
            return f.read().strip()
    except (OSError, AttributeError, ValueError):
        return "?"


def _reset_peak() -> bool:
    try:
        with open("/proc/self/clear_refs", "w") as f:
            f.write("5")
        return True
    except OSError:
        return False


def _equivalent(a, b) -> bool:
    if type(a) is not type(b):
        return False
    if isinstance(a, float):
        return (math.isnan(a) and math.isnan(b)) or a == b
    if isinstance(a, dict):
        return a.keys() == b.keys() and all(_equivalent(a[k], b[k]) for k in a)
    if isinstance(a, list):
        return len(a) == len(b) and all(_equivalent(x, y) for x, y in zip(a, b))
    return a == b


FRESH_BUDGET = 256 * 1024 * 1024


def worker(lib: str, op: str, dataset: str, samples: int, min_time: float, fresh: bool = True) -> dict:
    path = datasets.ensure(verbose=False)[dataset]
    with open(path, "rb") as f:
        raw = f.read()
    text = raw.decode("utf-8")
    fn = adapter(lib, op)
    if fn is None:
        return {"skipped": True}
    if op.startswith("loads"):
        arg = text if op == "loads_str" else raw
        reference = None
    else:
        arg = reference = json.loads(text)

    # Memory first, while this process has not called the library yet: the
    # increase of the peak RSS during one call (result + temporary buffers),
    # and the RSS still held afterwards (the result).
    gc.collect()
    mem = {}
    out = None
    if _reset_peak():
        base = _status_kb("VmRSS")
        try:
            out = fn(arg)
        except Exception as e:  # noqa: BLE001
            return {"error": f"{type(e).__name__}: {e}"[:200]}
        peak = _status_kb("VmHWM")
        after = _status_kb("VmRSS")
        mem = {"peak_kb": max(0, peak - base), "retained_kb": max(0, after - base)}

    # Correctness: compare with the stdlib.
    note = ""
    try:
        if out is None:
            out = fn(arg)
        if reference is None:
            reference = json.loads(text)
        if op.startswith("loads"):
            ok = _equivalent(out, reference)
        else:
            ok = _equivalent(json.loads(out), reference)
            if lib == "esjson" and op == "dumps_str":
                ok = ok and out == json.dumps(reference)
        if not ok:
            note = "output differs from json"
        del out
    except Exception as e:  # noqa: BLE001
        return {"error": f"{type(e).__name__}: {e}"[:200]}
    gc.collect()

    # Throughput. Calibrate the number of calls per sample on one input.
    loops = 1
    while True:
        t0 = time.perf_counter()
        if isinstance(fn, _ascii_false):
            f = fn.f
            for _ in range(loops):
                f(arg, ensure_ascii=False)
        else:
            for _ in range(loops):
                fn(arg)
        dt = time.perf_counter() - t0
        if dt >= min_time:
            break
        loops = max(loops * 2, int(loops * min_time / max(dt, 1e-9) * 1.1))
    # Fresh inputs (default): every timed call gets objects/strings that no
    # library has seen yet, like serializing data once in a real program.
    # Otherwise libraries that cache data inside the caller's objects (e.g. a
    # UTF-8 copy of each str) would be measured on their cache, not on the
    # work. Bounded by a memory budget (about 8 bytes of Python objects per
    # byte of JSON).
    if fresh and op != "loads_bytes":
        loops = max(1, min(loops, FRESH_BUDGET // (8 * len(raw) + 1)))

        def make_inputs():
            if op == "loads_str":
                return [raw.decode("utf-8") for _ in range(loops)]
            return [json.loads(text) for _ in range(loops)]
    else:
        def make_inputs():
            return [arg] * loops
    times: list[float] = []
    for _ in range(samples):
        inputs = make_inputs()
        gc.collect()
        t0 = time.perf_counter()
        if isinstance(fn, _ascii_false):
            f = fn.f
            for x in inputs:
                f(x, ensure_ascii=False)
        else:
            for x in inputs:
                fn(x)
        times.append((time.perf_counter() - t0) / loops)
        del inputs
    med = statistics.median(times)
    return {
        "bytes": len(raw),
        "loops": loops,
        "median_s": med,
        "min_s": min(times),
        "stdev_s": statistics.stdev(times) if len(times) > 1 else 0.0,
        "samples_s": times,
        "mb_s": len(raw) / med / 1e6,
        "note": note,
        "fresh": fresh and op != "loads_bytes",
        "governor": _own_governor(),
        **mem,
    }


# --------------------------------------------------------------------------
# Driver
# --------------------------------------------------------------------------

def git_rev() -> str:
    try:
        r = subprocess.run(["git", "-C", ROOT, "rev-parse", "--short", "HEAD"], capture_output=True, text=True, timeout=10)
        rev = r.stdout.strip() or "nogit"
        # Only changes to tracked files make the measured code differ from
        # the commit; untracked files (logs, results) do not.
        dirty = subprocess.run(["git", "-C", ROOT, "status", "--porcelain", "--untracked-files=no"],
                               capture_output=True, text=True, timeout=10)
        return rev + ("-dirty" if dirty.stdout.strip() else "")
    except (OSError, subprocess.SubprocessError):
        return "nogit"


def platform_summary() -> str:
    """Operating system, architecture and C library, e.g. "Linux x86_64, glibc 2.43"."""
    libc, version = platform.libc_ver()
    return f"{platform.system()} {platform.machine()}" + (f", {libc} {version}" if libc else "")


def environment() -> dict:
    cpu = "?"
    try:
        with open("/proc/cpuinfo") as f:
            for line in f:
                if line.startswith("model name"):
                    cpu = line.split(":", 1)[1].strip()
                    break
    except OSError:
        pass
    try:
        rustc = subprocess.run(["rustc", "--version"], capture_output=True, text=True, timeout=10).stdout.strip()
    except OSError:
        rustc = "?"
    return {
        "date": _dt.datetime.now(_dt.timezone.utc).isoformat(timespec="seconds"),
        # Only what matters for the numbers: no paths, host names, kernel or
        # distribution details of the machine that ran them.
        "python": f"{platform.python_implementation()} {platform.python_version()}",
        "gil_disabled": bool(__import__("sysconfig").get_config_var("Py_GIL_DISABLED")),
        "platform": platform_summary(),
        "cpu": cpu,
        "cpu_count": os.cpu_count(),
        "governor": governors(),
        "boost": boost_state(),
        "rustc": rustc,
        "esjson_git": git_rev(),
    }


def run_case(lib, op, ds, args) -> dict:
    cmd = [sys.executable, os.path.abspath(__file__), "--worker", lib, op, ds,
           "--samples", str(args.samples), "--min-time", str(args.min_time)] + (["--warm"] if args.warm else [])
    if args.cpu is not None:
        cmd = ["taskset", "-c", str(args.cpu)] + cmd
    r = subprocess.run(cmd, capture_output=True, text=True, timeout=1800)
    if r.returncode != 0:
        return {"error": (r.stderr.strip().splitlines() or ["?"])[-1][:200]}
    return json.loads(r.stdout)


def combine(runs: list[dict]) -> dict:
    """One case's result from its worker processes: the median of their
    medians (robust against one unlucky process), the smallest sample, the
    spread of all samples, and the median memory figures. The per-process
    medians stay in the result."""
    for r in runs:
        if "error" in r or r.get("skipped"):
            return r
    meds = [r["median_s"] for r in runs]
    samples = [t for r in runs for t in r.get("samples_s", [r["median_s"]])]
    med = statistics.median(meds)
    out = {
        "bytes": runs[0]["bytes"],
        "loops": runs[0]["loops"],
        "processes": len(runs),
        "median_s": med,
        "min_s": min(r["min_s"] for r in runs),
        "stdev_s": statistics.stdev(samples) if len(samples) > 1 else 0.0,
        "process_medians_s": meds,
        "mb_s": runs[0]["bytes"] / med / 1e6,
        "note": next((r["note"] for r in runs if r.get("note")), ""),
        "fresh": runs[0]["fresh"],
        "governor": ",".join(sorted({r.get("governor", "?") for r in runs})),
    }
    for field in ("peak_kb", "retained_kb"):
        values = [r[field] for r in runs if field in r]
        if values:
            out[field] = statistics.median(values)
    return out


def markdown(results: list[dict], env: dict, versions: dict) -> str:
    lines = ["# Benchmark results", "", "## Environment", ""]
    for k, v in env.items():
        lines.append(f"- **{k}**: {v}")
    lines += ["", "## Library versions", ""]
    for k, v in versions.items():
        lines.append(f"- {label(k)}: {v}")
    if any(lib in LABELS for lib in versions):
        lines += ["", "esjson (ensure_ascii=False) is not a separate package: it is esjson called with "
                  "`ensure_ascii=False` (`--libs esjson-utf8`)."]
    for op in OPS:
        rows = [r for r in results if r["op"] == op and "median_s" in r]
        if not rows:
            continue
        dsets = [d for d in dict.fromkeys(r["dataset"] for r in rows)]
        libs = [lib for lib in dict.fromkeys(r["lib"] for r in rows)]
        lines += ["", f"## {op}", "", "Throughput in MB/s of JSON text (median); `x` = speed-up vs `json`; "
                  "peak = extra peak RSS during one call.", ""]
        lines.append("| library | " + " | ".join(dsets) + " |")
        lines.append("|---|" + "---|" * len(dsets))
        base = {r["dataset"]: r["median_s"] for r in results if r["op"] == op and r["lib"] == "json" and "median_s" in r}
        for lib in libs:
            cells = []
            for d in dsets:
                r = next((x for x in rows if x["lib"] == lib and x["dataset"] == d), None)
                if r is None:
                    cells.append("–")
                    continue
                if r["bytes"] < 4096:
                    cell = f"{r['median_s'] * 1e9:.0f} ns"
                else:
                    cell = f"{r['mb_s']:.0f}"
                if d in base:
                    cell += f" ({base[d] / r['median_s']:.1f}x)"
                if "peak_kb" in r and d != "small.json":
                    cell += f"<br>peak {r['peak_kb'] / 1024:.1f} MB"
                if r.get("note"):
                    cell += " ⚠"
                cells.append(cell)
            lines.append(f"| {label(lib)} | " + " | ".join(cells) + " |")
    changed = sorted({r.get("governor") for r in results if "governor" in r} - {env.get("governor")})
    if env.get("governor_end", env.get("governor")) != env.get("governor") or changed:
        lines += ["", "## ⚠ CPU governor changed during the run", "",
                  f"Start: `{env.get('governor')}`, end: `{env.get('governor_end')}`, seen by workers: "
                  + ", ".join(f"`{g}`" for g in changed or [env.get("governor")])
                  + ". A power-management daemon probably rewrote it; see docs/benchmarks.md. Numbers may be skewed."]
    errs = [r for r in results if "error" in r]
    if errs:
        lines += ["", "## Errors / unsupported", ""]
        for r in errs:
            lines.append(f"- {label(r['lib'])} {r['op']} {r['dataset']}: {r['error']}")
    notes = [r for r in results if r.get("note")]
    if notes:
        lines += ["", "## ⚠ Output differences", ""]
        for r in notes:
            lines.append(f"- {label(r['lib'])} {r['op']} {r['dataset']}: {r['note']}")
    return "\n".join(lines) + "\n"


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--libs", default=",".join(LIBS))
    ap.add_argument("--ops", default=",".join(OPS))
    ap.add_argument("--datasets", default=",".join(datasets.ALL),
                    help="comma-separated; \"sizes\" for the document size classes (16 B to 4 MiB)")
    ap.add_argument("--samples", type=int, default=5, help="samples per worker process")
    ap.add_argument("--processes", type=int, default=3, help="worker processes per case")
    ap.add_argument("--min-time", type=float, default=0.1, help="seconds per sample")
    ap.add_argument("--cpu", type=int, default=None, help="pin workers to this CPU (taskset)")
    ap.add_argument("--warm", action="store_true",
                    help="time repeated calls on the same input object instead of fresh inputs")
    ap.add_argument("--out", default=os.path.join(HERE, "results"))
    ap.add_argument("--worker", nargs=3, metavar=("LIB", "OP", "DATASET"), help=argparse.SUPPRESS)
    args = ap.parse_args()

    if args.worker:
        print(json.dumps(worker(*args.worker, args.samples, args.min_time, fresh=not args.warm)))
        return 0

    datasets.ensure()
    libs = [x for x in args.libs.split(",") if x]
    ops = [x for x in args.ops.split(",") if x]
    # "sizes": the size classes of datasets.SIZE_CLASSES.
    dsets = [d for x in args.datasets.split(",") if x for d in (list(datasets.SIZES) if x == "sizes" else [x])]
    env = environment()
    env["inputs"] = "warm (repeated calls on the same objects)" if args.warm else "fresh (every call on new objects)"
    versions = {lib: lib_version(lib) for lib in libs}
    env["processes"] = args.processes
    env["samples_per_process"] = args.samples
    results = []
    for ds in dsets:
        for op in ops:
            # Rounds of one process per library, in a rotating order.
            runs: dict[str, list[dict]] = {lib: [] for lib in libs}
            for rnd in range(max(1, args.processes)):
                for lib in libs[rnd % len(libs):] + libs[:rnd % len(libs)]:
                    if runs[lib] and ("error" in runs[lib][0] or runs[lib][0].get("skipped")):
                        continue
                    runs[lib].append(run_case(lib, op, ds, args))
            for lib in libs:
                r = combine(runs[lib])
                if r.get("skipped"):
                    continue
                r.update({"lib": lib, "op": op, "dataset": ds})
                results.append(r)
                if "median_s" in r:
                    extra = f" peak={r.get('peak_kb', 0) / 1024:.1f}MB" if "peak_kb" in r else ""
                    print(f"{ds:18} {op:12} {lib:13} {r['mb_s']:9.1f} MB/s  {r['median_s'] * 1e6:10.1f} us{extra} {r['note']}",
                          file=sys.stderr)
                else:
                    print(f"{ds:18} {op:12} {lib:13} ERROR {r.get('error')}", file=sys.stderr)
    env["governor_end"] = governors()
    os.makedirs(args.out, exist_ok=True)
    stamp = _dt.datetime.now().strftime("%Y%m%d-%H%M%S")
    base = os.path.join(args.out, f"{stamp}-{env['esjson_git']}")
    with open(base + ".json", "w") as f:
        json.dump({"environment": env, "versions": versions, "results": results}, f, indent=1)
    with open(base + ".md", "w") as f:
        f.write(markdown(results, env, versions))
    print(base + ".md")
    return 0


if __name__ == "__main__":
    sys.exit(main())
