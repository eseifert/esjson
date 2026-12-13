#!/usr/bin/env python3
"""Condensed Markdown tables from a bench/run.py result file.

    python bench/summarize.py bench/results/<run>.json [--libs json,esjson,orjson]

Prints, per operation, throughput with the speed-up over the stdlib (``×``)
and, separately, the peak memory per call. The tables in README.md and
docs/benchmarks.md are generated with this script.
"""

from __future__ import annotations

import argparse
import json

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
    args = ap.parse_args()
    data = json.load(open(args.results))
    rows = [r for r in data["results"] if "median_s" in r]
    wanted = [x for x in args.libs.split(",") if x]

    def get(lib, op, ds):
        return next((r for r in rows if r["lib"] == lib and r["op"] == op and r["dataset"] == ds), None)

    for op in args.ops.split(","):
        libs = [lib for lib in (wanted or dict.fromkeys(r["lib"] for r in rows)) if any(get(lib, op, d) for d in DATASETS)]
        if not libs:
            continue
        print(f"\n**{OPS[op]}** — MB/s of JSON text (small.json: time per call), speed-up vs `json`\n")
        print("| library | " + " | ".join(d.removesuffix(".json") for d in DATASETS) + " |")
        print("|---|" + "---:|" * len(DATASETS))
        for lib in libs:
            cells = []
            for d in DATASETS:
                r = get(lib, op, d)
                base = get("json", op, d) or get("json", "dumps_str", d)
                if r is None:
                    cells.append("–")
                    continue
                val = f"{r['median_s'] * 1e9:,.0f} ns" if d == "small.json" else f"{r['mb_s']:,.0f}"
                cells.append(f"{val} ({base['median_s'] / r['median_s']:.1f}×)" + (" ⚠" if r.get("note") else ""))
            print(f"| {lib} | " + " | ".join(cells) + " |")
        if args.memory:
            print(f"\n**{OPS[op]}** — extra peak RSS during one call (MB)\n")
            dsets = DATASETS[:-1]
            print("| library | " + " | ".join(d.removesuffix(".json") for d in dsets) + " |")
            print("|---|" + "---:|" * len(dsets))
            for lib in libs:
                cells = []
                for d in dsets:
                    r = get(lib, op, d)
                    cells.append("–" if r is None or "peak_kb" not in r else f"{r['peak_kb'] / 1024:.1f}")
                print(f"| {lib} | " + " | ".join(cells) + " |")


if __name__ == "__main__":
    main()
