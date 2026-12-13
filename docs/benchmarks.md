# Benchmarks

All numbers in this repository come from [`bench/run.py`](../bench/run.py) and can be reproduced with the commands below. Raw results (JSON, including the full environment description) and a Markdown report are written to `bench/results/`.

## What is measured

| operation | meaning |
|---|---|
| `loads_str` | parse a `str` into Python objects |
| `loads_bytes` | parse UTF-8 `bytes` into Python objects |
| `dumps_str` | serialize to `str` — what `json.dumps` returns |
| `dumps_bytes` | serialize to UTF-8 `bytes` — what `orjson`/`msgspec` return; esjson: `esjson.dumpb` |

`esjson` is esjson with stdlib defaults (`ensure_ascii=True`, i.e. output identical to `json.dumps`); `esjson-utf8` uses `ensure_ascii=False`, which is the output convention of orjson, msgspec and others (non-ASCII text is written as UTF-8, not as `\uXXXX` escapes) and therefore the fairer comparison for them.

For every case the worker process:

1. **checks correctness**: the result must be equivalent to the stdlib's (`loads`: equal objects; `dumps`: output parses back to the same objects; esjson's `dumps` must even be byte-identical). Libraries that differ are flagged with ⚠ in the report;
2. **measures memory**: the increase of the process' peak resident set size (`VmHWM`, reset through `/proc/self/clear_refs`) during one call — this includes the result objects and all temporary buffers;
3. **measures throughput**: calibrates the number of calls per sample to at least `--min-time` seconds (default 0.1 s), takes `--samples` samples (default 15) with a `gc.collect()` before each, and reports the median time per call (plus min/stdev in the JSON) and MB/s of JSON text. Every timed call gets **fresh inputs** (see below).

Each (library, operation, dataset) runs in a **fresh interpreter** so that caches, allocator state and memory measurements are independent.

### Fresh inputs

By default, each timed call works on input that no library has touched before: `dumps` serializes newly built objects (a copy made with `json.loads` outside the timed region) and `loads(str)` parses a new `str` object. This matches the common case of serializing or parsing data once, and it matters: `PyUnicode_AsUTF8AndSize` — used by several libraries (and by esjson only without its layout fast paths) — stores a UTF-8 copy inside each non-ASCII `str` it is called on, and ssrjson writes such copies on purpose. Repeating a call on the *same* objects then measures that cache instead of the work. On `unicode.json` (serialize to `bytes`), for example, orjson takes 0.60 ms on objects it serialized before but 5.37 ms on fresh ones (ssrjson 0.69 vs 5.33 ms; esjson 4.8 vs 4.6 ms, it caches nothing). The number of fresh copies per sample is capped by a memory budget (256 MiB), so samples of large documents contain fewer calls. `bench/run.py --warm` reproduces the old behaviour (repeated calls on one input). `loads(bytes)` is unaffected (bytes objects cannot cache anything).

## Datasets

`bench/datasets.py` downloads the real-world files from a pinned commit of [nativejson-benchmark](https://github.com/miloyip/nativejson-benchmark) and generates the synthetic ones from fixed seeds; **all files are verified against SHA-256 digests**, so every run uses byte-identical inputs.

| file | size | character |
|---|---|---|
| `twitter.json` | 631 KB | real API response; short strings, much non-ASCII (CJK) |
| `citm_catalog.json` | 1.7 MB | many objects with repeated keys, integers, indentation |
| `canada.json` | 2.2 MB | GeoJSON; ~110k floats in small arrays |
| `records.json` | 5.9 MB | synthetic API records (ints, floats, strings, bools, null, nesting) |
| `unicode.json` | 1.3 MB | synthetic long non-ASCII strings (accents, CJK, emoji) and escapes |
| `small.json` | 159 B | one small object: per-call overhead (reported in ns) |

## Reproducing

```sh
cargo build --release                                  # the library under test
uv venv .venv-bench
uv pip install -p .venv-bench --require-hashes -r bench/requirements.txt
.venv-bench/bin/python bench/datasets.py               # fetch + verify inputs
.venv-bench/bin/python bench/run.py --cpu 2            # all cases, pinned to CPU 2
.venv-bench/bin/python bench/compat_matrix.py          # drop-in compatibility table
```

Useful options: `--libs esjson,orjson`, `--ops loads_str,dumps_str`, `--datasets canada.json`, `--samples 31 --min-time 0.5` for more precision.

For stable numbers: use a quiet machine on AC power, set the CPU frequency governor to `performance` (see below), pin the workers to one core with `--cpu`, and compare runs made on the same machine only. Competitor versions are pinned with hashes in [`bench/requirements.txt`](../bench/requirements.txt) (regenerate with `uv pip compile bench/requirements.in --generate-hashes`).

### Setting the CPU governor (Linux, without cpupower)

The governor is a per-CPU sysfs file; writing it needs root and lasts until the next reboot. `cpupower frequency-set -g performance` does the same.

```sh
cd /sys/devices/system/cpu
cat cpu0/cpufreq/scaling_driver                    # e.g. amd-pstate, intel_pstate, acpi-cpufreq
cat cpu0/cpufreq/scaling_available_governors       # governors this driver offers
old=$(cat cpu0/cpufreq/scaling_governor)           # remember the current one

echo performance | sudo tee cpu*/cpufreq/scaling_governor

# Drivers in "active" mode (amd-pstate, intel_pstate) also have an energy/performance hint:
[ -e cpu0/cpufreq/energy_performance_preference ] && echo performance | sudo tee cpu*/cpufreq/energy_performance_preference

# Optional, for steadier clocks: disable boost/turbo
[ -e cpufreq/boost ] && echo 0 | sudo tee cpufreq/boost                   # acpi-cpufreq, amd-pstate
[ -e intel_pstate/no_turbo ] && echo 1 | sudo tee intel_pstate/no_turbo   # intel_pstate

# ... run the benchmarks, then restore:
echo "$old" | sudo tee cpu*/cpufreq/scaling_governor
[ -e cpufreq/boost ] && echo 1 | sudo tee cpufreq/boost
[ -e intel_pstate/no_turbo ] && echo 0 | sudo tee intel_pstate/no_turbo
```

Check the effect with `grep MHz /proc/cpuinfo` while the benchmark runs. `bench/run.py` records the governor at the start and end of a run and the governor of the benchmark CPU in every case, and flags the report if it changed.

### When the governor does not stick

Power-management daemons rewrite the governor (on a profile switch, on AC/battery changes, or periodically). Find out which one is active with `systemctl list-units --type=service --state=running | grep -iE 'tccd|power-profiles|tlp|tuned|auto-cpufreq|thermald'`, then either switch that daemon to a performance setting or stop it for the duration of the benchmark:

| daemon | performance setting | stop temporarily |
|---|---|---|
| TUXEDO Control Center (`tccd`) | select or create a TCC profile with maximum CPU performance in the Control Center GUI | `sudo systemctl stop tccd`, afterwards `sudo systemctl start tccd` (re-applies your profile) |
| power-profiles-daemon | `powerprofilesctl set performance` (afterwards `balanced`) | `sudo systemctl stop power-profiles-daemon` |
| TLP | `CPU_SCALING_GOVERNOR_ON_AC=performance` in `/etc/tlp.conf`, then `sudo tlp start` | `sudo systemctl stop tlp` |
| tuned | `sudo tuned-adm profile throughput-performance` | `sudo systemctl stop tuned` |
| auto-cpufreq | `sudo auto-cpufreq --force=performance` (afterwards `--force=reset`) | `sudo systemctl stop auto-cpufreq` |

While `tccd` is stopped, the settings of your TCC profile (e.g. custom fan curves) are not applied and the firmware defaults take over; watch the temperatures during long runs. `tccd-sleep.service` (suspend handling) can stay as is. Set the governor via sysfs (above) after stopping the daemon, and restart the daemon when you are done.

### Hardware counters and profiles (perf)

Wall-clock time on a laptop varies by a few percent between runs; instruction counts do not. To compare two builds:

```sh
PYTHON=.venv-bench/bin/python bench/perf_stat.sh esjson dumps_str citm_catalog.json
```

To profile esjson itself, build with line tables and without stripping:

```sh
CARGO_PROFILE_RELEASE_DEBUG=line-tables-only CARGO_PROFILE_RELEASE_STRIP=false cargo build --release
perf record -g -- .venv-bench/bin/python bench/run.py --worker esjson loads_str twitter.json
perf report --no-children
```

## Results

Run of 2026-12-13 — AMD Ryzen 7 4800H (laptop, AC power), governor `performance` on all CPUs, boost off (steady 2.9 GHz), workers pinned to CPU 5, CPython 3.14.10, rustc 1.100.1, esjson at commit `12e203c`, **fresh inputs** for every call. Competitor versions as pinned in `bench/requirements.txt`. Full report: [`bench/results/2026-12-13-ryzen7-4800h-cpython3.14-12e203c-fresh.md`](../bench/results/2026-12-13-ryzen7-4800h-cpython3.14-12e203c-fresh.md); raw data in the `.json` next to it; tables generated with `bench/summarize.py`. ⚠ marks a library whose result differs from the stdlib's.

Note on output conventions: the `bytes` rows compare `dumpb(ensure_ascii=False)` with libraries that always write UTF-8. ssrjson's `dumps` ignores most `json.dumps` options (it always writes compact output without escaping non-ASCII characters), so its `str` output differs from `json.dumps`; the benchmark only checks that output parses back to the same data. See [`bench/compat_matrix.py`](../bench/compat_matrix.py) for which libraries produce the same output as `json`.

### Rank of esjson among all benchmarked tools

Rank by median time in each case (1 = fastest; the other esjson variant is not counted as a competitor). Bold: among the three fastest. `json`, `ujson`, `simplejson`, `rapidjson`, `pysimdjson` and `yyjson` produce `str`; orjson and msgspec only produce `bytes`, so they appear only in the `bytes` rows; fastsimdjson and ssrjson appear in both.

| operation | variant | twitter | citm_catalog | canada | records | unicode | small |
|---|---|---:|---:|---:|---:|---:|---:|
| `loads(str)` | esjson | 4/11 | **2/11** | 4/11 | 4/11 | **2/11** | 5/11 |
| `loads(bytes)` | esjson | 5/11 | 4/11 | 4/11 | 4/11 | 8/11 | 5/11 |
| `dumps()` → `str` | esjson | **2/8** | **3/8** | **3/8** | **3/8** | **3/8** | **3/8** |
| `dumps()` → `str` | esjson (`ensure_ascii=False`) | **3/8** | **3/8** | **3/8** | **3/8** | 4/8 | **3/8** |
| serialize → `bytes` | esjson | 5/6 | 5/6 | 5/6 | 5/6 | **1/6** | 5/6 |
| serialize → `bytes` | esjson (`ensure_ascii=False`) | 5/6 | 5/6 | 5/6 | 5/6 | **1/6** | 5/6 |

**`loads(str)`** — MB/s of JSON text (small.json: time per call), speed-up vs `json`

| library | twitter | citm_catalog | canada | records | unicode | small |
|---|---:|---:|---:|---:|---:|---:|
| json | 118 (1.0×) | 130 (1.0×) | 36 (1.0×) | 50 (1.0×) | 259 (1.0×) | 4,374 ns (1.0×) |
| esjson | 220 (1.9×) | 265 (2.0×) | 141 (3.9×) | 109 (2.2×) | 449 (1.7×) | 1,709 ns (2.6×) |
| orjson | 245 (2.1×) | 231 (1.8×) | 158 (4.4×) | 102 (2.0×) | 93 (0.4×) | 1,206 ns (3.6×) |
| msgspec | 202 (1.7×) | 192 (1.5×) | 133 (3.7×) | 113 (2.3×) | 106 (0.4×) | 1,135 ns (3.9×) |
| ujson | 156 (1.3×) | 176 (1.4×) | 92 (2.5×) | 72 (1.4×) | 111 (0.4×) | 2,380 ns (1.8×) |
| simplejson | 136 (1.2×) | 132 (1.0×) | 35 (1.0×) | 53 (1.0×) | 272 (1.0×) | 4,820 ns (0.9×) |
| rapidjson | 121 (1.0×) | 134 (1.0×) | 37 (1.0×) | 57 (1.1×) | 96 (0.4×) | 2,871 ns (1.5×) |
| pysimdjson | 158 (1.3×) | 163 (1.3×) | 139 (3.8×) | 72 (1.4×) | 104 (0.4×) | 3,050 ns (1.4×) |
| fastsimdjson | 278 (2.4×) | 261 (2.0×) | 190 (5.2×) | 184 (3.7×) | 148 (0.6×) | 1,007 ns (4.3×) |
| ssrjson | 293 (2.5×) | 309 (2.4×) | 150 (4.1×) | 124 (2.5×) | 670 (2.6×) | 905 ns (4.8×) |
| yyjson | 112 (0.9×) ⚠ | 125 (1.0×) ⚠ | 89 (2.5×) | 59 (1.2×) | 72 (0.3×) ⚠ | 3,167 ns (1.4×) |

**`loads(str)`** — extra peak RSS during one call (MB)

| library | twitter | citm_catalog | canada | records | unicode |
|---|---:|---:|---:|---:|---:|
| json | 0.6 | 3.2 | 8.7 | 20.6 | 2.3 |
| esjson | 0.9 | 3.3 | 8.2 | 20.5 | 2.6 |
| orjson | 2.4 | 7.6 | 12.5 | 35.8 | 5.0 |
| msgspec | 1.7 | 5.0 | 9.1 | 20.8 | 3.9 |
| ujson | 2.0 | 6.2 | 10.8 | 37.4 | 3.8 |
| simplejson | 1.7 | 3.3 | 8.8 | 20.5 | 6.4 |
| rapidjson | 2.1 | 6.7 | 11.0 | 26.2 | 4.9 |
| pysimdjson | 3.1 | 8.0 | 11.9 | 45.9 | 5.6 |
| fastsimdjson | 2.9 | 6.8 | 12.1 | 33.4 | 5.7 |
| ssrjson | 1.2 | 3.6 | 8.3 | 22.5 | 2.7 |
| yyjson | 3.2 | 9.1 | 12.7 | 45.8 | 4.7 |

**`loads(bytes)`** — MB/s of JSON text (small.json: time per call), speed-up vs `json`

| library | twitter | citm_catalog | canada | records | unicode | small |
|---|---:|---:|---:|---:|---:|---:|
| json | 88 (1.0×) | 107 (1.0×) | 37 (1.0×) | 55 (1.0×) | 116 (1.0×) | 5,342 ns (1.0×) |
| esjson | 241 (2.7×) | 299 (2.8×) | 146 (3.9×) | 109 (2.0×) | 108 (0.9×) | 1,765 ns (3.0×) |
| orjson | 346 (3.9×) | 326 (3.0×) | 158 (4.2×) | 106 (1.9×) | 137 (1.2×) | 1,231 ns (4.3×) |
| msgspec | 263 (3.0×) | 244 (2.3×) | 132 (3.6×) | 122 (2.2×) | 171 (1.5×) | 1,148 ns (4.7×) |
| ujson | 187 (2.1×) | 202 (1.9×) | 93 (2.5×) | 73 (1.3×) | 181 (1.6×) | 1,941 ns (2.8×) |
| simplejson | 124 (1.4×) | 125 (1.2×) | 35 (0.9×) | 54 (1.0×) | 108 (0.9×) | 4,945 ns (1.1×) |
| rapidjson | 84 (1.0×) | 103 (1.0×) | 37 (1.0×) | 54 (1.0×) | 62 (0.5×) | 2,947 ns (1.8×) |
| pysimdjson | 200 (2.3×) | 206 (1.9×) | 144 (3.9×) | 72 (1.3×) | 165 (1.4×) | 3,098 ns (1.7×) |
| fastsimdjson | 412 (4.7×) | 379 (3.5×) | 192 (5.2×) | 181 (3.3×) | 309 (2.7×) | 1,038 ns (5.1×) |
| ssrjson | 372 (4.2×) | 313 (2.9×) | 153 (4.1×) | 120 (2.2×) | 204 (1.8×) | 898 ns (5.9×) |
| yyjson | 133 (1.5×) ⚠ | 129 (1.2×) ⚠ | 90 (2.4×) | 60 (1.1×) | 97 (0.8×) ⚠ | 3,179 ns (1.7×) |

**`loads(bytes)`** — extra peak RSS during one call (MB)

| library | twitter | citm_catalog | canada | records | unicode |
|---|---:|---:|---:|---:|---:|
| json | 2.6 | 6.4 | 10.7 | 26.1 | 4.4 |
| esjson | 1.1 | 3.4 | 8.2 | 20.5 | 2.6 |
| orjson | 1.9 | 5.8 | 12.5 | 35.8 | 3.8 |
| msgspec | 1.1 | 3.4 | 9.0 | 20.8 | 2.6 |
| ujson | 1.4 | 4.6 | 8.8 | 31.9 | 2.7 |
| simplejson | 3.7 | 6.5 | 10.8 | 26.0 | 8.6 |
| rapidjson | 4.3 | 9.9 | 13.1 | 32.0 | 7.1 |
| pysimdjson | 2.5 | 6.4 | 11.9 | 45.9 | 4.4 |
| fastsimdjson | 2.3 | 5.2 | 12.1 | 33.4 | 4.5 |
| ssrjson | 1.8 | 5.3 | 10.3 | 27.9 | 3.9 |
| yyjson | 2.6 | 7.3 | 12.8 | 45.7 | 3.4 |

**`dumps()` → `str`** — MB/s of JSON text (small.json: time per call), speed-up vs `json`

| library | twitter | citm_catalog | canada | records | unicode | small |
|---|---:|---:|---:|---:|---:|---:|
| json | 201 (1.0×) | 224 (1.0×) | 24 (1.0×) | 58 (1.0×) | 147 (1.0×) | 5,732 ns (1.0×) |
| esjson | 614 (3.0×) | 710 (3.2×) | 234 (9.8×) | 234 (4.0×) | 273 (1.9×) | 978 ns (5.9×) |
| ujson | 242 (1.2×) | 319 (1.4×) | 82 (3.4×) | 120 (2.1×) | 105 (0.7×) | 1,828 ns (3.1×) |
| simplejson | 113 (0.6×) | 69 (0.3×) | 15 (0.6×) | 35 (0.6×) | 63 (0.4×) | 10,482 ns (0.5×) |
| rapidjson | 171 (0.9×) | 328 (1.5×) | 26 (1.1×) | 69 (1.2×) | 72 (0.5×) | 2,526 ns (2.3×) |
| fastsimdjson | 780 (3.9×) | 851 (3.8×) | 353 (14.7×) | 357 (6.2×) | 305 (2.1×) | 782 ns (7.3×) |
| ssrjson | 475 (2.4×) | 1,692 (7.6×) | 463 (19.3×) | 468 (8.1×) | 653 (4.4×) | 452 ns (12.7×) |
| yyjson | 147 (0.7×) | 268 (1.2×) | 84 (3.5×) | 92 (1.6×) | 68 (0.5×) | 2,980 ns (1.9×) |
| esjson-utf8 | 465 (2.3×) | 644 (2.9×) | 232 (9.7×) | 236 (4.1×) | 122 (0.8×) | 1,076 ns (5.3×) |

**`dumps()` → `str`** — extra peak RSS during one call (MB)

| library | twitter | citm_catalog | canada | records | unicode |
|---|---:|---:|---:|---:|---:|
| json | 0.6 | 0.6 | 3.0 | 7.2 | 4.0 |
| esjson | 1.3 | 1.0 | 5.2 | 12.1 | 6.6 |
| ujson | 1.1 | 1.0 | 4.8 | 11.1 | 7.0 |
| simplejson | 0.8 | 0.6 | 3.0 | 7.2 | 4.9 |
| rapidjson | 1.4 | 1.2 | 4.9 | 11.8 | 7.7 |
| fastsimdjson | 1.4 | 1.3 | 5.5 | 12.4 | 7.1 |
| ssrjson | 3.1 | 1.5 | 3.2 | 6.4 | 3.8 |
| yyjson | 3.3 | 3.1 | 8.8 | 26.4 | 6.9 |
| esjson-utf8 | 2.3 | 1.6 | 5.2 | 12.2 | 4.1 |

**serialize → `bytes`** — MB/s of JSON text (small.json: time per call), speed-up vs `json`

| library | twitter | citm_catalog | canada | records | unicode | small |
|---|---:|---:|---:|---:|---:|---:|
| json | 199 (1.0×) | 224 (1.0×) | 23 (1.0×) | 52 (1.0×) | 105 (1.0×) | 5,935 ns (1.0×) |
| esjson | 632 (3.2×) | 671 (3.0×) | 234 (10.2×) | 239 (4.6×) | 283 (2.7×) | 966 ns (6.1×) |
| orjson | 1,074 (5.4×) | 1,704 (7.6×) | 461 (20.1×) | 501 (9.6×) | 243 (2.3×) | 451 ns (13.2×) |
| msgspec | 856 (4.3×) | 1,488 (6.7×) | 354 (15.4×) | 415 (8.0×) | 219 (2.1×) | 692 ns (8.6×) |
| fastsimdjson | 1,166 (5.9×) | 1,683 (7.5×) | 444 (19.4×) | 593 (11.4×) | 260 (2.5×) | 569 ns (10.4×) |
| ssrjson | 1,350 (6.8×) | 1,963 (8.8×) | 437 (19.0×) | 485 (9.3×) | 243 (2.3×) | 424 ns (14.0×) |
| esjson-utf8 | 610 (3.1×) | 678 (3.0×) | 236 (10.3×) | 239 (4.6×) | 319 (3.0×) | 1,065 ns (5.6×) |

**serialize → `bytes`** — extra peak RSS during one call (MB)

| library | twitter | citm_catalog | canada | records | unicode |
|---|---:|---:|---:|---:|---:|
| json | 1.2 | 1.1 | 5.0 | 12.8 | 6.8 |
| esjson | 1.3 | 1.0 | 5.2 | 12.3 | 6.5 |
| orjson | 0.5 | 0.6 | 2.5 | 5.1 | 3.4 |
| msgspec | 0.6 | 0.6 | 2.8 | 6.6 | 2.5 |
| fastsimdjson | 1.2 | 1.2 | 3.3 | 6.5 | 2.9 |
| ssrjson | 1.0 | 1.0 | 3.3 | 6.4 | 3.7 |
| esjson-utf8 | 1.0 | 1.0 | 5.2 | 12.1 | 2.5 |

### Reading the numbers

- **Compared with `json`**, esjson is 1.9–3.9× faster at decoding and 3.0–9.8× faster at encoding `twitter`, `citm_catalog`, `canada` and `records`, and 2.6–3.0× (decoding) and 5.9× (encoding) faster for a small document, while producing exactly the same results.
- **Encoding to `str`** (what `json.dumps` returns): esjson is among the three fastest tools in every case, behind fastsimdjson and/or ssrjson (4th only for `unicode` with `ensure_ascii=False`).
- **Encoding to `bytes`**: on mostly non-ASCII text (`unicode`), esjson is the fastest tool (fastsimdjson, orjson, ssrjson and msgspec need 1.2–1.5× its time), because it encodes strings straight from their storage; on the other datasets msgspec is 1.4–2.2× faster, orjson, fastsimdjson and ssrjson 1.8–2.9×.
- **Decoding** ranks 2nd to 5th of 11 and reaches 0.70–1.14× of orjson's throughput on the large documents: fastsimdjson is up to 1.7× faster, ssrjson 1.05–1.5×, orjson up to 1.4×, msgspec 0.7–1.1×; for a small document they are 1.4–2.0× faster. Memory use stays at the level of `json` (below it for `bytes` input).
- **Non-ASCII text**: esjson parses a `str` in its own representation (Latin-1, UCS-2 or UCS-4 code units), like ssrjson: `unicode.json` as `str` runs at 1.7× of `json`, second after ssrjson (the previous run, which encoded the `str` to UTF-8 first, measured 0.41×). From `bytes` it runs at 0.94× of `json`: CPython's UTF-8 decoder creates the strings, which faster transcoding (planned) would replace.

### Planned optimizations

- SIMD UTF-8 → UCS transcoding for non-ASCII strings in `bytes` input, and SIMD (SSE2/AVX2/NEON) string scanning and escaping, in a small audited module outside the `unsafe`-free core.
- A cache for short repeated string values.
- Writing `dumps` output directly into the final object (halves peak memory, saves a copy).
- Lower per-item overhead in the encoder (list and dict iteration, short strings), where it executes twice as many instructions as orjson.

Measured and rejected:

- Presized dicts: building each object's dict at its final size from buffered members. `_PyDict_NewPresized` creates a general key table, larger than the stdlib's str-only one (visible in `sys.getsizeof` and memory use); `_PyDict_FromItems` (3.13+) creates the same dicts, but buffering the members cost more than the saved resizes: twitter 2–6% fewer cycles, citm, records and small 3–6% more (`perf stat`, fixed code alignment). fastsimdjson gets the member counts for free from simdjson's tape; a single-pass parser does not.
- Aligning all functions to 64 bytes and jump targets to 32 bytes (LLVM options), to make speed independent of code placement: 2–5% fewer cycles on most datasets but 3% more on `canada`, and 8% more code.
