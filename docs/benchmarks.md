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

By default, each timed call works on input that no library has touched before: `dumps` serializes newly built objects (a copy made with `json.loads` outside the timed region) and `loads(str)` parses a new `str` object. This matches the common case of serializing or parsing data once, and it matters: `PyUnicode_AsUTF8AndSize` — used by several libraries, and by esjson for `loads(str)` — stores a UTF-8 copy inside each non-ASCII `str` it is called on, and ssrjson writes such copies on purpose. Repeating a call on the *same* objects then measures that cache instead of the work. On `unicode.json` (serialize to `bytes`), for example, orjson takes 0.60 ms on objects it serialized before but 5.37 ms on fresh ones (ssrjson 0.69 vs 5.33 ms; esjson 4.8 vs 4.6 ms, it caches nothing). The number of fresh copies per sample is capped by a memory budget (256 MiB), so samples of large documents contain fewer calls. `bench/run.py --warm` reproduces the old behaviour (repeated calls on one input). `loads(bytes)` is unaffected (bytes objects cannot cache anything).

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

Run of 2026-12-13 — AMD Ryzen 7 4800H (laptop, AC power), governor `performance` on all CPUs, boost off (steady 2.9 GHz), workers pinned to CPU 5, CPython 3.14.10, rustc 1.100.1, esjson at commit `cce695c`, **fresh inputs** for every call. Competitor versions as pinned in `bench/requirements.txt`. Full report: [`bench/results/2026-12-13-ryzen7-4800h-cpython3.14-cce695c-fresh.md`](../bench/results/2026-12-13-ryzen7-4800h-cpython3.14-cce695c-fresh.md); raw data in the `.json` next to it; tables generated with `bench/summarize.py`. ⚠ marks a library whose result differs from the stdlib's.

Note on output conventions: the `bytes` rows compare `dumpb(ensure_ascii=False)` with libraries that always write UTF-8. ssrjson's `dumps` ignores most `json.dumps` options (it always writes compact output without escaping non-ASCII characters), so its `str` output differs from `json.dumps`; the benchmark only checks that output parses back to the same data. See [`bench/compat_matrix.py`](../bench/compat_matrix.py) for which libraries produce the same output as `json`.

### Rank of esjson among all benchmarked tools

Rank by median time in each case (1 = fastest; the other esjson variant is not counted as a competitor). Bold: among the three fastest. `json`, `ujson`, `simplejson`, `rapidjson`, `pysimdjson` and `yyjson` produce `str`; orjson and msgspec only produce `bytes`, so they appear only in the `bytes` rows; fastsimdjson and ssrjson appear in both.

| operation | variant | twitter | citm_catalog | canada | records | unicode | small |
|---|---|---:|---:|---:|---:|---:|---:|
| `loads(str)` | esjson | 5/11 | 4/11 | 5/11 | 4/11 | 7/11 | 5/11 |
| `loads(bytes)` | esjson | 5/11 | 4/11 | 5/11 | 4/11 | 8/11 | 5/11 |
| `dumps()` → `str` | esjson | **2/8** | **3/8** | **3/8** | **3/8** | **3/8** | **3/8** |
| `dumps()` → `str` | esjson (`ensure_ascii=False`) | **3/8** | **3/8** | **3/8** | **3/8** | 4/8 | **3/8** |
| serialize → `bytes` | esjson | 5/6 | 5/6 | 5/6 | 5/6 | **2/6** | 5/6 |
| serialize → `bytes` | esjson (`ensure_ascii=False`) | 5/6 | 5/6 | 5/6 | 5/6 | **1/6** | 5/6 |

**`loads(str)`** — MB/s of JSON text (small.json: time per call), speed-up vs `json`

| library | twitter | citm_catalog | canada | records | unicode | small |
|---|---:|---:|---:|---:|---:|---:|
| json | 115 (1.0×) | 125 (1.0×) | 38 (1.0×) | 55 (1.0×) | 254 (1.0×) | 4,503 ns (1.0×) |
| esjson | 193 (1.7×) | 198 (1.6×) | 142 (3.7×) | 114 (2.1×) | 105 (0.4×) | 1,767 ns (2.5×) |
| orjson | 240 (2.1×) | 223 (1.8×) | 162 (4.3×) | 106 (1.9×) | 93 (0.4×) | 1,194 ns (3.8×) |
| msgspec | 201 (1.8×) | 188 (1.5×) | 137 (3.6×) | 121 (2.2×) | 106 (0.4×) | 1,128 ns (4.0×) |
| fastsimdjson | 276 (2.4×) | 262 (2.1×) | 194 (5.1×) | 182 (3.3×) | 138 (0.5×) | 1,090 ns (4.1×) |
| ssrjson | 289 (2.5×) | 305 (2.4×) | 155 (4.1×) | 124 (2.2×) | 627 (2.5×) | 887 ns (5.1×) |
| ujson | 155 (1.4×) | 175 (1.4×) | 93 (2.4×) | 73 (1.3×) | 110 (0.4×) | 2,367 ns (1.9×) |
| simplejson | 135 (1.2×) | 132 (1.1×) | 36 (1.0×) | 53 (1.0×) | 267 (1.1×) | 4,981 ns (0.9×) |
| rapidjson | 118 (1.0×) | 133 (1.1×) | 39 (1.0×) | 58 (1.1×) | 96 (0.4×) | 3,007 ns (1.5×) |
| pysimdjson | 156 (1.4×) | 163 (1.3×) | 148 (3.9×) | 72 (1.3×) | 101 (0.4×) | 3,212 ns (1.4×) |
| yyjson | 111 (1.0×) ⚠ | 126 (1.0×) ⚠ | 91 (2.4×) | 60 (1.1×) | 70 (0.3×) ⚠ | 3,152 ns (1.4×) |

**`loads(str)`** — extra peak RSS during one call (MB)

| library | twitter | citm_catalog | canada | records | unicode |
|---|---:|---:|---:|---:|---:|
| json | 0.6 | 3.2 | 8.7 | 20.6 | 2.3 |
| esjson | 1.5 | 4.9 | 8.2 | 20.5 | 3.7 |
| orjson | 2.4 | 7.4 | 12.5 | 35.9 | 5.0 |
| msgspec | 1.7 | 5.0 | 9.1 | 20.8 | 3.8 |
| fastsimdjson | 2.9 | 6.8 | 12.1 | 33.4 | 5.7 |
| ssrjson | 1.2 | 3.6 | 8.3 | 22.5 | 2.7 |
| ujson | 2.0 | 6.2 | 10.8 | 37.4 | 3.8 |
| simplejson | 1.7 | 3.3 | 8.8 | 20.5 | 6.4 |
| rapidjson | 2.2 | 6.7 | 11.0 | 26.2 | 5.0 |
| pysimdjson | 3.1 | 8.1 | 11.9 | 45.9 | 5.6 |
| yyjson | 3.2 | 9.1 | 12.7 | 45.7 | 4.6 |

**`loads(bytes)`** — MB/s of JSON text (small.json: time per call), speed-up vs `json`

| library | twitter | citm_catalog | canada | records | unicode | small |
|---|---:|---:|---:|---:|---:|---:|
| json | 89 (1.0×) | 106 (1.0×) | 38 (1.0×) | 54 (1.0×) | 116 (1.0×) | 5,322 ns (1.0×) |
| esjson | 243 (2.7×) | 269 (2.5×) | 141 (3.7×) | 115 (2.1×) | 109 (0.9×) | 1,719 ns (3.1×) |
| orjson | 349 (3.9×) | 329 (3.1×) | 160 (4.2×) | 106 (1.9×) | 133 (1.1×) | 1,282 ns (4.2×) |
| msgspec | 266 (3.0×) | 248 (2.3×) | 138 (3.6×) | 122 (2.3×) | 169 (1.5×) | 1,161 ns (4.6×) |
| fastsimdjson | 423 (4.7×) | 388 (3.6×) | 194 (5.1×) | 184 (3.4×) | 288 (2.5×) | 1,040 ns (5.1×) |
| ssrjson | 384 (4.3×) | 319 (3.0×) | 158 (4.2×) | 121 (2.2×) | 193 (1.7×) | 975 ns (5.5×) |
| ujson | 186 (2.1×) | 206 (1.9×) | 94 (2.5×) | 73 (1.3×) | 180 (1.5×) | 1,893 ns (2.8×) |
| simplejson | 121 (1.4×) | 125 (1.2×) | 35 (0.9×) | 53 (1.0×) | 108 (0.9×) | 4,979 ns (1.1×) |
| rapidjson | 84 (0.9×) | 104 (1.0×) | 37 (1.0×) | 54 (1.0×) | 59 (0.5×) | 3,144 ns (1.7×) |
| pysimdjson | 198 (2.2×) | 213 (2.0×) | 147 (3.9×) | 73 (1.3×) | 157 (1.4×) | 3,179 ns (1.7×) |
| yyjson | 133 (1.5×) ⚠ | 132 (1.2×) ⚠ | 90 (2.4×) | 60 (1.1×) | 96 (0.8×) ⚠ | 3,334 ns (1.6×) |

**`loads(bytes)`** — extra peak RSS during one call (MB)

| library | twitter | citm_catalog | canada | records | unicode |
|---|---:|---:|---:|---:|---:|
| json | 2.7 | 6.4 | 10.7 | 26.1 | 4.5 |
| esjson | 0.9 | 3.4 | 8.2 | 20.6 | 2.7 |
| orjson | 1.9 | 5.9 | 12.5 | 35.9 | 3.8 |
| msgspec | 1.1 | 3.4 | 9.1 | 20.7 | 2.6 |
| fastsimdjson | 2.3 | 5.2 | 12.1 | 33.4 | 4.5 |
| ssrjson | 1.8 | 5.3 | 10.3 | 27.9 | 3.9 |
| ujson | 1.4 | 4.6 | 8.8 | 31.9 | 2.7 |
| simplejson | 3.7 | 6.5 | 10.8 | 26.1 | 8.6 |
| rapidjson | 4.3 | 9.9 | 13.1 | 32.0 | 7.1 |
| pysimdjson | 2.5 | 6.4 | 11.9 | 45.9 | 4.4 |
| yyjson | 2.6 | 7.3 | 12.8 | 45.8 | 3.4 |

**`dumps()` → `str`** — MB/s of JSON text (small.json: time per call), speed-up vs `json`

| library | twitter | citm_catalog | canada | records | unicode | small |
|---|---:|---:|---:|---:|---:|---:|
| json | 197 (1.0×) | 230 (1.0×) | 24 (1.0×) | 58 (1.0×) | 147 (1.0×) | 6,016 ns (1.0×) |
| esjson | 575 (2.9×) | 675 (2.9×) | 223 (9.2×) | 234 (4.1×) | 246 (1.7×) | 1,025 ns (5.9×) |
| esjson-utf8 | 420 (2.1×) | 624 (2.7×) | 219 (9.1×) | 229 (4.0×) | 116 (0.8×) | 1,136 ns (5.3×) |
| fastsimdjson | 749 (3.8×) | 894 (3.9×) | 360 (14.9×) | 352 (6.1×) | 300 (2.0×) | 814 ns (7.4×) |
| ssrjson | 461 (2.3×) | 1,765 (7.7×) | 479 (19.8×) | 469 (8.1×) | 643 (4.4×) | 481 ns (12.5×) |
| ujson | 233 (1.2×) | 315 (1.4×) | 84 (3.5×) | 121 (2.1×) | 104 (0.7×) | 1,974 ns (3.0×) |
| simplejson | 108 (0.5×) | 71 (0.3×) | 15 (0.6×) | 35 (0.6×) | 64 (0.4×) | 11,153 ns (0.5×) |
| rapidjson | 164 (0.8×) | 343 (1.5×) | 26 (1.1×) | 69 (1.2×) | 69 (0.5×) | 2,554 ns (2.4×) |
| yyjson | 140 (0.7×) | 288 (1.3×) | 86 (3.6×) | 92 (1.6×) | 65 (0.4×) | 3,155 ns (1.9×) |

**`dumps()` → `str`** — extra peak RSS during one call (MB)

| library | twitter | citm_catalog | canada | records | unicode |
|---|---:|---:|---:|---:|---:|
| json | 0.6 | 0.6 | 3.0 | 7.2 | 4.0 |
| esjson | 1.3 | 1.1 | 5.1 | 12.1 | 6.6 |
| esjson-utf8 | 2.3 | 1.7 | 5.3 | 12.1 | 4.1 |
| fastsimdjson | 1.4 | 1.3 | 5.5 | 12.4 | 7.1 |
| ssrjson | 3.1 | 1.5 | 3.2 | 6.4 | 3.8 |
| ujson | 1.1 | 1.0 | 4.9 | 11.1 | 7.0 |
| simplejson | 0.8 | 0.6 | 3.0 | 7.2 | 4.9 |
| rapidjson | 1.4 | 1.2 | 4.9 | 11.8 | 7.6 |
| yyjson | 3.2 | 3.1 | 8.8 | 26.4 | 7.0 |

**serialize → `bytes`** — MB/s of JSON text (small.json: time per call), speed-up vs `json`

| library | twitter | citm_catalog | canada | records | unicode | small |
|---|---:|---:|---:|---:|---:|---:|
| json | 199 (1.0×) | 225 (1.0×) | 23 (1.0×) | 52 (1.0×) | 99 (1.0×) | 6,157 ns (1.0×) |
| esjson | 619 (3.1×) | 686 (3.0×) | 222 (9.5×) | 236 (4.6×) | 257 (2.6×) | 1,006 ns (6.1×) |
| esjson-utf8 | 547 (2.8×) | 689 (3.1×) | 215 (9.2×) | 232 (4.5×) | 302 (3.1×) | 1,113 ns (5.5×) |
| orjson | 1,030 (5.2×) | 1,783 (7.9×) | 467 (20.0×) | 501 (9.7×) | 233 (2.4×) | 457 ns (13.5×) |
| msgspec | 823 (4.1×) | 1,560 (6.9×) | 381 (16.3×) | 412 (8.0×) | 211 (2.1×) | 689 ns (8.9×) |
| fastsimdjson | 1,118 (5.6×) | 1,730 (7.7×) | 484 (20.7×) | 591 (11.4×) | 258 (2.6×) | 571 ns (10.8×) |
| ssrjson | 1,286 (6.5×) | 2,042 (9.1×) | 482 (20.6×) | 486 (9.4×) | 233 (2.4×) | 425 ns (14.5×) |

**serialize → `bytes`** — extra peak RSS during one call (MB)

| library | twitter | citm_catalog | canada | records | unicode |
|---|---:|---:|---:|---:|---:|
| json | 1.2 | 1.1 | 5.0 | 12.7 | 7.0 |
| esjson | 1.2 | 1.1 | 5.2 | 12.1 | 6.5 |
| esjson-utf8 | 1.1 | 1.0 | 5.1 | 12.1 | 2.4 |
| orjson | 0.5 | 0.6 | 2.5 | 5.1 | 3.4 |
| msgspec | 0.6 | 0.6 | 2.8 | 6.6 | 2.5 |
| fastsimdjson | 1.2 | 1.2 | 3.3 | 6.5 | 2.9 |
| ssrjson | 1.0 | 1.0 | 3.3 | 6.4 | 3.7 |

### Reading the numbers

- **Compared with `json`**, esjson is 1.6–3.7× faster at decoding and 2.8–9.2× faster at encoding `twitter`, `citm_catalog`, `canada` and `records`, and 2.5–5.9× faster for a small document, while producing exactly the same results.
- **Encoding to `str`** (what `json.dumps` returns): esjson is among the three fastest tools in every case, behind fastsimdjson and/or ssrjson.
- **Encoding to `bytes`**: on mostly non-ASCII text (`unicode`), esjson is the fastest tool (orjson, ssrjson and msgspec need 1.3–1.4× its time), because it encodes strings straight from their storage; on the other datasets orjson, msgspec, fastsimdjson and ssrjson are 1.5–3.0× faster.
- **Decoding** reaches 0.7–1.09× of orjson's throughput on the large documents and ranks 4th or 5th of 11: fastsimdjson is 1.3–1.7× faster, ssrjson up to 1.6×, orjson up to 1.4×, msgspec 0.9–1.1×; for a small document they are 1.3–2.0× faster. Memory use stays at the level of `json`.
- **Decoding a non-ASCII `str`** is esjson's weak spot: `unicode.json` as `str` runs at 0.41× of `json` (from `bytes`: 0.94×), because the stable C API makes esjson encode the whole `str` to UTF-8 first (`PyUnicode_AsUTF8AndSize`, which also leaves that copy inside the input object) and decode every string again, while `json` works on the `str` directly. With fresh inputs this cost appears in every call; ssrjson avoids it by parsing the `str`'s own representation. esjson does the same since this run (see the CHANGELOG); new results will replace this paragraph.

### Planned optimizations

- SIMD UTF-8 → UCS transcoding for non-ASCII strings in `bytes` input, and SIMD (SSE2/AVX2/NEON) string scanning and escaping, in a small audited module outside the `unsafe`-free core.
- A cache for short repeated string values.
- Faster number formatting and writing `dumps` output directly into the final object (halves peak memory, saves a copy).

Measured and rejected:

- Presized dicts: building each object's dict at its final size from buffered members. `_PyDict_NewPresized` creates a general key table, larger than the stdlib's str-only one (visible in `sys.getsizeof` and memory use); `_PyDict_FromItems` (3.13+) creates the same dicts, but buffering the members cost more than the saved resizes: twitter 2–6% fewer cycles, citm, records and small 3–6% more (`perf stat`, fixed code alignment). fastsimdjson gets the member counts for free from simdjson's tape; a single-pass parser does not.
