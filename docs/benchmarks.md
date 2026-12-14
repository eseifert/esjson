# Benchmarks

All numbers in this repository come from [`bench/run.py`](../bench/run.py) and can be reproduced with the commands below. Raw results (JSON, including the full environment description) and a Markdown report are written to `bench/results/`.

## What is measured

| operation | meaning |
|---|---|
| `loads_str` | parse a `str` into Python objects |
| `loads_bytes` | parse UTF-8 `bytes` into Python objects |
| `dumps_str` | serialize to `str` — what `json.dumps` returns |
| `dumps_bytes` | serialize to UTF-8 `bytes` — what `orjson`/`msgspec` return; esjson: `esjson.dumpb` |

Encoding is measured for two esjson variants, which appear as two rows in the tables: **esjson** with the stdlib's defaults (`ensure_ascii=True`, output identical to `json.dumps`), and **esjson (`ensure_ascii=False`)**, the same library called with `ensure_ascii=False`. That is the output convention of orjson, msgspec and others (non-ASCII text is written as UTF-8, not as `\uXXXX` escapes) and therefore the fairer comparison for them. It is not a separate package; on `bench/run.py`'s command line the variant is called `esjson-utf8` (`--libs esjson,esjson-utf8`).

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

Power-management daemons rewrite the governor (on a profile switch, on AC/battery changes, or periodically). Find out which one is active with `systemctl list-units --type=service --state=running | grep -iE 'power|profile|tlp|tuned|cpufreq|thermald'`, then either switch that daemon to a performance setting or stop it for the duration of the benchmark:

| daemon | performance setting | stop temporarily |
|---|---|---|
| power-profiles-daemon | `powerprofilesctl set performance` (afterwards `balanced`) | `sudo systemctl stop power-profiles-daemon` |
| TLP | `CPU_SCALING_GOVERNOR_ON_AC=performance` in `/etc/tlp.conf`, then `sudo tlp start` | `sudo systemctl stop tlp` |
| tuned | `sudo tuned-adm profile throughput-performance` | `sudo systemctl stop tuned` |
| auto-cpufreq | `sudo auto-cpufreq --force=performance` (afterwards `--force=reset`) | `sudo systemctl stop auto-cpufreq` |

Vendor tools for laptops often run such a daemon too; their GUI usually offers a profile with maximum CPU performance. While a daemon is stopped, its settings (e.g. custom fan curves) are not applied and the firmware defaults take over; watch the temperatures during long runs. Set the governor via sysfs (above) after stopping the daemon, and restart the daemon when you are done.

### Hardware counters and profiles (perf)

Wall-clock time on a laptop varies by a few percent between runs; instruction counts do not. Two caveats: a change can move hot loops to other addresses and shift cycles by ±5–8% at the same instruction count (up to 10% for `canada` decoding on Zen 2, even between builds that differ only in the order of their functions, such as a build with symbols and a stripped one; 0.2.0's release build happened to be on the fast side there) (compare builds with `RUSTFLAGS="-C llvm-args=-align-all-functions=6 -C llvm-args=-align-all-nofallthru-blocks=5"` to see the effect of the change alone), and `cycles:u` does not include kernel time such as page faults, which `bench/run.py`'s wall-clock times do (check `page-faults` too). To compare two builds:

On Zen 2, such swings are usually the micro-op cache: hot code that does not fit is decoded again on every pass. `perf stat -e de_dis_uops_from_decoder.decoder_dispatched,de_dis_uops_from_decoder.opcache_dispatched` shows it (decoding `canada` from 0.2.0 sent 12M micro-ops per call through the decoder, the build with the value cache inlined into the parser loop 53M). Which code competes for the cache depends on the placement of esjson's code and of libpython's hot functions, so code that is not needed on the hot path (error handling, cache misses) belongs out of line, even when that does not change the instruction count. The effect is large and changes with every build: the 0.2.0 code decodes `canada` 9% slower when built with fixed alignment, and commits that only change the encoder moved `canada` decoding by up to 4% in cycles. Fixed alignment does not remove it (it only draws other layouts). Judge such changes by instructions and decoded micro-ops, and treat cycle differences below about 5% in these cases as placement unless they hold across several layouts (for example a stripped and an unstripped build).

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

Run of 2026-12-14 — AMD Ryzen 7 4800H (laptop, AC power), governor `performance` on all CPUs, boost off (steady 2.9 GHz), workers pinned to CPU 5, light desktop load (load average 1–2), CPython 3.14.10, rustc 1.100.1, esjson at commit `8eca3f6` (after 0.2.0; the changes since 0.2.0 are listed under [Measured and kept](#planned-optimizations)), **fresh inputs** for every call. Competitor versions as pinned in `bench/requirements.txt`. Full report: [`bench/results/2026-12-14-ryzen7-4800h-cpython3.14-8eca3f6-fresh.md`](../bench/results/2026-12-14-ryzen7-4800h-cpython3.14-8eca3f6-fresh.md); raw data in the `.json` next to it; tables generated with `bench/summarize.py`. ⚠ marks a library whose result differs from the stdlib's. In the throughput and memory tables, rows are sorted by library name, and esjson's name and the best value of each column (fastest or least memory, among results identical to the stdlib's) are bold. The encoding tables have two esjson rows: the same library with the stdlib's default `ensure_ascii=True` and with `ensure_ascii=False` (see [What is measured](#what-is-measured)).

Note on output conventions: the `bytes` rows compare `dumpb(ensure_ascii=False)` with libraries that always write UTF-8. ssrjson's `dumps` ignores most `json.dumps` options (it always writes compact output without escaping non-ASCII characters), so its `str` output differs from `json.dumps`; the benchmark only checks that output parses back to the same data. See [`bench/compat_matrix.py`](../bench/compat_matrix.py) for which libraries produce the same output as `json`.

### Rank of esjson among all benchmarked tools

Rank by median time in each case (1 = fastest; the other esjson variant is not counted as a competitor). Bold: among the three fastest. `json`, `ujson`, `simplejson`, `rapidjson`, `pysimdjson` and `yyjson` produce `str`; orjson and msgspec only produce `bytes`, so they appear only in the `bytes` rows; fastsimdjson and ssrjson appear in both.

| operation | variant | twitter | citm_catalog | canada | records | unicode | small |
|---|---|---:|---:|---:|---:|---:|---:|
| `loads(str)` | esjson | 4/11 | **3/11** | 5/11 | 4/11 | **2/11** | 5/11 |
| `loads(bytes)` | esjson | 5/11 | 4/11 | 5/11 | **3/11** | 5/11 | 5/11 |
| `dumps()` → `str` | esjson | **2/8** | **2/8** | **3/8** | **3/8** | **3/8** | **2/8** |
| `dumps()` → `str` | esjson (`ensure_ascii=False`) | **2/8** | **2/8** | **3/8** | **3/8** | 4/8 | **3/8** |
| serialize → `bytes` | esjson | 5/6 | 5/6 | 5/6 | 5/6 | **1/6** | 4/6 |
| serialize → `bytes` | esjson (`ensure_ascii=False`) | 5/6 | 5/6 | 5/6 | 5/6 | **1/6** | 5/6 |

**`loads(str)`** — MB/s of JSON text (small.json: time per call), speed-up vs `json`

| library | twitter | citm_catalog | canada | records | unicode | small |
|---|---:|---:|---:|---:|---:|---:|
| **esjson** | 219 (1.9×) | 243 (2.0×) | 135 (3.6×) | 113 (2.1×) | 438 (1.7×) | 1,767 ns (2.5×) |
| fastsimdjson | 273 (2.4×) | 243 (2.0×) | **191 (5.1×)** | **174 (3.2×)** | 146 (0.6×) | 1,022 ns (4.3×) |
| json | 115 (1.0×) | 122 (1.0×) | 38 (1.0×) | 54 (1.0×) | 250 (1.0×) | 4,362 ns (1.0×) |
| msgspec | 198 (1.7×) | 174 (1.4×) | 126 (3.4×) | 114 (2.1×) | 105 (0.4×) | 1,149 ns (3.8×) |
| orjson | 243 (2.1×) | 219 (1.8×) | 151 (4.0×) | 98 (1.8×) | 92 (0.4×) | 1,199 ns (3.6×) |
| pysimdjson | 156 (1.4×) | 163 (1.3×) | 138 (3.7×) | 68 (1.2×) | 104 (0.4×) | 3,096 ns (1.4×) |
| rapidjson | 114 (1.0×) | 129 (1.1×) | 35 (0.9×) | 55 (1.0×) | 95 (0.4×) | 2,946 ns (1.5×) |
| simplejson | 133 (1.2×) | 125 (1.0×) | 34 (0.9×) | 50 (0.9×) | 266 (1.1×) | 4,993 ns (0.9×) |
| ssrjson | **287 (2.5×)** | **294 (2.4×)** | 150 (4.0×) | 123 (2.3×) | **659 (2.6×)** | **905 ns (4.8×)** |
| ujson | 154 (1.3×) | 167 (1.4×) | 87 (2.3×) | 67 (1.2×) | 110 (0.4×) | 2,430 ns (1.8×) |
| yyjson | 113 (1.0×) ⚠ | 124 (1.0×) ⚠ | 85 (2.3×) | 58 (1.1×) | 72 (0.3×) ⚠ | 3,141 ns (1.4×) |

**`loads(str)`** — extra peak RSS during one call (MB)

| library | twitter | citm_catalog | canada | records | unicode |
|---|---:|---:|---:|---:|---:|
| **esjson** | 0.9 | 3.4 | **8.2** | **17.9** | 2.5 |
| fastsimdjson | 2.9 | 6.8 | 12.1 | 33.4 | 5.7 |
| json | **0.6** | **3.2** | 8.8 | 20.6 | **2.3** |
| msgspec | 1.7 | 5.1 | 9.0 | 20.8 | 3.8 |
| orjson | 2.4 | 7.5 | 12.6 | 35.9 | 5.0 |
| pysimdjson | 3.1 | 8.1 | 11.9 | 45.9 | 5.6 |
| rapidjson | 2.1 | 6.7 | 11.0 | 26.3 | 4.9 |
| simplejson | 1.7 | 3.3 | 8.8 | 20.6 | 6.4 |
| ssrjson | 1.2 | 3.7 | 8.3 | 22.5 | 2.7 |
| ujson | 2.0 | 6.2 | 10.8 | 37.4 | 3.9 |
| yyjson | 3.2 | 9.1 | 12.7 | 45.7 | 4.6 |

**`loads(bytes)`** — MB/s of JSON text (small.json: time per call), speed-up vs `json`

| library | twitter | citm_catalog | canada | records | unicode | small |
|---|---:|---:|---:|---:|---:|---:|
| **esjson** | 257 (2.9×) | 279 (2.8×) | 139 (3.9×) | 115 (2.1×) | 166 (1.4×) | 1,762 ns (3.1×) |
| fastsimdjson | **419 (4.7×)** | **353 (3.5×)** | **191 (5.3×)** | **178 (3.3×)** | **289 (2.5×)** | 1,106 ns (4.9×) |
| json | 89 (1.0×) | 102 (1.0×) | 36 (1.0×) | 54 (1.0×) | 115 (1.0×) | 5,378 ns (1.0×) |
| msgspec | 266 (3.0×) | 228 (2.2×) | 133 (3.7×) | 114 (2.1×) | 168 (1.5×) | 1,187 ns (4.5×) |
| orjson | 348 (3.9×) | 297 (2.9×) | 159 (4.4×) | 100 (1.9×) | 135 (1.2×) | 1,279 ns (4.2×) |
| pysimdjson | 196 (2.2×) | 202 (2.0×) | 145 (4.0×) | 72 (1.3×) | 158 (1.4×) | 3,231 ns (1.7×) |
| rapidjson | 83 (0.9×) | 97 (1.0×) | 36 (1.0×) | 50 (0.9×) | 61 (0.5×) | 3,187 ns (1.7×) |
| simplejson | 122 (1.4×) | 116 (1.1×) | 34 (0.9×) | 50 (0.9×) | 108 (0.9×) | 5,266 ns (1.0×) |
| ssrjson | 374 (4.2×) | 299 (2.9×) | 153 (4.2×) | 116 (2.2×) | 191 (1.7×) | **962 ns (5.6×)** |
| ujson | 187 (2.1×) | 189 (1.9×) | 94 (2.6×) | 67 (1.2×) | 179 (1.6×) | 1,971 ns (2.7×) |
| yyjson | 130 (1.5×) ⚠ | 125 (1.2×) ⚠ | 89 (2.5×) | 58 (1.1×) | 92 (0.8×) ⚠ | 3,377 ns (1.6×) |

**`loads(bytes)`** — extra peak RSS during one call (MB)

| library | twitter | citm_catalog | canada | records | unicode |
|---|---:|---:|---:|---:|---:|
| **esjson** | **0.8** | **3.3** | **8.4** | **17.9** | **2.5** |
| fastsimdjson | 2.3 | 5.2 | 12.1 | 33.4 | 4.5 |
| json | 2.6 | 6.5 | 10.7 | 26.1 | 4.4 |
| msgspec | 1.1 | 3.4 | 9.1 | 20.8 | 2.6 |
| orjson | 1.8 | 5.8 | 12.6 | 35.8 | 3.8 |
| pysimdjson | 2.5 | 6.5 | 11.9 | 45.9 | 4.4 |
| rapidjson | 4.1 | 9.9 | 13.1 | 32.0 | 7.1 |
| simplejson | 3.7 | 6.5 | 10.8 | 26.0 | 8.7 |
| ssrjson | 1.8 | 5.3 | 10.3 | 27.9 | 3.9 |
| ujson | 1.4 | 4.6 | 8.8 | 31.9 | 2.7 |
| yyjson | 2.7 | 7.4 | 12.8 | 45.8 | 3.3 |

**`dumps()` → `str`** — MB/s of JSON text (small.json: time per call), speed-up vs `json`

| library | twitter | citm_catalog | canada | records | unicode | small |
|---|---:|---:|---:|---:|---:|---:|
| **esjson** | 713 (3.7×) | 968 (4.5×) | 297 (12.5×) | 313 (6.1×) | 274 (1.9×) | 714 ns (8.5×) |
| **esjson** (`ensure_ascii=False`) | 534 (2.8×) | 861 (4.0×) | 297 (12.5×) | 318 (6.1×) | 124 (0.9×) | 836 ns (7.3×) |
| fastsimdjson | **760 (3.9×)** | 848 (3.9×) | 358 (15.0×) | 336 (6.5×) | 301 (2.1×) | 829 ns (7.3×) |
| json | 192 (1.0×) | 217 (1.0×) | 24 (1.0×) | 52 (1.0×) | 146 (1.0×) | 6,067 ns (1.0×) |
| rapidjson | 164 (0.9×) | 305 (1.4×) | 26 (1.1×) | 67 (1.3×) | 70 (0.5×) | 2,643 ns (2.3×) |
| simplejson | 106 (0.6×) | 67 (0.3×) | 15 (0.6×) | 35 (0.7×) | 60 (0.4×) | 11,235 ns (0.5×) |
| ssrjson | 468 (2.4×) | **1,685 (7.8×)** | **470 (19.8×)** | **444 (8.6×)** | **637 (4.4×)** | **459 ns (13.2×)** |
| ujson | 226 (1.2×) | 309 (1.4×) | 83 (3.5×) | 114 (2.2×) | 100 (0.7×) | 1,911 ns (3.2×) |
| yyjson | 146 (0.8×) | 266 (1.2×) | 85 (3.6×) | 88 (1.7×) | 68 (0.5×) | 3,095 ns (2.0×) |

**`dumps()` → `str`** — extra peak RSS during one call (MB)

| library | twitter | citm_catalog | canada | records | unicode |
|---|---:|---:|---:|---:|---:|
| **esjson** | 1.3 | 1.1 | 5.2 | 12.3 | 7.0 |
| **esjson** (`ensure_ascii=False`) | 2.3 | 1.7 | 5.4 | 12.3 | 4.6 |
| fastsimdjson | 1.4 | 1.3 | 5.5 | 12.4 | 7.1 |
| json | **0.6** | **0.6** | **3.0** | 7.2 | 4.0 |
| rapidjson | 1.4 | 1.2 | 5.0 | 11.8 | 7.6 |
| simplejson | 0.8 | 0.6 | 3.0 | 7.2 | 4.9 |
| ssrjson | 3.1 | 1.5 | 3.2 | **6.4** | **3.8** |
| ujson | 1.1 | 1.0 | 4.8 | 11.1 | 7.0 |
| yyjson | 3.2 | 3.1 | 8.8 | 26.4 | 7.0 |

**serialize → `bytes`** — MB/s of JSON text (small.json: time per call), speed-up vs `json`

| library | twitter | citm_catalog | canada | records | unicode | small |
|---|---:|---:|---:|---:|---:|---:|
| **esjson** | 770 (3.9×) | 984 (4.6×) | 301 (12.9×) | 322 (6.4×) | 300 (2.9×) | 696 ns (8.9×) |
| **esjson** (`ensure_ascii=False`) | 757 (3.9×) | 985 (4.6×) | 299 (12.9×) | 326 (6.5×) | **343 (3.3×)** | 851 ns (7.3×) |
| fastsimdjson | 1,109 (5.7×) | 1,675 (7.9×) | **477 (20.5×)** | **561 (11.1×)** | 259 (2.5×) | 578 ns (10.8×) |
| json | 196 (1.0×) | 212 (1.0×) | 23 (1.0×) | 50 (1.0×) | 103 (1.0×) | 6,226 ns (1.0×) |
| msgspec | 852 (4.3×) | 1,474 (6.9×) | 379 (16.3×) | 394 (7.8×) | 218 (2.1×) | 703 ns (8.9×) |
| orjson | 1,052 (5.4×) | 1,765 (8.3×) | 463 (19.9×) | 477 (9.5×) | 240 (2.3×) | 482 ns (12.9×) |
| ssrjson | **1,284 (6.5×)** | **1,996 (9.4×)** | 430 (18.5×) | 454 (9.0×) | 242 (2.3×) | **436 ns (14.3×)** |

**serialize → `bytes`** — extra peak RSS during one call (MB)

| library | twitter | citm_catalog | canada | records | unicode |
|---|---:|---:|---:|---:|---:|
| **esjson** | 1.3 | 1.1 | 5.4 | 12.3 | 7.0 |
| **esjson** (`ensure_ascii=False`) | 1.1 | 1.1 | 5.4 | 12.3 | 2.5 |
| fastsimdjson | 1.2 | 1.2 | 3.3 | 6.5 | 2.9 |
| json | 1.2 | 1.1 | 5.0 | 12.7 | 6.8 |
| msgspec | 0.6 | **0.6** | 2.8 | 6.6 | **2.5** |
| orjson | **0.5** | **0.6** | **2.5** | **5.2** | 3.4 |
| ssrjson | 1.0 | 1.0 | 3.3 | 6.4 | 3.7 |

### Reading the numbers

- **Compared with `json`**, esjson is 1.9–3.9× faster at decoding and 3.7–13× faster at encoding `twitter`, `citm_catalog`, `canada` and `records`, and 2.5–3.1× (decoding) and 8.5–8.9× (encoding) faster for a small document, while producing exactly the same results. With the stdlib's default options it is faster than `json` in every case, now also when decoding mostly non-ASCII text from `bytes` (1.45×; 0.96× in 0.2.0). The one case below `json` is encoding mostly non-ASCII text to `str` with `ensure_ascii=False` (0.9× of `json` with its default `ensure_ascii=True`): CPython has to build a non-ASCII `str` from the UTF-8 output.
- **Encoding to `str`** (what `json.dumps` returns): esjson is among the three fastest tools in every case and second on `twitter`, `citm_catalog` and `small` (4th only for `unicode` with `ensure_ascii=False`); elsewhere fastsimdjson is up to 1.2× faster, ssrjson up to 1.7× on the large documents and 2.3× on `unicode`.
- **Encoding to `bytes`**: on mostly non-ASCII text (`unicode`), esjson is the fastest tool (fastsimdjson, orjson, ssrjson and msgspec need 1.3–1.6× its time), because it encodes strings straight from their storage; on the other datasets msgspec is 1.1–1.5× faster, orjson 1.4–1.8×, fastsimdjson 1.5–1.7×, ssrjson 1.4–2.0×.
- **Decoding** ranks 2nd to 5th of 11 and reaches 0.74–1.15× of orjson's throughput on the large documents: fastsimdjson is up to 1.6× faster, ssrjson up to 1.5×, orjson up to 1.35×, msgspec 0.7–1.0×; for a small document they are 1.4–2.0× faster. Memory use stays at the level of `json` from `str` (0.1–0.3 MB more on `twitter`, `citm_catalog` and `unicode`, less on `canada` and `records`) and below it from `bytes`, where esjson needs the least memory of all libraries on every large document (`records`: 17.9 MB, `json` 26.1 MB).
- **Non-ASCII text**: esjson parses a `str` in its own representation (Latin-1, UCS-2 or UCS-4 code units), like ssrjson: `unicode.json` as `str` runs at 1.75× of `json`, second after ssrjson. From `bytes`, CPython's UTF-8 decoder creates the strings; since UTF-8 is no longer validated in a separate pass first, that runs at 1.45× of `json` (rank 5 of 11, 8 in 0.2.0); SIMD transcoding (planned) could do better.
- **Since 0.2.0** (run `243bdfa`; changes of the time relative to `json` in the same run, which cancels differences between the runs such as `citm_catalog`, where `json` itself was 9% slower in this run): decoding from `bytes` takes 34% less time on `unicode`, 10% on `records` and 6% on `twitter`; decoding `twitter` from `str` 5% less; encoding 10–12% less on `small`, 2–9% on `records`, 3–5% on `citm_catalog` and `canada`; decoding `records` needs 13% less peak memory (17.9 instead of 20.6 MB). Slower: decoding `canada` (12% from `str`, 5% from `bytes`) and encoding `twitter` and `unicode` with the defaults (3–6%), with the same or fewer instructions per call. These cases depend on code placement (see [Hardware counters and profiles](#hardware-counters-and-profiles-perf)): with fixed code alignment, the current code decodes `canada` 3–4% faster than 0.2.0 and encodes `twitter` and `unicode` as fast.

### Planned optimizations

- SIMD UTF-8 → UCS transcoding for non-ASCII strings in `bytes` input, in a small audited module outside the `unsafe`-free core. SIMD string scanning and escaping (SSE2/AVX2/NEON) can gain less: scanning is 4–7% of decoding time in profiles of the datasets.
- Writing `dumps` output directly into the final object: halves peak memory; the copy it saves is under 3% of the time.
- Lower per-item overhead in the encoder, which executed 1.6–1.9× as many instructions as orjson in 0.2.0. It runs at about three instructions per cycle with almost no mispredictions, so only fewer instructions help; most of the remaining cost is C-API calls (see the analysis below).

Measured and kept since 0.2.0 (all included in the run above), each against the commit before it (`perf stat` on CPU 5, cycles per call, median of 5 runs, unless noted):

- `loads(bytes)` checks UTF-8 only while creating strings (CPython's decoder checks them anyway) instead of in a separate pass over the whole input first: `unicode` 33% fewer cycles (27% fewer instructions), `twitter` 5%, `citm_catalog` 3%, `canada` and `small` 2%, `records` 0.4%.
- Float formatting chooses between the shortest digits and one digit more with a mask instead of a branch: which one applies depends on the digits (about every other value of `canada`), so the branch was mispredicted 0.5 times per float. `shortest_decimal` alone: 15% fewer cycles on `canada`'s floats, 11% on `records`', 21% on random bit patterns (a Rust microbenchmark over the dataset's values); `dumps`: `canada` 3.5% fewer cycles, `records` 1.1%, others unchanged.
- Float formatting counts the zeros at the end of Schubfach's digits in the digit chunks it computes anyway (`leading_zeros` of the words) instead of dividing by 10 until a non-zero digit is left. The zeros are not rare: every value with fewer digits than Schubfach's precision has them (`957.020589` comes out as `95702058900000000`), 40% of `records`' floats, and the loop's exit was mispredicted. Microbenchmark with fixed code alignment: `records`' floats 13% fewer cycles, `canada`'s 3%, short decimals (up to 8 decimal places) 31%; values in exponent notation with all 17 digits 4% more (the check for a zero at the end comes first, so that the output length, which the next value's position depends on, is known before the digits are converted; counting the zeros unconditionally cost 10% there). `dumps`: `records` 3.4% fewer cycles, `small` 4.8%, `canada` 2.2%.
- The encoder's `leave_marker` (after every container) keeps only the common case inline and moves the deep-nesting case into a cold function, so the compiler inlines it: `dumps` (fixed code alignment, as all following numbers) `small` 5.7% fewer cycles, `twitter` 4.8%, `canada` 2.6%, `citm_catalog` 1.3%.
- `loads` shares one `str` between equal short ASCII string values (2–32 bytes) of a document of 4 KiB or more with UTF-8 input, through a per-call cache (documented difference: equal values become one object). Benchmark worker, wall time per call (the memory saved also saves page faults, which `cycles:u` misses): `records` 5% faster and 13% less peak memory, `twitter` from `bytes` 2% faster and 14% less memory, `citm_catalog` and `unicode` from `bytes` 1.6–1.8% faster; `small` and non-ASCII `str` input unchanged (the cache is not used there).
- The value cache's miss (creating the `str`, storing it in the slot) is a function of its own instead of being inlined into the parser's main loop with the lookup: the inlined code pushed more of the loop's hot code out of the micro-op cache. Decoding `canada` (which has almost no strings) sent 25% fewer micro-ops through the decoder and took 4% fewer cycles from `str` and 6% from `bytes`; `twitter` and `citm_catalog` 1–3% fewer, encoding `unicode` 2% and `twitter` 2% fewer (placement only: the encoder is unchanged); `records` 0.6–1.4% more, `small` within 1%.
- The digit conversion and the step that appends digits to the significand use wrapping arithmetic: neither can overflow (digit lanes hold 0–9; the significand stays at 19 digits or fewer), but the overflow checks of the release build added a branch to every step of the hottest code of number parsing. `canada` 3% fewer instructions, `citm_catalog` 1.3%, `small` 1%.
- The value cache's table is recycled between calls in a slot of its own that only documents using the cache touch, instead of together with the key cache's buffers on every call: decoding `small` took 2–3% more time than in 0.2.0 after the value cache was added, now 1–1.5% (benchmark worker); `perf stat`: 2–3% fewer cycles.
- Number parsing reads up to eight digits per step, also when fewer than eight follow (one load: the digits up to the first non-digit, moved to the end of the word behind '0's, converted with the eight-digit SWAR), instead of eight at a time and the rest one by one. `canada`'s floats end in about seven digits after the first group of eight: 4% fewer instructions and 8% fewer cycles (fixed code alignment); `citm_catalog`'s 9-digit integers take a second step for their last digit: 3% more instructions, cycles unchanged; other datasets within ±1% instructions, 1–3% fewer cycles.

Measured and rejected:

- Presized dicts: building each object's dict at its final size from buffered members. `_PyDict_NewPresized` creates a general key table, larger than the stdlib's str-only one (visible in `sys.getsizeof` and memory use); `_PyDict_FromItems` (3.13+) creates the same dicts, but buffering the members cost more than the saved resizes: twitter 2–6% fewer cycles, citm, records and small 3–6% more (`perf stat`, fixed code alignment). fastsimdjson gets the member counts for free from simdjson's tape; a single-pass parser does not.
- Reading dict entries in place (`ma_keys` and the entries of combined tables, at offsets verified at import) instead of calling `PyDict_Next`. The table's location must be read again whenever Python code may have run, which includes every nested container (its items may call `default()`); in `citm_catalog` that is 21,580 of 25,869 members, and each re-read costs as much as a `PyDict_Next` call. Result: 8% more instructions and 2% fewer cycles (`perf stat`, fixed code alignment), not worth the extra unsafe code.
- Decoding non-ASCII strings of `bytes` input with a scalar UTF-8 decoder in safe Rust (count characters, pick the width, decode into the new `str`) instead of CPython's: 29% more instructions on `unicode.json` and 8% more on `twitter`; CPython's decoder needs about 3–4 instructions per byte of CJK text. Only SIMD transcoding (planned) can beat it.
- Formatting floats in fixed notation from a 128-bit register (digits left-aligned by a shift, stored directly) instead of a byte buffer that is read back at a variable offset: 0.5% more instructions and 4.5% more cycles on `canada`.
- Splitting a float's digits into integer and fraction part arithmetically (one multiplication by a reciprocal of 10^k) and writing both from registers, so that no digit is read back from a buffer just written (which stalls store-to-load forwarding about three times per float, 32 million stalls per 100 passes over `canada`'s floats). The stalls disappeared, but the digit conversion then has to wait for the digit count and the split, while the buffer version converts all digits in parallel: 13% more instructions and 21% more cycles (microbenchmark over `canada`'s floats).
- The value cache with the key cache's layout (every new value copied into an arena, hits compared there) and for every document: `records` 4% more cycles despite 59% repeated values (L1 misses up 28%, as the arena grows with every distinct value), `citm_catalog` 2.7%, `small` 9% (only misses, no repeats). Comparing hits with the cached object's characters (no arena) fixed `records`, but small documents still paid for the lookups (5–6.5% slower) and non-ASCII `str` input for converting code units (`citm_catalog` as `str` 3% slower); hence the size limit and UTF-8 input only. A cache hit saves less than it seems: CPython allocates a short `str` from its small-object pools in a few nanoseconds, while a hit hashes, reads the slot and the cached object, and calls `Py_IncRef`.
- Inlining `write_u64` into every caller (`#[inline(always)]`) in `dumps`: `citm_catalog` 0.7% fewer cycles, but 2.4% more instructions and `records` 2.5% more cycles.
- Separate steps for a group of eight digits and the digits after it (two loads of the same bytes): `canada` 2.5% fewer instructions, but `citm_catalog` and `small` 1.9% more.
- Other placements of the value cache's code, measured against the cache inlined completely (cycles, release build): only the lookup out of line: `canada` 1.7% fewer, but `twitter` from `bytes` 2.3% more; the whole string-value path out of line: `canada` 5.6% fewer, but `records` 2.8% and encoding `twitter` 3.6% more; the cached path out of line, the uncached one inline: `canada` 3.4% fewer, but encoding `unicode` 2.4% more.
- Analyzed with `perf`, not worth changing: the encoder runs at about three instructions per cycle with almost no branch mispredictions (3,600 per `citm_catalog` call), so only fewer instructions help, and most of the remaining per-item cost is C-API calls (`PyDict_Next` and its internals about 11% of `citm_catalog`, `Py_IncRef`/`Py_DecRef` for owning nested containers about 4.5%, which the reference rules require). For small documents, `loads` allocates its container stack once per call (`malloc` and `free` under 2%), and `_dl_tlsdesc_return` (3%) comes from libpython's own thread-state lookups in a shared libpython build, not from esjson.
- Aligning all functions to 64 bytes and jump targets to 32 bytes (LLVM options), to make speed independent of code placement: 2–5% fewer cycles on most datasets but 3% more on `canada`, and 8% more code.
