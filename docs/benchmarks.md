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
3. **measures throughput**: calibrates the number of calls per sample to at least `--min-time` seconds (default 0.1 s), takes `--samples` samples (default 15) with a `gc.collect()` before each, and reports the median time per call (plus min/stdev in the JSON) and MB/s of JSON text.

Each (library, operation, dataset) runs in a **fresh interpreter** so that caches, allocator state and memory measurements are independent.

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

Run of 2026-12-13 — AMD Ryzen 7 4800H (laptop, AC power), governor `performance` on all CPUs, boost off (steady 2.9 GHz), workers pinned to CPU 5, CPython 3.14.10, rustc 1.100.1, esjson at commit `7295e1c`. Competitor versions as pinned in `bench/requirements.txt`. Full report: [`bench/results/2026-12-13-ryzen7-4800h-cpython3.14-7295e1c.md`](../bench/results/2026-12-13-ryzen7-4800h-cpython3.14-7295e1c.md); raw data in the `.json` next to it; tables generated with `bench/summarize.py`. ⚠ marks a library whose result differs from the stdlib's.

### Rank of esjson among all benchmarked tools

Rank by median time in each case (1 = fastest; the other esjson variant is not counted as a competitor). Bold: among the three fastest. `json`, `ujson`, `simplejson`, `rapidjson`, `pysimdjson` and `yyjson` produce `str`; orjson and msgspec only produce `bytes`, so they appear only in the `bytes` rows; fastsimdjson and ssrjson appear in both.

| operation | variant | twitter | citm_catalog | canada | records | unicode | small |
|---|---|---:|---:|---:|---:|---:|---:|
| `loads(str)` | esjson | 5/11 | 4/11 | 4/11 | 4/11 | 5/11 | 5/11 |
| `loads(bytes)` | esjson | 5/11 | 4/11 | 4/11 | 4/11 | 8/11 | 5/11 |
| `dumps()` → `str` | esjson | **2/8** | **3/8** | **3/8** | **3/8** | **3/8** | **3/8** |
| `dumps()` → `str` | esjson (`ensure_ascii=False`) | **2/8** | **3/8** | **3/8** | **3/8** | **3/8** | **3/8** |
| serialize → `bytes` | esjson | 5/6 | 5/6 | 5/6 | 5/6 | 5/6 | 5/6 |
| serialize → `bytes` | esjson (`ensure_ascii=False`) | 5/6 | 5/6 | 5/6 | 5/6 | 4/6 | 5/6 |

**`loads(str)`** — MB/s of JSON text (small.json: time per call), speed-up vs `json`

| library | twitter | citm_catalog | canada | records | unicode | small |
|---|---:|---:|---:|---:|---:|---:|
| json | 115 (1.0×) | 133 (1.0×) | 38 (1.0×) | 55 (1.0×) | 253 (1.0×) | 4,371 ns (1.0×) |
| esjson | 250 (2.2×) | 280 (2.1×) | 149 (3.9×) | 113 (2.1×) | 169 (0.7×) | 1,638 ns (2.7×) |
| orjson | 359 (3.1×) | 336 (2.5×) | 162 (4.2×) | 104 (1.9×) | 138 (0.5×) | 1,243 ns (3.5×) |
| msgspec | 267 (2.3×) | 255 (1.9×) | 138 (3.6×) | 121 (2.2×) | 171 (0.7×) | 1,153 ns (3.8×) |
| fastsimdjson | 421 (3.7×) | 388 (2.9×) | 194 (5.1×) | 183 (3.3×) | 311 (1.2×) | 1,023 ns (4.3×) |
| ssrjson | 292 (2.5×) | 305 (2.3×) | 155 (4.1×) | 125 (2.3×) | 670 (2.6×) | 920 ns (4.7×) |
| ujson | 157 (1.4×) | 178 (1.3×) | 93 (2.4×) | 71 (1.3×) | 112 (0.4×) | 2,390 ns (1.8×) |
| simplejson | 132 (1.1×) | 136 (1.0×) | 36 (0.9×) | 54 (1.0×) | 67 (0.3×) | 4,971 ns (0.9×) |
| rapidjson | 142 (1.2×) | 161 (1.2×) | 39 (1.0×) | 57 (1.0×) | 145 (0.6×) | 2,986 ns (1.5×) |
| pysimdjson | 202 (1.8×) | 212 (1.6×) | 148 (3.9×) | 73 (1.3×) | 166 (0.7×) | 3,037 ns (1.4×) |
| yyjson | 132 (1.1×) ⚠ | 148 (1.1×) ⚠ | 90 (2.4×) | 60 (1.1×) | 97 (0.4×) ⚠ | 3,227 ns (1.4×) |

**`loads(str)`** — extra peak RSS during one call (MB)

| library | twitter | citm_catalog | canada | records | unicode |
|---|---:|---:|---:|---:|---:|
| json | 0.6 | 3.2 | 8.7 | 20.6 | 2.3 |
| esjson | 1.6 | 4.9 | 8.2 | 20.5 | 3.8 |
| orjson | 2.4 | 7.6 | 12.6 | 35.9 | 5.1 |
| msgspec | 1.7 | 5.0 | 9.1 | 20.8 | 3.9 |
| fastsimdjson | 2.9 | 6.8 | 12.1 | 33.4 | 5.7 |
| ssrjson | 1.2 | 3.7 | 8.3 | 22.5 | 2.7 |
| ujson | 2.0 | 6.2 | 10.8 | 37.4 | 3.8 |
| simplejson | 1.7 | 3.3 | 8.8 | 20.5 | 6.4 |
| rapidjson | 2.1 | 6.7 | 11.0 | 26.4 | 5.0 |
| pysimdjson | 3.1 | 8.0 | 11.9 | 45.9 | 5.6 |
| yyjson | 3.2 | 9.1 | 12.7 | 45.8 | 4.7 |

**`loads(bytes)`** — MB/s of JSON text (small.json: time per call), speed-up vs `json`

| library | twitter | citm_catalog | canada | records | unicode | small |
|---|---:|---:|---:|---:|---:|---:|
| json | 90 (1.0×) | 108 (1.0×) | 38 (1.0×) | 55 (1.0×) | 116 (1.0×) | 5,352 ns (1.0×) |
| esjson | 239 (2.6×) | 266 (2.5×) | 150 (4.0×) | 113 (2.1×) | 109 (0.9×) | 1,683 ns (3.2×) |
| orjson | 349 (3.9×) | 329 (3.1×) | 162 (4.3×) | 106 (1.9×) | 137 (1.2×) | 1,241 ns (4.3×) |
| msgspec | 264 (2.9×) | 252 (2.3×) | 138 (3.6×) | 122 (2.2×) | 171 (1.5×) | 1,147 ns (4.7×) |
| fastsimdjson | 433 (4.8×) | 387 (3.6×) | 194 (5.1×) | 178 (3.3×) | 309 (2.7×) | 1,071 ns (5.0×) |
| ssrjson | 380 (4.2×) | 324 (3.0×) | 159 (4.2×) | 120 (2.2×) | 206 (1.8×) | 958 ns (5.6×) |
| ujson | 189 (2.1×) | 207 (1.9×) | 94 (2.5×) | 70 (1.3×) | 182 (1.6×) | 1,871 ns (2.9×) |
| simplejson | 124 (1.4×) | 126 (1.2×) | 36 (0.9×) | 53 (1.0×) | 108 (0.9×) | 4,861 ns (1.1×) |
| rapidjson | 85 (0.9×) | 103 (1.0×) | 37 (1.0×) | 52 (0.9×) | 61 (0.5×) | 3,083 ns (1.7×) |
| pysimdjson | 201 (2.2×) | 213 (2.0×) | 149 (3.9×) | 73 (1.3×) | 167 (1.4×) | 3,087 ns (1.7×) |
| yyjson | 133 (1.5×) ⚠ | 132 (1.2×) ⚠ | 91 (2.4×) | 60 (1.1×) | 97 (0.8×) ⚠ | 3,181 ns (1.7×) |

**`loads(bytes)`** — extra peak RSS during one call (MB)

| library | twitter | citm_catalog | canada | records | unicode |
|---|---:|---:|---:|---:|---:|
| json | 2.7 | 6.4 | 10.8 | 26.0 | 4.4 |
| esjson | 1.1 | 3.4 | 8.2 | 20.5 | 2.7 |
| orjson | 1.9 | 5.9 | 12.5 | 35.9 | 3.9 |
| msgspec | 1.1 | 3.3 | 9.1 | 20.8 | 2.6 |
| fastsimdjson | 2.3 | 5.2 | 12.1 | 33.4 | 4.5 |
| ssrjson | 1.8 | 5.3 | 10.3 | 27.9 | 3.9 |
| ujson | 1.4 | 4.6 | 8.8 | 31.9 | 2.7 |
| simplejson | 3.8 | 6.6 | 10.8 | 26.0 | 8.6 |
| rapidjson | 4.1 | 9.9 | 13.1 | 32.0 | 7.1 |
| pysimdjson | 2.5 | 6.4 | 11.9 | 45.9 | 4.4 |
| yyjson | 2.6 | 7.3 | 12.7 | 45.7 | 3.3 |

**`dumps()` → `str`** — MB/s of JSON text (small.json: time per call), speed-up vs `json`

| library | twitter | citm_catalog | canada | records | unicode | small |
|---|---:|---:|---:|---:|---:|---:|
| json | 206 (1.0×) | 232 (1.0×) | 24 (1.0×) | 60 (1.0×) | 148 (1.0×) | 5,758 ns (1.0×) |
| esjson | 558 (2.7×) | 757 (3.3×) | 240 (9.8×) | 268 (4.4×) | 154 (1.0×) | 1,028 ns (5.6×) |
| esjson-utf8 | 528 (2.6×) | 685 (3.0×) | 241 (9.8×) | 261 (4.3×) | 156 (1.1×) | 1,096 ns (5.3×) |
| fastsimdjson | 807 (3.9×) | 939 (4.1×) | 377 (15.4×) | 408 (6.8×) | 304 (2.1×) | 795 ns (7.2×) |
| ssrjson | 491 (2.4×) | 2,142 (9.2×) | 499 (20.4×) | 581 (9.6×) | 652 (4.4×) | 469 ns (12.3×) |
| ujson | 247 (1.2×) | 328 (1.4×) | 87 (3.6×) | 125 (2.1×) | 105 (0.7×) | 1,892 ns (3.0×) |
| simplejson | 112 (0.5×) | 71 (0.3×) | 16 (0.6×) | 38 (0.6×) | 63 (0.4×) | 10,589 ns (0.5×) |
| rapidjson | 183 (0.9×) | 351 (1.5×) | 27 (1.1×) | 74 (1.2×) | 98 (0.7×) | 2,548 ns (2.3×) |
| yyjson | 155 (0.8×) | 292 (1.3×) | 88 (3.6×) | 101 (1.7×) | 80 (0.5×) | 2,997 ns (1.9×) |

**`dumps()` → `str`** — extra peak RSS during one call (MB)

| library | twitter | citm_catalog | canada | records | unicode |
|---|---:|---:|---:|---:|---:|
| json | 0.6 | 0.6 | 3.0 | 7.2 | 4.0 |
| esjson | 1.2 | 1.0 | 5.3 | 12.2 | 7.1 |
| esjson-utf8 | 2.4 | 1.7 | 5.2 | 12.2 | 4.8 |
| fastsimdjson | 1.4 | 1.3 | 5.5 | 12.4 | 7.1 |
| ssrjson | 3.1 | 1.5 | 3.2 | 6.4 | 3.8 |
| ujson | 1.1 | 1.0 | 4.9 | 11.1 | 7.0 |
| simplejson | 0.8 | 0.6 | 3.0 | 7.2 | 4.9 |
| rapidjson | 1.4 | 1.2 | 5.0 | 11.8 | 7.5 |
| yyjson | 3.2 | 3.2 | 8.9 | 26.3 | 7.0 |

**serialize → `bytes`** — MB/s of JSON text (small.json: time per call), speed-up vs `json`

| library | twitter | citm_catalog | canada | records | unicode | small |
|---|---:|---:|---:|---:|---:|---:|
| json | 201 (1.0×) | 229 (1.0×) | 24 (1.0×) | 58 (1.0×) | 115 (1.0×) | 5,909 ns (1.0×) |
| esjson | 585 (2.9×) | 775 (3.4×) | 240 (10.0×) | 269 (4.6×) | 153 (1.3×) | 942 ns (6.3×) |
| esjson-utf8 | 752 (3.7×) | 764 (3.3×) | 239 (10.0×) | 269 (4.6×) | 793 (6.9×) | 1,083 ns (5.5×) |
| orjson | 1,840 (9.1×) | 2,248 (9.8×) | 493 (20.6×) | 634 (11.0×) | 2,248 (19.6×) | 467 ns (12.7×) |
| msgspec | 1,284 (6.4×) | 1,921 (8.4×) | 399 (16.7×) | 500 (8.6×) | 1,138 (9.9×) | 689 ns (8.6×) |
| fastsimdjson | 1,476 (7.3×) | 2,363 (10.3×) | 509 (21.3×) | 784 (13.5×) | 262 (2.3×) | 504 ns (11.7×) |
| ssrjson | 2,442 (12.1×) | 2,729 (11.9×) | 503 (21.0×) | 608 (10.5×) | 2,414 (21.0×) | 438 ns (13.5×) |

**serialize → `bytes`** — extra peak RSS during one call (MB)

| library | twitter | citm_catalog | canada | records | unicode |
|---|---:|---:|---:|---:|---:|
| json | 1.2 | 1.1 | 4.9 | 12.7 | 6.9 |
| esjson | 1.3 | 1.1 | 5.4 | 12.3 | 7.0 |
| esjson-utf8 | 1.2 | 1.0 | 5.2 | 12.3 | 3.8 |
| orjson | 0.6 | 0.6 | 2.5 | 5.1 | 3.4 |
| msgspec | 0.6 | 0.6 | 2.8 | 6.6 | 2.4 |
| fastsimdjson | 1.2 | 1.2 | 3.3 | 6.5 | 2.9 |
| ssrjson | 1.0 | 1.0 | 3.3 | 6.4 | 3.7 |

### Reading the numbers

- **Compared with `json`**, esjson is 2.1–3.9× faster at decoding and 2.7–9.8× faster at encoding `twitter`, `citm_catalog`, `canada` and `records`, and 2.7–5.6× faster for a small document, while producing exactly the same results.
- **Encoding to `str`** (what `json.dumps` returns): esjson is among the three fastest tools in every case, behind fastsimdjson and/or ssrjson.
- **Decoding** reaches 0.7–1.08× of orjson's throughput on the large documents and ranks 4th or 5th of 11 tools: fastsimdjson decodes 1.3–1.8× faster, ssrjson up to 1.6×, orjson up to 1.5×, msgspec 0.9–1.1× as fast; for a small document they are 1.3–1.8× faster. Memory use stays at the level of `json`.
- **Encoding to `bytes`** (`dumpb(ensure_ascii=False)`, the same output convention): orjson is 2.1–2.9× faster, ssrjson 2.1–3.6×, fastsimdjson 2.0–3.1× (but 3× slower than esjson on `unicode`), msgspec 1.4–2.5×; esjson ranks 4th–5th of 6.
- **Long non-ASCII text** remains the weak spot: decoding a `str` that is mostly non-ASCII (`unicode.json`) runs at 0.67× of `json` and from `bytes` at 0.95×, because the stable C API forces UTF-8 transcoding (the `str` is encoded to UTF-8, parsed, and every string is decoded again), while `json` works on the `str` directly.

### Planned optimizations

- Decode non-ASCII strings with an own UTF-8 → UCS1/2/4 transcoder straight into new `str` objects, and parse `str` input in CPython's native representation, avoiding the UTF-8 round trip.
- An output buffer with reserved capacity and unchecked writes, and SIMD (SSE2/AVX2/NEON) string scanning and escaping, in a small audited module outside the `unsafe`-free core.
- Write `dumps` output directly into the final `bytes`/`str` object to halve peak memory and save a copy.
