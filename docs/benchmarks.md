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

Every (library, operation, dataset) case runs in several **fresh interpreters** (`--processes`, default 3), each of which:

1. **checks correctness**: the result must be equivalent to the stdlib's (`loads`: equal objects; `dumps`: output parses back to the same objects; esjson's `dumps` must even be byte-identical). Libraries that differ are flagged with ⚠ in the report;
2. **measures memory**: the increase of the process' peak resident set size (`VmHWM`, reset through `/proc/self/clear_refs`) during one call — this includes the result objects and all temporary buffers;
3. **measures throughput**: calibrates the number of calls per sample to at least `--min-time` seconds (default 0.1 s), takes `--samples` samples (default 5) with a `gc.collect()` before each, and reports their median time per call. Every timed call gets **fresh inputs** (see below).

Separate processes keep caches, allocator state and memory measurements independent, and several of them average out what depends on one process' memory layout (address randomization, heap state); like pyperf's worker processes, address and hash randomization stay enabled. A case's result is the median of its processes' medians, with MB/s of JSON text; the JSON keeps each process' median, all samples' minimum and spread, and the median of the memory figures. The libraries take turns: per dataset and operation, each round starts one process per library, in an order that rotates from round to round, so slow drift (temperature, background load) affects all of them alike. Earlier runs (up to those for `be32fc2` and `c264172`) used one process with 15 samples per case.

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

Useful options: `--libs esjson,orjson`, `--ops loads_str,dumps_str`, `--datasets canada.json`, `--processes 5 --samples 9 --min-time 0.5` for more precision.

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

### Comparing two versions over several layouts

A change that promises less than about 5%, or that touches the hottest code (number and string parsing, the encoder's loops over items), is judged over several code layouts per version and on both benchmark machines (Zen 2 and Intel), not on one build each. [`bench/layouts.py`](../bench/layouts.py) builds each version several times with a random function order (lld's `--shuffle-sections`) and measures cycles and instructions per call for representative cases, the versions taking turns:

```sh
.venv-bench/bin/python bench/layouts.py build                     # HEAD and the working tree, 5 layouts each (needs ld.lld)
.venv-bench/bin/python bench/layouts.py build --revs v0.2.0,HEAD  # or any two commits
.venv-bench/bin/python bench/layouts.py measure bench/layouts --cpu 5
```

The libraries can be measured on another machine of the same platform (copy the directory, run `measure` from a checkout there). The rule: a change is kept if its instruction count does not grow (or the growth is justified, e.g. by fewer branch mispredictions) and its median cycles over the layouts get no worse than the spread between layouts on both machines. Example: the wrapping digit arithmetic (`06e17b1`) and recycling the value cache separately (`be32fc2`) together, against `1ef07c4`, two layouts each on Zen 2: decoding `canada` 2.9% fewer instructions, cycles +0.4% with a spread of 5.5–6.5% between layouts (no change in time); a small document 1.0% fewer instructions and 5.8% fewer cycles, the layouts' ranges not overlapping (a real gain).

### Instruction counts in CI

Every pull request is checked for added work: the CI job `instructions` builds the pull request and its base and runs [`bench/instructions.py`](../bench/instructions.py), which counts the instructions per call of the cases above under Valgrind's Cachegrind (cache simulation off) and fails if any case needs more than 2% more than the base. The counts are exact and repeat exactly (fixed hash seed, no `.pyc` files written; interpreter start-up and loading the dataset are subtracted by a run without calls), so they work on shared CI runners, where timing does not. Each version runs with its own Python package, so a pull request that changes the ABI between library and package can still be compared. What the counts cannot show are effects of caches, branch prediction and code placement; those need `bench/layouts.py` on real hardware. To run it locally:

```sh
python bench/instructions.py base/libesjson.so target/release/libesjson.so --base-python base/python
```

A change that needs more instructions on purpose (a correctness fix, a check) fails the job; the reason belongs in the pull request.

To profile esjson itself, build with line tables and without stripping:

```sh
CARGO_PROFILE_RELEASE_DEBUG=line-tables-only CARGO_PROFILE_RELEASE_STRIP=false cargo build --release
perf record -g -- .venv-bench/bin/python bench/run.py --worker esjson loads_str twitter.json
perf report --no-children
```

## Results

Runs of 2026-12-14 on two machines, both with CPython 3.14.10, governor `performance` on all CPUs and a fixed clock, workers pinned to one core, **fresh inputs** for every call, and 3 processes × 5 samples per case with the libraries taking turns. esjson at commit `bfa7993` (after 0.2.0; the library is the same as in `be32fc2`, the changes since 0.2.0 are listed under [Measured and kept](#planned-optimizations)). Competitor versions as pinned in `bench/requirements.txt`; tables generated with `bench/summarize.py`.

| machine | conditions | Rust | report |
|---|---|---|---|
| AMD Ryzen 7 4800H (Zen 2, laptop) | AC power, boost off (steady 2.9 GHz), workers on CPU 5, light desktop load (load average 1–2) | rustc 1.100.1 | [`…ryzen7-4800h…bfa7993-fresh.md`](../bench/results/2026-12-14-ryzen7-4800h-cpython3.14-bfa7993-fresh.md) |
| Intel Xeon E5-2640 v4 (Broadwell, server) | Turbo Boost off (steady 2.4 GHz), workers on CPU 4 of socket 0 with its second hardware thread idle, otherwise idle | rustc 1.99.1 | [`…xeon-e5-2640v4…bfa7993-fresh.md`](../bench/results/2026-12-14-xeon-e5-2640v4-cpython3.14-bfa7993-fresh.md) |

Raw data is in the `.json` next to each report. ⚠ marks a library whose result differs from the stdlib's. In the throughput and memory tables, rows are sorted by library name, and esjson's name and the best value of each column (fastest or least memory, among results identical to the stdlib's) are bold. The encoding tables have two esjson rows: the same library with the stdlib's default `ensure_ascii=True` and with `ensure_ascii=False` (see [What is measured](#what-is-measured)).

Note on output conventions: the `bytes` rows compare `dumpb(ensure_ascii=False)` with libraries that always write UTF-8. ssrjson's `dumps` ignores most `json.dumps` options (it always writes compact output without escaping non-ASCII characters), so its `str` output differs from `json.dumps`; the benchmark only checks that output parses back to the same data. See [`bench/compat_matrix.py`](../bench/compat_matrix.py) for which libraries produce the same output as `json`.

### Overview

esjson's speed-up over `json` and its rank among all benchmarked tools (1 = fastest; the other esjson variant is not counted as a competitor), per machine. Bold: among the three fastest. `json`, `ujson`, `simplejson`, `rapidjson`, `pysimdjson` and `yyjson` produce `str`; orjson and msgspec only produce `bytes`, so they appear only in the `bytes` rows; fastsimdjson and ssrjson appear in both. Encoding to `bytes` is compared with `ensure_ascii=False`, the output convention of the other tools.

| operation | machine | twitter | citm_catalog | canada | records | unicode | small |
|---|---|---:|---:|---:|---:|---:|---:|
| `loads(str)` | Ryzen 7 4800H | 1.9× · 4/11 | **2.0× · 3/11** | 3.7× · 4/11 | 2.0× · 4/11 | **1.7× · 2/11** | 2.5× · 5/11 |
| `loads(str)` | Xeon E5-2640 v4 | 1.9× · 4/11 | **2.2× · 2/11** | 3.9× · 5/11 | 2.0× · 4/11 | **1.7× · 2/11** | 2.4× · 5/11 |
| `loads(bytes)` | Ryzen 7 4800H | 3.0× · 5/11 | 2.8× · 4/11 | 3.8× · 5/11 | 2.1× · 4/11 | 1.4× · 6/11 | 3.0× · 5/11 |
| `loads(bytes)` | Xeon E5-2640 v4 | 2.2× · 4/11 | **2.9× · 3/11** | 3.9× · 5/11 | 2.1× · 4/11 | 1.3× · 6/11 | 3.0× · 5/11 |
| `dumps()` → `str` | Ryzen 7 4800H | **3.8× · 2/8** | **4.6× · 2/8** | **12.2× · 3/8** | **5.9× · 3/8** | **2.4× · 3/8** | **7.9× · 2/8** |
| `dumps()` → `str` | Xeon E5-2640 v4 | **3.7× · 1/8** | **4.2× · 2/8** | **10.8× · 3/8** | **5.9× · 3/8** | **2.3× · 3/8** | **7.8× · 2/8** |
| serialize → `bytes` (`ensure_ascii=False`) | Ryzen 7 4800H | 3.8× · 5/6 | 4.7× · 5/6 | 13.0× · 5/6 | 6.6× · 5/6 | **3.3× · 1/6** | 7.3× · 5/6 |
| serialize → `bytes` (`ensure_ascii=False`) | Xeon E5-2640 v4 | 3.6× · 5/6 | 4.4× · 5/6 | 11.3× · 5/6 | 6.3× · 5/6 | **2.5× · 1/6** | 7.4× · 5/6 |

### AMD Ryzen 7 4800H (Zen 2)

**`loads(str)`** — MB/s of JSON text (small.json: time per call), speed-up vs `json`

| library | twitter | citm_catalog | canada | records | unicode | small |
|---|---:|---:|---:|---:|---:|---:|
| **esjson** | 217 (1.9×) | 253 (2.0×) | 140 (3.7×) | 105 (2.0×) | 418 (1.7×) | 1,755 ns (2.5×) |
| fastsimdjson | 265 (2.3×) | 257 (2.0×) | **186 (5.0×)** | **177 (3.4×)** | 146 (0.6×) | 1,045 ns (4.2×) |
| json | 116 (1.0×) | 129 (1.0×) | 37 (1.0×) | 53 (1.0×) | 252 (1.0×) | 4,375 ns (1.0×) |
| msgspec | 194 (1.7×) | 187 (1.5×) | 131 (3.5×) | 112 (2.1×) | 101 (0.4×) | 1,120 ns (3.9×) |
| orjson | 233 (2.0×) | 229 (1.8×) | 153 (4.1×) | 98 (1.9×) | 92 (0.4×) | 1,207 ns (3.6×) |
| pysimdjson | 156 (1.3×) | 165 (1.3×) | 140 (3.7×) | 70 (1.3×) | 100 (0.4×) | 3,023 ns (1.4×) |
| rapidjson | 121 (1.0×) | 133 (1.0×) | 38 (1.0×) | 55 (1.1×) | 94 (0.4×) | 2,925 ns (1.5×) |
| simplejson | 129 (1.1×) | 128 (1.0×) | 35 (0.9×) | 50 (1.0×) | 247 (1.0×) | 4,933 ns (0.9×) |
| ssrjson | **289 (2.5×)** | **299 (2.3×)** | 146 (3.9×) | 114 (2.2×) | **655 (2.6×)** | **884 ns (4.9×)** |
| ujson | 154 (1.3×) | 175 (1.4×) | 90 (2.4×) | 68 (1.3×) | 109 (0.4×) | 2,411 ns (1.8×) |
| yyjson | 109 (0.9×) ⚠ | 125 (1.0×) ⚠ | 87 (2.3×) | 57 (1.1×) | 70 (0.3×) ⚠ | 3,166 ns (1.4×) |

**`loads(str)`** — extra peak RSS during one call (MB)

| library | twitter | citm_catalog | canada | records | unicode |
|---|---:|---:|---:|---:|---:|
| **esjson** | 0.9 | 3.3 | 8.3 | **17.9** | 2.5 |
| fastsimdjson | 2.9 | 6.8 | 12.1 | 33.4 | 5.7 |
| json | **0.6** | **3.2** | 8.7 | 20.6 | **2.3** |
| msgspec | 1.7 | 5.0 | 9.1 | 20.7 | 3.8 |
| orjson | 2.4 | 7.5 | 12.5 | 35.9 | 5.0 |
| pysimdjson | 3.2 | 8.0 | 11.9 | 45.9 | 5.6 |
| rapidjson | 2.1 | 6.7 | 11.0 | 26.4 | 5.0 |
| simplejson | 1.7 | 3.3 | 8.8 | 20.6 | 6.4 |
| ssrjson | 1.2 | 3.6 | **8.3** | 22.5 | 2.7 |
| ujson | 2.0 | 6.2 | 10.8 | 37.4 | 3.8 |
| yyjson | 3.2 | 9.1 | 12.7 | 45.8 | 4.7 |

**`loads(bytes)`** — MB/s of JSON text (small.json: time per call), speed-up vs `json`

| library | twitter | citm_catalog | canada | records | unicode | small |
|---|---:|---:|---:|---:|---:|---:|
| **esjson** | 252 (3.0×) | 293 (2.8×) | 139 (3.8×) | 104 (2.1×) | 164 (1.4×) | 1,773 ns (3.0×) |
| fastsimdjson | **407 (4.8×)** | **375 (3.6×)** | **188 (5.1×)** | **179 (3.6×)** | **301 (2.6×)** | 1,006 ns (5.4×) |
| json | 85 (1.0×) | 105 (1.0×) | 37 (1.0×) | 50 (1.0×) | 115 (1.0×) | 5,406 ns (1.0×) |
| msgspec | 265 (3.1×) | 246 (2.3×) | 127 (3.5×) | 113 (2.2×) | 171 (1.5×) | 1,149 ns (4.7×) |
| orjson | 333 (3.9×) | 319 (3.0×) | 149 (4.0×) | 99 (2.0×) | 136 (1.2×) | 1,220 ns (4.4×) |
| pysimdjson | 195 (2.3×) | 213 (2.0×) | 142 (3.8×) | 70 (1.4×) | 166 (1.4×) | 3,082 ns (1.8×) |
| rapidjson | 84 (1.0×) | 102 (1.0×) | 35 (1.0×) | 52 (1.0×) | 61 (0.5×) | 2,946 ns (1.8×) |
| simplejson | 119 (1.4×) | 120 (1.1×) | 35 (1.0×) | 50 (1.0×) | 107 (0.9×) | 5,069 ns (1.1×) |
| ssrjson | 367 (4.3×) | 310 (2.9×) | 152 (4.1×) | 107 (2.1×) | 202 (1.8×) | **925 ns (5.8×)** |
| ujson | 185 (2.2×) | 201 (1.9×) | 90 (2.4×) | 68 (1.4×) | 179 (1.6×) | 1,936 ns (2.8×) |
| yyjson | 126 (1.5×) ⚠ | 131 (1.2×) ⚠ | 88 (2.4×) | 56 (1.1×) | 96 (0.8×) ⚠ | 3,173 ns (1.7×) |

**`loads(bytes)`** — extra peak RSS during one call (MB)

| library | twitter | citm_catalog | canada | records | unicode |
|---|---:|---:|---:|---:|---:|
| **esjson** | **0.8** | **3.3** | **8.3** | **17.9** | **2.5** |
| fastsimdjson | 2.3 | 5.2 | 12.1 | 33.4 | 4.5 |
| json | 2.6 | 6.4 | 10.8 | 26.1 | 4.4 |
| msgspec | 1.1 | 3.4 | 9.1 | 20.8 | 2.6 |
| orjson | 1.9 | 5.7 | 12.5 | 35.9 | 3.9 |
| pysimdjson | 2.5 | 6.5 | 11.9 | 45.9 | 4.4 |
| rapidjson | 4.1 | 9.9 | 13.1 | 32.0 | 7.1 |
| simplejson | 3.7 | 6.5 | 10.8 | 26.0 | 8.6 |
| ssrjson | 1.8 | 5.3 | 10.3 | 28.0 | 3.9 |
| ujson | 1.4 | 4.6 | 8.8 | 31.9 | 2.7 |
| yyjson | 2.6 | 7.4 | 12.7 | 45.8 | 3.4 |

**`dumps()` → `str`** — MB/s of JSON text (small.json: time per call), speed-up vs `json`

| library | twitter | citm_catalog | canada | records | unicode | small |
|---|---:|---:|---:|---:|---:|---:|
| **esjson** | 762 (3.8×) | 1,035 (4.6×) | 291 (12.2×) | 317 (5.9×) | 286 (2.4×) | 727 ns (7.9×) |
| **esjson** (`ensure_ascii=False`) | 546 (2.7×) | 916 (4.1×) | 296 (12.4×) | 327 (6.1×) | 123 (1.0×) | 835 ns (6.9×) |
| fastsimdjson | **778 (3.9×)** | 895 (4.0×) | 344 (14.5×) | 321 (6.0×) | 301 (2.5×) | 849 ns (6.8×) |
| json | 200 (1.0×) | 224 (1.0×) | 24 (1.0×) | 54 (1.0×) | 121 (1.0×) | 5,769 ns (1.0×) |
| rapidjson | 171 (0.9×) | 330 (1.5×) | 25 (1.0×) | 66 (1.2×) | 71 (0.6×) | 2,539 ns (2.3×) |
| simplejson | 112 (0.6×) | 69 (0.3×) | 14 (0.6×) | 33 (0.6×) | 63 (0.5×) | 10,671 ns (0.5×) |
| ssrjson | 473 (2.4×) | **1,780 (7.9×)** | **440 (18.4×)** | **450 (8.4×)** | **644 (5.3×)** | **457 ns (12.6×)** |
| ujson | 242 (1.2×) | 316 (1.4×) | 82 (3.5×) | 115 (2.1×) | 105 (0.9×) | 1,887 ns (3.1×) |
| yyjson | 147 (0.7×) | 278 (1.2×) | 85 (3.6×) | 90 (1.7×) | 68 (0.6×) | 2,985 ns (1.9×) |

**`dumps()` → `str`** — extra peak RSS during one call (MB)

| library | twitter | citm_catalog | canada | records | unicode |
|---|---:|---:|---:|---:|---:|
| **esjson** | 1.3 | 1.1 | 5.2 | 12.3 | 7.0 |
| **esjson** (`ensure_ascii=False`) | 2.3 | 1.6 | 5.3 | 12.3 | 4.5 |
| fastsimdjson | 1.4 | 1.3 | 5.5 | 12.4 | 7.1 |
| json | **0.6** | **0.6** | 3.0 | 7.2 | 4.0 |
| rapidjson | 1.4 | 1.2 | 4.9 | 11.8 | 7.7 |
| simplejson | 0.8 | 0.6 | **3.0** | 7.2 | 4.9 |
| ssrjson | 3.1 | 1.5 | 3.2 | **6.4** | **3.8** |
| ujson | 1.1 | 1.0 | 4.9 | 11.1 | 7.0 |
| yyjson | 3.2 | 3.1 | 8.8 | 26.4 | 7.0 |

**serialize → `bytes`** — MB/s of JSON text (small.json: time per call), speed-up vs `json`

| library | twitter | citm_catalog | canada | records | unicode | small |
|---|---:|---:|---:|---:|---:|---:|
| **esjson** | 790 (4.0×) | 1,032 (4.7×) | 297 (12.8×) | 338 (6.6×) | 298 (2.9×) | 716 ns (8.3×) |
| **esjson** (`ensure_ascii=False`) | 755 (3.8×) | 1,051 (4.7×) | 301 (13.0×) | 338 (6.6×) | **338 (3.3×)** | 817 ns (7.3×) |
| fastsimdjson | 1,174 (5.9×) | 1,717 (7.7×) | **477 (20.7×)** | **563 (11.0×)** | 260 (2.5×) | 569 ns (10.5×) |
| json | 197 (1.0×) | 222 (1.0×) | 23 (1.0×) | 51 (1.0×) | 103 (1.0×) | 5,970 ns (1.0×) |
| msgspec | 854 (4.3×) | 1,558 (7.0×) | 369 (16.0×) | 409 (8.0×) | 218 (2.1×) | 693 ns (8.6×) |
| orjson | 1,061 (5.4×) | 1,738 (7.8×) | 464 (20.1×) | 484 (9.4×) | 241 (2.3×) | 454 ns (13.2×) |
| ssrjson | **1,350 (6.8×)** | **1,961 (8.8×)** | 456 (19.7×) | 471 (9.2×) | 241 (2.3×) | **428 ns (14.0×)** |

**serialize → `bytes`** — extra peak RSS during one call (MB)

| library | twitter | citm_catalog | canada | records | unicode |
|---|---:|---:|---:|---:|---:|
| **esjson** | 1.3 | 1.1 | 5.3 | 12.1 | 6.9 |
| **esjson** (`ensure_ascii=False`) | 1.1 | 1.1 | 5.3 | 12.2 | **2.4** |
| fastsimdjson | 1.2 | 1.2 | 3.3 | 6.5 | 2.9 |
| json | 1.2 | 1.1 | 5.0 | 12.8 | 6.9 |
| msgspec | 0.6 | 0.6 | 2.8 | 6.6 | 2.5 |
| orjson | **0.6** | **0.6** | **2.5** | **5.1** | 3.4 |
| ssrjson | 1.0 | 1.0 | 3.3 | 6.4 | 3.7 |

### Intel Xeon E5-2640 v4 (Broadwell)

Peak memory agrees with the laptop's within 0.3 MB for esjson and 0.7 MB for every library (see the report), so only throughput is shown here.

**`loads(str)`** — MB/s of JSON text (small.json: time per call), speed-up vs `json`

| library | twitter | citm_catalog | canada | records | unicode | small |
|---|---:|---:|---:|---:|---:|---:|
| **esjson** | 170 (1.9×) | 251 (2.2×) | 133 (3.9×) | 104 (2.0×) | 387 (1.7×) | 1,982 ns (2.4×) |
| fastsimdjson | 210 (2.3×) | 238 (2.1×) | **165 (4.8×)** | **166 (3.2×)** | 127 (0.6×) | 1,182 ns (4.1×) |
| json | 91 (1.0×) | 116 (1.0×) | 34 (1.0×) | 51 (1.0×) | 222 (1.0×) | 4,839 ns (1.0×) |
| msgspec | 154 (1.7×) | 163 (1.4×) | 138 (4.0×) | 114 (2.2×) | 91 (0.4×) | 1,310 ns (3.7×) |
| orjson | 207 (2.3×) | 208 (1.8×) | 151 (4.4×) | 95 (1.9×) | 77 (0.3×) | 1,450 ns (3.3×) |
| pysimdjson | 133 (1.5×) | 163 (1.4×) | 126 (3.7×) | 74 (1.4×) | 91 (0.4×) | 3,053 ns (1.6×) |
| rapidjson | 101 (1.1×) | 123 (1.1×) | 34 (1.0×) | 58 (1.1×) | 84 (0.4×) | 2,891 ns (1.7×) |
| simplejson | 114 (1.3×) | 122 (1.1×) | 33 (1.0×) | 50 (1.0×) | 252 (1.1×) | 5,366 ns (0.9×) |
| ssrjson | **254 (2.8×)** | **274 (2.4×)** | 142 (4.1×) | 122 (2.4×) | **607 (2.7×)** | **1,109 ns (4.4×)** |
| ujson | 115 (1.3×) | 166 (1.4×) | 84 (2.4×) | 65 (1.3×) | 100 (0.4×) | 2,747 ns (1.8×) |
| yyjson | 86 (0.9×) ⚠ | 111 (1.0×) ⚠ | 76 (2.2×) | 51 (1.0×) | 57 (0.3×) ⚠ | 3,810 ns (1.3×) |

**`loads(bytes)`** — MB/s of JSON text (small.json: time per call), speed-up vs `json`

| library | twitter | citm_catalog | canada | records | unicode | small |
|---|---:|---:|---:|---:|---:|---:|
| **esjson** | 187 (2.2×) | 289 (2.9×) | 135 (3.9×) | 104 (2.1×) | 148 (1.3×) | 1,979 ns (3.0×) |
| fastsimdjson | **339 (4.0×)** | **384 (3.8×)** | **165 (4.8×)** | **167 (3.3×)** | **255 (2.3×)** | 1,191 ns (5.0×) |
| json | 86 (1.0×) | 101 (1.0×) | 34 (1.0×) | 51 (1.0×) | 113 (1.0×) | 6,006 ns (1.0×) |
| msgspec | 183 (2.1×) | 209 (2.1×) | 138 (4.0×) | 115 (2.3×) | 150 (1.3×) | 1,308 ns (4.6×) |
| orjson | 282 (3.3×) | 315 (3.1×) | 151 (4.4×) | 94 (1.9×) | 115 (1.0×) | 1,506 ns (4.0×) |
| pysimdjson | 174 (2.0×) | 222 (2.2×) | 126 (3.7×) | 74 (1.5×) | 148 (1.3×) | 3,070 ns (2.0×) |
| rapidjson | 81 (0.9×) | 100 (1.0×) | 34 (1.0×) | 53 (1.1×) | 59 (0.5×) | 3,129 ns (1.9×) |
| simplejson | 102 (1.2×) | 109 (1.1×) | 33 (0.9×) | 50 (1.0×) | 110 (1.0×) | 6,050 ns (1.0×) |
| ssrjson | 283 (3.3×) | 289 (2.9×) | 143 (4.2×) | 115 (2.3×) | 176 (1.6×) | **1,142 ns (5.3×)** |
| ujson | 124 (1.4×) | 167 (1.7×) | 84 (2.5×) | 66 (1.3×) | 162 (1.4×) | 2,719 ns (2.2×) |
| yyjson | 100 (1.2×) ⚠ | 126 (1.2×) ⚠ | 76 (2.2×) | 51 (1.0×) | 75 (0.7×) ⚠ | 4,028 ns (1.5×) |

**`dumps()` → `str`** — MB/s of JSON text (small.json: time per call), speed-up vs `json`

| library | twitter | citm_catalog | canada | records | unicode | small |
|---|---:|---:|---:|---:|---:|---:|
| **esjson** | **625 (3.7×)** | 862 (4.2×) | 239 (10.8×) | 295 (5.9×) | 243 (2.3×) | 810 ns (7.8×) |
| **esjson** (`ensure_ascii=False`) | 403 (2.4×) | 725 (3.5×) | 239 (10.8×) | 298 (5.9×) | 109 (1.0×) | 935 ns (6.8×) |
| fastsimdjson | 621 (3.7×) | 751 (3.7×) | 280 (12.6×) | 303 (6.0×) | 270 (2.6×) | 887 ns (7.2×) |
| json | 169 (1.0×) | 205 (1.0×) | 22 (1.0×) | 50 (1.0×) | 105 (1.0×) | 6,346 ns (1.0×) |
| rapidjson | 176 (1.0×) | 308 (1.5×) | 24 (1.1×) | 65 (1.3×) | 66 (0.6×) | 2,754 ns (2.3×) |
| simplejson | 100 (0.6×) | 76 (0.4×) | 15 (0.7×) | 36 (0.7×) | 60 (0.6×) | 10,875 ns (0.6×) |
| ssrjson | 483 (2.9×) | **1,254 (6.1×)** | **393 (17.7×)** | **450 (9.0×)** | **693 (6.6×)** | **533 ns (11.9×)** |
| ujson | 233 (1.4×) | 317 (1.5×) | 72 (3.3×) | 107 (2.1×) | 92 (0.9×) | 1,875 ns (3.4×) |
| yyjson | 129 (0.8×) | 245 (1.2×) | 74 (3.3×) | 80 (1.6×) | 56 (0.5×) | 3,318 ns (1.9×) |

**serialize → `bytes`** — MB/s of JSON text (small.json: time per call), speed-up vs `json`

| library | twitter | citm_catalog | canada | records | unicode | small |
|---|---:|---:|---:|---:|---:|---:|
| **esjson** | 647 (3.9×) | 876 (4.3×) | 242 (11.4×) | 301 (6.2×) | 250 (2.4×) | 782 ns (8.5×) |
| **esjson** (`ensure_ascii=False`) | 598 (3.6×) | 888 (4.4×) | 240 (11.3×) | 303 (6.3×) | **259 (2.5×)** | 899 ns (7.4×) |
| fastsimdjson | 1,004 (6.1×) | 1,440 (7.1×) | 378 (17.8×) | **520 (10.8×)** | 228 (2.2×) | 670 ns (9.9×) |
| json | 165 (1.0×) | 204 (1.0×) | 21 (1.0×) | 48 (1.0×) | 103 (1.0×) | 6,653 ns (1.0×) |
| msgspec | 704 (4.3×) | 1,252 (6.1×) | 298 (14.0×) | 362 (7.5×) | 190 (1.8×) | 816 ns (8.1×) |
| orjson | 846 (5.1×) | 1,349 (6.6×) | **408 (19.2×)** | 466 (9.7×) | 215 (2.1×) | 516 ns (12.9×) |
| ssrjson | **1,033 (6.3×)** | **1,483 (7.3×)** | 392 (18.5×) | 453 (9.4×) | 200 (1.9×) | **513 ns (13.0×)** |

### Reading the numbers

- **Compared with `json`**, esjson is 1.9–3.9× faster at decoding and 3.7–13× faster at encoding `twitter`, `citm_catalog`, `canada` and `records`, and 2.4–3.0× (decoding) and 7.3–8.5× (encoding) faster for a small document, on both machines, while producing exactly the same results. It is faster than `json` in every case on both machines, also when decoding mostly non-ASCII text from `bytes` (1.3–1.4×; 0.96× in 0.2.0) and when encoding it to `str` with `ensure_ascii=False` (1.0× of `json` with its default `ensure_ascii=True`; CPython has to build a non-ASCII `str` from the UTF-8 output).
- **Encoding to `str`** (what `json.dumps` returns): esjson is among the three fastest tools in every case on both machines, the fastest on `twitter` on the Xeon and second on `twitter` (laptop), `citm_catalog` and `small`; elsewhere fastsimdjson is up to 1.2× faster, ssrjson up to 1.7× on the large documents and 2.3× (laptop) to 2.9× (Xeon) on `unicode`.
- **Encoding to `bytes`**: on mostly non-ASCII text (`unicode`), esjson is the fastest tool on both machines (the others need 1.1–1.5× its time), because it encodes strings straight from their storage; on the other datasets msgspec is 1.1–1.5× faster, orjson 1.4–1.7×, fastsimdjson 1.5–1.7×, ssrjson 1.4–1.9×.
- **Decoding** ranks 2nd to 6th of 11 and reaches 0.66–1.21× of orjson's throughput on the large documents: fastsimdjson is up to 1.8× faster, ssrjson and orjson up to 1.5×, msgspec 0.7–1.1×; for a small document they are 1.3–2.0× faster. Memory use stays at the level of `json` from `str` (0.1–0.3 MB more on `twitter`, `citm_catalog` and `unicode`, less on `canada` and `records`) and below it from `bytes`, where esjson needs the least memory of all libraries on every large document (`records`: 17.9 MB, `json` 26.1 MB).
- **Non-ASCII text**: esjson parses a `str` in its own representation (Latin-1, UCS-2 or UCS-4 code units), like ssrjson: `unicode.json` as `str` runs at 1.7× of `json`, second after ssrjson. From `bytes`, CPython's UTF-8 decoder creates the strings; since UTF-8 is no longer validated in a separate pass first, that runs at 1.3–1.4× of `json` (rank 6 of 11, 8 in 0.2.0); SIMD transcoding (planned) could do better.
- **Since 0.2.0**, measured with [`bench/layouts.py`](#comparing-two-versions-over-several-layouts) on both machines: `v0.2.0` (`0f82d35`) against `8a5d65c` (the library of the runs above), 5 code layouts each; change of the median cycles and instructions per call, and the larger of the two versions' spreads between layouts:

| operation | dataset | Zen 2: cycles | instructions | spread | Xeon: cycles | instructions | spread |
|---|---|---:|---:|---:|---:|---:|---:|
| `loads(str)` | canada | -3.2% | -7.2% | 9% | -4.4% | -6.7% | 4% |
| `loads(bytes)` | twitter | -4.8% | -7.4% | 12% | -7.3% | -6.6% | 9% |
| `loads(bytes)` | records | +1.5% | -1.7% | 10% | -2.5% | -1.5% | 5% |
| `loads(str)` | citm_catalog | +0.5% | +0.0% | 8% | +0.9% | +0.1% | 9% |
| `loads(str)` | small | +1.1% | +1.3% | 12% | +2.6% | +1.5% | 7% |
| `dumps()` → `str` | twitter | +1.3% | -0.2% | 5% | -0.4% | -0.1% | 1% |
| `dumps()` → `str` | unicode | -0.7% | -0.1% | 6% | -0.5% | -0.1% | 1% |
| `dumpb()` | canada | -3.3% | +1.9% | 3% | -4.6% | +1.8% | 9% |
| `dumps()` → `str` | citm_catalog | +0.7% | -0.7% | 9% | -0.2% | -0.5% | 2% |
| `dumps()` → `str` | small | -3.0% | -2.9% | 7% | -5.5% | -2.7% | 3% |

Faster on both machines: decoding `canada` (3–4%) and `twitter` (5–7%) and encoding `canada` (3–5%, with 2% more instructions but fewer mispredicted branches) and small documents (3–6%); decoding `unicode` from `bytes` takes a third less time (full runs). Slower: decoding small documents, 1–3% more cycles and 1.3–1.5% more instructions (the per-call cost of the value cache and of the digit steps). The other changes are smaller than the spread between layouts. Decoding `records` needs 13% less peak memory (17.9 instead of 20.6 MB). Single builds can show something else: the release build measured in the full runs decodes `canada` 3–10% slower than 0.2.0's on the laptop, a placement effect of that build (see [Hardware counters and profiles](#hardware-counters-and-profiles-perf)).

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
