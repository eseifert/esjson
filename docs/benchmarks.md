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

Run of 2026-12-13 — AMD Ryzen 7 4800H (laptop, AC power), governor `performance` on all CPUs, boost off (steady 2.9 GHz), workers pinned to CPU 5, light desktop load (load average 0.5–2), CPython 3.14.10, rustc 1.100.1, esjson 0.2.0 (commit `243bdfa`), **fresh inputs** for every call. Competitor versions as pinned in `bench/requirements.txt`. Full report: [`bench/results/2026-12-13-ryzen7-4800h-cpython3.14-243bdfa-fresh.md`](../bench/results/2026-12-13-ryzen7-4800h-cpython3.14-243bdfa-fresh.md); raw data in the `.json` next to it; tables generated with `bench/summarize.py`. ⚠ marks a library whose result differs from the stdlib's. In the throughput and memory tables, rows are sorted by library name, and esjson's name and the best value of each column (fastest or least memory, among results identical to the stdlib's) are bold.

Note on output conventions: the `bytes` rows compare `dumpb(ensure_ascii=False)` with libraries that always write UTF-8. ssrjson's `dumps` ignores most `json.dumps` options (it always writes compact output without escaping non-ASCII characters), so its `str` output differs from `json.dumps`; the benchmark only checks that output parses back to the same data. See [`bench/compat_matrix.py`](../bench/compat_matrix.py) for which libraries produce the same output as `json`.

### Rank of esjson among all benchmarked tools

Rank by median time in each case (1 = fastest; the other esjson variant is not counted as a competitor). Bold: among the three fastest. `json`, `ujson`, `simplejson`, `rapidjson`, `pysimdjson` and `yyjson` produce `str`; orjson and msgspec only produce `bytes`, so they appear only in the `bytes` rows; fastsimdjson and ssrjson appear in both.

| operation | variant | twitter | citm_catalog | canada | records | unicode | small |
|---|---|---:|---:|---:|---:|---:|---:|
| `loads(str)` | esjson | 4/11 | **2/11** | **3/11** | 4/11 | **2/11** | 5/11 |
| `loads(bytes)` | esjson | 5/11 | 4/11 | 4/11 | 4/11 | 8/11 | 5/11 |
| `dumps()` → `str` | esjson | **2/8** | **2/8** | **3/8** | **3/8** | **3/8** | **2/8** |
| `dumps()` → `str` | esjson (`ensure_ascii=False`) | **2/8** | **3/8** | **3/8** | **3/8** | 4/8 | **3/8** |
| serialize → `bytes` | esjson | 5/6 | 5/6 | 5/6 | 5/6 | **1/6** | 5/6 |
| serialize → `bytes` | esjson (`ensure_ascii=False`) | 5/6 | 5/6 | 5/6 | 5/6 | **1/6** | 5/6 |

**`loads(str)`** — MB/s of JSON text (small.json: time per call), speed-up vs `json`

| library | twitter | citm_catalog | canada | records | unicode | small |
|---|---:|---:|---:|---:|---:|---:|
| **esjson** | 213 (1.8×) | 262 (2.0×) | 154 (4.0×) | 108 (2.0×) | 441 (1.8×) | 1,822 ns (2.5×) |
| fastsimdjson | 275 (2.3×) | 256 (1.9×) | **194 (5.1×)** | **184 (3.4×)** | 147 (0.6×) | 1,086 ns (4.2×) |
| json | 117 (1.0×) | 132 (1.0×) | 38 (1.0×) | 53 (1.0×) | 251 (1.0×) | 4,589 ns (1.0×) |
| msgspec | 199 (1.7×) | 189 (1.4×) | 138 (3.6×) | 116 (2.2×) | 104 (0.4×) | 1,144 ns (4.0×) |
| orjson | 241 (2.0×) | 232 (1.8×) | 161 (4.2×) | 99 (1.9×) | 93 (0.4×) | 1,322 ns (3.5×) |
| pysimdjson | 155 (1.3×) | 161 (1.2×) | 149 (3.9×) | 72 (1.4×) | 105 (0.4×) | 3,219 ns (1.4×) |
| rapidjson | 120 (1.0×) | 132 (1.0×) | 39 (1.0×) | 57 (1.1×) | 96 (0.4×) | 3,000 ns (1.5×) |
| simplejson | 127 (1.1×) | 132 (1.0×) | 36 (1.0×) | 52 (1.0×) | 268 (1.1×) | 5,064 ns (0.9×) |
| ssrjson | **292 (2.5×)** | **299 (2.3×)** | 154 (4.0×) | 122 (2.3×) | **660 (2.6×)** | **932 ns (4.9×)** |
| ujson | 142 (1.2×) | 176 (1.3×) | 95 (2.5×) | 68 (1.3×) | 111 (0.4×) | 2,368 ns (1.9×) |
| yyjson | 111 (0.9×) ⚠ | 125 (0.9×) ⚠ | 91 (2.4×) | 59 (1.1×) | 72 (0.3×) ⚠ | 3,283 ns (1.4×) |

**`loads(str)`** — extra peak RSS during one call (MB)

| library | twitter | citm_catalog | canada | records | unicode |
|---|---:|---:|---:|---:|---:|
| **esjson** | 0.9 | 3.3 | **8.2** | 20.6 | 2.5 |
| fastsimdjson | 2.9 | 6.8 | 12.1 | 33.4 | 5.7 |
| json | **0.6** | **3.2** | 8.7 | 20.6 | **2.3** |
| msgspec | 1.7 | 5.0 | 9.1 | 20.8 | 3.8 |
| orjson | 2.4 | 7.4 | 12.5 | 35.8 | 5.0 |
| pysimdjson | 3.1 | 8.0 | 11.9 | 45.9 | 5.6 |
| rapidjson | 2.2 | 6.7 | 11.0 | 26.4 | 4.9 |
| simplejson | 1.7 | 3.3 | 8.8 | **20.6** | 6.4 |
| ssrjson | 1.2 | 3.7 | 8.3 | 22.5 | 2.7 |
| ujson | 2.0 | 6.2 | 10.8 | 37.4 | 3.8 |
| yyjson | 3.2 | 9.1 | 12.8 | 45.7 | 4.6 |

**`loads(bytes)`** — MB/s of JSON text (small.json: time per call), speed-up vs `json`

| library | twitter | citm_catalog | canada | records | unicode | small |
|---|---:|---:|---:|---:|---:|---:|
| **esjson** | 242 (2.7×) | 292 (2.8×) | 152 (4.0×) | 106 (1.9×) | 108 (1.0×) | 1,848 ns (3.1×) |
| fastsimdjson | **416 (4.7×)** | **383 (3.6×)** | **194 (5.1×)** | **175 (3.2×)** | **289 (2.6×)** | 1,103 ns (5.2×) |
| json | 89 (1.0×) | 106 (1.0×) | 38 (1.0×) | 55 (1.0×) | 113 (1.0×) | 5,686 ns (1.0×) |
| msgspec | 263 (2.9×) | 251 (2.4×) | 137 (3.6×) | 112 (2.0×) | 170 (1.5×) | 1,190 ns (4.8×) |
| orjson | 342 (3.8×) | 325 (3.1×) | 161 (4.3×) | 100 (1.8×) | 135 (1.2×) | 1,277 ns (4.5×) |
| pysimdjson | 196 (2.2×) | 207 (1.9×) | 149 (3.9×) | 70 (1.3×) | 157 (1.4×) | 3,195 ns (1.8×) |
| rapidjson | 84 (0.9×) | 103 (1.0×) | 35 (0.9×) | 53 (1.0×) | 58 (0.5×) | 3,153 ns (1.8×) |
| simplejson | 118 (1.3×) | 123 (1.2×) | 36 (0.9×) | 53 (1.0×) | 103 (0.9×) | 5,222 ns (1.1×) |
| ssrjson | 359 (4.0×) | 321 (3.0×) | 158 (4.2×) | 116 (2.1×) | 196 (1.7×) | **964 ns (5.9×)** |
| ujson | 183 (2.1×) | 204 (1.9×) | 95 (2.5×) | 67 (1.2×) | 174 (1.5×) | 1,971 ns (2.9×) |
| yyjson | 122 (1.4×) ⚠ | 130 (1.2×) ⚠ | 90 (2.4×) | 57 (1.0×) | 94 (0.8×) ⚠ | 3,336 ns (1.7×) |

**`loads(bytes)`** — extra peak RSS during one call (MB)

| library | twitter | citm_catalog | canada | records | unicode |
|---|---:|---:|---:|---:|---:|
| **esjson** | **1.1** | 3.4 | **8.3** | **20.6** | 2.6 |
| fastsimdjson | 2.3 | 5.2 | 12.1 | 33.4 | 4.5 |
| json | 2.7 | 6.3 | 10.7 | 26.1 | 4.5 |
| msgspec | **1.1** | **3.3** | 9.1 | 20.7 | **2.6** |
| orjson | 1.8 | 5.9 | 12.5 | 35.8 | 3.8 |
| pysimdjson | 2.5 | 6.4 | 11.9 | 45.9 | 4.4 |
| rapidjson | 4.3 | 9.9 | 13.1 | 32.0 | 7.1 |
| simplejson | 3.7 | 6.6 | 10.9 | 26.1 | 8.6 |
| ssrjson | 1.8 | 5.3 | 10.4 | 28.0 | 3.9 |
| ujson | 1.4 | 4.6 | 8.8 | 31.9 | 2.7 |
| yyjson | 2.6 | 7.4 | 12.6 | 45.7 | 3.4 |

**`dumps()` → `str`** — MB/s of JSON text (small.json: time per call), speed-up vs `json`

| library | twitter | citm_catalog | canada | records | unicode | small |
|---|---:|---:|---:|---:|---:|---:|
| **esjson** | 733 (3.8×) | 981 (4.3×) | 291 (12.1×) | 300 (5.6×) | 281 (2.0×) | 807 ns (7.5×) |
| **esjson** (`ensure_ascii=False`) | 538 (2.8×) | 875 (3.8×) | 290 (12.1×) | 299 (5.6×) | 118 (0.8×) | 921 ns (6.6×) |
| fastsimdjson | **778 (4.1×)** | 885 (3.9×) | 352 (14.7×) | 336 (6.3×) | 289 (2.1×) | 822 ns (7.3×) |
| json | 191 (1.0×) | 228 (1.0×) | 24 (1.0×) | 54 (1.0×) | 141 (1.0×) | 6,036 ns (1.0×) |
| rapidjson | 171 (0.9×) | 338 (1.5×) | 26 (1.1×) | 69 (1.3×) | 70 (0.5×) | 2,684 ns (2.2×) |
| simplejson | 112 (0.6×) | 71 (0.3×) | 15 (0.6×) | 35 (0.7×) | 64 (0.5×) | 10,583 ns (0.6×) |
| ssrjson | 467 (2.5×) | **1,777 (7.8×)** | **467 (19.4×)** | **440 (8.2×)** | **613 (4.4×)** | **460 ns (13.1×)** |
| ujson | 242 (1.3×) | 319 (1.4×) | 81 (3.4×) | 113 (2.1×) | 100 (0.7×) | 1,941 ns (3.1×) |
| yyjson | 147 (0.8×) | 278 (1.2×) | 85 (3.5×) | 89 (1.7×) | 62 (0.4×) | 3,179 ns (1.9×) |

**`dumps()` → `str`** — extra peak RSS during one call (MB)

| library | twitter | citm_catalog | canada | records | unicode |
|---|---:|---:|---:|---:|---:|
| **esjson** | 1.3 | 1.1 | 5.2 | 12.3 | 7.0 |
| **esjson** (`ensure_ascii=False`) | 2.3 | 1.7 | 5.2 | 12.2 | 4.5 |
| fastsimdjson | 1.4 | 1.3 | 5.5 | 12.4 | 7.1 |
| json | **0.6** | **0.6** | **3.0** | 7.2 | 4.0 |
| rapidjson | 1.4 | 1.2 | 5.0 | 11.8 | 7.6 |
| simplejson | 0.8 | 0.6 | **3.0** | 7.2 | 4.9 |
| ssrjson | 3.1 | 1.5 | 3.2 | **6.4** | **3.7** |
| ujson | 1.1 | 1.0 | 4.8 | 11.1 | 7.0 |
| yyjson | 3.1 | 3.1 | 8.8 | 26.4 | 7.0 |

**serialize → `bytes`** — MB/s of JSON text (small.json: time per call), speed-up vs `json`

| library | twitter | citm_catalog | canada | records | unicode | small |
|---|---:|---:|---:|---:|---:|---:|
| **esjson** | 806 (4.0×) | 1,006 (4.4×) | 280 (12.3×) | 300 (6.1×) | 290 (3.0×) | 788 ns (7.9×) |
| **esjson** (`ensure_ascii=False`) | 756 (3.8×) | 1,009 (4.4×) | 282 (12.4×) | 311 (6.3×) | **319 (3.3×)** | 863 ns (7.2×) |
| fastsimdjson | 1,165 (5.8×) | 1,724 (7.6×) | **455 (20.1×)** | **567 (11.5×)** | 247 (2.5×) | 600 ns (10.4×) |
| json | 200 (1.0×) | 228 (1.0×) | 23 (1.0×) | 49 (1.0×) | 97 (1.0×) | 6,218 ns (1.0×) |
| msgspec | 855 (4.3×) | 1,546 (6.8×) | 361 (15.9×) | 410 (8.3×) | 209 (2.1×) | 717 ns (8.7×) |
| orjson | 1,043 (5.2×) | 1,773 (7.8×) | 442 (19.5×) | 502 (10.2×) | 231 (2.4×) | 474 ns (13.1×) |
| ssrjson | **1,350 (6.8×)** | **2,023 (8.9×)** | 447 (19.7×) | 484 (9.8×) | 230 (2.4×) | **449 ns (13.9×)** |

**serialize → `bytes`** — extra peak RSS during one call (MB)

| library | twitter | citm_catalog | canada | records | unicode |
|---|---:|---:|---:|---:|---:|
| **esjson** | 1.2 | 1.1 | 5.2 | 12.3 | 6.9 |
| **esjson** (`ensure_ascii=False`) | 1.1 | 1.1 | 5.2 | 12.3 | **2.4** |
| fastsimdjson | 1.1 | 1.1 | 3.3 | 6.5 | 2.8 |
| json | 1.2 | 1.1 | 5.0 | 12.7 | 6.9 |
| msgspec | 0.6 | 0.6 | 2.8 | 6.6 | 2.5 |
| orjson | **0.5** | **0.6** | **2.5** | **5.2** | 3.4 |
| ssrjson | 1.0 | 1.0 | 3.3 | 6.4 | 3.7 |

### Reading the numbers

- **Compared with `json`**, esjson is 1.8–4.0× faster at decoding and 3.8–12× faster at encoding `twitter`, `citm_catalog`, `canada` and `records`, and 2.5–3.1× (decoding) and 7.5–7.9× (encoding) faster for a small document, while producing exactly the same results.
- **Encoding to `str`** (what `json.dumps` returns): esjson is among the three fastest tools in every case and second on `twitter`, `citm_catalog` and `small` (4th only for `unicode` with `ensure_ascii=False`); elsewhere fastsimdjson is up to 1.2× and ssrjson up to 1.8× faster.
- **Encoding to `bytes`**: on mostly non-ASCII text (`unicode`), esjson is the fastest tool (fastsimdjson, orjson, ssrjson and msgspec need 1.2–1.4× its time), because it encodes strings straight from their storage; on the other datasets msgspec is 1.1–1.5× faster, orjson 1.3–1.8×, fastsimdjson 1.4–1.9×, ssrjson 1.6–2.0×. Compared with the run for 0.1.0 (`8768512`), esjson's encoding is 3–19% faster on `twitter`, `citm_catalog`, `records` and `small` (short dict keys written with both separators at once, integers eight digits at a time, a cheaper escape check, a dedicated loop for lists) and unchanged on `canada` and `unicode`; the checks that turn running out of memory into `MemoryError` cost about 1%.
- **Decoding** ranks 2nd to 5th of 11 (8th for `unicode` from `bytes`) and reaches 0.71–1.13× of orjson's throughput on the large documents: fastsimdjson is up to 1.7× faster, ssrjson up to 1.5×, orjson up to 1.4×, msgspec 0.7–1.1×; for a small document they are 1.4–2.0× faster. Decoding is unchanged since 0.1.0 within the run-to-run spread. Memory use stays at the level of `json` (below it for `bytes` input).
- **Non-ASCII text**: esjson parses a `str` in its own representation (Latin-1, UCS-2 or UCS-4 code units), like ssrjson: `unicode.json` as `str` runs at 1.75× of `json`, second after ssrjson. From `bytes` it runs at 0.96× of `json`: CPython's UTF-8 decoder creates the strings, which only SIMD transcoding (planned) can beat.

### Planned optimizations

- SIMD UTF-8 → UCS transcoding for non-ASCII strings in `bytes` input, in a small audited module outside the `unsafe`-free core. SIMD string scanning and escaping (SSE2/AVX2/NEON) can gain less: scanning is 4–7% of decoding time in profiles of the datasets.
- Writing `dumps` output directly into the final object: halves peak memory; the copy it saves is under 3% of the time.
- Lower per-item overhead in the encoder, which executed 1.6–1.9× as many instructions as orjson in 0.2.0. It runs at about three instructions per cycle with almost no mispredictions, so only fewer instructions help; most of the remaining cost is C-API calls (see the analysis below).

Measured and kept since the published run, each against the commit before it (`perf stat` on CPU 5, cycles per call, median of 5 runs, unless noted):

- `loads(bytes)` checks UTF-8 only while creating strings (CPython's decoder checks them anyway) instead of in a separate pass over the whole input first: `unicode` 33% fewer cycles (27% fewer instructions), `twitter` 5%, `citm_catalog` 3%, `canada` and `small` 2%, `records` 0.4%.
- Float formatting chooses between the shortest digits and one digit more with a mask instead of a branch: which one applies depends on the digits (about every other value of `canada`), so the branch was mispredicted 0.5 times per float. `shortest_decimal` alone: 15% fewer cycles on `canada`'s floats, 11% on `records`', 21% on random bit patterns (a Rust microbenchmark over the dataset's values); `dumps`: `canada` 3.5% fewer cycles, `records` 1.1%, others unchanged.
- Float formatting counts the zeros at the end of Schubfach's digits in the digit chunks it computes anyway (`leading_zeros` of the words) instead of dividing by 10 until a non-zero digit is left. The zeros are not rare: every value with fewer digits than Schubfach's precision has them (`957.020589` comes out as `95702058900000000`), 40% of `records`' floats, and the loop's exit was mispredicted. Microbenchmark with fixed code alignment: `records`' floats 13% fewer cycles, `canada`'s 3%, short decimals (up to 8 decimal places) 31%; values in exponent notation with all 17 digits 4% more (the check for a zero at the end comes first, so that the output length, which the next value's position depends on, is known before the digits are converted; counting the zeros unconditionally cost 10% there). `dumps`: `records` 3.4% fewer cycles, `small` 4.8%, `canada` 2.2%.
- The encoder's `leave_marker` (after every container) keeps only the common case inline and moves the deep-nesting case into a cold function, so the compiler inlines it: `dumps` (fixed code alignment, as all following numbers) `small` 5.7% fewer cycles, `twitter` 4.8%, `canada` 2.6%, `citm_catalog` 1.3%.
- `loads` shares one `str` between equal short ASCII string values (2–32 bytes) of a document of 4 KiB or more with UTF-8 input, through a per-call cache (documented difference: equal values become one object). Benchmark worker, wall time per call (the memory saved also saves page faults, which `cycles:u` misses): `records` 5% faster and 13% less peak memory, `twitter` from `bytes` 2% faster and 14% less memory, `citm_catalog` and `unicode` from `bytes` 1.6–1.8% faster; `small` and non-ASCII `str` input unchanged (the cache is not used there).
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
- Analyzed with `perf`, not worth changing: the encoder runs at about three instructions per cycle with almost no branch mispredictions (3,600 per `citm_catalog` call), so only fewer instructions help, and most of the remaining per-item cost is C-API calls (`PyDict_Next` and its internals about 11% of `citm_catalog`, `Py_IncRef`/`Py_DecRef` for owning nested containers about 4.5%, which the reference rules require). For small documents, `loads` allocates its container stack once per call (`malloc` and `free` under 2%), and `_dl_tlsdesc_return` (3%) comes from libpython's own thread-state lookups in a shared libpython build, not from esjson.
- Aligning all functions to 64 bytes and jump targets to 32 bytes (LLVM options), to make speed independent of code placement: 2–5% fewer cycles on most datasets but 3% more on `canada`, and 8% more code.
