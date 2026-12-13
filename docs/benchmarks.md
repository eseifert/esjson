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

Run of 2026-12-13 — AMD Ryzen 7 4800H (laptop, AC power), governor `performance` on all CPUs, boost off (steady 2.9 GHz), workers pinned to CPU 5, CPython 3.14.10, rustc 1.100.1, esjson at commit `c3454fb` (the same code as 0.1.0). Competitor versions as pinned in `bench/requirements.txt`. Full report: [`bench/results/2026-12-13-ryzen7-4800h-cpython3.14.md`](../bench/results/2026-12-13-ryzen7-4800h-cpython3.14.md); raw data in the `.json` next to it; tables generated with `bench/summarize.py`. ⚠ marks a library whose result differs from the stdlib's.

**`loads(str)`** — MB/s of JSON text (small.json: time per call), speed-up vs `json`

| library | twitter | citm_catalog | canada | records | unicode | small |
|---|---:|---:|---:|---:|---:|---:|
| json | 117 (1.0×) | 131 (1.0×) | 38 (1.0×) | 55 (1.0×) | 257 (1.0×) | 4,407 ns (1.0×) |
| esjson | 244 (2.1×) | 261 (2.0×) | 142 (3.7×) | 109 (2.0×) | 172 (0.7×) | 2,672 ns (1.6×) |
| orjson | 344 (2.9×) | 328 (2.5×) | 162 (4.2×) | 105 (1.9×) | 137 (0.5×) | 1,214 ns (3.6×) |
| msgspec | 249 (2.1×) | 247 (1.9×) | 137 (3.6×) | 121 (2.2×) | 169 (0.7×) | 1,169 ns (3.8×) |
| fastsimdjson | 423 (3.6×) | 376 (2.9×) | 195 (5.1×) | 183 (3.3×) | 307 (1.2×) | 1,065 ns (4.1×) |
| ssrjson | 282 (2.4×) | 303 (2.3×) | 155 (4.1×) | 123 (2.2×) | 666 (2.6×) | 918 ns (4.8×) |
| ujson | 153 (1.3×) | 177 (1.4×) | 94 (2.5×) | 70 (1.3×) | 111 (0.4×) | 2,358 ns (1.9×) |
| simplejson | 126 (1.1×) | 134 (1.0×) | 36 (0.9×) | 54 (1.0×) | 66 (0.3×) | 4,855 ns (0.9×) |
| rapidjson | 138 (1.2×) | 160 (1.2×) | 39 (1.0×) | 57 (1.0×) | 142 (0.6×) | 2,873 ns (1.5×) |
| pysimdjson | 196 (1.7×) | 209 (1.6×) | 146 (3.8×) | 73 (1.3×) | 165 (0.6×) | 3,063 ns (1.4×) |
| yyjson | 123 (1.1×) ⚠ | 146 (1.1×) ⚠ | 91 (2.4×) | 60 (1.1×) | 97 (0.4×) ⚠ | 3,173 ns (1.4×) |

**`loads(str)`** — extra peak RSS during one call (MB)

| library | twitter | citm_catalog | canada | records | unicode |
|---|---:|---:|---:|---:|---:|
| json | 0.6 | 3.2 | 8.7 | 20.6 | 2.3 |
| esjson | 1.6 | 4.9 | 8.2 | 20.6 | 3.8 |
| orjson | 2.4 | 7.4 | 12.5 | 35.9 | 5.1 |
| msgspec | 1.7 | 5.1 | 9.1 | 20.8 | 3.8 |
| fastsimdjson | 2.9 | 6.8 | 12.1 | 33.4 | 5.7 |
| ssrjson | 1.2 | 3.7 | 8.3 | 22.5 | 2.7 |
| ujson | 2.0 | 6.2 | 10.8 | 37.4 | 3.8 |
| simplejson | 1.6 | 3.3 | 8.8 | 20.6 | 6.4 |
| rapidjson | 2.1 | 6.7 | 11.0 | 26.2 | 5.0 |
| pysimdjson | 3.1 | 8.1 | 11.9 | 45.9 | 5.6 |
| yyjson | 3.2 | 9.1 | 12.7 | 45.8 | 4.7 |

**`loads(bytes)`** — MB/s of JSON text (small.json: time per call), speed-up vs `json`

| library | twitter | citm_catalog | canada | records | unicode | small |
|---|---:|---:|---:|---:|---:|---:|
| json | 69 (1.0×) | 106 (1.0×) | 37 (1.0×) | 54 (1.0×) | 115 (1.0×) | 5,351 ns (1.0×) |
| esjson | 150 (2.2×) | 253 (2.4×) | 139 (3.7×) | 110 (2.0×) | 109 (0.9×) | 2,740 ns (2.0×) |
| orjson | 197 (2.9×) | 326 (3.1×) | 162 (4.3×) | 104 (1.9×) | 136 (1.2×) | 1,242 ns (4.3×) |
| msgspec | 170 (2.5×) | 245 (2.3×) | 138 (3.7×) | 121 (2.2×) | 171 (1.5×) | 1,153 ns (4.6×) |
| fastsimdjson | 337 (4.9×) | 387 (3.6×) | 192 (5.1×) | 181 (3.3×) | 304 (2.6×) | 1,083 ns (4.9×) |
| ssrjson | 265 (3.8×) | 321 (3.0×) | 159 (4.2×) | 119 (2.2×) | 202 (1.8×) | 958 ns (5.6×) |
| ujson | 135 (1.9×) | 206 (1.9×) | 95 (2.5×) | 73 (1.3×) | 177 (1.5×) | 1,927 ns (2.8×) |
| simplejson | 98 (1.4×) | 125 (1.2×) | 36 (1.0×) | 53 (1.0×) | 104 (0.9×) | 4,921 ns (1.1×) |
| rapidjson | 69 (1.0×) | 103 (1.0×) | 37 (1.0×) | 53 (1.0×) | 61 (0.5×) | 2,931 ns (1.8×) |
| pysimdjson | 167 (2.4×) | 210 (2.0×) | 146 (3.9×) | 72 (1.3×) | 165 (1.4×) | 3,080 ns (1.7×) |
| yyjson | 121 (1.8×) ⚠ | 131 (1.2×) ⚠ | 90 (2.4×) | 59 (1.1×) | 96 (0.8×) ⚠ | 3,196 ns (1.7×) |

**`loads(bytes)`** — extra peak RSS during one call (MB)

| library | twitter | citm_catalog | canada | records | unicode |
|---|---:|---:|---:|---:|---:|
| json | 2.7 | 6.3 | 10.7 | 26.1 | 4.4 |
| esjson | 1.1 | 3.4 | 8.2 | 20.6 | 2.6 |
| orjson | 1.9 | 5.9 | 12.5 | 35.9 | 3.7 |
| msgspec | 1.1 | 3.3 | 9.1 | 20.8 | 2.6 |
| fastsimdjson | 2.3 | 5.2 | 12.1 | 33.4 | 4.5 |
| ssrjson | 1.8 | 5.3 | 10.3 | 27.9 | 3.8 |
| ujson | 1.4 | 4.6 | 8.8 | 31.9 | 2.7 |
| simplejson | 3.7 | 6.5 | 10.8 | 26.0 | 8.6 |
| rapidjson | 4.3 | 9.9 | 13.1 | 31.7 | 7.1 |
| pysimdjson | 2.7 | 6.5 | 11.9 | 45.9 | 4.4 |
| yyjson | 2.6 | 7.3 | 12.7 | 45.7 | 3.4 |

**`dumps()` → `str`** — MB/s of JSON text (small.json: time per call), speed-up vs `json`

| library | twitter | citm_catalog | canada | records | unicode | small |
|---|---:|---:|---:|---:|---:|---:|
| json | 201 (1.0×) | 232 (1.0×) | 24 (1.0×) | 60 (1.0×) | 146 (1.0×) | 5,772 ns (1.0×) |
| esjson | 527 (2.6×) | 593 (2.6×) | 181 (7.4×) | 237 (4.0×) | 147 (1.0×) | 1,453 ns (4.0×) |
| esjson-utf8 | 504 (2.5×) | 563 (2.4×) | 183 (7.5×) | 238 (4.0×) | 155 (1.1×) | 1,896 ns (3.0×) |
| fastsimdjson | 840 (4.2×) | 917 (4.0×) | 376 (15.4×) | 405 (6.7×) | 302 (2.1×) | 803 ns (7.2×) |
| ssrjson | 485 (2.4×) | 2,087 (9.0×) | 500 (20.4×) | 580 (9.7×) | 658 (4.5×) | 473 ns (12.2×) |
| ujson | 242 (1.2×) | 327 (1.4×) | 85 (3.5×) | 126 (2.1×) | 106 (0.7×) | 1,923 ns (3.0×) |
| simplejson | 111 (0.6×) | 72 (0.3×) | 15 (0.6×) | 38 (0.6×) | 62 (0.4×) | 10,769 ns (0.5×) |
| rapidjson | 183 (0.9×) | 326 (1.4×) | 26 (1.1×) | 73 (1.2×) | 98 (0.7×) | 2,551 ns (2.3×) |
| yyjson | 153 (0.8×) | 290 (1.3×) | 89 (3.6×) | 100 (1.7×) | 80 (0.5×) | 2,998 ns (1.9×) |

**`dumps()` → `str`** — extra peak RSS during one call (MB)

| library | twitter | citm_catalog | canada | records | unicode |
|---|---:|---:|---:|---:|---:|
| json | 0.6 | 0.6 | 3.0 | 7.2 | 4.0 |
| esjson | 1.3 | 1.1 | 5.2 | 12.3 | 7.0 |
| esjson-utf8 | 2.4 | 1.7 | 5.1 | 12.3 | 4.9 |
| fastsimdjson | 1.4 | 1.3 | 5.5 | 12.4 | 7.1 |
| ssrjson | 3.1 | 1.5 | 3.2 | 6.4 | 3.8 |
| ujson | 1.1 | 1.0 | 4.8 | 11.1 | 7.0 |
| simplejson | 0.8 | 0.6 | 3.0 | 7.2 | 4.9 |
| rapidjson | 1.4 | 1.2 | 4.9 | 11.8 | 7.6 |
| yyjson | 3.2 | 3.1 | 8.8 | 26.4 | 7.0 |

**serialize → `bytes`** — MB/s of JSON text (small.json: time per call), speed-up vs `json`

| library | twitter | citm_catalog | canada | records | unicode | small |
|---|---:|---:|---:|---:|---:|---:|
| json | 203 (1.0×) | 228 (1.0×) | 24 (1.0×) | 58 (1.0×) | 115 (1.0×) | 5,977 ns (1.0×) |
| esjson | 535 (2.6×) | 598 (2.6×) | 184 (7.7×) | 241 (4.1×) | 147 (1.3×) | 1,737 ns (3.4×) |
| esjson-utf8 | 677 (3.3×) | 610 (2.7×) | 181 (7.6×) | 243 (4.1×) | 742 (6.5×) | 1,794 ns (3.3×) |
| orjson | 1,815 (8.9×) | 2,245 (9.8×) | 491 (20.5×) | 625 (10.7×) | 2,290 (19.9×) | 467 ns (12.8×) |
| msgspec | 1,281 (6.3×) | 1,920 (8.4×) | 397 (16.6×) | 497 (8.5×) | 1,143 (10.0×) | 710 ns (8.4×) |
| fastsimdjson | 1,472 (7.2×) | 2,300 (10.1×) | 512 (21.4×) | 772 (13.2×) | 262 (2.3×) | 507 ns (11.8×) |
| ssrjson | 2,415 (11.9×) | 2,660 (11.7×) | 506 (21.2×) | 606 (10.4×) | 2,485 (21.6×) | 437 ns (13.7×) |

**serialize → `bytes`** — extra peak RSS during one call (MB)

| library | twitter | citm_catalog | canada | records | unicode |
|---|---:|---:|---:|---:|---:|
| json | 1.2 | 1.1 | 4.9 | 12.8 | 6.9 |
| esjson | 1.1 | 1.1 | 5.1 | 12.3 | 7.1 |
| esjson-utf8 | 1.2 | 1.1 | 5.3 | 12.2 | 3.7 |
| orjson | 0.6 | 0.6 | 2.5 | 5.1 | 3.4 |
| msgspec | 0.6 | 0.6 | 2.8 | 6.6 | 2.5 |
| fastsimdjson | 1.2 | 1.2 | 3.3 | 6.5 | 2.9 |
| ssrjson | 1.0 | 1.0 | 3.3 | 6.4 | 3.7 |

### Reading the numbers

- **Compared with `json`**, esjson is 2.0–3.7× faster at decoding and 2.6–7.7× faster at encoding `twitter`, `citm_catalog`, `canada` and `records`, and 1.6–4× faster for a small document, while producing exactly the same results.
- **Decoding** is close to orjson and msgspec for larger documents (0.7–1.06× orjson's throughput) and needs no more memory than `json` — about 40 % less than orjson or fastsimdjson on `records.json`. fastsimdjson and ssrjson decode 1.1–1.7× faster; the gap for small documents is mostly object creation for keys, which those libraries cache across calls (esjson deliberately keeps no state between documents, see [security.md](security.md)).
- **Encoding** to `bytes` is 2.5–4.5× slower than orjson, ssrjson and fastsimdjson, and esjson needs about twice the output size as peak memory (output buffer plus the final copy into the result object), where orjson needs about one output size.
- **Long non-ASCII text** is esjson's weak spot: decoding a `str` with mostly non-ASCII text (`unicode.json`) runs at 0.7× of `json`, because the stable C API forces a UTF-8 round trip (the `str` is encoded to UTF-8, parsed, and the strings are decoded again), while `json` works on the `str` directly. Decoding the same document from `bytes` runs at 0.9× of `json`. Encoding it with `ensure_ascii=True` (the default) is as fast as `json`; with `ensure_ascii=False`, `dumpb` is 6.5× faster, but `dumps` spends most of its time in CPython's UTF-8 decoder building the result `str`.

### Planned optimizations

- Read `str` input and build `str` output in CPython's native representation (UCS1/2/4) where the running interpreter allows it safely, avoiding the UTF-8 round trip.
- Write `dumps` output directly into the final `bytes`/`str` object to halve peak memory and save a copy.
- SIMD (SSE2/AVX2/NEON with runtime detection) for string scanning and escaping, in a small audited module outside the `unsafe`-free core.
- Fewer C-API calls per element when iterating lists and dicts.

