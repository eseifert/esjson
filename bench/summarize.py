#!/usr/bin/env python3
"""Condensed Markdown tables from a bench/run.py result file.

    python bench/summarize.py bench/results/<run>.json [--libs json,esjson,orjson]

Prints, per operation, throughput with the speed-up over the stdlib (``×``)
and, separately, the peak memory per call. Rows are sorted by library name;
esjson's name and the best value of each column (fastest, least memory;
results that differ from the stdlib's excluded) are bold. The tables in README.md and
docs/benchmarks.md are generated with this script.
"""

from __future__ import annotations

import argparse
import json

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
    ap.add_argument("results")
    ap.add_argument("--libs", default="")
    ap.add_argument("--ops", default=",".join(OPS))
    ap.add_argument("--memory", action="store_true", help="also print peak-memory tables")
    ap.add_argument("--ranks", action="store_true", help="print esjson's rank among all tools per case")
    args = ap.parse_args()
    data = json.load(open(args.results))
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
                case = sorted((r for r in rows if r["op"] == op and r["dataset"] == d), key=lambda r: r["median_s"])
                tools = [r["lib"] for r in case if r["lib"] == var or not r["lib"].startswith("esjson")]
                if var not in tools:
                    cells.append("–")
                    continue
                rank = tools.index(var) + 1
                cells.append(f"{'**' if rank <= 3 else ''}{rank}/{len(tools)}{'**' if rank <= 3 else ''}")
            if any(c != "–" for c in cells):
                print(f"| {OPS[op]} | {label} | " + " | ".join(cells) + " |")


if __name__ == "__main__":
    main()
