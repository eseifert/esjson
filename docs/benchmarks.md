# Benchmarks

All numbers in this repository come from [`bench/run.py`](../bench/run.py) and can be reproduced with the commands below. Raw results (JSON, including the full environment description) and a Markdown report are written to `bench/results/`.

## What is measured

| operation | meaning |
|---|---|
| `loads_str` | parse a `str` into Python objects |
| `loads_bytes` | parse UTF-8 `bytes` into Python objects |
| `dumps_str` | serialize to `str` — what `json.dumps` returns |
| `dumps_bytes` | serialize to UTF-8 `bytes` — what `orjson`/`msgspec` return; esjson: `esjson.dumpb` |

Encoding is measured for two esjson variants, which appear as two rows in the tables: **esjson** with the stdlib's defaults (`ensure_ascii=True`, output identical to `json.dumps`), and **esjson (`ensure_ascii=False`)**, the same library called with `ensure_ascii=False`. That is the output convention of orjson, msgspec and others (non-ASCII text is written as UTF-8, not as `\uXXXX` escapes) and therefore the fairer comparison for them. It is not a separate package; on `bench/run.py`'s command line the variant is called `esjson-utf8` (`--libs esjson,esjson-utf8`). The worker calls it with the keyword argument directly in its timing loop (`dumpb(x, ensure_ascii=False)`), as a program would; until 2026-12-20 it went through a Python function, which added about 50 ns per call.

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

For speed by document size, `bench/datasets.py` also generates **size classes** (`size-16B.json` … `size-4MiB.json`): documents of one kind at 15 sizes, in steps of 2× up to 16 KiB and 4× above, so that small documents, where per-call costs dominate, are covered finely. Each is the largest document of its kind that fits its class (stdlib formatting): below 1 KiB one object with the first members of API-style records (ints, a bool, floats, short strings, `null`, a list, a nested object, a long integer, an e-mail address, a hex id), from 1 KiB on `{"data": [record, ...]}`. The actual sizes are 9, 21, 37, 105, 216, 472 and 784 bytes, then within 6% of the class. They are not part of the default run: `bench/run.py --datasets sizes`, tables with `bench/summarize.py --sizes` (see [By document size](#by-document-size)).

## Reproducing

```sh
cargo build --release                                  # the library under test
uv venv .venv-bench
uv pip install -p .venv-bench --require-hashes -r bench/requirements.txt
.venv-bench/bin/python bench/datasets.py               # fetch + verify inputs
.venv-bench/bin/python bench/run.py --cpu 2            # all cases, pinned to CPU 2
.venv-bench/bin/python bench/compat_matrix.py          # drop-in compatibility table
.venv-bench/bin/python bench/run.py --cpu 2 --datasets sizes   # by document size (16 B to 4 MiB)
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

A change that promises less than about 5%, or that touches the hottest code (number and string parsing, the encoder's loops over items), is judged over several code layouts per version and on both benchmark machines (Zen 2 and Intel), not on one build each. [`bench/layouts.py`](../bench/layouts.py) builds each version several times with a random function order (lld's `--shuffle-sections`) and measures cycles and instructions per call for representative cases, the versions taking turns (each count minus that of the same process without calls, which starts the interpreter and reads and checks the input):

```sh
.venv-bench/bin/python bench/layouts.py build                     # HEAD and the working tree, 5 layouts each (needs ld.lld)
.venv-bench/bin/python bench/layouts.py build --revs v0.2.0,HEAD  # or any two commits
.venv-bench/bin/python bench/layouts.py measure bench/layouts --cpu 5
```

The libraries can be measured on another machine of the same platform (copy the directory, run `measure` from a checkout there); each version's Python package is stored with its libraries, so versions with different ABI versions can be compared. Results in this document from before 2026-12-21 were measured with the start-up included in the counts per call (on Zen 2 about 6.5 million instructions per call of `citm_catalog`, 40% of its count; a smaller share for cases that take longer per byte): their changes are understated by that share, their signs and order hold. The rule: a change is kept if its instruction count does not grow (or the growth is justified, e.g. by fewer branch mispredictions) and its median cycles over the layouts get no worse than the spread between layouts on both machines. Example: the wrapping digit arithmetic (`06e17b1`) and recycling the value cache separately (`be32fc2`) together, against `1ef07c4`, two layouts each on Zen 2: decoding `canada` 2.9% fewer instructions, cycles +0.4% with a spread of 5.5–6.5% between layouts (no change in time); a small document 1.0% fewer instructions and 5.8% fewer cycles, the layouts' ranges not overlapping (a real gain).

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

Runs of 2026-12-14 on two machines, both with CPython 3.14.10, governor `performance` on all CPUs and a fixed clock, workers pinned to one core, **fresh inputs** for every call, and 3 processes × 5 samples per case with the libraries taking turns. esjson at commit `d926805` (after 0.2.0; the changes since 0.2.0 are listed under [Measured and kept](#planned-optimizations)). Competitor versions as pinned in `bench/requirements.txt`; tables generated with `bench/summarize.py`.

| machine | conditions | Rust | report |
|---|---|---|---|
| AMD Ryzen 7 4800H (Zen 2, laptop) | AC power, boost off (steady 2.9 GHz), workers on CPU 5, light desktop load (load average 1–2) | rustc 1.100.1 | [`…ryzen7-4800h…d926805-fresh.md`](../bench/results/2026-12-14-ryzen7-4800h-cpython3.14-d926805-fresh.md) |
| Intel Xeon E5-2640 v4 (Broadwell, server) | Turbo Boost off (steady 2.4 GHz), workers on CPU 4 of socket 0 with its second hardware thread idle, otherwise idle | rustc 1.99.1 | [`…xeon-e5-2640v4…d926805-fresh.md`](../bench/results/2026-12-14-xeon-e5-2640v4-cpython3.14-d926805-fresh.md) |

Raw data is in the `.json` next to each report. ⚠ marks a library whose result differs from the stdlib's. In the throughput and memory tables, rows are sorted by library name, and esjson's name and the best value of each column (fastest or least memory, among results identical to the stdlib's) are bold. The encoding tables have two esjson rows: the same library with the stdlib's default `ensure_ascii=True` and with `ensure_ascii=False` (see [What is measured](#what-is-measured)).

Note on output conventions: the `bytes` rows compare `dumpb(ensure_ascii=False)` with libraries that always write UTF-8. ssrjson's `dumps` ignores most `json.dumps` options (it always writes compact output without escaping non-ASCII characters), so its `str` output differs from `json.dumps`; the benchmark only checks that output parses back to the same data. See [`bench/compat_matrix.py`](../bench/compat_matrix.py) for which libraries produce the same output as `json`.

### Overview

esjson's speed-up over `json` and its rank among all benchmarked tools (1 = fastest; the other esjson variant is not counted as a competitor), per machine. Bold: among the three fastest. `json`, `ujson`, `simplejson`, `rapidjson`, `pysimdjson` and `yyjson` produce `str`; orjson, msgspec and yjson only produce `bytes`, so they appear only in the `bytes` rows; fastsimdjson, ssrjson and pyrjson appear in both. Encoding to `bytes` is compared with `ensure_ascii=False`, the output convention of the other tools.

| operation | machine | twitter | citm_catalog | canada | records | unicode | small |
|---|---|---:|---:|---:|---:|---:|---:|
| `loads(str)` | Ryzen 7 4800H | 1.9× · 6/13 | **2.0× · 2/13** | 4.1× · 4/13 | 2.1× · 6/13 | **1.7× · 2/13** | 2.6× · 7/13 |
| `loads(str)` | Xeon E5-2640 v4 | 1.8× · 6/13 | **2.2× · 2/13** | 3.8× · 7/13 | 2.0× · 6/13 | **1.8× · 2/13** | 2.4× · 7/13 |
| `loads(bytes)` | Ryzen 7 4800H | 2.9× · 7/13 | 2.8× · 6/13 | 4.1× · 5/13 | 2.1× · 6/13 | 1.4× · 7/13 | 3.1× · 7/13 |
| `loads(bytes)` | Xeon E5-2640 v4 | 2.5× · 6/13 | 2.8× · 6/13 | 3.9× · 7/13 | 2.0× · 6/13 | 1.3× · 6/13 | 2.9× · 7/13 |
| `dumps()` → `str` | Ryzen 7 4800H | **3.7× · 3/9** | **4.1× · 3/9** | 12.2× · 4/9 | 5.9× · 4/9 | 2.3× · 4/9 | **8.2× · 3/9** |
| `dumps()` → `str` | Xeon E5-2640 v4 | **3.8× · 2/9** | **4.2× · 3/9** | 10.7× · 4/9 | 6.0× · 4/9 | 2.3× · 4/9 | **8.2× · 3/9** |
| serialize → `bytes` (`ensure_ascii=False`) | Ryzen 7 4800H | 3.7× · 7/8 | 4.2× · 7/8 | 12.7× · 7/8 | 6.6× · 7/8 | **3.0× · 1/8** | 7.4× · 7/8 |
| serialize → `bytes` (`ensure_ascii=False`) | Xeon E5-2640 v4 | 3.7× · 7/8 | 4.3× · 7/8 | 11.3× · 7/8 | 6.5× · 7/8 | **2.5× · 1/8** | 7.4× · 7/8 |

### Overall score

All speed measurements of a run in one number per tool, generated with `bench/summarize.py --score`: the speed-up over `json` of every case (dataset and operation), combined by geometric means (as SPEC does: every case counts the same however long it takes, and the order does not depend on the baseline). **Decoding** is the geometric mean over all `loads(str)` and `loads(bytes)` cases; **encoding** over the datasets, each with the faster of the tool's outputs (`str` or `bytes`; esjson's `bytes` with `ensure_ascii=False`, like the other tools'); **overall** is the geometric mean of the two, so that both directions weigh the same however many operations a tool offers. Results that differ from the stdlib's (⚠) do not count, and a tool without a case (pysimdjson cannot encode; yyjson's decoded results differ) has no overall score. Bold: esjson and the best value of each column.

The score measures speed only: of these tools, only esjson produces exactly what `json` produces in all [compatibility checks](../README.md#compatibility) (the others pass 1–17 of 21), and several write output that `json.dumps` would not (compact separators, no `\uXXXX` escapes). The weights are a choice too: each dataset counts the same, from the 159-byte `small.json` to the 5.9 MB `records.json`.

Six datasets, both machines (the runs of the tables above, esjson at `d926805`):

| rank | library | Ryzen 7 4800H: overall | decoding | encoding | Xeon E5-2640 v4: overall | decoding | encoding |
|---:|---|---:|---:|---:|---:|---:|---:|
| 1 | ssrjson | **5.45×** | 3.08× | 9.64× | **5.28×** | **3.04×** | 9.17× |
| 2 | pyrjson | 5.09× | 2.59× | **10.04×** | 4.83× | 2.53× | **9.22×** |
| 3 | fastsimdjson | 4.97× | **3.10×** | 7.98× | 4.74× | 2.97× | 7.54× |
| 4 | yjson | 4.63× | 2.34× | 9.16× | 4.47× | 2.31× | 8.64× |
| 5 | orjson | 4.15× | 2.25× | 7.64× | 4.01× | 2.22× | 7.25× |
| 6 | **esjson** | 3.65× | 2.44× | 5.46× | 3.51× | 2.34× | 5.28× |
| 7 | msgspec | 3.65× | 2.16× | 6.16× | 3.50× | 2.14× | 5.73× |
| 8 | ujson | 1.70× | 1.59× | 1.82× | 1.69× | 1.53× | 1.86× |
| 9 | rapidjson | 1.05× | 0.95× | 1.15× | 1.10× | 0.99× | 1.23× |
| 10 | simplejson | 0.73× | 1.02× | 0.53× | 0.78× | 1.05× | 0.58× |
|  | yyjson | – | 1.59× | 1.35× | – | 1.45× | 1.30× |
|  | pysimdjson | – | 1.61× | – | – | 1.65× | – |

The [size classes](#by-document-size) (15 documents from 9 B to 4 MiB, 8 of them below 4 KiB, so per-call costs weigh more), Zen 2, esjson at `c5e3864`:

| rank | library | Ryzen 7 4800H: overall | decoding | encoding |
|---:|---|---:|---:|---:|
| 1 | yjson | **7.95×** | 4.28× | **14.77×** |
| 2 | ssrjson | 7.83× | **4.62×** | 13.27× |
| 3 | pyrjson | 7.73× | 4.29× | 13.92× |
| 4 | fastsimdjson | 6.62× | 4.21× | 10.43× |
| 5 | orjson | 6.31× | 3.61× | 11.03× |
| 6 | msgspec | 5.98× | 3.86× | 9.27× |
| 7 | **esjson** | 4.76× | 3.03× | 7.48× |
| 8 | ujson | 2.24× | 1.95× | 2.57× |
| 9 | yyjson | 1.68× | 1.42× | 1.98× |
| 10 | rapidjson | 1.60× | 1.42× | 1.81× |
| 11 | simplejson | 0.75× | 0.97× | 0.58× |
|  | pysimdjson | – | 1.62× | – |

esjson ranks sixth on the six datasets on both machines (level with msgspec) and seventh on the size classes: its decoding is in the middle of the fast tools (ahead of yjson, orjson and msgspec on the six datasets), its encoding the slowest of them (`dumpb()`). The changes since these runs (Żmij floats, borrowed references in `loads`, direct output, keyword arguments; see [Measured and kept](#planned-optimizations)) are not in them; a quick run of 9 tools on Zen 2 at `4b16755` (one process per case, not under the published conditions) scored esjson 4.00× overall (decoding 2.64×, encoding 6.07×), sixth, ahead of msgspec (3.68×), behind orjson (4.15×). Reaching the top three would take an encoder about 1.6× as fast.

### AMD Ryzen 7 4800H (Zen 2)

**`loads(str)`** — MB/s of JSON text (small.json: time per call), speed-up vs `json`

| library | twitter | citm_catalog | canada | records | unicode | small |
|---|---:|---:|---:|---:|---:|---:|
| **esjson** | 220 (1.9×) | 257 (2.0×) | 148 (4.1×) | 107 (2.1×) | 438 (1.7×) | 1,790 ns (2.6×) |
| fastsimdjson | 270 (2.3×) | 255 (2.0×) | **183 (5.1×)** | **180 (3.4×)** | 138 (0.5×) | 1,066 ns (4.3×) |
| json | 118 (1.0×) | 127 (1.0×) | 36 (1.0×) | 52 (1.0×) | 252 (1.0×) | 4,601 ns (1.0×) |
| msgspec | 198 (1.7×) | 184 (1.5×) | 127 (3.5×) | 113 (2.2×) | 102 (0.4×) | 1,206 ns (3.8×) |
| orjson | 241 (2.1×) | 226 (1.8×) | 148 (4.1×) | 97 (1.9×) | 89 (0.4×) | 1,263 ns (3.6×) |
| pyrjson | 269 (2.3×) | 219 (1.7×) | 160 (4.4×) | 120 (2.3×) | 119 (0.5×) | 1,093 ns (4.2×) |
| pysimdjson | 158 (1.3×) | 166 (1.3×) | 136 (3.7×) | 70 (1.3×) | 100 (0.4×) | 3,212 ns (1.4×) |
| rapidjson | 119 (1.0×) | 134 (1.1×) | 37 (1.0×) | 55 (1.1×) | 92 (0.4×) | 3,034 ns (1.5×) |
| simplejson | 134 (1.1×) | 129 (1.0×) | 34 (0.9×) | 50 (1.0×) | 242 (1.0×) | 5,187 ns (0.9×) |
| ssrjson | **291 (2.5×)** | **297 (2.4×)** | 143 (3.9×) | 116 (2.2×) | **656 (2.6×)** | **939 ns (4.9×)** |
| ujson | 154 (1.3×) | 175 (1.4×) | 90 (2.5×) | 68 (1.3×) | 108 (0.4×) | 2,500 ns (1.8×) |
| yjson | 252 (2.1×) | 223 (1.8×) | 144 (4.0×) | 114 (2.2×) | 85 (0.3×) | 1,069 ns (4.3×) |
| yyjson | 112 (0.9×) ⚠ | 124 (1.0×) ⚠ | 88 (2.4×) | 58 (1.1×) | 69 (0.3×) ⚠ | 3,293 ns (1.4×) |

**`loads(str)`** — extra peak RSS during one call (MB)

| library | twitter | citm_catalog | canada | records | unicode |
|---|---:|---:|---:|---:|---:|
| **esjson** | 1.0 | 3.3 | 8.3 | **18.0** | 2.6 |
| fastsimdjson | 2.9 | 6.8 | 12.1 | 33.4 | 5.7 |
| json | **0.6** | **3.2** | 8.7 | 20.6 | **2.3** |
| msgspec | 1.7 | 5.1 | 9.1 | 20.7 | 3.8 |
| orjson | 2.4 | 7.4 | 12.5 | 35.9 | 5.0 |
| pyrjson | 1.5 | 5.0 | **7.9** | 22.1 | 3.4 |
| pysimdjson | 3.1 | 8.0 | 11.9 | 45.9 | 5.6 |
| rapidjson | 2.1 | 6.7 | 11.0 | 26.2 | 5.0 |
| simplejson | 1.7 | 3.3 | 8.8 | 20.6 | 6.4 |
| ssrjson | 1.2 | 3.7 | 8.3 | 22.5 | 2.7 |
| ujson | 2.0 | 6.2 | 10.8 | 37.4 | 3.8 |
| yjson | 1.3 | 4.9 | 8.0 | 20.5 | 3.6 |
| yyjson | 3.2 | 9.1 | 12.7 | 45.8 | 4.7 |

**`loads(bytes)`** — MB/s of JSON text (small.json: time per call), speed-up vs `json`

| library | twitter | citm_catalog | canada | records | unicode | small |
|---|---:|---:|---:|---:|---:|---:|
| **esjson** | 259 (2.9×) | 295 (2.8×) | 147 (4.1×) | 109 (2.1×) | 165 (1.4×) | 1,743 ns (3.1×) |
| fastsimdjson | **421 (4.7×)** | **379 (3.6×)** | **184 (5.1×)** | **177 (3.4×)** | **308 (2.7×)** | 1,031 ns (5.3×) |
| json | 89 (1.0×) | 106 (1.0×) | 36 (1.0×) | 52 (1.0×) | 115 (1.0×) | 5,473 ns (1.0×) |
| msgspec | 262 (2.9×) | 243 (2.3×) | 127 (3.5×) | 111 (2.1×) | 173 (1.5×) | 1,157 ns (4.7×) |
| orjson | 343 (3.8×) | 320 (3.0×) | 148 (4.1×) | 99 (1.9×) | 137 (1.2×) | 1,249 ns (4.4×) |
| pyrjson | 371 (4.2×) | 307 (2.9×) | 160 (4.5×) | 118 (2.3×) | 215 (1.9×) | 1,107 ns (4.9×) |
| pysimdjson | 200 (2.2×) | 212 (2.0×) | 139 (3.9×) | 69 (1.3×) | 165 (1.4×) | 3,054 ns (1.8×) |
| rapidjson | 84 (0.9×) | 102 (1.0×) | 35 (1.0×) | 52 (1.0×) | 62 (0.5×) | 3,037 ns (1.8×) |
| simplejson | 122 (1.4×) | 121 (1.1×) | 34 (1.0×) | 51 (1.0×) | 107 (0.9×) | 5,010 ns (1.1×) |
| ssrjson | 372 (4.2×) | 311 (2.9×) | 149 (4.2×) | 112 (2.1×) | 204 (1.8×) | **943 ns (5.8×)** |
| ujson | 188 (2.1×) | 200 (1.9×) | 89 (2.5×) | 68 (1.3×) | 181 (1.6×) | 1,894 ns (2.9×) |
| yjson | 355 (4.0×) | 319 (3.0×) | 140 (3.9×) | 111 (2.1×) | 124 (1.1×) | 1,036 ns (5.3×) |
| yyjson | 133 (1.5×) ⚠ | 131 (1.2×) ⚠ | 85 (2.4×) | 57 (1.1×) | 97 (0.8×) ⚠ | 3,269 ns (1.7×) |

**`loads(bytes)`** — extra peak RSS during one call (MB)

| library | twitter | citm_catalog | canada | records | unicode |
|---|---:|---:|---:|---:|---:|
| **esjson** | 0.9 | 3.3 | 8.2 | **18.0** | 2.5 |
| fastsimdjson | 2.3 | 5.2 | 12.1 | 33.4 | 4.5 |
| json | 2.8 | 6.4 | 10.7 | 26.1 | 4.4 |
| msgspec | 1.1 | 3.3 | 9.1 | 20.8 | 2.6 |
| orjson | 1.8 | 5.9 | 12.5 | 35.9 | 3.8 |
| pyrjson | 0.9 | 3.4 | **8.0** | 22.1 | **2.3** |
| pysimdjson | 2.7 | 6.5 | 11.9 | 45.9 | 4.4 |
| rapidjson | 4.1 | 9.9 | 13.1 | 32.0 | 7.1 |
| simplejson | 3.7 | 6.5 | 10.8 | 26.0 | 8.7 |
| ssrjson | 1.8 | 5.3 | 10.3 | 27.9 | 3.9 |
| ujson | 1.4 | 4.6 | 8.8 | 31.9 | 2.7 |
| yjson | **0.7** | **3.2** | 8.0 | 20.5 | 2.4 |
| yyjson | 2.6 | 7.3 | 12.8 | 45.7 | 3.4 |

**`dumps()` → `str`** — MB/s of JSON text (small.json: time per call), speed-up vs `json`

| library | twitter | citm_catalog | canada | records | unicode | small |
|---|---:|---:|---:|---:|---:|---:|
| **esjson** | 742 (3.7×) | 929 (4.1×) | 279 (12.2×) | 315 (5.9×) | 274 (2.3×) | 718 ns (8.2×) |
| **esjson** (`ensure_ascii=False`) | 534 (2.7×) | 838 (3.7×) | 282 (12.3×) | 319 (6.0×) | 125 (1.0×) | 818 ns (7.2×) |
| fastsimdjson | 779 (3.9×) | 900 (4.0×) | 356 (15.5×) | 341 (6.4×) | 304 (2.5×) | 787 ns (7.4×) |
| json | 200 (1.0×) | 225 (1.0×) | 23 (1.0×) | 53 (1.0×) | 120 (1.0×) | 5,859 ns (1.0×) |
| pyrjson | **1,293 (6.5×)** | **1,845 (8.2×)** | **607 (26.5×)** | **639 (12.0×)** | 578 (4.8×) | 519 ns (11.3×) |
| rapidjson | 172 (0.9×) | 336 (1.5×) | 25 (1.1×) | 65 (1.2×) | 71 (0.6×) | 2,543 ns (2.3×) |
| simplejson | 112 (0.6×) | 70 (0.3×) | 15 (0.7×) | 34 (0.6×) | 64 (0.5×) | 10,596 ns (0.6×) |
| ssrjson | 473 (2.4×) | 1,779 (7.9×) | 462 (20.1×) | 449 (8.4×) | **653 (5.4×)** | **460 ns (12.7×)** |
| ujson | 243 (1.2×) | 317 (1.4×) | 84 (3.7×) | 115 (2.2×) | 105 (0.9×) | 1,894 ns (3.1×) |
| yyjson | 147 (0.7×) | 281 (1.2×) | 85 (3.7×) | 88 (1.6×) | 68 (0.6×) | 3,096 ns (1.9×) |

**`dumps()` → `str`** — extra peak RSS during one call (MB)

| library | twitter | citm_catalog | canada | records | unicode |
|---|---:|---:|---:|---:|---:|
| **esjson** | 1.3 | 1.1 | 5.2 | 12.3 | 6.9 |
| **esjson** (`ensure_ascii=False`) | 2.3 | 1.7 | 5.2 | 12.3 | 4.5 |
| fastsimdjson | 1.4 | 1.3 | 5.5 | 12.4 | 7.1 |
| json | **0.6** | **0.6** | 3.0 | 7.2 | 4.0 |
| pyrjson | 2.2 | 1.6 | **2.7** | **5.8** | **2.6** |
| rapidjson | 1.4 | 1.2 | 4.9 | 11.8 | 7.6 |
| simplejson | 0.8 | 0.6 | 3.0 | 7.2 | 4.9 |
| ssrjson | 3.1 | 1.5 | 3.2 | 6.4 | 3.8 |
| ujson | 1.1 | 1.0 | 4.9 | 11.1 | 7.0 |
| yyjson | 3.2 | 3.1 | 8.8 | 26.4 | 7.0 |

**serialize → `bytes`** — MB/s of JSON text (small.json: time per call), speed-up vs `json`

| library | twitter | citm_catalog | canada | records | unicode | small |
|---|---:|---:|---:|---:|---:|---:|
| **esjson** | 776 (3.9×) | 941 (4.2×) | 287 (12.8×) | 314 (6.3×) | 271 (2.5×) | 701 ns (8.5×) |
| **esjson** (`ensure_ascii=False`) | 741 (3.7×) | 952 (4.2×) | 286 (12.7×) | 325 (6.6×) | **326 (3.0×)** | 803 ns (7.4×) |
| fastsimdjson | 1,170 (5.9×) | 1,720 (7.7×) | 480 (21.4×) | 564 (11.4×) | 260 (2.4×) | 568 ns (10.5×) |
| json | 199 (1.0×) | 224 (1.0×) | 22 (1.0×) | 49 (1.0×) | 110 (1.0×) | 5,973 ns (1.0×) |
| msgspec | 857 (4.3×) | 1,576 (7.0×) | 380 (16.9×) | 397 (8.0×) | 209 (1.9×) | 689 ns (8.7×) |
| orjson | 1,059 (5.3×) | 1,791 (8.0×) | 464 (20.6×) | 500 (10.1×) | 231 (2.1×) | 453 ns (13.2×) |
| pyrjson | 1,156 (5.8×) | 1,899 (8.5×) | 609 (27.1×) | 632 (12.8×) | 249 (2.3×) | 479 ns (12.5×) |
| ssrjson | 1,328 (6.7×) | **1,996 (8.9×)** | 475 (21.1×) | 468 (9.5×) | 240 (2.2×) | 424 ns (14.1×) |
| yjson | **1,358 (6.8×)** | 1,906 (8.5×) | **657 (29.2×)** | **684 (13.8×)** | 224 (2.0×) | **392 ns (15.2×)** |

**serialize → `bytes`** — extra peak RSS during one call (MB)

| library | twitter | citm_catalog | canada | records | unicode |
|---|---:|---:|---:|---:|---:|
| **esjson** | 1.3 | 1.1 | 5.2 | 12.3 | 6.9 |
| **esjson** (`ensure_ascii=False`) | 1.1 | 1.1 | 5.2 | 12.3 | **2.4** |
| fastsimdjson | 1.2 | 1.2 | 3.3 | 6.5 | 2.9 |
| json | 1.2 | 1.1 | 5.0 | 12.8 | 6.9 |
| msgspec | 0.6 | 0.6 | 2.8 | 6.6 | 2.5 |
| orjson | **0.5** | **0.6** | **2.5** | **5.1** | 3.4 |
| pyrjson | 0.8 | 0.6 | 2.6 | 5.8 | 2.5 |
| ssrjson | 1.0 | 1.0 | 3.3 | 6.4 | 3.7 |
| yjson | 0.7 | 0.8 | 3.2 | 6.4 | 3.4 |

### Intel Xeon E5-2640 v4 (Broadwell)

Peak memory agrees with the laptop's within 0.3 MB for esjson and 0.7 MB for every library (see the report), so only throughput is shown here.

**`loads(str)`** — MB/s of JSON text (small.json: time per call), speed-up vs `json`

| library | twitter | citm_catalog | canada | records | unicode | small |
|---|---:|---:|---:|---:|---:|---:|
| **esjson** | 170 (1.8×) | 242 (2.2×) | 132 (3.8×) | 101 (2.0×) | 379 (1.8×) | 1,997 ns (2.4×) |
| fastsimdjson | 217 (2.2×) | 238 (2.2×) | **165 (4.8×)** | **166 (3.3×)** | 121 (0.6×) | 1,181 ns (4.1×) |
| json | 97 (1.0×) | 110 (1.0×) | 34 (1.0×) | 51 (1.0×) | 210 (1.0×) | 4,800 ns (1.0×) |
| msgspec | 154 (1.6×) | 159 (1.4×) | 138 (4.0×) | 114 (2.2×) | 91 (0.4×) | 1,326 ns (3.6×) |
| orjson | 206 (2.1×) | 209 (1.9×) | 149 (4.3×) | 96 (1.9×) | 77 (0.4×) | 1,451 ns (3.3×) |
| pyrjson | 207 (2.1×) | 208 (1.9×) | 159 (4.6×) | 121 (2.4×) | 111 (0.5×) | 1,303 ns (3.7×) |
| pysimdjson | 136 (1.4×) | 162 (1.5×) | 126 (3.7×) | 74 (1.4×) | 91 (0.4×) | 3,166 ns (1.5×) |
| rapidjson | 104 (1.1×) | 120 (1.1×) | 35 (1.0×) | 58 (1.1×) | 85 (0.4×) | 2,940 ns (1.6×) |
| simplejson | 113 (1.2×) | 118 (1.1×) | 33 (1.0×) | 51 (1.0×) | 254 (1.2×) | 5,234 ns (0.9×) |
| ssrjson | **254 (2.6×)** | **277 (2.5×)** | 141 (4.1×) | 119 (2.3×) | **606 (2.9×)** | **1,107 ns (4.3×)** |
| ujson | 119 (1.2×) | 150 (1.4×) | 83 (2.4×) | 64 (1.3×) | 100 (0.5×) | 2,687 ns (1.8×) |
| yjson | 190 (2.0×) | 200 (1.8×) | 140 (4.1×) | 126 (2.5×) | 76 (0.4×) | 1,191 ns (4.0×) |
| yyjson | 88 (0.9×) ⚠ | 110 (1.0×) ⚠ | 76 (2.2×) | 51 (1.0×) | 57 (0.3×) ⚠ | 3,865 ns (1.2×) |

**`loads(bytes)`** — MB/s of JSON text (small.json: time per call), speed-up vs `json`

| library | twitter | citm_catalog | canada | records | unicode | small |
|---|---:|---:|---:|---:|---:|---:|
| **esjson** | 212 (2.5×) | 286 (2.8×) | 133 (3.9×) | 102 (2.0×) | 149 (1.3×) | 2,078 ns (2.9×) |
| fastsimdjson | **335 (3.9×)** | **383 (3.8×)** | **166 (4.9×)** | **167 (3.3×)** | **252 (2.2×)** | 1,177 ns (5.1×) |
| json | 85 (1.0×) | 100 (1.0×) | 34 (1.0×) | 51 (1.0×) | 113 (1.0×) | 5,961 ns (1.0×) |
| msgspec | 201 (2.4×) | 210 (2.1×) | 138 (4.0×) | 116 (2.3×) | 151 (1.3×) | 1,286 ns (4.6×) |
| orjson | 278 (3.3×) | 314 (3.1×) | 152 (4.5×) | 95 (1.9×) | 115 (1.0×) | 1,448 ns (4.1×) |
| pyrjson | 289 (3.4×) | 291 (2.9×) | 165 (4.8×) | 122 (2.4×) | 187 (1.7×) | 1,397 ns (4.3×) |
| pysimdjson | 171 (2.0×) | 207 (2.1×) | 126 (3.7×) | 74 (1.5×) | 148 (1.3×) | 3,045 ns (2.0×) |
| rapidjson | 81 (0.9×) | 100 (1.0×) | 34 (1.0×) | 53 (1.0×) | 59 (0.5×) | 3,187 ns (1.9×) |
| simplejson | 103 (1.2×) | 111 (1.1×) | 33 (1.0×) | 50 (1.0×) | 110 (1.0×) | 5,547 ns (1.1×) |
| ssrjson | 283 (3.3×) | 296 (2.9×) | 143 (4.2×) | 116 (2.3×) | 177 (1.6×) | **1,115 ns (5.3×)** |
| ujson | 148 (1.7×) | 178 (1.8×) | 85 (2.5×) | 65 (1.3×) | 161 (1.4×) | 2,207 ns (2.7×) |
| yjson | 261 (3.1×) | 286 (2.9×) | 140 (4.1×) | 126 (2.5×) | 111 (1.0×) | 1,179 ns (5.1×) |
| yyjson | 100 (1.2×) ⚠ | 126 (1.3×) ⚠ | 76 (2.2×) | 51 (1.0×) | 75 (0.7×) ⚠ | 3,836 ns (1.6×) |

**`dumps()` → `str`** — MB/s of JSON text (small.json: time per call), speed-up vs `json`

| library | twitter | citm_catalog | canada | records | unicode | small |
|---|---:|---:|---:|---:|---:|---:|
| **esjson** | 633 (3.8×) | 866 (4.2×) | 238 (10.7×) | 300 (6.0×) | 246 (2.3×) | 788 ns (8.2×) |
| **esjson** (`ensure_ascii=False`) | 407 (2.4×) | 724 (3.5×) | 238 (10.7×) | 300 (6.0×) | 108 (1.0×) | 923 ns (7.0×) |
| fastsimdjson | 621 (3.7×) | 753 (3.7×) | 280 (12.6×) | 303 (6.1×) | 270 (2.6×) | 886 ns (7.3×) |
| json | 168 (1.0×) | 205 (1.0×) | 22 (1.0×) | 50 (1.0×) | 106 (1.0×) | 6,492 ns (1.0×) |
| pyrjson | **1,060 (6.3×)** | **1,343 (6.5×)** | **469 (21.1×)** | **571 (11.5×)** | 496 (4.7×) | 550 ns (11.8×) |
| rapidjson | 174 (1.0×) | 309 (1.5×) | 24 (1.1×) | 65 (1.3×) | 67 (0.6×) | 2,541 ns (2.6×) |
| simplejson | 100 (0.6×) | 76 (0.4×) | 16 (0.7×) | 36 (0.7×) | 61 (0.6×) | 10,818 ns (0.6×) |
| ssrjson | 482 (2.9×) | 1,254 (6.1×) | 393 (17.7×) | 449 (9.0×) | **704 (6.7×)** | **549 ns (11.8×)** |
| ujson | 232 (1.4×) | 319 (1.6×) | 72 (3.3×) | 105 (2.1×) | 92 (0.9×) | 2,030 ns (3.2×) |
| yyjson | 129 (0.8×) | 244 (1.2×) | 74 (3.3×) | 80 (1.6×) | 56 (0.5×) | 3,439 ns (1.9×) |

**serialize → `bytes`** — MB/s of JSON text (small.json: time per call), speed-up vs `json`

| library | twitter | citm_catalog | canada | records | unicode | small |
|---|---:|---:|---:|---:|---:|---:|
| **esjson** | 660 (4.0×) | 879 (4.3×) | 242 (11.3×) | 306 (6.5×) | **256 (2.5×)** | 767 ns (8.8×) |
| **esjson** (`ensure_ascii=False`) | 609 (3.7×) | 885 (4.3×) | 242 (11.3×) | 306 (6.5×) | 254 (2.5×) | 911 ns (7.4×) |
| fastsimdjson | 1,005 (6.1×) | 1,441 (7.1×) | 378 (17.7×) | 517 (10.9×) | 228 (2.2×) | 669 ns (10.1×) |
| json | 166 (1.0×) | 204 (1.0×) | 21 (1.0×) | 47 (1.0×) | 103 (1.0×) | 6,784 ns (1.0×) |
| msgspec | 700 (4.2×) | 1,251 (6.1×) | 298 (14.0×) | 362 (7.6×) | 190 (1.8×) | 817 ns (8.3×) |
| orjson | 847 (5.1×) | 1,349 (6.6×) | 409 (19.1×) | 463 (9.8×) | 215 (2.1×) | 514 ns (13.2×) |
| pyrjson | 940 (5.7×) | 1,424 (7.0×) | 469 (22.0×) | 572 (12.1×) | 225 (2.2×) | 529 ns (12.8×) |
| ssrjson | 1,025 (6.2×) | 1,485 (7.3×) | 392 (18.4×) | 451 (9.5×) | 199 (1.9×) | 516 ns (13.2×) |
| yjson | **1,124 (6.8×)** | **1,677 (8.2×)** | **491 (23.0×)** | **626 (13.2×)** | 196 (1.9×) | **440 ns (15.4×)** |

### By document size

Time per call on the [size classes](#datasets) (16 B to 4 MiB of API-style records; the header shows each document's actual size), every tool, on the AMD Ryzen 7 4800H under the conditions above (run of 2026-12-20, esjson at `c5e3864`, which formats floats with Schubfach and checks the output of `dumps` like 0.3.0; competitor versions as in the other tables). The last row of each table is esjson's rank among all tools (bold: among the three fastest) and its speed-up over `json`; encoding to `bytes` ranks esjson's `ensure_ascii=False` variant, the output convention of the other tools. Report: [`…ryzen7-4800h…c5e3864-sizes.md`](../bench/results/2026-12-20-ryzen7-4800h-cpython3.14-c5e3864-sizes.md); regenerate the tables with `bench/summarize.py --sizes`. For the smallest documents the times include the timing loop's own cost (about 20 ns per call, the same for every tool).

**`loads(str)`** — time per call by document size

| library | 9 B | 21 B | 37 B | 105 B | 216 B | 472 B | 784 B | 2 KiB | 4 KiB | 8 KiB | 16 KiB | 64 KiB | 256 KiB | 1024 KiB | 4 MiB |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| **esjson** | 297 ns | 359 ns | 464 ns | 1.09 µs | 1.63 µs | 3.39 µs | 5.16 µs | 11.8 µs | 25 µs | 52.6 µs | 108 µs | 450 µs | 1.93 ms | 7.88 ms | 37.6 ms |
| fastsimdjson | 237 ns | 280 ns | 367 ns | 714 ns | 1.25 µs | 2.39 µs | 3.78 µs | 8.22 µs | 17.4 µs | 36.1 µs | 72.9 µs | 332 µs | **1.4 ms** | **6.28 ms** | **25.2 ms** |
| json | 1.94 µs | 2.12 µs | 2.51 µs | 3.67 µs | 5.16 µs | 8.79 µs | 13.1 µs | 27.5 µs | 55.8 µs | 114 µs | 229 µs | 943 µs | 3.98 ms | 16.6 ms | 76.1 ms |
| msgspec | 158 ns | 202 ns | 290 ns | 788 ns | 1.28 µs | 2.58 µs | 4.32 µs | 9.84 µs | 21.3 µs | 42.1 µs | 90.4 µs | 384 µs | 1.77 ms | 7.43 ms | 37.9 ms |
| orjson | 234 ns | 297 ns | 381 ns | 861 ns | 1.32 µs | 2.63 µs | 4.33 µs | 9.48 µs | 19.8 µs | 39.5 µs | 83.3 µs | 361 µs | 1.73 ms | 7.56 ms | 45.6 ms |
| pyrjson | 171 ns | 215 ns | 316 ns | 712 ns | 1.16 µs | **2.19 µs** | 3.65 µs | 8.22 µs | 17.8 µs | 34.1 µs | 71 µs | 308 µs | 1.57 ms | 6.82 ms | 37 ms |
| pysimdjson | 1.35 µs | 1.47 µs | 1.69 µs | 2.53 µs | 3.49 µs | 5.56 µs | 8.3 µs | 16.8 µs | 33.9 µs | 67.1 µs | 137 µs | 578 µs | 2.6 ms | 12 ms | 60.4 ms |
| rapidjson | 675 ns | 810 ns | 1.11 µs | 2.22 µs | 3.71 µs | 6.97 µs | 11.4 µs | 25.1 µs | 52.4 µs | 107 µs | 218 µs | 896 µs | 3.82 ms | 15.5 ms | 70.4 ms |
| simplejson | 2.38 µs | 2.51 µs | 2.9 µs | 4.1 µs | 5.72 µs | 9.59 µs | 14.6 µs | 29.4 µs | 60.7 µs | 121 µs | 244 µs | 995 µs | 4.22 ms | 17.1 ms | 78.9 ms |
| ssrjson | **138 ns** | **187 ns** | **255 ns** | **607 ns** | **1.01 µs** | 2.21 µs | **3.42 µs** | **7.4 µs** | **16 µs** | **33.4 µs** | **68.6 µs** | **304 µs** | 1.55 ms | 6.73 ms | 38.9 ms |
| ujson | 815 ns | 914 ns | 1.16 µs | 1.91 µs | 2.85 µs | 5.62 µs | 8.15 µs | 17.9 µs | 36.6 µs | 72.6 µs | 149 µs | 635 µs | 2.78 ms | 12.7 ms | 63.5 ms |
| yjson | 149 ns | 191 ns | 285 ns | 720 ns | 1.16 µs | 2.32 µs | 3.87 µs | 8.7 µs | 18.4 µs | 37.9 µs | 78.6 µs | 331 µs | 1.6 ms | 6.95 ms | 38.5 ms |
| yyjson | 679 ns | 844 ns | 1.1 µs | 2.27 µs | 3.65 µs | 7.33 µs | 11.4 µs | 25.3 µs | 53.3 µs | 105 µs | 214 µs | 902 µs | 3.76 ms | 16 ms | 76.1 ms |
| **esjson**: rank · vs `json` | 7/13 · 6.5× | 7/13 · 5.9× | 7/13 · 5.4× | 7/13 · 3.4× | 7/13 · 3.2× | 7/13 · 2.6× | 7/13 · 2.5× | 7/13 · 2.3× | 7/13 · 2.2× | 7/13 · 2.2× | 7/13 · 2.1× | 7/13 · 2.1× | 7/13 · 2.1× | 7/13 · 2.1× | **3/13 · 2.0×** |

**`loads(bytes)`** — time per call by document size

| library | 9 B | 21 B | 37 B | 105 B | 216 B | 472 B | 784 B | 2 KiB | 4 KiB | 8 KiB | 16 KiB | 64 KiB | 256 KiB | 1024 KiB | 4 MiB |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| **esjson** | 303 ns | 356 ns | 473 ns | 1.1 µs | 1.68 µs | 3.31 µs | 5.27 µs | 11.8 µs | 24.3 µs | 52.3 µs | 108 µs | 451 µs | 1.9 ms | 7.86 ms | 37 ms |
| fastsimdjson | 234 ns | 272 ns | 363 ns | 701 ns | 1.23 µs | 2.22 µs | 3.79 µs | 8.36 µs | 17.3 µs | 34.8 µs | 73.6 µs | 332 µs | **1.4 ms** | **6.2 ms** | **25.1 ms** |
| json | 2.93 µs | 3.09 µs | 3.47 µs | 4.63 µs | 6.31 µs | 10 µs | 14.5 µs | 29 µs | 57.8 µs | 114 µs | 236 µs | 954 µs | 3.99 ms | 16.6 ms | 76.5 ms |
| msgspec | 168 ns | 216 ns | 305 ns | 795 ns | 1.31 µs | 2.52 µs | 4.28 µs | 9.8 µs | 20.9 µs | 43.1 µs | 89.4 µs | 385 µs | 1.81 ms | 7.45 ms | 38.6 ms |
| orjson | 244 ns | 317 ns | 400 ns | 882 ns | 1.36 µs | 2.43 µs | 4.32 µs | 9.31 µs | 19.8 µs | 39.6 µs | 81.7 µs | 358 µs | 1.76 ms | 7.49 ms | 46.5 ms |
| pyrjson | 190 ns | 229 ns | 327 ns | 726 ns | 1.19 µs | 2.17 µs | 3.55 µs | 8.38 µs | 17.1 µs | 34.6 µs | 71.6 µs | **308 µs** | 1.52 ms | 6.96 ms | 37.1 ms |
| pysimdjson | 1.34 µs | 1.47 µs | 1.72 µs | 2.53 µs | 3.5 µs | 5.54 µs | 8.28 µs | 16.9 µs | 34.3 µs | 67.2 µs | 139 µs | 578 µs | 2.58 ms | 11.7 ms | 60.1 ms |
| rapidjson | 754 ns | 897 ns | 1.21 µs | 2.31 µs | 3.79 µs | 7.02 µs | 11.4 µs | 25.2 µs | 52.7 µs | 109 µs | 218 µs | 901 µs | 3.84 ms | 17 ms | 75.4 ms |
| simplejson | 2.39 µs | 2.58 µs | 2.97 µs | 4.11 µs | 5.86 µs | 9.56 µs | 14.4 µs | 29.6 µs | 61.2 µs | 123 µs | 249 µs | 1 ms | 4.28 ms | 17.4 ms | 78.9 ms |
| ssrjson | 147 ns | 194 ns | **263 ns** | **634 ns** | **1.03 µs** | **2.13 µs** | **3.4 µs** | **7.77 µs** | **16.5 µs** | **33.2 µs** | **67.7 µs** | 308 µs | 1.57 ms | 7.14 ms | 39.1 ms |
| ujson | 353 ns | 472 ns | 670 ns | 1.4 µs | 2.41 µs | 4.81 µs | 7.51 µs | 16.8 µs | 36 µs | 71.3 µs | 148 µs | 634 µs | 2.75 ms | 12.5 ms | 63.1 ms |
| yjson | **145 ns** | **185 ns** | 281 ns | 704 ns | 1.16 µs | 2.25 µs | 3.86 µs | 8.51 µs | 17.9 µs | 36.7 µs | 77.1 µs | 337 µs | 1.62 ms | 7.01 ms | 38.9 ms |
| yyjson | 664 ns | 834 ns | 1.12 µs | 2.32 µs | 3.7 µs | 7.12 µs | 11.4 µs | 25 µs | 52.1 µs | 106 µs | 215 µs | 911 µs | 3.78 ms | 16.7 ms | 75.7 ms |
| **esjson**: rank · vs `json` | 7/13 · 9.7× | 7/13 · 8.7× | 7/13 · 7.3× | 7/13 · 4.2× | 7/13 · 3.7× | 7/13 · 3.0× | 7/13 · 2.7× | 7/13 · 2.5× | 7/13 · 2.4× | 7/13 · 2.2× | 7/13 · 2.2× | 7/13 · 2.1× | 7/13 · 2.1× | 7/13 · 2.1× | **2/13 · 2.1×** |

**`dumps()` → `str`** — time per call by document size

| library | 9 B | 21 B | 37 B | 105 B | 216 B | 472 B | 784 B | 2 KiB | 4 KiB | 8 KiB | 16 KiB | 64 KiB | 256 KiB | 1024 KiB | 4 MiB |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| **esjson** | 250 ns | 278 ns | 320 ns | 518 ns | 810 ns | 1.47 µs | 2.34 µs | 5.15 µs | 10.5 µs | 20.4 µs | 40 µs | 162 µs | 643 µs | 3.24 ms | 14 ms |
| **esjson** (`ensure_ascii=False`) | 355 ns | 390 ns | 432 ns | 630 ns | 927 ns | 1.57 µs | 2.45 µs | 5.29 µs | 10.5 µs | 20.2 µs | 39.6 µs | 162 µs | 639 µs | 3.26 ms | 14.2 ms |
| fastsimdjson | 285 ns | 320 ns | 374 ns | 611 ns | 886 ns | 1.58 µs | 2.55 µs | 5.46 µs | 11.2 µs | 21.9 µs | 43.8 µs | 174 µs | 706 µs | 2.9 ms | 12.4 ms |
| json | 2.6 µs | 2.82 µs | 3.51 µs | 4.63 µs | 6.86 µs | 11.4 µs | 17.1 µs | 34.9 µs | 69.3 µs | 137 µs | 268 µs | 1.06 ms | 4.23 ms | 17 ms | 71 ms |
| pyrjson | **138 ns** | **170 ns** | **205 ns** | **332 ns** | 527 ns | **781 ns** | 1.26 µs | **2.76 µs** | **5.5 µs** | **10.5 µs** | **20.6 µs** | 81.8 µs | 328 µs | 1.36 ms | **6.34 ms** |
| rapidjson | 518 ns | 570 ns | 1.1 µs | 1.71 µs | 3.6 µs | 7.37 µs | 11.1 µs | 24.7 µs | 52.1 µs | 107 µs | 212 µs | 845 µs | 3.34 ms | 13.7 ms | 58.1 ms |
| simplejson | 4.34 µs | 4.69 µs | 5.47 µs | 8.13 µs | 12.1 µs | 20.1 µs | 30.9 µs | 61.1 µs | 119 µs | 235 µs | 461 µs | 1.84 ms | 7.23 ms | 28.9 ms | 123 ms |
| ssrjson | 215 ns | 233 ns | 269 ns | 373 ns | **503 ns** | 826 ns | **1.26 µs** | 2.77 µs | 5.59 µs | 10.8 µs | 20.7 µs | **81.7 µs** | **327 µs** | **1.35 ms** | 8.67 ms |
| ujson | 524 ns | 617 ns | 814 ns | 1.34 µs | 2.27 µs | 4.35 µs | 7.09 µs | 16 µs | 34.6 µs | 67.9 µs | 137 µs | 538 µs | 2.16 ms | 10 ms | 36.5 ms |
| yyjson | 1.31 µs | 1.43 µs | 1.71 µs | 2.37 µs | 3.28 µs | 5.49 µs | 8.15 µs | 16.7 µs | 33.1 µs | 63.9 µs | 125 µs | 502 µs | 2.06 ms | 11.1 ms | 46.9 ms |
| **esjson**: rank · vs `json` | **3/9 · 10.4×** | **3/9 · 10.1×** | **3/9 · 11.0×** | **3/9 · 8.9×** | **3/9 · 8.5×** | **3/9 · 7.7×** | **3/9 · 7.3×** | **3/9 · 6.8×** | **3/9 · 6.6×** | **3/9 · 6.7×** | **3/9 · 6.7×** | **3/9 · 6.6×** | **3/9 · 6.6×** | 4/9 · 5.3× | 4/9 · 5.1× |

**serialize → `bytes`** — time per call by document size

| library | 9 B | 21 B | 37 B | 105 B | 216 B | 472 B | 784 B | 2 KiB | 4 KiB | 8 KiB | 16 KiB | 64 KiB | 256 KiB | 1024 KiB | 4 MiB |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| **esjson** | 243 ns | 274 ns | 319 ns | 525 ns | 814 ns | 1.46 µs | 2.32 µs | 5.18 µs | 10.2 µs | 20.2 µs | 40.2 µs | 162 µs | 646 µs | 3.26 ms | 14.1 ms |
| **esjson** (`ensure_ascii=False`) | 351 ns | 381 ns | 416 ns | 630 ns | 906 ns | 1.54 µs | 2.43 µs | 5.23 µs | 10.3 µs | 20 µs | 39.4 µs | 158 µs | 630 µs | 3.22 ms | 13.9 ms |
| fastsimdjson | 260 ns | 288 ns | 336 ns | 454 ns | 703 ns | 1.2 µs | 1.79 µs | 3.4 µs | 6.26 µs | 12.2 µs | 24.1 µs | 94.3 µs | 374 µs | 1.54 ms | 6.97 ms |
| json | 2.79 µs | 2.99 µs | 3.7 µs | 4.74 µs | 7.08 µs | 11.6 µs | 17.3 µs | 35 µs | 68.8 µs | 136 µs | 270 µs | 1.07 ms | 4.27 ms | 18.2 ms | 76.5 ms |
| msgspec | **112 ns** | **134 ns** | 253 ns | 432 ns | 706 ns | 1.33 µs | 2.32 µs | 4.79 µs | 9.39 µs | 18.5 µs | 35.8 µs | 147 µs | 593 µs | 2.44 ms | 10.6 ms |
| orjson | 166 ns | 180 ns | 225 ns | 344 ns | 537 ns | 1.13 µs | 1.56 µs | 3.68 µs | 7.22 µs | 14.3 µs | 27.8 µs | 110 µs | 446 µs | 1.86 ms | 8.23 ms |
| pyrjson | 139 ns | 165 ns | 201 ns | 322 ns | 521 ns | 796 ns | 1.26 µs | 2.7 µs | 5.31 µs | 10.4 µs | 20.5 µs | 81.8 µs | 330 µs | 1.36 ms | 6.31 ms |
| ssrjson | 202 ns | 217 ns | 252 ns | 349 ns | 477 ns | **764 ns** | **1.17 µs** | **2.58 µs** | **5.12 µs** | **10.2 µs** | **19.6 µs** | 77 µs | 307 µs | 1.29 ms | 8.4 ms |
| yjson | 125 ns | 148 ns | **182 ns** | **276 ns** | **476 ns** | 829 ns | 1.21 µs | 2.64 µs | 5.17 µs | 10.4 µs | 19.6 µs | **76.5 µs** | **306 µs** | **1.28 ms** | **5.99 ms** |
| **esjson** (`ensure_ascii=False`): rank · vs `json` | 7/8 · 8.0× | 7/8 · 7.8× | 7/8 · 8.9× | 7/8 · 7.5× | 7/8 · 7.8× | 7/8 · 7.5× | 7/8 · 7.1× | 7/8 · 6.7× | 7/8 · 6.7× | 7/8 · 6.8× | 7/8 · 6.9× | 7/8 · 6.7× | 7/8 · 6.8× | 7/8 · 5.7× | 7/8 · 5.5× |

- **Decoding** ranks seventh of 13 at every size up to 1 MiB, at 2.1–2.6× of `json` from 472 B on and up to 6.5× (`str`) and 9.7× (`bytes`) for the smallest documents; ssrjson, yjson, msgspec, pyrjson, fastsimdjson and orjson need 0.46–0.96× its time (ssrjson and yjson under half of it for the smallest documents). The difference is largest for documents below 1 KiB (a fixed cost of about 150 ns per call more than ssrjson, plus more time per value), and from 256 KiB on it shrinks as allocation dominates: third at 4 MiB.
- **Encoding to `str`** ranks third of 9 up to 256 KiB (6.6–11× of `json`), behind pyrjson (0.42–0.65× its time) and ssrjson (0.42–0.86×), and fourth from 1 MiB on, where fastsimdjson is faster (0.9×). With `ensure_ascii=False` (and any other keyword argument) small documents take about 100 ns more per call: the keyword arguments are read with more work than the call itself (planned).
- **Encoding to `bytes`** ranks seventh of 8 at every size: from 2 KiB on yjson, ssrjson and pyrjson need 0.4–0.6× its time, fastsimdjson and orjson 0.5–0.7×, msgspec 0.76–0.94×; for the smallest documents msgspec, yjson and pyrjson about a third to half.

### Reading the numbers

- **Compared with `json`**, esjson is 1.8–4.1× faster at decoding and 3.7–13× faster at encoding `twitter`, `citm_catalog`, `canada` and `records`, and 2.4–3.1× (decoding) and 7.0–8.8× (encoding) faster for a small document, on both machines, while producing exactly the same results. It is faster than `json` in every case on both machines, also when decoding mostly non-ASCII text from `bytes` (1.3–1.4×; 0.96× in 0.2.0) and when encoding it to `str` with `ensure_ascii=False` (1.0× of `json` with its default `ensure_ascii=True`; CPython has to build a non-ASCII `str` from the UTF-8 output).
- **Encoding to `str`** (what `json.dumps` returns): esjson is among the four fastest of 9 tools in every case on both machines, third on `twitter` (second on the Xeon), `citm_catalog` and `small`; pyrjson is 1.6–2.2× faster (2.0–2.1× on `unicode`), ssrjson up to 1.9× on the large documents and 2.4–2.9× on `unicode`, fastsimdjson up to 1.3×.
- **Encoding to `bytes`**: on mostly non-ASCII text (`unicode`), esjson is the fastest of 8 tools on both machines (the others need 1.1–1.6× its time), because it encodes strings straight from their storage; on the other datasets msgspec is 1.1–1.7× faster, orjson 1.4–1.9×, ssrjson 1.4–2.1×, pyrjson 1.5–2.1×, fastsimdjson 1.6–1.8×, yjson 1.8–2.3×.
- **Decoding** ranks 2nd to 7th of 13 and reaches 0.75–1.16× of orjson's throughput on the large documents: fastsimdjson is up to 1.7× faster, ssrjson up to 1.5×, pyrjson and yjson up to 1.4×, orjson up to 1.3×, msgspec 0.7–1.1×; for a small document they are 1.4–1.9× faster. Memory use stays at the level of `json` from `str` (0.1–0.4 MB more on `twitter`, `citm_catalog` and `unicode`, less on `canada` and `records`) and below it from `bytes`; on `records`, esjson needs the least memory of all libraries (18.0 MB, `json` 26.1 MB).
- **Non-ASCII text**: esjson parses a `str` in its own representation (Latin-1, UCS-2 or UCS-4 code units), like ssrjson: `unicode.json` as `str` runs at 1.7–1.8× of `json`, second after ssrjson. From `bytes`, CPython's UTF-8 decoder creates the strings; since UTF-8 is no longer validated in a separate pass first, that runs at 1.3–1.4× of `json` (rank 6–7 of 13; 8 of 11 in 0.2.0); SIMD transcoding (planned) could do better.
- **Since 0.2.0**, measured with [`bench/layouts.py`](#comparing-two-versions-over-several-layouts) on both machines: `v0.2.0` (`0f82d35`) against `8a5d65c` (the library since changed by at most 0.5% in instructions per call, `bench/instructions.py`), 5 code layouts each; change of the median cycles and instructions per call, and the larger of the two versions' spreads between layouts:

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

Faster on both machines: decoding `canada` (3–4%) and `twitter` (5–7%) and encoding `canada` (3–5%, with 2% more instructions but fewer mispredicted branches) and small documents (3–6%); decoding `unicode` from `bytes` takes a third less time (full runs). Slower: decoding small documents, 1–3% more cycles and 1.3–1.5% more instructions (the per-call cost of the value cache and of the digit steps). The other changes are smaller than the spread between layouts. Decoding `records` needs 13% less peak memory (17.9 instead of 20.6 MB).

### Planned optimizations

- SIMD UTF-8 → UCS transcoding for non-ASCII strings in `bytes` input, in a small audited module outside the `unsafe`-free core. SIMD string scanning and escaping (SSE2/AVX2/NEON) can gain less: scanning is 4–7% of decoding time in profiles of the datasets.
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

Measured and kept since the run above (not yet in the published tables):

- Short keys (up to 15 bytes without escapes; from a `str` in Latin-1, UCS-2 or UCS-4 if ASCII) are found with two 8-byte loads instead of the scanning loop and handed to the key caches as two words, which now hold each key's length and first 16 bytes, so that a hit compares two words instead of calling `memcmp` (longer keys are still compared byte by byte). `bench/layouts.py`, 5 layouts each, cycles on Zen 2 / Xeon: `small` (decoding) 11.7% / 9.6% fewer, `records` 6.7% / 6.9%, `citm_catalog` as `str` 5.8% / 5.8%, `twitter` from `bytes` 4.1% / 5.8%; `canada` −2.0% / +0.7% (spread between layouts 6.5% / 3.4%); instructions 3–12% fewer on these cases.
- Strings of a UCS-2 or UCS-4 `str` are scanned four words (16 or 8 characters) per loop iteration with one branch: decoding `twitter` as `str` (UCS-4) 18% fewer instructions (Callgrind), 2.4% less time; its remaining time is spent creating the strings.
- The encoder writes scalars in tight loops: the items of an exact list with at least four items from its start, and dict members with a short ASCII key and a scalar value, are formatted into zeroed windows of the output buffer's spare capacity at a position kept in a local variable, and the buffer's length is set once at the end (instead of a store and a load of the `Vec`'s length for every write, which chain from item to item; see the rejected first attempt below). Separators and literals are written with one fixed-size store (as calls to `extend_from_slice`, which LLVM chose for some layouts of the list loop, they cost more than an item). Integers below 10,000 come from the digit-pair table instead of the eight-digit conversion (a chain of multiplications). Long strings are checked for escapes, and whole `dumps` outputs for non-ASCII bytes, 32 or 64 bytes per step with one branch (as in G. Endignoux, "UTF-8 vs. ASCII validation in Rust", 2026). `bench/layouts.py`, 5 layouts each, cycles on Zen 2 / Xeon: encoding `twitter` 5.3% / 4.6% fewer, `small` 3.8% / 7.3%, `records` 2.9% / 6.2%, `unicode` 1.6% / 2.5%, `canada` 0.1% / 0.4%, `citm_catalog` +3.5% (spread 3.9%, 2.2% fewer instructions) / −1.3%; decoding `unicode` from `bytes` 1.3% / 1.8% fewer, `twitter` 1.1% / 2.0%, `records` +0.7% / +0.2% (within the spread; 0.4–0.6% more instructions for the length check before the long path of the ASCII check). Lists of scalars alone (Xeon, ns per item): small ints 22 → 10, `None` 7.2 → 4.2, 8-byte strings 25 → 17, 40-byte strings 45 → 37; dicts of 8 members 300 → 262 ns.

- `dumps`/`dumpb` write outputs above 64 KiB directly into the result object (`bytes`, or a compact ASCII `str`), which grows by `realloc` (by half its size each time) and is shortened to the output's length in place at the end (its length field), instead of a `Vec` that is copied into a new object: peak memory of one call (benchmark worker, Zen 2) `twitter` 1.3 → 0.8 MB, `citm_catalog` 1.2 → 0.6 MB, `canada` 5.2 → 3.2 MB, `records` 12.1 → 6.8 MB, `unicode` 7.0 → 4.0 MB, the output's size plus 0.2–1.2 MB (glibc copies blocks that it cannot grow in place). 60 calls in a row (task clock, against `a88a033`, which also formatted floats with Schubfach): `twitter` 120 → 90 ms, `records` 1,068 → 1,026 ms, `canada` 563 → 506 ms, `unicode` unchanged, page faults as before or fewer. The first version shrank the object with `realloc`: user time was 1–8% lower, but glibc then trimmed its heap after every call and the next call faulted all pages in again (11× the page faults, 8× the kernel time; `unicode` 24% and `records` 15% slower in wall time). Reserving a large block up front (8 MiB) kept every benchmark output at its own size, but repeated medium outputs then got fresh pages from the kernel every call: `twitter` 51% slower. Xeon, 5 layouts each, user cycles: shortening in place, compared with `realloc`, takes 7.7% fewer on `unicode` and 4.5% on `canada`.

- Floats get their shortest digits from Żmij (V. Zverovich, 2025; a Schubfach variant that computes one 64×128-bit product instead of three and derives the last digit from the fraction), ported from its reference implementation; fixed notation is then written from registers (the digits are always 16 or 17, i.e. a first digit and one 128-bit word, into which the point goes with a mask and a shift) instead of from a buffer read back at a position that depends on the value. Equal to the previous Schubfach digits on ten billion random doubles and every exponent's edge cases. Shortest digits alone (Zen 2, `canada`'s floats, throughput) 16.0 → 9.0 ns per float, the whole formatting in sequence 39.5 → 36.0 ns; `bench/layouts.py`, 5 layouts each, Zen 2: encoding `canada` 4.1% (`str`) and 4.9% (`bytes`) fewer cycles (spread up to 4.3%) and 9.1% fewer instructions, `records` 2.3% fewer instructions (cycles −0.6%), `small` −1.4%, `twitter` unchanged, `citm_catalog` (no floats; identical instructions) +4.3% within its spread of 6–8%. An earlier attempt with Żmij alone (below, rejected) gained 1.5% on `canada`. Xeon, 5 layouts each, cycles: encoding `canada` (`bytes`) 8.1% fewer (spread 2.8%), the others within the spreads.
- `loads` hands borrowed references for cache entries and `None`/`True`/`False` to the sink instead of owned ones: a dict member no longer costs three reference count updates of ours (calls into libpython: increment on the cache hit, decrement of key and value after `PyDict_SetItem`, which takes its own references). List items are made owned when pushed; evicted keys are released after the parse, evicted values at once (a borrowed value is attached before the next string is parsed). `bench/layouts.py`, 5 layouts each, Zen 2, of a first version that also kept list items and evicted values borrowed until the end: decoding `small` 6.4% fewer cycles, the 16 KiB size class 4.7%, `twitter` from `bytes` 3.6%, `records` 3.5%, `citm_catalog` 0.7%; `canada` +3.8% (spread 7.9%), and `records` needed 0.5 MB more memory for the evicted values. The final version against it (`perf stat`, one layout): `canada` 4.7% fewer cycles, `records` 2.8%, the 16 KiB size class 2.0%, others within ±1%; peak memory as before the change (`records` 17.9 MB). Xeon, 5 layouts each, cycles of the final version against the code before: decoding `small` 3.7% fewer, `records` 3.2%, `twitter` from `bytes` 1.5% (each in every layout), `citm_catalog` 0.7%; `canada` +2.2% (spread 4.6%, 1.7% more instructions).
- The lean encoder (`src/python/dumps/lean.rs`) for single-line `dumps`/`dumpb` on GIL builds of 3.12+: nested exact lists and dicts are encoded from borrowed references at an output position in a local variable, empty ones are written like scalars, and the containers being encoded (and their keys) become owned only before a step that may run Python code. Per item of a list of 1,000 (Zen 2, instructions / cycles): `[]` 175 / 50 → 60 / 22 (orjson 49 / 16), `[1]` 383 / 102 → 253 / 66, `{"ab": 1}` 593 / 177 → 442 / 129. `bench/layouts.py`, 5 layouts each, cycles on Zen 2 (start-up subtracted): encoding `citm_catalog` 33.7% fewer (25.4% fewer instructions), `small` 18.0%, `canada` 13.7% (18.4% fewer instructions), `twitter` 12.0%, `records` 11.2%, `unicode` 3.1%; decoding: identical instructions, `canada` +5.0% (spread 7.5%), `twitter` from `bytes` +2.8% (spread 1.8%; normal, unshuffled builds within ±2% of each other from run to run). Xeon, 5 layouts each, cycles: `citm_catalog` 25.9% fewer, `small` 13.6%, `canada` 12.6%, `twitter` 6.4%, `unicode` 2.4%; decoding within the spreads.
- The lean encoder reads the entries of exact dicts with combined tables in place (`LAYOUT_DICT`: offsets verified at import on GIL builds of 3.12+, the same layout up to 3.15) through a cursor made once per dict and again after any step that may have run Python code, instead of calling `PyDict_Next` for every member (about 34 instructions per call, 13% of encoding `citm_catalog`): 3–5% fewer instructions on `citm_catalog`, `records` and `twitter` (`bench/instructions.py`). `bench/layouts.py`, 5 layouts each, Zen 2, cycles: `citm_catalog` 12.9% fewer, `twitter` 4.0%, `unicode` 3.5%, `records` 2.6%, `small` 2.3%; `canada` +1.4% (identical instructions, spread 3.8%); decoding unchanged (identical instructions, within the spread). Xeon, 5 layouts each, cycles: `citm_catalog` 5.0% fewer, `small` 3.2%, `unicode` and `twitter` within 1%, but `canada` 2.8% more at the same instruction count, in every layout and above the spread of 1.8% (cause unknown; it has hardly any dicts). Kept although that breaks the rule above: with the next change, `canada` is back at +0.1%, `citm_catalog` 6.5%, `small` 4.7% and `twitter` 1.9% fewer. The layout probe reads one- and two-byte index tables only: a sample with four-byte indices (45,000 entries) cost 85 ms at import when read in full, and 6 ms just to build.
- Less bookkeeping per lean container: the circular-reference check scans the ancestors only if the container's bit is set in a 64-bit filter of their addresses (instead of a scan of every ancestor for every container, about 30 instructions at `canada`'s depth); `depth` and the marker count are set only before the general encoder is entered (they equal the number of lean levels); output positions and counters use wrapping arithmetic (bounded by the buffer's capacity). Instructions (`bench/instructions.py`): `canada` 8.5% fewer, `citm_catalog` 7.9%, `records` 3.2%, `twitter` and `small` 2.5%. `bench/layouts.py`, 5 layouts each, Zen 2, cycles: `records` 4.7% fewer, `small` 4.4%, `canada` 3.4%, `citm_catalog` 3.1%, `twitter` 2.4%, `unicode` unchanged (each within its spread of 2.5–13%, all with fewer instructions). Xeon, 5 layouts each, cycles: `canada` 2.7% fewer (spread 2.0%), `twitter` 2.6%, `citm_catalog` and `small` 1.6% (within their spreads), `unicode` unchanged.
- The lean encoder writes `str` keys that are long (over 32 bytes), not ASCII or need escapes itself (no Python code runs), in a function of their own, instead of passing the whole member to the general encoder, which first owns all ancestors and makes the dict cursor read its table again (`twitter`'s users have keys of 34 bytes). Instructions: `twitter` 2.0% fewer, the others 0.3–0.5%; fresh inputs (alternating builds): `twitter` and `records` 1–2% faster; `bench/layouts.py`, 3 layouts each, Zen 2: cycles within the spreads both ways. As a branch of the item step (inlined) it cost 3.5–4.6% more instructions on every document. Xeon, 5 layouts each: cycles within the spreads too (`twitter` −0.1%, `citm_catalog` +2.1%, `small` +3.2% with a spread of 6.7%).
- The lean encoder keeps the written form of short ASCII keys (`"key": `) in a per-call cache of 128 slots, by object address, from the 8th dict of a call on; a hit copies it instead of checking the type, the representation, the length and escapes, and copying the key. An entry counts only in the epoch it was made in: every step that may run Python code, and every release of a reference by the lean encoder, starts a new one, so no object can have been freed or made at that address since (the lean encoder makes no objects). The slot is a hash of the address with its high bits folded in: a multiplication alone repeated its top bits every three objects of 48 bytes, so `records`' 12 keys shared 7 slots (40% hits instead of 83%); the same fix applies to the filter of the circular-reference check. Instructions (`bench/instructions.py`): `citm_catalog` 15.9% fewer, `twitter` 9.2%, `records` 8.5%, `small` +0.9% (no cache there; counting keys instead of dicts cost 3.8%). `bench/layouts.py`, 5 layouts each, Zen 2, cycles (cache from the 32nd key on): `records` 7.1% fewer, `twitter` 2.1%, `unicode` 1.0%, `citm_catalog` and `canada` unchanged; fresh inputs (alternating builds): `records` 6% faster, `citm_catalog` 4%. A cache of written keys in the general encoder was rejected before (no change in time, see below). Xeon, 5 layouts each, cycles: `citm_catalog` 13.7% fewer, `twitter` 4.2%, `unicode` and `canada` within 1%, `small` +2.7% (spread 6.1%).
- `\uXXXX` escapes (`ensure_ascii=True`, mostly for non-ASCII text) take their four hex digits from a table of the 256 byte values' digit pairs (two lookups instead of four) and are written with one 8-byte store instead of six byte stores. Instructions: `unicode` 25.0% fewer, `twitter` 8.1–9.2%; `bench/layouts.py`, 3 layouts each, Zen 2, cycles: `twitter` 6.8% (`str`) and 4.5% (`bytes`) fewer, `unicode` 5.3%, `citm_catalog` (no escapes) +2.3% within its spread of 5.5%; fresh inputs (alternating builds): `unicode` 7–9% faster, `twitter` 5%. Xeon, 5 layouts each, cycles: `unicode` 8.0% fewer, `twitter` (`str`) 3.1%, the other encoding cases within 1%.
- New ASCII `str` objects of `loads` get their 2 to 32 bytes with two overlapping fixed-size copies instead of a call to `memcpy` (2.2% of decoding a small document in a profile). `bench/layouts.py`, 3 layouts each, Zen 2, cycles: `small` 2.8% (`str`) and 1.5% (`bytes`) fewer (spreads 1–2%), `twitter`, `records` −0.5 to −0.7% and `citm_catalog` +2.3% within their spreads; 0.1–0.4% more instructions. Xeon, 5 layouts each, cycles: `small` (`str`) 2.9% fewer, in every layout (spread 3.7%), the other decoding cases within 1%.
- Exact ints of two 30-bit digits (below 2⁶⁰ in magnitude: IDs, timestamps) are read in place like those of one digit, instead of taking the general encoder through the C API (in the lean encoder, which also owns all ancestors for such a step and reads the dict's table again). Instructions: `records` 7.9% fewer, `twitter` 3.2%, `citm_catalog` 0.8%. `bench/layouts.py`, 5 layouts each, Zen 2, cycles: `records` 12.8% fewer, `citm_catalog` 5.3%, `twitter` 2.9%; `canada` −0.7% and `small` +1.4% (within the spreads, same instructions). Xeon, 5 layouts each, cycles: `twitter` 5.1% fewer, `citm_catalog` 2.8% and `small` 1.9% (within their spreads), `canada` +0.3%.

Measured and rejected:
- Float formatting alone (`format_f64_repr` over `canada`'s 111,080 floats, Zen 2) takes 35 ns per float whether each position depends on the previous length or not: it is bound by its instructions (255 per float at 2.5 per cycle), not by the dependency between floats. In the encoder a float of `canada` costs about 63 ns, so about half is the list and item steps around it. Tried and rejected: the decimal point and the trailing zeros on two 64-bit words instead of one 128-bit word (1.2% fewer instructions, 20% more mispredictions, 2.5% slower); `format_f64_repr` inlined into the item steps (`canada` 3.2% fewer instructions, `twitter` 4.4% more); lists of up to four scalars written without a lean level (`canada` 2.9% fewer instructions, `twitter` 3.2% more, whose short lists mostly hold dicts or long strings).
- Writing the ASCII parts of Latin-1, UCS-2 and UCS-4 strings four characters at a time without `ensure_ascii` (one check of four units, one four-byte write; otherwise the four one by one): fresh inputs, Zen 2: `unicode` 11% slower (21% more instructions: CJK text pays for the check and the extra loop), `twitter` 5–6% slower, and `twitter` with `ensure_ascii=True`, whose code shares the function, 5% slower.
- Releasing `loads`' own reference to a new dict value inline after `PyDict_SetItem` (the dict holds another, so the count is at least 2 and nothing is freed), instead of calling `Py_DecRef`: a prototype saved 0.2–0.6% of the instructions (most values are borrowed cache entries or singletons), too little for the first write to the reference counts of objects that the caller can see.
- Counting a float's trailing zeros always instead of only when its last digit is zero (the count is zero then anyway): `canada`'s floats mix 16 and 17 significant digits, and the branch was mispredicted about 0.25 times per float (950,000 of 30 calls, 13 times as many as yjson's). Without it 4.3 times fewer mispredictions, but the same cycles (fresh inputs, Zen 2): the output's length then always waits for the digits' conversion, which costs as much as the mispredictions did.
- Prefetching the objects of list items and dict values three items ahead in the lean encoder (each item's header is a cache miss on fresh data): fresh inputs, Zen 2, alternating builds: `records` 1–2% slower, `citm_catalog` 3–5%, `canada` and `twitter` unchanged, 2–4% more instructions. The objects of a document made by `json.loads` lie in a few sequential runs, which the hardware prefetchers already follow.
- Taking the length of an integer of 5 to 8 digits (and of the leading part of longer ones) from the value (`decimal_len`: a leading-zero count and one comparison) instead of from its converted digits, so that the next value's position does not wait for the conversion's chain of multiplications: `bench/layouts.py`, 3 layouts each, Zen 2: encoding `citm_catalog` 4.8% fewer cycles (spread up to 13%), `records` unchanged, `twitter` and `small` 2.2% more, 0.1–0.6% more instructions.
- A different shortest-digits algorithm for floats alone (Żmij, a Schubfach variant that computes one 128-bit product instead of three): 35% faster in a throughput microbenchmark over `canada`'s floats (27.5 instead of 42.7 ns), but encoding `canada` took only 3% less time and 1.5% fewer cycles (11% fewer instructions). In the encoder, a float's formatting does not overlap with the next one's (the instruction window does not reach that far), so its latency counts, not its throughput; formatting is about 42 ns of the 71 ns per float. Removing the store-forwarding stall of the digit buffer (digits stored straight from registers, output layout ignored) gained 5%.
- A per-call cache of rendered dict keys in the encoder (`"key": ` per key object, holding a reference to the key, from the 32nd key of a call on): about 29 instructions fewer per key hit (`records` 6.5% fewer instructions), but no change in time on fresh inputs (`records`, `citm_catalog`, `twitter` within ±1%); writing a short key is not what limits the encoder.
- Passing the output position through the encoder as a value (so that it stays in a register instead of being stored and loaded with the `Vec`'s length for every write), with the buffer kept initialized ahead of it and numbers written into fixed windows, plus a tight loop for runs of scalars in lists. Lists of scalars became much faster (Xeon, ns per item: `None` 7.2 → 3.9, small ints 22.2 → 9.3, 8-byte strings 25.7 → 20.0), but documents did not: `records` 5% and `small` 5.6% less time, `citm_catalog` 6.1%, `unicode` 3.6% and `canada` 2.3% more (and 5–14% more instructions outside `records`). Zero-filling the buffer as it grows doubles the memory writes of large outputs (outputs above 1 MiB are not kept between calls), and the explicit position did not keep the general per-item loops tight. The tight loop over scalars was kept in a second attempt (above), inside the `Vec`-based encoder and only where it pays off: runs at the start of lists of four or more items (attempting a run in every list, or again after every container, cost up to 4% on `citm_catalog` and `canada`), dict members, and windows zeroed per item instead of a zero-filled buffer.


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
