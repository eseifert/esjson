#!/usr/bin/env python3
"""Condensed Markdown tables from a bench/run.py result file.

    python bench/summarize.py bench/results/<run>.json [--libs json,esjson,orjson]
    python bench/summarize.py --overview bench/results/<run1>.json bench/results/<run2>.json
    python bench/summarize.py --summary bench/results/<run1>.json bench/results/<run2>.json
    python bench/summarize.py --sizes bench/results/<run>.json
    python bench/summarize.py --score bench/results/<run1>.json bench/results/<run2>.json

Prints, per operation, throughput with the speed-up over the stdlib (``×``)
and, separately, the peak memory per call. Rows are sorted by library name;
esjson's name and the best value of each column (fastest, least memory;
results that differ from the stdlib's excluded) are bold. The tables in README.md and
docs/benchmarks.md are generated with this script. ``--overview`` prints one
table for several runs (machines): esjson's speed-up over the stdlib and its
rank among all tools, per operation and dataset; ``--summary`` only the range
of esjson's speed-up over all datasets, per operation and machine.
``--sizes`` prints, for a run over the document size classes (``bench/run.py
--datasets sizes``), the time per call of every tool per size class and
operation, and esjson's rank. ``--score`` combines all speed measurements of
a run into one overall score per tool (see `print_score`), one column group
per run (machine).
"""

from __future__ import annotations

import argparse
import json
import math
import re

from run import LABELS  # display names of variants that are not separate libraries

DATASETS = ["twitter.json", "citm_catalog.json", "canada.json", "records.json", "unicode.json", "small.json"]
OPS = {
    "loads_str": "`loads(str)`",
    "loads_bytes": "`loads(bytes)`",
    "dumps_str": "`dumps()` → `str`",
    "dumps_bytes": "serialize → `bytes`",
}


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("results", nargs="+", help="result file(s); several only with --overview")
    ap.add_argument("--libs", default="")
    ap.add_argument("--ops", default=",".join(OPS))
    ap.add_argument("--memory", action="store_true", help="also print peak-memory tables")
    ap.add_argument("--ranks", action="store_true", help="print esjson's rank among all tools per case")
    ap.add_argument("--overview", action="store_true", help="speed-up and rank of esjson for several runs")
    ap.add_argument("--summary", action="store_true", help="range of esjson's speed-up for several runs")
    ap.add_argument("--sizes", action="store_true", help="time per call by document size class")
    ap.add_argument("--score", action="store_true", help="one overall speed score per tool, for several runs")
    args = ap.parse_args()
    if args.score:
        print_score(args.results)
        return
    if args.sizes:
        print_sizes(args.results[0], [x for x in args.libs.split(",") if x], args.ops.split(","))
        return
    if args.overview:
        print_overview(args.results)
        return
    if args.summary:
        print_summary(args.results)
        return
    if len(args.results) != 1:
        ap.error("several result files only with --overview")
    data = json.load(open(args.results[0]))
    rows = [r for r in data["results"] if "median_s" in r]
    wanted = [x for x in args.libs.split(",") if x]

    def get(lib, op, ds):
        return next((r for r in rows if r["lib"] == lib and r["op"] == op and r["dataset"] == ds), None)

    if args.ranks:
        print_ranks(rows, args.ops.split(","))
        return

    for op in args.ops.split(","):
        candidates = wanted or dict.fromkeys(r["lib"] for r in rows)
        libs = [lib for lib in candidates if any(get(lib, op, d) for d in DATASETS)]
        if not libs:
            continue
        libs.sort(key=str.lower)
        print(f"\n**{OPS[op]}** — MB/s of JSON text (small.json: time per call), speed-up vs `json`\n")
        print("| library | " + " | ".join(d.removesuffix(".json") for d in DATASETS) + " |")
        print("|---|" + "---:|" * len(DATASETS))
        fastest = {d: best([get(lib, op, d) for lib in libs], "median_s") for d in DATASETS}
        for lib in libs:
            cells = []
            for d in DATASETS:
                r = get(lib, op, d)
                base = get("json", op, d) or get("json", "dumps_str", d)
                if r is None:
                    cells.append("–")
                    continue
                val = f"{r['median_s'] * 1e9:,.0f} ns" if d == "small.json" else f"{r['mb_s']:,.0f}"
                cell = f"{val} ({base['median_s'] / r['median_s']:.1f}×)"
                cells.append(bold(cell, r["median_s"] == fastest[d]) + (" ⚠" if r.get("note") else ""))
            print(f"| {name(lib)} | " + " | ".join(cells) + " |")
        if args.memory:
            print(f"\n**{OPS[op]}** — extra peak RSS during one call (MB)\n")
            dsets = DATASETS[:-1]
            print("| library | " + " | ".join(d.removesuffix(".json") for d in dsets) + " |")
            print("|---|" + "---:|" * len(dsets))
            least = {d: best([get(lib, op, d) for lib in libs], "peak_kb") for d in dsets}
            for lib in libs:
                cells = []
                for d in dsets:
                    r = get(lib, op, d)
                    if r is None or "peak_kb" not in r:
                        cells.append("–")
                    else:
                        cells.append(bold(f"{r['peak_kb'] / 1024:.1f}", r["peak_kb"] == least[d]))
                print(f"| {name(lib)} | " + " | ".join(cells) + " |")


def best(results, field):
    """The smallest `field` among the results of one column, ignoring
    results that differ from the stdlib's (flagged ⚠)."""
    values = [r[field] for r in results if r is not None and field in r and not r.get("note")]
    return min(values, default=None)


def is_esjson(lib):
    return lib.startswith("esjson")


def name(lib):
    """Library column: esjson's variants in bold, with their option."""
    if lib in LABELS:
        base, _, option = LABELS[lib].partition(" (")
        return f"**{base}** (`{option.removesuffix(')')}`)"
    return f"**{lib}**" if is_esjson(lib) else lib


def bold(cell, winner):
    """The best value of each column in bold."""
    return f"**{cell}**" if winner else cell


def rank(rows, op, ds, var):
    """(rank, number of tools) of esjson variant `var` (the other esjson
    variant is not counted as a competitor), or None."""
    case = sorted((r for r in rows if r["op"] == op and r["dataset"] == ds), key=lambda r: r["median_s"])
    tools = [r["lib"] for r in case if r["lib"] == var or not r["lib"].startswith("esjson")]
    return (tools.index(var) + 1, len(tools)) if var in tools else None


def machine(env):
    """A short name of the machine of a run, from its CPU model."""
    cpu = env.get("cpu", "?")
    cpu = re.sub(r"\(R\)|\(TM\)|CPU|@.*|with Radeon Graphics|AMD|Intel", "", cpu)
    return " ".join(cpu.split())


def print_overview(paths):
    """esjson's speed-up over the stdlib and its rank, per operation and
    dataset, one row per run (machine). Encoding to bytes uses the
    ensure_ascii=False variant: the output convention of the other tools."""
    runs = []
    for path in paths:
        data = json.load(open(path))
        runs.append((machine(data["environment"]), [r for r in data["results"] if "median_s" in r]))
    variants = {"loads_str": "esjson", "loads_bytes": "esjson", "dumps_str": "esjson", "dumps_bytes": "esjson-utf8"}
    print("| operation | machine | " + " | ".join(d.removesuffix(".json") for d in DATASETS) + " |")
    print("|---|---|" + "---:|" * len(DATASETS))
    for op, var in variants.items():
        label = OPS[op] + (" (`ensure_ascii=False`)" if var != "esjson" else "")
        for name, rows in runs:
            cells = []
            for d in DATASETS:
                r = next((x for x in rows if x["lib"] == var and x["op"] == op and x["dataset"] == d), None)
                base = next((x for x in rows if x["lib"] == "json" and x["op"] == op and x["dataset"] == d), None)
                base = base or next((x for x in rows if x["lib"] == "json" and x["op"] == "dumps_str"
                                     and x["dataset"] == d), None)
                rk = rank(rows, op, d, var)
                if r is None or base is None or rk is None:
                    cells.append("–")
                    continue
                cell = f"{base['median_s'] / r['median_s']:.1f}× · {rk[0]}/{rk[1]}"
                cells.append(f"**{cell}**" if rk[0] <= 3 else cell)
            print(f"| {label} | {name} | " + " | ".join(cells) + " |")


def print_summary(paths):
    """The range of esjson's speed-up over the stdlib across all datasets,
    per operation (stdlib defaults; dumpb against json.dumps().encode()),
    one column per run (machine)."""
    runs = []
    for path in paths:
        data = json.load(open(path))
        runs.append((machine(data["environment"]), [r for r in data["results"] if "median_s" in r]))
    labels = {"loads_str": "`loads(str)`", "loads_bytes": "`loads(bytes)`", "dumps_str": "`dumps()` → `str`",
              "dumps_bytes": "`dumpb()` → `bytes`"}
    print("| operation | " + " | ".join(name for name, _ in runs) + " |")
    print("|---|" + "---:|" * len(runs))
    for op, label in labels.items():
        cells = []
        for _, rows in runs:
            ups = []
            for d in DATASETS:
                r = next((x for x in rows if x["lib"] == "esjson" and x["op"] == op and x["dataset"] == d), None)
                base = next((x for x in rows if x["lib"] == "json" and x["op"] == op and x["dataset"] == d), None)
                if r and base:
                    ups.append(base["median_s"] / r["median_s"])
            cells.append(f"{min(ups):.1f}–{max(ups):.1f}×" if ups else "–")
        print(f"| {label} | " + " | ".join(cells) + " |")


def duration(seconds):
    """A time per call with three significant digits, e.g. `412 ns`, `3.81 µs`, `12.4 ms`."""
    for unit, scale in (("s", 1.0), ("ms", 1e-3), ("µs", 1e-6), ("ns", 1e-9)):
        if seconds >= scale or unit == "ns":
            v = seconds / scale
            return f"{v:.3g} {unit}" if v < 1000 else f"{v:,.0f} {unit}"
    return "?"


def print_sizes(path, wanted, ops):
    """Time per call of every tool, one column per document size class (the
    actual size in the header), one table per operation; the fastest value
    of each column (results identical to the stdlib's) in bold. Below each
    table, esjson's rank (bytes: the ensure_ascii=False variant, the output
    convention of the other tools) and its speed-up over `json`."""
    data = json.load(open(path))
    rows = [r for r in data["results"] if "median_s" in r]
    dsets = sorted({r["dataset"] for r in rows if r["dataset"].startswith("size-")},
                   key=lambda d: next(r["bytes"] for r in rows if r["dataset"] == d))
    size = {d: next(r["bytes"] for r in rows if r["dataset"] == d) for d in dsets}

    def get(lib, op, ds):
        return next((r for r in rows if r["lib"] == lib and r["op"] == op and r["dataset"] == ds), None)

    def head(d):
        n = size[d]
        return f"{n} B" if n < 1024 else f"{n / 1024:.0f} KiB" if n < 1 << 20 else f"{n / (1 << 20):.0f} MiB"

    for op in ops:
        libs = [lib for lib in (wanted or dict.fromkeys(r["lib"] for r in rows)) if any(get(lib, op, d) for d in dsets)]
        if not libs:
            continue
        libs.sort(key=str.lower)
        print(f"\n**{OPS[op]}** — time per call by document size\n")
        print("| library | " + " | ".join(head(d) for d in dsets) + " |")
        print("|---|" + "---:|" * len(dsets))
        fastest = {d: best([get(lib, op, d) for lib in libs], "median_s") for d in dsets}
        for lib in libs:
            cells = []
            for d in dsets:
                r = get(lib, op, d)
                if r is None:
                    cells.append("–")
                    continue
                cell = bold(duration(r["median_s"]), r["median_s"] == fastest[d])
                cells.append(cell + (" ⚠" if r.get("note") else ""))
            print(f"| {name(lib)} | " + " | ".join(cells) + " |")
        var = "esjson-utf8" if op == "dumps_bytes" and any(get("esjson-utf8", op, d) for d in dsets) else "esjson"
        cells = []
        for d in dsets:
            rk, r = rank(rows, op, d, var), get(var, op, d)
            base = get("json", op, d) or get("json", "dumps_str", d)
            if rk is None or r is None or base is None:
                cells.append("–")
                continue
            cell = f"{rk[0]}/{rk[1]} · {base['median_s'] / r['median_s']:.1f}×"
            cells.append(f"**{cell}**" if rk[0] <= 3 else cell)
        print(f"| {name(var)}: rank · vs `json` | " + " | ".join(cells) + " |")


def geomean(xs):
    return math.exp(sum(map(math.log, xs)) / len(xs)) if xs else None


def scores(rows):
    """{tool: (overall, decoding, encoding)} of one run (see `print_score`);
    overall is None for a tool that misses a case."""

    def t(lib, op, ds):
        r = next((r for r in rows if r["lib"] == lib and r["op"] == op and r["dataset"] == ds), None)
        return None if r is None or r.get("note") else r["median_s"]  # output differs from json: no score

    dsets = sorted({r["dataset"] for r in rows})
    out = {}
    for lib in sorted({r["lib"] for r in rows} - {"json", "esjson-utf8"}):
        dec = [t("json", op, d) / t(lib, op, d) for op in ("loads_str", "loads_bytes") for d in dsets
               if t(lib, op, d) and t("json", op, d)]
        enc = []
        for d in dsets:
            # The faster of the tool's outputs; esjson's bytes: ensure_ascii=False.
            outs = [x for x in (t(lib, "dumps_str", d), t("esjson-utf8" if lib == "esjson" else lib, "dumps_bytes", d))
                    if x]
            if outs and t("json", "dumps_str", d):
                enc.append(t("json", "dumps_str", d) / min(outs))
        complete = len(dec) == 2 * len(dsets) and len(enc) == len(dsets)
        d, e = geomean(dec), geomean(enc)
        out[lib] = (geomean([d, e]) if complete else None, d, e)
    return out


def print_score(paths):
    """One overall speed score per tool: the speed-up over `json` of every
    case (dataset and operation), combined by geometric means — decoding over
    all `loads(str)` and `loads(bytes)` cases, encoding over the datasets
    (per dataset the faster of the tool's outputs, `str` or `bytes`; esjson's
    `bytes` with `ensure_ascii=False`), overall of the two, so that both
    directions weigh the same however many operations a tool offers. Results
    that differ from the stdlib's (⚠) do not count; a tool without a case
    (e.g. one that cannot encode) has no overall score. Sorted by the first
    run's overall score; bold: esjson and the best value of each column."""
    runs = []
    for path in paths:
        data = json.load(open(path))
        runs.append((machine(data["environment"]), scores([r for r in data["results"] if "median_s" in r])))
    libs = sorted(set().union(*(s for _, s in runs)), key=lambda lib: -(runs[0][1].get(lib, (None,))[0] or 0))
    head = "| rank | library | " + " | ".join(f"{m}: overall | decoding | encoding" for m, _ in runs) + " |"
    print(head)
    print("|---:|---|" + "---:|---:|---:|" * len(runs))
    best = [[max((v[i] for v in s.values() if v[i]), default=None) for i in range(3)] for _, s in runs]
    rank = 0
    for lib in libs:
        first = runs[0][1].get(lib, (None,))[0]
        rank += first is not None
        cells = []
        for (_, s), b in zip(runs, best, strict=True):
            v = s.get(lib, (None, None, None))
            cells += [bold(f"{x:.2f}×", x == b[i]) if x else "–" for i, x in enumerate(v)]
        print(f"| {rank if first else ''} | {name(lib)} | " + " | ".join(cells) + " |")


def print_ranks(rows, ops):
    """Rank of each esjson variant among all tools (the other esjson
    variant is not counted as a competitor)."""
    variants = {"esjson": "esjson", "esjson-utf8": "esjson (`ensure_ascii=False`)"}
    print("| operation | variant | " + " | ".join(d.removesuffix(".json") for d in DATASETS) + " |")
    print("|---|---|" + "---:|" * len(DATASETS))
    for op in ops:
        for var, label in variants.items():
            cells = []
            for d in DATASETS:
                rk = rank(rows, op, d, var)
                if rk is None:
                    cells.append("–")
                    continue
                cells.append(f"{'**' if rk[0] <= 3 else ''}{rk[0]}/{rk[1]}{'**' if rk[0] <= 3 else ''}")
            if any(c != "–" for c in cells):
                print(f"| {OPS[op]} | {label} | " + " | ".join(cells) + " |")


if __name__ == "__main__":
    main()
