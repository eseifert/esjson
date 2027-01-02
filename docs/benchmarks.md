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

Every pull request is checked for added work: the CI job `instructions` builds the pull request and its base and runs [`bench/instructions.py`](../bench/instructions.py), which counts the instructions per call of the cases above under Valgrind's Cachegrind (cache simulation off) and fails if any case needs more than 2% more than the base. The counts repeat exactly (fixed hash seed, no `.pyc` files written; interpreter start-up and loading the dataset are subtracted by a run without calls), so they work on shared CI runners, where timing does not. Each version runs with its own Python package, so a pull request that changes the ABI between library and package can still be compared. What the counts cannot show are effects of caches, branch prediction and code placement; those need `bench/layouts.py` on real hardware. To run it locally:

```sh
python bench/instructions.py base/libesjson.so target/release/libesjson.so --base-python base/python
```

Two things besides the code change the counts, and the script keeps them out of the comparison:

- **Addresses of the input.** The encoder's key cache is indexed by the address of the key object, so the number of collisions depends on where the keys lie: up to 5% for the same code (`twitter`, `citm_catalog`). Both versions get their input at the same addresses (paths of the same length, input made before esjson is imported), and the encoder's counts are averaged over four positions of the input in memory.
- **Copies in glibc.** Large blocks are copied with `rep movsb`, which Valgrind counts as one instruction per byte. Whether the output buffer grows in place or is copied changed the count of `dumpb` on `canada` by up to 4%. The script sets `GLIBC_TUNABLES` so that glibc uses its vector loops.

Two builds of the same commit in different directories now give the same counts in all ten cases; before, they differed by up to 2.5% in CI, and the job failed for a pull request that changed no code.

A change that needs more instructions on purpose (a correctness fix, a check) fails the job; the reason belongs in the pull request.

To profile esjson itself, build with line tables and without stripping:

```sh
CARGO_PROFILE_RELEASE_DEBUG=line-tables-only CARGO_PROFILE_RELEASE_STRIP=false cargo build --release
perf record -g -- .venv-bench/bin/python bench/run.py --worker esjson loads_str twitter.json
perf report --no-children
```

## Results

Runs of 2027-01-01 on two machines, both with CPython 3.14.10, governor `performance` on all CPUs and a fixed clock, workers pinned to one core, **fresh inputs** for every call, and 3 processes × 5 samples per case with the libraries taking turns. esjson at commit `04b97fc` (the development version after 0.3.0, not yet released; the changes are listed under [Measured and kept](#planned-optimizations)). Competitor versions as pinned in `bench/requirements.txt`; tables generated with `bench/summarize.py`.

| machine | conditions | Rust | report |
|---|---|---|---|
| AMD Ryzen 7 4800H (Zen 2, laptop) | AC power, boost off (steady 2.9 GHz), workers on CPU 5, light desktop load (load average 1.7 on average, at most 2.4) | rustc 1.100.1 | [`…ryzen7-4800h…04b97fc-fresh.md`](../bench/results/2027-01-01-ryzen7-4800h-cpython3.14-04b97fc-fresh.md) |
| Intel Xeon E5-2640 v4 (Broadwell, server) | Turbo Boost off (steady 2.4 GHz), workers on CPU 4 of socket 0 with its second hardware thread idle, otherwise idle | rustc 1.99.1 | [`…xeon-e5-2640v4…04b97fc-fresh.md`](../bench/results/2027-01-01-xeon-e5-2640v4-cpython3.14-04b97fc-fresh.md) |

Raw data is in the `.json` next to each report. ⚠ marks a library whose result differs from the stdlib's. In the throughput and memory tables, rows are sorted by library name, and esjson's name and the best value of each column (fastest or least memory, among results identical to the stdlib's) are bold. The encoding tables have two esjson rows: the same library with the stdlib's default `ensure_ascii=True` and with `ensure_ascii=False` (see [What is measured](#what-is-measured)).

Note on output conventions: the `bytes` rows compare `dumpb(ensure_ascii=False)` with libraries that always write UTF-8. ssrjson's `dumps` ignores most `json.dumps` options (it always writes compact output without escaping non-ASCII characters), so its `str` output differs from `json.dumps`; the benchmark only checks that output parses back to the same data. See [`bench/compat_matrix.py`](../bench/compat_matrix.py) for which libraries produce the same output as `json`.

### Overview

esjson's speed-up over `json` and its rank among all benchmarked tools (1 = fastest; the other esjson variant is not counted as a competitor), per machine. Bold: among the three fastest. `json`, `ujson`, `simplejson`, `rapidjson`, `pysimdjson` and `yyjson` produce `str`; orjson, msgspec and yjson only produce `bytes`, so they appear only in the `bytes` rows; fastsimdjson, ssrjson and pyrjson appear in both. Encoding to `bytes` is compared with `ensure_ascii=False`, the output convention of the other tools.

| operation | machine | twitter | citm_catalog | canada | records | unicode | small |
|---|---|---:|---:|---:|---:|---:|---:|
| `loads(str)` | Ryzen 7 4800H | 2.2× · 4/13 | **2.2× · 2/13** | 3.8× · 7/13 | **2.2× · 2/13** | **2.0× · 2/13** | 3.0× · 7/13 |
| `loads(str)` | Xeon E5-2640 v4 | 2.0× · 5/13 | **2.2× · 2/13** | 3.8× · 7/13 | 2.2× · 6/13 | **2.0× · 2/13** | 2.7× · 7/13 |
| `loads(bytes)` | Ryzen 7 4800H | 3.2× · 6/13 | **3.1× · 2/13** | 3.9× · 7/13 | **2.2× · 2/13** | 1.5× · 5/13 | 3.7× · 7/13 |
| `loads(bytes)` | Xeon E5-2640 v4 | 2.6× · 6/13 | **3.1× · 3/13** | 3.8× · 7/13 | 2.2× · 6/13 | 1.4× · 5/13 | 3.6× · 7/13 |
| `dumps()` → `str` | Ryzen 7 4800H | **5.3× · 2/9** | **7.5× · 3/9** | **16.9× · 3/9** | **10.4× · 2/9** | **3.2× · 3/9** | **10.4× · 3/9** |
| `dumps()` → `str` | Xeon E5-2640 v4 | **5.3× · 2/9** | **7.2× · 1/9** | **14.3× · 3/9** | **9.8× · 2/9** | **2.9× · 3/9** | **10.5× · 3/9** |
| serialize → `bytes` (`ensure_ascii=False`) | Ryzen 7 4800H | 4.9× · 6/8 | 7.3× · 6/8 | 17.0× · 6/8 | 10.5× · 4/8 | **3.1× · 1/8** | 10.4× · 5/8 |
| serialize → `bytes` (`ensure_ascii=False`) | Xeon E5-2640 v4 | 4.7× · 6/8 | 7.3× · 5/8 | 14.3× · 6/8 | 10.2× · 4/8 | **2.4× · 1/8** | 10.8× · 5/8 |

### Overall score

All speed measurements of a run in one number per tool, generated with `bench/summarize.py --score`: the speed-up over `json` of every case (dataset and operation), combined by geometric means (as SPEC does: every case counts the same however long it takes, and the order does not depend on the baseline). **Decoding** is the geometric mean over all `loads(str)` and `loads(bytes)` cases; **encoding** over the datasets, each with the faster of the tool's outputs (`str` or `bytes`; esjson's `bytes` with `ensure_ascii=False`, like the other tools'); **overall** is the geometric mean of the two, so that both directions weigh the same however many operations a tool offers. Results that differ from the stdlib's (⚠) do not count, and a tool without a case (pysimdjson cannot encode; yyjson's decoded results differ) has no overall score. Bold: esjson and the best value of each column.

The score measures speed only: of these tools, only esjson produces exactly what `json` produces in all [compatibility checks](../README.md#compatibility) (the others pass 1–17 of 21), and several write output that `json.dumps` would not (compact separators, no `\uXXXX` escapes). The weights are a choice too: each dataset counts the same, from the 159-byte `small.json` to the 5.9 MB `records.json`.

Six datasets, both machines (the runs of the tables above, esjson at `04b97fc`):

| rank | library | Ryzen 7 4800H: overall | decoding | encoding | Xeon E5-2640 v4: overall | decoding | encoding |
|---:|---|---:|---:|---:|---:|---:|---:|
| 1 | ssrjson | **5.45×** | **3.07×** | 9.67× | **5.31×** | **3.01×** | 9.39× |
| 2 | pyrjson | 5.05× | 2.53× | **10.06×** | 4.89× | 2.54× | **9.40×** |
| 3 | fastsimdjson | 4.95× | 3.07× | 8.00× | 4.79× | 2.96× | 7.74× |
| 4 | yjson | 4.62× | 2.34× | 9.14× | 4.50× | 2.30× | 8.78× |
| 5 | **esjson** | 4.54× | 2.64× | 7.83× | 4.33× | 2.53× | 7.42× |
| 6 | orjson | 4.14× | 2.25× | 7.62× | 4.04× | 2.22× | 7.38× |
| 7 | msgspec | 3.66× | 2.15× | 6.25× | 3.52× | 2.12× | 5.84× |
| 8 | ujson | 1.71× | 1.58× | 1.85× | 1.69× | 1.51× | 1.90× |
| 9 | rapidjson | 1.05× | 0.95× | 1.17× | 1.12× | 1.00× | 1.26× |
| 10 | simplejson | 0.74× | 1.03× | 0.53× | 0.78× | 1.04× | 0.58× |
|  | yyjson | – | 1.57× | 1.36× | – | 1.47× | 1.35× |
|  | pysimdjson | – | 1.60× | – | – | 1.64× | – |

The [size classes](#by-document-size) (15 documents from 9 B to 4 MiB, 8 of them below 4 KiB, so per-call costs weigh more), both machines, runs of 2027-01-02, esjson at `04b97fc`:

| rank | library | Ryzen 7 4800H: overall | decoding | encoding | Xeon E5-2640 v4: overall | decoding | encoding |
|---:|---|---:|---:|---:|---:|---:|---:|
| 1 | yjson | **7.97×** | 4.26× | **14.91×** | **7.57×** | 4.11× | **13.94×** |
| 2 | ssrjson | 7.68× | **4.56×** | 12.94× | 7.31× | **4.38×** | 12.19× |
| 3 | pyrjson | 7.64× | 4.19× | 13.92× | 7.12× | 3.92× | 12.92× |
| 4 | fastsimdjson | 6.54× | 4.12× | 10.37× | 6.25× | 3.98× | 9.81× |
| 5 | orjson | 6.18× | 3.52× | 10.85× | 6.08× | 3.45× | 10.72× |
| 6 | msgspec | 5.80× | 3.73× | 9.02× | 5.69× | 3.72× | 8.71× |
| 7 | **esjson** | 5.62× | 3.02× | 10.45× | 5.31× | 2.96× | 9.56× |
| 8 | ujson | 2.19× | 1.91× | 2.52× | 2.21× | 1.84× | 2.66× |
| 9 | yyjson | 1.66× | 1.39× | 1.98× | 1.56× | 1.31× | 1.86× |
| 10 | rapidjson | 1.57× | 1.38× | 1.77× | 1.75× | 1.61× | 1.90× |
| 11 | simplejson | 0.75× | 0.96× | 0.59× | 0.79× | 1.00× | 0.62× |
|  | pysimdjson | – | 1.59× | – | – | 1.76× | – |

esjson ranks fifth on the six datasets on both machines, ahead of orjson and msgspec, and seventh on the size classes, where small documents weigh more, just behind msgspec. On the six datasets its decoding is third (Zen 2) and fourth (Xeon, level with pyrjson); on the size classes it is the slowest of the seven fast tools (3.0× of `json`, the others 3.4–4.6×), because of its higher cost per call and per value in small documents. Its encoding is fifth on the six datasets on both machines, and fifth (Zen 2) and sixth (Xeon) on the size classes, close to fastsimdjson. Reaching the top three on the six datasets would take an encoder or a decoder about 1.2× as fast.

### AMD Ryzen 7 4800H (Zen 2)

**`loads(str)`** — MB/s of JSON text (small.json: time per call), speed-up vs `json`

| library | twitter | citm_catalog | canada | records | unicode | small |
|---|---:|---:|---:|---:|---:|---:|
| **esjson** | 263 (2.2×) | 279 (2.2×) | 145 (3.8×) | 118 (2.2×) | 496 (2.0×) | 1,448 ns (3.0×) |
| fastsimdjson | 274 (2.3×) | 253 (2.0×) | **188 (5.0×)** | **180 (3.4×)** | 137 (0.5×) | 1,024 ns (4.2×) |
| json | 119 (1.0×) | 129 (1.0×) | 38 (1.0×) | 53 (1.0×) | 251 (1.0×) | 4,321 ns (1.0×) |
| msgspec | 197 (1.7×) | 182 (1.4×) | 133 (3.5×) | 112 (2.1×) | 101 (0.4×) | 1,138 ns (3.8×) |
| orjson | 241 (2.0×) | 226 (1.8×) | 157 (4.2×) | 97 (1.9×) | 88 (0.4×) | 1,192 ns (3.6×) |
| pyrjson | 265 (2.2×) | 213 (1.7×) | 172 (4.6×) | 115 (2.2×) | 124 (0.5×) | 1,105 ns (3.9×) |
| pysimdjson | 157 (1.3×) | 166 (1.3×) | 147 (3.9×) | 69 (1.3×) | 100 (0.4×) | 3,065 ns (1.4×) |
| rapidjson | 120 (1.0×) | 133 (1.0×) | 38 (1.0×) | 55 (1.0×) | 95 (0.4×) | 2,855 ns (1.5×) |
| simplejson | 133 (1.1×) | 131 (1.0×) | 36 (0.9×) | 51 (1.0×) | 264 (1.1×) | 4,789 ns (0.9×) |
| ssrjson | **289 (2.4×)** | **298 (2.3×)** | 153 (4.1×) | 115 (2.2×) | **663 (2.6×)** | **909 ns (4.8×)** |
| ujson | 152 (1.3×) | 172 (1.3×) | 91 (2.4×) | 68 (1.3×) | 110 (0.4×) | 2,354 ns (1.8×) |
| yjson | 247 (2.1×) | 223 (1.7×) | 146 (3.9×) | 115 (2.2×) | 87 (0.3×) | 1,015 ns (4.3×) |
| yyjson | 112 (0.9×) ⚠ | 124 (1.0×) ⚠ | 89 (2.4×) | 57 (1.1×) | 70 (0.3×) ⚠ | 3,148 ns (1.4×) |

**`loads(str)`** — extra peak RSS during one call (MB)

| library | twitter | citm_catalog | canada | records | unicode |
|---|---:|---:|---:|---:|---:|
| **esjson** | 0.9 | 3.3 | 8.2 | **17.9** | 2.4 |
| fastsimdjson | 2.9 | 6.7 | 11.9 | 33.3 | 5.6 |
| json | **0.6** | **3.2** | 8.7 | 20.5 | **2.2** |
| msgspec | 1.6 | 4.9 | 8.9 | 20.6 | 3.7 |
| orjson | 2.3 | 7.3 | 12.4 | 35.8 | 4.9 |
| pyrjson | 1.5 | 4.9 | **7.8** | 22.0 | 3.2 |
| pysimdjson | 3.2 | 8.0 | 11.8 | 45.8 | 5.6 |
| rapidjson | 2.1 | 6.6 | 10.9 | 26.1 | 4.9 |
| simplejson | 1.7 | 3.3 | 8.6 | 20.4 | 6.3 |
| ssrjson | 1.3 | 3.7 | 8.2 | 22.3 | 2.6 |
| ujson | 2.0 | 6.2 | 10.8 | 37.3 | 3.7 |
| yjson | 1.3 | 4.8 | 8.0 | 20.5 | 3.7 |
| yyjson | 3.2 | 9.0 | 12.8 | 45.7 | 4.5 |

**`loads(bytes)`** — MB/s of JSON text (small.json: time per call), speed-up vs `json`

| library | twitter | citm_catalog | canada | records | unicode | small |
|---|---:|---:|---:|---:|---:|---:|
| **esjson** | 280 (3.2×) | 327 (3.1×) | 144 (3.9×) | 118 (2.2×) | 170 (1.5×) | 1,449 ns (3.7×) |
| fastsimdjson | **417 (4.7×)** | **378 (3.6×)** | **188 (5.0×)** | **176 (3.4×)** | **307 (2.7×)** | 1,043 ns (5.1×) |
| json | 88 (1.0×) | 105 (1.0×) | 37 (1.0×) | 52 (1.0×) | 115 (1.0×) | 5,310 ns (1.0×) |
| msgspec | 261 (3.0×) | 244 (2.3×) | 134 (3.6×) | 111 (2.1×) | 169 (1.5×) | 1,145 ns (4.6×) |
| orjson | 346 (3.9×) | 318 (3.0×) | 156 (4.2×) | 98 (1.9×) | 135 (1.2×) | 1,228 ns (4.3×) |
| pyrjson | 363 (4.1×) | 296 (2.8×) | 167 (4.5×) | 113 (2.2×) | 213 (1.9×) | 1,108 ns (4.8×) |
| pysimdjson | 198 (2.2×) | 216 (2.1×) | 144 (3.9×) | 70 (1.3×) | 164 (1.4×) | 3,078 ns (1.7×) |
| rapidjson | 85 (1.0×) | 102 (1.0×) | 36 (1.0×) | 52 (1.0×) | 61 (0.5×) | 2,975 ns (1.8×) |
| simplejson | 121 (1.4×) | 122 (1.2×) | 35 (0.9×) | 51 (1.0×) | 106 (0.9×) | 4,869 ns (1.1×) |
| ssrjson | 371 (4.2×) | 311 (3.0×) | 156 (4.2×) | 112 (2.1×) | 203 (1.8×) | **930 ns (5.7×)** |
| ujson | 185 (2.1×) | 202 (1.9×) | 92 (2.5×) | 68 (1.3×) | 179 (1.6×) | 1,883 ns (2.8×) |
| yjson | 360 (4.1×) | 315 (3.0×) | 146 (3.9×) | 115 (2.2×) | 122 (1.1×) | 999 ns (5.3×) |
| yyjson | 131 (1.5×) ⚠ | 131 (1.2×) ⚠ | 89 (2.4×) | 57 (1.1×) | 96 (0.8×) ⚠ | 3,189 ns (1.7×) |

**`loads(bytes)`** — extra peak RSS during one call (MB)

| library | twitter | citm_catalog | canada | records | unicode |
|---|---:|---:|---:|---:|---:|
| **esjson** | 0.8 | **3.2** | 8.2 | **17.9** | 2.4 |
| fastsimdjson | 2.3 | 5.1 | 11.9 | 33.3 | 4.4 |
| json | 2.7 | 6.3 | 10.7 | 25.9 | 4.3 |
| msgspec | 1.0 | 3.4 | 8.9 | 20.6 | 2.5 |
| orjson | 1.7 | 5.9 | 12.4 | 35.8 | 3.7 |
| pyrjson | 0.9 | 3.4 | **7.9** | 22.0 | **2.2** |
| pysimdjson | 2.5 | 6.5 | 11.8 | 45.8 | 4.3 |
| rapidjson | 4.2 | 9.9 | 13.1 | 31.8 | 7.1 |
| simplejson | 3.8 | 6.5 | 10.7 | 26.0 | 8.6 |
| ssrjson | 1.9 | 5.2 | 10.3 | 27.8 | 3.7 |
| ujson | 1.5 | 4.6 | 8.7 | 31.8 | 2.6 |
| yjson | **0.8** | 3.2 | 8.0 | 20.5 | 2.4 |
| yyjson | 2.6 | 7.3 | 12.8 | 45.7 | 3.3 |

**`dumps()` → `str`** — MB/s of JSON text (small.json: time per call), speed-up vs `json`

| library | twitter | citm_catalog | canada | records | unicode | small |
|---|---:|---:|---:|---:|---:|---:|
| **esjson** | 1,029 (5.3×) | 1,686 (7.5×) | 396 (16.9×) | 543 (10.4×) | 373 (3.2×) | 549 ns (10.4×) |
| **esjson** (`ensure_ascii=False`) | 639 (3.3×) | 1,357 (6.0×) | 390 (16.6×) | 536 (10.3×) | 126 (1.1×) | 602 ns (9.5×) |
| fastsimdjson | 777 (4.0×) | 893 (4.0×) | 353 (15.0×) | 356 (6.8×) | 299 (2.5×) | 798 ns (7.2×) |
| json | 196 (1.0×) | 226 (1.0×) | 24 (1.0×) | 52 (1.0×) | 118 (1.0×) | 5,709 ns (1.0×) |
| pyrjson | **1,272 (6.5×)** | **1,832 (8.1×)** | **606 (25.8×)** | **648 (12.4×)** | 576 (4.9×) | 509 ns (11.2×) |
| rapidjson | 171 (0.9×) | 339 (1.5×) | 26 (1.1×) | 68 (1.3×) | 71 (0.6×) | 2,565 ns (2.2×) |
| simplejson | 113 (0.6×) | 71 (0.3×) | 15 (0.6×) | 35 (0.7×) | 65 (0.6×) | 10,384 ns (0.5×) |
| ssrjson | 462 (2.4×) | 1,776 (7.9×) | 467 (19.9×) | 463 (8.9×) | **628 (5.3×)** | **450 ns (12.7×)** |
| ujson | 243 (1.2×) | 323 (1.4×) | 84 (3.6×) | 121 (2.3×) | 104 (0.9×) | 1,845 ns (3.1×) |
| yyjson | 145 (0.7×) | 277 (1.2×) | 85 (3.6×) | 90 (1.7×) | 67 (0.6×) | 2,934 ns (1.9×) |

**`dumps()` → `str`** — extra peak RSS during one call (MB)

| library | twitter | citm_catalog | canada | records | unicode |
|---|---:|---:|---:|---:|---:|
| **esjson** | 0.8 | 0.6 | 3.3 | 6.8 | 4.0 |
| **esjson** (`ensure_ascii=False`) | 2.3 | 1.7 | 3.3 | 6.8 | 4.4 |
| fastsimdjson | 1.4 | 1.2 | 5.5 | 12.3 | 7.1 |
| json | **0.6** | **0.5** | 3.5 | 6.9 | 4.0 |
| pyrjson | 2.1 | 1.4 | **2.6** | **5.8** | **2.6** |
| rapidjson | 1.4 | 1.1 | 5.4 | 11.3 | 7.7 |
| simplejson | 0.8 | 0.5 | 3.5 | 6.9 | 4.9 |
| ssrjson | 3.1 | 1.4 | 3.2 | 6.4 | 3.8 |
| ujson | 1.1 | 0.8 | 4.9 | 11.2 | 7.0 |
| yyjson | 3.2 | 3.0 | 8.8 | 26.4 | 7.1 |

**serialize → `bytes`** — MB/s of JSON text (small.json: time per call), speed-up vs `json`

| library | twitter | citm_catalog | canada | records | unicode | small |
|---|---:|---:|---:|---:|---:|---:|
| **esjson** | 1,030 (5.3×) | 1,680 (7.4×) | 396 (17.0×) | 543 (10.4×) | **376 (3.3×)** | 530 ns (11.1×) |
| **esjson** (`ensure_ascii=False`) | 947 (4.9×) | 1,657 (7.3×) | 396 (17.0×) | 550 (10.5×) | 357 (3.1×) | 566 ns (10.4×) |
| fastsimdjson | 1,159 (6.0×) | 1,752 (7.7×) | 480 (20.6×) | 586 (11.2×) | 259 (2.3×) | 584 ns (10.0×) |
| json | 193 (1.0×) | 227 (1.0×) | 23 (1.0×) | 52 (1.0×) | 114 (1.0×) | 5,865 ns (1.0×) |
| msgspec | 848 (4.4×) | 1,568 (6.9×) | 384 (16.5×) | 411 (7.9×) | 218 (1.9×) | 688 ns (8.5×) |
| orjson | 1,045 (5.4×) | 1,770 (7.8×) | 463 (19.9×) | 500 (9.6×) | 239 (2.1×) | 469 ns (12.5×) |
| pyrjson | 1,162 (6.0×) | 1,940 (8.6×) | 606 (26.0×) | 644 (12.3×) | 251 (2.2×) | 483 ns (12.1×) |
| ssrjson | 1,317 (6.8×) | **2,051 (9.0×)** | 472 (20.3×) | 482 (9.2×) | 240 (2.1×) | 423 ns (13.9×) |
| yjson | **1,352 (7.0×)** | 1,863 (8.2×) | **654 (28.1×)** | **691 (13.2×)** | 226 (2.0×) | **393 ns (14.9×)** |

**serialize → `bytes`** — extra peak RSS during one call (MB)

| library | twitter | citm_catalog | canada | records | unicode |
|---|---:|---:|---:|---:|---:|
| **esjson** | 0.8 | 0.6 | 3.2 | 6.8 | 4.0 |
| **esjson** (`ensure_ascii=False`) | 0.7 | 0.6 | 3.2 | 6.8 | **2.3** |
| fastsimdjson | 1.2 | 1.1 | 3.3 | 6.5 | 2.9 |
| json | 1.2 | 1.0 | 5.6 | 12.3 | 6.9 |
| msgspec | 0.6 | 0.4 | 3.2 | 6.2 | 2.5 |
| orjson | **0.5** | **0.4** | **2.5** | **5.1** | 3.4 |
| pyrjson | 0.7 | 0.5 | 2.6 | 5.8 | 2.6 |
| ssrjson | 1.0 | 0.8 | 3.3 | 6.4 | 3.7 |
| yjson | 0.7 | 0.7 | 3.2 | 6.3 | 3.6 |

### Intel Xeon E5-2640 v4 (Broadwell)

Peak memory agrees with the laptop's within 0.1 MB for esjson and 0.5 MB for every library (see the report), so only throughput is shown here.

**`loads(str)`** — MB/s of JSON text (small.json: time per call), speed-up vs `json`

| library | twitter | citm_catalog | canada | records | unicode | small |
|---|---:|---:|---:|---:|---:|---:|
| **esjson** | 201 (2.0×) | 254 (2.2×) | 131 (3.8×) | 112 (2.2×) | 432 (2.0×) | 1,806 ns (2.7×) |
| fastsimdjson | 223 (2.3×) | 238 (2.1×) | **164 (4.7×)** | **165 (3.3×)** | 122 (0.6×) | 1,149 ns (4.2×) |
| json | 99 (1.0×) | 113 (1.0×) | 35 (1.0×) | 50 (1.0×) | 220 (1.0×) | 4,801 ns (1.0×) |
| msgspec | 162 (1.6×) | 163 (1.4×) | 137 (4.0×) | 115 (2.3×) | 93 (0.4×) | 1,334 ns (3.6×) |
| orjson | 206 (2.1×) | 209 (1.8×) | 150 (4.3×) | 95 (1.9×) | 77 (0.4×) | 1,453 ns (3.3×) |
| pyrjson | 214 (2.2×) | 200 (1.8×) | 163 (4.7×) | 126 (2.5×) | 111 (0.5×) | 1,327 ns (3.6×) |
| pysimdjson | 133 (1.3×) | 163 (1.4×) | 126 (3.6×) | 74 (1.5×) | 91 (0.4×) | 3,160 ns (1.5×) |
| rapidjson | 103 (1.0×) | 123 (1.1×) | 36 (1.0×) | 58 (1.2×) | 84 (0.4×) | 2,889 ns (1.7×) |
| simplejson | 112 (1.1×) | 120 (1.1×) | 33 (1.0×) | 50 (1.0×) | 259 (1.2×) | 5,271 ns (0.9×) |
| ssrjson | **254 (2.6×)** | **267 (2.4×)** | 145 (4.2×) | 123 (2.5×) | **595 (2.7×)** | **1,114 ns (4.3×)** |
| ujson | 110 (1.1×) | 149 (1.3×) | 84 (2.4×) | 64 (1.3×) | 100 (0.5×) | 2,657 ns (1.8×) |
| yjson | 193 (2.0×) | 202 (1.8×) | 140 (4.1×) | 125 (2.5×) | 76 (0.3×) | 1,194 ns (4.0×) |
| yyjson | 86 (0.9×) ⚠ | 112 (1.0×) ⚠ | 76 (2.2×) | 51 (1.0×) | 57 (0.3×) ⚠ | 3,812 ns (1.3×) |

**`loads(bytes)`** — MB/s of JSON text (small.json: time per call), speed-up vs `json`

| library | twitter | citm_catalog | canada | records | unicode | small |
|---|---:|---:|---:|---:|---:|---:|
| **esjson** | 221 (2.6×) | 312 (3.1×) | 131 (3.8×) | 113 (2.2×) | 153 (1.4×) | 1,754 ns (3.6×) |
| fastsimdjson | **312 (3.7×)** | **370 (3.7×)** | **165 (4.8×)** | **168 (3.3×)** | **255 (2.3×)** | 1,160 ns (5.5×) |
| json | 85 (1.0×) | 100 (1.0×) | 35 (1.0×) | 51 (1.0×) | 112 (1.0×) | 6,343 ns (1.0×) |
| msgspec | 179 (2.1×) | 207 (2.1×) | 138 (4.0×) | 114 (2.2×) | 150 (1.3×) | 1,300 ns (4.9×) |
| orjson | 279 (3.3×) | 314 (3.1×) | 151 (4.4×) | 96 (1.9×) | 115 (1.0×) | 1,459 ns (4.3×) |
| pyrjson | 287 (3.4×) | 290 (2.9×) | 164 (4.8×) | 124 (2.4×) | 189 (1.7×) | 1,374 ns (4.6×) |
| pysimdjson | 159 (1.9×) | 221 (2.2×) | 126 (3.7×) | 74 (1.5×) | 149 (1.3×) | 3,208 ns (2.0×) |
| rapidjson | 84 (1.0×) | 101 (1.0×) | 35 (1.0×) | 53 (1.1×) | 59 (0.5×) | 3,025 ns (2.1×) |
| simplejson | 102 (1.2×) | 106 (1.1×) | 33 (1.0×) | 47 (0.9×) | 111 (1.0×) | 5,239 ns (1.2×) |
| ssrjson | 267 (3.1×) | 285 (2.8×) | 143 (4.1×) | 117 (2.3×) | 177 (1.6×) | **1,142 ns (5.6×)** |
| ujson | 133 (1.6×) | 182 (1.8×) | 85 (2.5×) | 66 (1.3×) | 161 (1.4×) | 2,242 ns (2.8×) |
| yjson | 239 (2.8×) | 296 (3.0×) | 140 (4.1×) | 124 (2.4×) | 111 (1.0×) | 1,152 ns (5.5×) |
| yyjson | 100 (1.2×) ⚠ | 127 (1.3×) ⚠ | 76 (2.2×) | 50 (1.0×) | 74 (0.7×) ⚠ | 3,829 ns (1.7×) |

**`dumps()` → `str`** — MB/s of JSON text (small.json: time per call), speed-up vs `json`

| library | twitter | citm_catalog | canada | records | unicode | small |
|---|---:|---:|---:|---:|---:|---:|
| **esjson** | 893 (5.3×) | **1,401 (7.2×)** | 310 (14.3×) | 472 (9.8×) | 308 (2.9×) | 618 ns (10.5×) |
| **esjson** (`ensure_ascii=False`) | 477 (2.9×) | 1,023 (5.2×) | 307 (14.2×) | 469 (9.7×) | 107 (1.0×) | 663 ns (9.8×) |
| fastsimdjson | 622 (3.7×) | 753 (3.8×) | 280 (12.9×) | 303 (6.3×) | 270 (2.6×) | 890 ns (7.3×) |
| json | 167 (1.0×) | 196 (1.0×) | 22 (1.0×) | 48 (1.0×) | 106 (1.0×) | 6,515 ns (1.0×) |
| pyrjson | **1,060 (6.3×)** | 1,343 (6.9×) | **468 (21.6×)** | **571 (11.8×)** | 497 (4.7×) | 555 ns (11.7×) |
| rapidjson | 175 (1.0×) | 308 (1.6×) | 24 (1.1×) | 65 (1.4×) | 67 (0.6×) | 2,533 ns (2.6×) |
| simplejson | 96 (0.6×) | 76 (0.4×) | 15 (0.7×) | 34 (0.7×) | 60 (0.6×) | 10,786 ns (0.6×) |
| ssrjson | 491 (2.9×) | 1,257 (6.4×) | 394 (18.2×) | 447 (9.3×) | **704 (6.7×)** | **517 ns (12.6×)** |
| ujson | 230 (1.4×) | 314 (1.6×) | 72 (3.3×) | 106 (2.2×) | 92 (0.9×) | 1,905 ns (3.4×) |
| yyjson | 131 (0.8×) | 245 (1.3×) | 74 (3.4×) | 80 (1.7×) | 56 (0.5×) | 3,218 ns (2.0×) |

**serialize → `bytes`** — MB/s of JSON text (small.json: time per call), speed-up vs `json`

| library | twitter | citm_catalog | canada | records | unicode | small |
|---|---:|---:|---:|---:|---:|---:|
| **esjson** | 899 (5.4×) | 1,398 (7.3×) | 310 (14.2×) | 473 (10.1×) | **308 (3.0×)** | 596 ns (11.4×) |
| **esjson** (`ensure_ascii=False`) | 776 (4.7×) | 1,400 (7.3×) | 311 (14.3×) | 479 (10.2×) | 251 (2.4×) | 630 ns (10.8×) |
| fastsimdjson | 1,008 (6.1×) | 1,443 (7.5×) | 378 (17.4×) | 521 (11.1×) | 228 (2.2×) | 646 ns (10.5×) |
| json | 166 (1.0×) | 192 (1.0×) | 22 (1.0×) | 47 (1.0×) | 103 (1.0×) | 6,783 ns (1.0×) |
| msgspec | 694 (4.2×) | 1,255 (6.5×) | 294 (13.5×) | 363 (7.7×) | 191 (1.8×) | 803 ns (8.4×) |
| orjson | 840 (5.1×) | 1,352 (7.0×) | 408 (18.7×) | 465 (9.9×) | 214 (2.1×) | 513 ns (13.2×) |
| pyrjson | 939 (5.7×) | 1,421 (7.4×) | 469 (21.5×) | 572 (12.2×) | 224 (2.2×) | 522 ns (13.0×) |
| ssrjson | 1,034 (6.2×) | 1,488 (7.7×) | 393 (18.0×) | 449 (9.5×) | 200 (1.9×) | 504 ns (13.5×) |
| yjson | **1,111 (6.7×)** | **1,680 (8.7×)** | **491 (22.5×)** | **625 (13.3×)** | 196 (1.9×) | **439 ns (15.4×)** |

### By document size

Time per call on the [size classes](#datasets) (16 B to 4 MiB of API-style records; the header shows each document's actual size), every tool, on the AMD Ryzen 7 4800H under the conditions above (run of 2027-01-02, esjson at `04b97fc`, load average 1.4 on average, at most 2.3; competitor versions as in the other tables). The last row of each table is esjson's rank among all tools (bold: among the three fastest) and its speed-up over `json`; encoding to `bytes` ranks esjson's `ensure_ascii=False` variant, the output convention of the other tools. Reports: [`…ryzen7-4800h…04b97fc-sizes.md`](../bench/results/2027-01-02-ryzen7-4800h-cpython3.14-04b97fc-sizes.md) and, for the Xeon, whose results are similar, [`…xeon-e5-2640v4…04b97fc-sizes.md`](../bench/results/2027-01-02-xeon-e5-2640v4-cpython3.14-04b97fc-sizes.md); regenerate the tables with `bench/summarize.py --sizes`. For the smallest documents the times include the timing loop's own cost (about 20 ns per call, the same for every tool).

**`loads(str)`** — time per call by document size

| library | 9 B | 21 B | 37 B | 105 B | 216 B | 472 B | 784 B | 2 KiB | 4 KiB | 8 KiB | 16 KiB | 64 KiB | 256 KiB | 1024 KiB | 4 MiB |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| **esjson** | 314 ns | 379 ns | 487 ns | 1.04 µs | 1.58 µs | 3.11 µs | 5.28 µs | 11.3 µs | 23.9 µs | 50.4 µs | 104 µs | 435 µs | 1.82 ms | 7.57 ms | 36 ms |
| fastsimdjson | 248 ns | 288 ns | 377 ns | 734 ns | 1.23 µs | 2.26 µs | 3.9 µs | 8.35 µs | 17.3 µs | 34.9 µs | 75.9 µs | 323 µs | **1.37 ms** | **6.04 ms** | **25.1 ms** |
| json | 1.92 µs | 2.09 µs | 2.46 µs | 3.64 µs | 5.12 µs | 8.32 µs | 13.2 µs | 27.8 µs | 54.7 µs | 111 µs | 222 µs | 926 µs | 3.84 ms | 15.9 ms | 73.9 ms |
| msgspec | 166 ns | 219 ns | 327 ns | 834 ns | 1.28 µs | 2.52 µs | 4.44 µs | 10.1 µs | 20.9 µs | 42.8 µs | 89.1 µs | 388 µs | 1.79 ms | 7.37 ms | 38.1 ms |
| orjson | 253 ns | 307 ns | 392 ns | 898 ns | 1.32 µs | 2.45 µs | 4.39 µs | 9.62 µs | 19.5 µs | 39.5 µs | 82.8 µs | 352 µs | 1.71 ms | 7.49 ms | 45.3 ms |
| pyrjson | 178 ns | 222 ns | 332 ns | 726 ns | 1.12 µs | 2.12 µs | 3.66 µs | 8.17 µs | 16.8 µs | 34.5 µs | 72.9 µs | 309 µs | 1.55 ms | 6.75 ms | 36.8 ms |
| pysimdjson | 1.37 µs | 1.5 µs | 1.74 µs | 2.54 µs | 3.38 µs | 5.38 µs | 8.28 µs | 17.1 µs | 34.1 µs | 67.6 µs | 136 µs | 580 µs | 2.57 ms | 11.7 ms | 60.2 ms |
| rapidjson | 713 ns | 846 ns | 1.15 µs | 2.2 µs | 3.56 µs | 6.82 µs | 11.4 µs | 25.4 µs | 53.1 µs | 108 µs | 219 µs | 892 µs | 3.81 ms | 15.4 ms | 70.1 ms |
| simplejson | 2.34 µs | 2.5 µs | 2.9 µs | 4.04 µs | 5.57 µs | 9.08 µs | 14.3 µs | 30.1 µs | 59.7 µs | 119 µs | 245 µs | 975 µs | 4.13 ms | 16.7 ms | 78.6 ms |
| ssrjson | **139 ns** | **191 ns** | **261 ns** | **608 ns** | **993 ns** | **2.08 µs** | **3.39 µs** | **7.73 µs** | **15.9 µs** | **32.9 µs** | **68.3 µs** | **306 µs** | 1.58 ms | 6.73 ms | 38.3 ms |
| ujson | 839 ns | 940 ns | 1.16 µs | 1.93 µs | 2.82 µs | 5.25 µs | 8.25 µs | 18.2 µs | 36.5 µs | 71.7 µs | 148 µs | 627 µs | 2.74 ms | 12.5 ms | 63.7 ms |
| yjson | 150 ns | 191 ns | 282 ns | 734 ns | 1.12 µs | 2.19 µs | 3.77 µs | 8.48 µs | 18 µs | 36.4 µs | 77.2 µs | 330 µs | 1.59 ms | 6.69 ms | 38.1 ms |
| yyjson | 705 ns | 879 ns | 1.17 µs | 2.28 µs | 3.59 µs | 7.01 µs | 11.5 µs | 25.4 µs | 52.1 µs | 106 µs | 214 µs | 892 µs | 3.67 ms | 16.4 ms | 75.5 ms |
| **esjson**: rank · vs `json` | 7/13 · 6.1× | 7/13 · 5.5× | 7/13 · 5.1× | 7/13 · 3.5× | 7/13 · 3.2× | 7/13 · 2.7× | 7/13 · 2.5× | 7/13 · 2.4× | 7/13 · 2.3× | 7/13 · 2.2× | 7/13 · 2.1× | 7/13 · 2.1× | 7/13 · 2.1× | 7/13 · 2.1× | **2/13 · 2.1×** |

**`loads(bytes)`** — time per call by document size

| library | 9 B | 21 B | 37 B | 105 B | 216 B | 472 B | 784 B | 2 KiB | 4 KiB | 8 KiB | 16 KiB | 64 KiB | 256 KiB | 1024 KiB | 4 MiB |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| **esjson** | 330 ns | 382 ns | 490 ns | 1.08 µs | 1.6 µs | 3.16 µs | 5.31 µs | 12.2 µs | 23.7 µs | 49.8 µs | 104 µs | 439 µs | 1.84 ms | 7.6 ms | 36 ms |
| fastsimdjson | 243 ns | 282 ns | 371 ns | 699 ns | 1.19 µs | 2.29 µs | 3.9 µs | 8.65 µs | 17 µs | 34.1 µs | 72.2 µs | 325 µs | **1.42 ms** | **6.11 ms** | **25.3 ms** |
| json | 2.87 µs | 3.04 µs | 3.45 µs | 4.62 µs | 6.08 µs | 9.55 µs | 14.5 µs | 29.7 µs | 56.9 µs | 115 µs | 229 µs | 928 µs | 3.97 ms | 16.2 ms | 75.7 ms |
| msgspec | 175 ns | 221 ns | 334 ns | 813 ns | 1.29 µs | 2.51 µs | 4.4 µs | 9.93 µs | 20.8 µs | 42.7 µs | 90.9 µs | 390 µs | 1.78 ms | 7.43 ms | 38 ms |
| orjson | 265 ns | 320 ns | 406 ns | 909 ns | 1.34 µs | 2.47 µs | 4.33 µs | 10.1 µs | 19.4 µs | 39.2 µs | 82.7 µs | 355 µs | 1.76 ms | 7.51 ms | 45.5 ms |
| pyrjson | 192 ns | 237 ns | 341 ns | 767 ns | 1.16 µs | 2.13 µs | 3.78 µs | 8.54 µs | 17.1 µs | 34.6 µs | 71 µs | 303 µs | 1.56 ms | 6.89 ms | 36.6 ms |
| pysimdjson | 1.37 µs | 1.53 µs | 1.77 µs | 2.58 µs | 3.43 µs | 5.53 µs | 8.48 µs | 18 µs | 33.9 µs | 67.7 µs | 136 µs | 572 µs | 2.57 ms | 11.7 ms | 60.5 ms |
| rapidjson | 800 ns | 942 ns | 1.23 µs | 2.33 µs | 3.74 µs | 6.92 µs | 11.5 µs | 27 µs | 52.6 µs | 107 µs | 217 µs | 892 µs | 3.78 ms | 16.5 ms | 74.9 ms |
| simplejson | 2.37 µs | 2.57 µs | 2.96 µs | 4.1 µs | 5.69 µs | 9.1 µs | 14.5 µs | 30.5 µs | 59.3 µs | 121 µs | 243 µs | 978 µs | 4.15 ms | 16.9 ms | 78.3 ms |
| ssrjson | 150 ns | 196 ns | 273 ns | **658 ns** | **1.01 µs** | **2.12 µs** | **3.38 µs** | **8.04 µs** | **15.7 µs** | **32 µs** | **67.4 µs** | **299 µs** | 1.54 ms | 6.91 ms | 38.7 ms |
| ujson | 381 ns | 490 ns | 694 ns | 1.49 µs | 2.38 µs | 4.66 µs | 7.61 µs | 17.3 µs | 34.8 µs | 71.4 µs | 148 µs | 622 µs | 2.72 ms | 12.2 ms | 63.3 ms |
| yjson | **147 ns** | **187 ns** | **270 ns** | 715 ns | 1.13 µs | 2.2 µs | 3.87 µs | 8.66 µs | 18.2 µs | 36.2 µs | 76.6 µs | 323 µs | 1.59 ms | 6.83 ms | 37.7 ms |
| yyjson | 686 ns | 897 ns | 1.14 µs | 2.38 µs | 3.63 µs | 6.98 µs | 11.7 µs | 26.3 µs | 51.5 µs | 104 µs | 214 µs | 890 µs | 3.68 ms | 16.4 ms | 75.9 ms |
| **esjson**: rank · vs `json` | 7/13 · 8.7× | 7/13 · 7.9× | 7/13 · 7.0× | 7/13 · 4.3× | 7/13 · 3.8× | 7/13 · 3.0× | 7/13 · 2.7× | 7/13 · 2.4× | 7/13 · 2.4× | 7/13 · 2.3× | 7/13 · 2.2× | 7/13 · 2.1× | 7/13 · 2.2× | 7/13 · 2.1× | **2/13 · 2.1×** |

**`dumps()` → `str`** — time per call by document size

| library | 9 B | 21 B | 37 B | 105 B | 216 B | 472 B | 784 B | 2 KiB | 4 KiB | 8 KiB | 16 KiB | 64 KiB | 256 KiB | 1024 KiB | 4 MiB |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| **esjson** | 207 ns | 220 ns | 301 ns | 408 ns | 632 ns | 1.11 µs | 1.77 µs | 4.31 µs | 7.19 µs | 13.5 µs | 25.9 µs | 102 µs | 403 µs | 1.65 ms | 7.49 ms |
| **esjson** (`ensure_ascii=False`) | 254 ns | 275 ns | 333 ns | 454 ns | 679 ns | 1.15 µs | 1.84 µs | 4.35 µs | 7.24 µs | 13.6 µs | 26 µs | 102 µs | 404 µs | 1.66 ms | 7.67 ms |
| fastsimdjson | 306 ns | 341 ns | 392 ns | 629 ns | 894 ns | 1.57 µs | 2.58 µs | 5.69 µs | 10.9 µs | 21.8 µs | 43.1 µs | 171 µs | 697 µs | 2.91 ms | 12.2 ms |
| json | 2.6 µs | 2.79 µs | 3.49 µs | 4.53 µs | 6.65 µs | 11.2 µs | 17.2 µs | 35.6 µs | 67.2 µs | 136 µs | 265 µs | 1.05 ms | 4.19 ms | 17 ms | 70.4 ms |
| pyrjson | **149 ns** | **174 ns** | **214 ns** | **317 ns** | 518 ns | **764 ns** | 1.28 µs | **2.84 µs** | **5.17 µs** | **10.2 µs** | **19.9 µs** | **79.3 µs** | **320 µs** | **1.33 ms** | **6.14 ms** |
| rapidjson | 556 ns | 602 ns | 1.13 µs | 1.75 µs | 3.57 µs | 7.37 µs | 11.3 µs | 25.6 µs | 51.6 µs | 106 µs | 210 µs | 832 µs | 3.33 ms | 13.5 ms | 57.8 ms |
| simplejson | 4.27 µs | 4.55 µs | 5.4 µs | 7.89 µs | 11.7 µs | 19.6 µs | 30.9 µs | 62.3 µs | 115 µs | 230 µs | 447 µs | 1.78 ms | 7.03 ms | 28.1 ms | 120 ms |
| ssrjson | 220 ns | 234 ns | 274 ns | 359 ns | **495 ns** | 805 ns | **1.27 µs** | 2.87 µs | 5.43 µs | 10.7 µs | 20.8 µs | 81.2 µs | 325 µs | 1.34 ms | 8.61 ms |
| ujson | 534 ns | 651 ns | 857 ns | 1.37 µs | 2.23 µs | 4.28 µs | 7.18 µs | 16.3 µs | 34.6 µs | 68.6 µs | 136 µs | 541 µs | 2.17 ms | 9.76 ms | 36.7 ms |
| yyjson | 1.35 µs | 1.46 µs | 1.73 µs | 2.25 µs | 3.19 µs | 5.39 µs | 8.21 µs | 16.9 µs | 32.4 µs | 63.4 µs | 124 µs | 499 µs | 2.01 ms | 11.1 ms | 46.3 ms |
| **esjson**: rank · vs `json` | **2/9 · 12.6×** | **2/9 · 12.7×** | **3/9 · 11.6×** | **3/9 · 11.1×** | **3/9 · 10.5×** | **3/9 · 10.2×** | **3/9 · 9.7×** | **3/9 · 8.3×** | **3/9 · 9.3×** | **3/9 · 10.1×** | **3/9 · 10.2×** | **3/9 · 10.3×** | **3/9 · 10.4×** | **3/9 · 10.3×** | **2/9 · 9.4×** |

**serialize → `bytes`** — time per call by document size

| library | 9 B | 21 B | 37 B | 105 B | 216 B | 472 B | 784 B | 2 KiB | 4 KiB | 8 KiB | 16 KiB | 64 KiB | 256 KiB | 1024 KiB | 4 MiB |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| **esjson** | 204 ns | 218 ns | 279 ns | 382 ns | 612 ns | 1.08 µs | 1.75 µs | 4.19 µs | 7.23 µs | 13.4 µs | 25.9 µs | 102 µs | 404 µs | 1.65 ms | 7.52 ms |
| **esjson** (`ensure_ascii=False`) | 245 ns | 271 ns | 313 ns | 408 ns | 639 ns | 1.11 µs | 1.79 µs | 4.12 µs | 7.17 µs | 13.4 µs | 25.7 µs | 101 µs | 401 µs | 1.64 ms | 7.43 ms |
| fastsimdjson | 267 ns | 292 ns | 342 ns | 432 ns | 665 ns | 1.19 µs | 1.86 µs | 3.46 µs | 6.28 µs | 12.3 µs | 23.9 µs | 93.2 µs | 367 µs | 1.52 ms | 6.91 ms |
| json | 2.75 µs | 2.94 µs | 3.66 µs | 4.62 µs | 6.81 µs | 11.7 µs | 17.4 µs | 35.6 µs | 67.6 µs | 136 µs | 264 µs | 1.06 ms | 4.19 ms | 18 ms | 76.2 ms |
| msgspec | **114 ns** | **135 ns** | 275 ns | 428 ns | 727 ns | 1.38 µs | 2.41 µs | 5.05 µs | 9.53 µs | 18.7 µs | 36.1 µs | 146 µs | 592 µs | 2.42 ms | 10.5 ms |
| orjson | 175 ns | 194 ns | 243 ns | 335 ns | 537 ns | 1.13 µs | 1.6 µs | 3.69 µs | 7.05 µs | 14.3 µs | 27.2 µs | 109 µs | 441 µs | 1.83 ms | 8.19 ms |
| pyrjson | 145 ns | 170 ns | 208 ns | 311 ns | 509 ns | 771 ns | 1.27 µs | 2.73 µs | 5.21 µs | 10.2 µs | 20 µs | 79.5 µs | 320 µs | 1.33 ms | 6.2 ms |
| ssrjson | 225 ns | 241 ns | 272 ns | 342 ns | 488 ns | **770 ns** | **1.2 µs** | **2.62 µs** | 5.13 µs | 10.2 µs | 19.6 µs | **75 µs** | 306 µs | 1.27 ms | 8.33 ms |
| yjson | 127 ns | 150 ns | **187 ns** | **259 ns** | **434 ns** | 792 ns | 1.21 µs | 2.65 µs | **5.05 µs** | **9.95 µs** | **19.2 µs** | 75.5 µs | **303 µs** | **1.26 ms** | **5.93 ms** |
| **esjson** (`ensure_ascii=False`): rank · vs `json` | 6/8 · 11.2× | 6/8 · 10.8× | 6/8 · 11.7× | 5/8 · 11.3× | 5/8 · 10.7× | 4/8 · 10.6× | 5/8 · 9.7× | 6/8 · 8.7× | 6/8 · 9.4× | 5/8 · 10.2× | 5/8 · 10.3× | 5/8 · 10.4× | 5/8 · 10.5× | 5/8 · 11.0× | 4/8 · 10.3× |

- **Decoding** ranks seventh of 13 at every size up to 1 MiB (on the Xeon fifth to seventh), at 2.1–3.0× of `json` from 472 B on and up to 6.1× (`str`) and 8.7× (`bytes`) for the smallest documents; ssrjson, yjson, msgspec, pyrjson, fastsimdjson and orjson need 0.44–0.99× its time (ssrjson and yjson about half of it for the smallest documents). The difference is largest for documents below 1 KiB (a fixed cost of about 175 ns per call more than ssrjson, plus more time per value), and from 256 KiB on it shrinks as allocation dominates: second at 4 MiB. Documents of 16 to 64 B took 17–27 ns (4–9%) longer than in the run of 2026-12-20 (`c5e3864`), which is not esjson's code: compared directly (`bench/layouts.py`, 5 layouts each, Zen 2), `04b97fc` needs 1.4–4.5% fewer cycles and 1.3–2.5% fewer instructions for them.
- **Encoding to `str`** ranks second or third of 9 at every size (8.3–12.7× of `json`; on the Xeon third), behind pyrjson (0.66–0.82× its time) and, from 64 B to 1 MiB, ssrjson (0.67–0.91×); fastsimdjson needs 1.3–1.8× its time. It takes 6–25% less time than in the run of 2026-12-20 up to 2 KiB and 31–49% less above.
- **Encoding to `bytes`** ranks fourth to sixth of 8 (on the Xeon fifth to seventh; seventh at every size on 2026-12-20), at 8.7–11.7× of `json`: from 2 KiB to 1 MiB yjson, ssrjson and pyrjson need 0.64–0.81× its time, fastsimdjson 0.84–0.93×, orjson 0.90–1.11× and msgspec 1.2–1.5×; for the smallest documents (16 and 32 B) msgspec, yjson and pyrjson about half to 0.63×. With `ensure_ascii=False`, small documents take about 25–55 ns more per call than without a keyword argument.

### Reading the numbers

- **Compared with `json`**, esjson is 2.0–3.9× faster at decoding and 4.7–17× faster at encoding `twitter`, `citm_catalog`, `canada` and `records`, and 2.7–3.7× (decoding) and 10–11× (encoding) faster for a small document, on both machines, while producing exactly the same results. It is faster than `json` in every case on both machines, also when decoding mostly non-ASCII text from `bytes` (1.4–1.5×; 0.96× in 0.2.0); encoding such text to `str` with `ensure_ascii=False` takes about as long as `json` with its default `ensure_ascii=True` (1.0–1.1×; CPython has to build a non-ASCII `str` from the UTF-8 output).
- **Encoding to `str`** (what `json.dumps` returns): esjson is among the three fastest of 9 tools in every case on both machines, second on `twitter` and `records` and, on the Xeon, first on `citm_catalog`. pyrjson is 1.1–1.2× faster on `twitter`, `records` and `small`, level on `citm_catalog` (0.96–1.09×) and 1.5–1.6× faster on `canada` and `unicode`; ssrjson is 1.2–1.3× faster on `canada` and `small` and 1.7–2.3× on `unicode`, level on `citm_catalog` (0.90–1.05×), and slower on `records` and `twitter`; esjson is 1.1–1.9× faster than fastsimdjson.
- **Encoding to `bytes`**: on mostly non-ASCII text (`unicode`), esjson is the fastest of 8 tools on both machines (the others need 1.1–1.6× its time), because it encodes strings straight from their storage. On the other datasets it is 1.0–1.3× faster than msgspec; orjson reaches 0.9–1.3× of esjson's speed, ssrjson 0.9–1.4×, fastsimdjson 1.0–1.3×, pyrjson 1.0–1.5× and yjson 1.1–1.7×.
- **Decoding** ranks 2nd to 7th of 13 and reaches 0.79–1.23× of orjson's throughput on `twitter`, `citm_catalog`, `canada` and `records`: there, fastsimdjson is up to 1.5× faster, ssrjson, pyrjson, yjson and orjson up to 1.3×, msgspec at most 1.05×; for a small document these six are 1.2–1.6× faster. Memory use stays at the level of `json` from `str` (0.1–0.3 MB more on `twitter`, `citm_catalog` and `unicode`, less on `canada` and `records`) and below it from `bytes`; on `records`, esjson needs the least memory of all libraries (17.9 MB, `json` 20.5 MB from `str` and 25.9 MB from `bytes`).
- **Non-ASCII text**: esjson parses a `str` in its own representation (Latin-1, UCS-2 or UCS-4 code units), like ssrjson: `unicode.json` as `str` runs at 2.0× of `json`, second after ssrjson. From `bytes`, CPython's UTF-8 decoder creates the strings; since UTF-8 is no longer validated in a separate pass first, that runs at 1.4–1.5× of `json` (rank 5 of 13; 8 of 11 in 0.2.0), fastsimdjson at 1.7–1.8× of esjson; SIMD transcoding (planned) could do better.
- **Since 0.3.0**, time per call in these runs against those of 2026-12-14 (`d926805`, with the code of 0.3.0 except for a fix to `dump()`; `json` itself differs by up to 6% between the runs): encoding with the default options takes 24–45% less on Zen 2 and 17–38% less on the Xeon, with 37–45% less peak memory on the documents above 64 KiB (`records` 12.3 → 6.8 MB); with `ensure_ascii=False` the gains are similar (15–43%), except on `unicode` (from 9% less to 1% more); decoding takes 3–19% and 3–16% less, except for `canada`, which takes 1–3% more on both machines (1.9% more instructions since `a88a033`, 1.2% from the borrowed references in `loads`, which make most other documents faster).
- **From 0.2.0 to 0.3.0**, measured with [`bench/layouts.py`](#comparing-two-versions-over-several-layouts) on both machines: `v0.2.0` (`0f82d35`) against `8a5d65c` (the library since changed by at most 0.5% in instructions per call, `bench/instructions.py`), 5 code layouts each; change of the median cycles and instructions per call, and the larger of the two versions' spreads between layouts:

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

Measured and kept from 0.2.0 to 0.3.0 (all included in the run above), each against the commit before it (`perf stat` on CPU 5, cycles per call, median of 5 runs, unless noted):

- `loads(bytes)` checks UTF-8 only while creating strings (CPython's decoder checks them anyway) instead of in a separate pass over the whole input first: `unicode` 33% fewer cycles (27% fewer instructions), `twitter` 5%, `citm_catalog` 3%, `canada` and `small` 2%, `records` 0.4%.
- Float formatting chooses between the shortest digits and one digit more with a mask instead of a branch: which one applies depends on the digits (about every other value of `canada`), so the branch was mispredicted 0.5 times per float. `shortest_decimal` alone: 15% fewer cycles on `canada`'s floats, 11% on `records`', 21% on random bit patterns (a Rust microbenchmark over the dataset's values); `dumps`: `canada` 3.5% fewer cycles, `records` 1.1%, others unchanged.
- Float formatting counts the zeros at the end of Schubfach's digits in the digit chunks it computes anyway (`leading_zeros` of the words) instead of dividing by 10 until a non-zero digit is left. The zeros are not rare: every value with fewer digits than Schubfach's precision has them (`957.020589` comes out as `95702058900000000`), 40% of `records`' floats, and the loop's exit was mispredicted. Microbenchmark with fixed code alignment: `records`' floats 13% fewer cycles, `canada`'s 3%, short decimals (up to 8 decimal places) 31%; values in exponent notation with all 17 digits 4% more (the check for a zero at the end comes first, so that the output length, which the next value's position depends on, is known before the digits are converted; counting the zeros unconditionally cost 10% there). `dumps`: `records` 3.4% fewer cycles, `small` 4.8%, `canada` 2.2%.
- The encoder's `leave_marker` (after every container) keeps only the common case inline and moves the deep-nesting case into a cold function, so the compiler inlines it: `dumps` (fixed code alignment, as all following numbers) `small` 5.7% fewer cycles, `twitter` 4.8%, `canada` 2.6%, `citm_catalog` 1.3%.
- `loads` shares one `str` between equal short ASCII string values (2–32 bytes) of a document of 4 KiB or more with UTF-8 input, through a per-call cache (documented difference: equal values become one object). Benchmark worker, wall time per call (the memory saved also saves page faults, which `cycles:u` misses): `records` 5% faster and 13% less peak memory, `twitter` from `bytes` 2% faster and 14% less memory, `citm_catalog` and `unicode` from `bytes` 1.6–1.8% faster; `small` and non-ASCII `str` input unchanged (the cache is not used there).
- The value cache's miss (creating the `str`, storing it in the slot) is a function of its own instead of being inlined into the parser's main loop with the lookup: the inlined code pushed more of the loop's hot code out of the micro-op cache. Decoding `canada` (which has almost no strings) sent 25% fewer micro-ops through the decoder and took 4% fewer cycles from `str` and 6% from `bytes`; `twitter` and `citm_catalog` 1–3% fewer, encoding `unicode` 2% and `twitter` 2% fewer (placement only: the encoder is unchanged); `records` 0.6–1.4% more, `small` within 1%.
- The digit conversion and the step that appends digits to the significand use wrapping arithmetic: neither can overflow (digit lanes hold 0–9; the significand stays at 19 digits or fewer), but the overflow checks of the release build added a branch to every step of the hottest code of number parsing. `canada` 3% fewer instructions, `citm_catalog` 1.3%, `small` 1%.
- The value cache's table is recycled between calls in a slot of its own that only documents using the cache touch, instead of together with the key cache's buffers on every call: decoding `small` took 2–3% more time than in 0.2.0 after the value cache was added, now 1–1.5% (benchmark worker); `perf stat`: 2–3% fewer cycles.
- Number parsing reads up to eight digits per step, also when fewer than eight follow (one load: the digits up to the first non-digit, moved to the end of the word behind '0's, converted with the eight-digit SWAR), instead of eight at a time and the rest one by one. `canada`'s floats end in about seven digits after the first group of eight: 4% fewer instructions and 8% fewer cycles (fixed code alignment); `citm_catalog`'s 9-digit integers take a second step for their last digit: 3% more instructions, cycles unchanged; other datasets within ±1% instructions, 1–3% fewer cycles.

Measured and kept since 0.3.0 (all included in the run above):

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
- The cache of written keys has two possible slots per key (from different bits of the address hash, replaced in turn when both are taken) instead of one, and is dropped for 1024 dicts when fewer than about three keys are found per key entered (checked every 256 entered keys, from the number of items of the finished dicts). With one slot, 23% of `twitter`'s keys were not found because of collisions (median of 24 processes, simulated with the real key addresses; 2% with two slots), and small dicts whose keys never repeat were about a quarter slower to encode than without a cache. Replacing the older entry instead of taking turns gained nothing: keys repeat in cycles, so each is evicted just before its next use. 256 slots were rejected (`small` 2.4% more instructions). `bench/layouts.py`, 5 layouts each, cycles on Zen 2 / Xeon: `twitter` 2.6% / 2.9% fewer (spread 4.6% / 1.3%), `records` +2.4% / −2.1% (8.5% / 2.8%), `citm_catalog` −1.8% / −0.3%, `unicode` +2.6% / +0.5% (3.9% / 2.1%), `small` −0.4% / +1.1%, `canada` within 0.6%; instructions: `twitter` 7.4% / 6.5% fewer, all others between −1.7% and +0.7%. Made-up documents, same method: 2000 dicts of 10 unique keys 28% / 22% fewer cycles, a graph as a dict of small dicts with unique keys 19% / 18%, 200 dicts with the same 96 keys 27% / 19%; one dict of 20,000 keys (too few dicts for a cache) 0.7% more instructions, +2.9% cycles on the Xeon (spread 10.3%).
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
