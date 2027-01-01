# esjson

[![CI](https://github.com/eseifert/esjson/actions/workflows/ci.yml/badge.svg)](https://github.com/eseifert/esjson/actions/workflows/ci.yml) [![PyPI](https://img.shields.io/pypi/v/esjson)](https://pypi.org/project/esjson/) [![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](#license) ![Python 3.10–3.15](https://img.shields.io/badge/python-3.10%E2%80%933.15%20%7C%20free--threaded-blue) ![Rust core](https://img.shields.io/badge/core-Rust%2C%20no%20unsafe-orange)

**Make Python's JSON faster with a one-line import change.**

esjson is a fast, Rust-powered replacement for Python's standard `json` module. It preserves JSON output, formatting options, custom encoders, decoding hooks, and exception handling.

```sh
pip install esjson
```

```python
import esjson as json
```

* Up to 4.1× faster decoding and 12.2× faster string encoding in [published benchmarks](#performance).
* Passes all 21 published [standard-library compatibility checks](#compatibility).
* Tested against CPython's own JSON test suite ([results](docs/compatibility.md#cpython-test_json-results)).
* Incremental file serialization: `dump()` writes 64 KiB pieces as it encodes.
* Memory-safe Rust core (`#![forbid(unsafe_code)]`).
* One native wheel per supported platform, for CPython 3.10–3.15 including free-threaded builds.
* Automatic standard-library fallback (other interpreters, subinterpreters, a missing library).

See the [compatibility documentation](docs/compatibility.md#deliberate-differences) for deliberate implementation differences.

> Status: **alpha** (0.3.0). The API is the stdlib's and will not change; internals and the C API may.

## Performance

esjson's speed-up over `json` with the standard library's default options, lowest to highest across the six benchmark documents (`twitter`, `citm_catalog`, `canada`, `records`, `unicode`, `small`), on two machines with fixed clocks; [details below](#benchmarks-in-detail). Measured with the development version after 0.3.0 (`04b97fc`); its [improvements](CHANGELOG.md) are not released yet.

| operation | Ryzen 7 4800H | Xeon E5-2640 v4 |
|---|---:|---:|
| `loads(str)` | 2.0–3.8× | 2.0–3.8× |
| `loads(bytes)` | 1.5–3.9× | 1.4–3.8× |
| `dumps()` → `str` | 3.2–16.9× | 2.9–14.3× |
| `dumpb()` → `bytes` | 3.3–17.0× | 3.0–14.2× |

All speed measurements combined into one number (the geometric mean of the speed-ups over `json`, decoding and encoding weighted equally; [method and table](docs/benchmarks.md#overall-score)): esjson 4.54× on the Ryzen and 4.33× on the Xeon, fifth of the 10 tools with a complete score; ssrjson (5.45× / 5.31×), pyrjson, fastsimdjson and yjson are faster — and none of them produces the stdlib's output in all compatibility checks.

## Compatibility

Each library is called through the standard library's API and passes a check only if it produces exactly what `json` produces; [all 21 checks below](#compatibility-in-detail).

| | json 3.14 | esjson 0.3.0 | simplejson 4.3.0 | fastsimdjson 2.2.0 | pysimdjson 8.0.0 | rapidjson 1.26 | ujson 6.1.0 | pyrjson 0.4.0 | orjson 3.13.0 | yjson 0.3.3 | ssrjson 0.0.27 | yyjson 4.0.6 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| stdlib checks passed | 21/21 | **21/21** | 17/21 | 17/21 | 13/21 | 7/21 | 6/21 | 6/21 | 4/21 | 4/21 | 3/21 | 1/21 |

## Installation

```sh
pip install esjson            # wheels: Linux (glibc, musl), macOS, Windows; x86-64 and ARM64
pip install .                 # from a source checkout (needs a Rust toolchain)
```

The wheels run on these systems or newer ones: Linux with glibc 2.28 or musl 1.2, macOS 10.13 (Intel) or 11.0 (Apple silicon), Windows 10 1809 or Windows Server 2019 ([details](docs/compatibility.md#supported-systems)). Other platforms build from the source distribution, which needs Rust 1.85 or newer. The Rust crates are on crates.io: [`esjson-core`](https://crates.io/crates/esjson-core) (parser, serializer and DOM, no `unsafe`) and [`esjson-capi`](https://crates.io/crates/esjson-capi) (the C library).

## Usage

Replace `import json` with `import esjson as json`. To make *other* libraries that `import json` use esjson too:

```python
import esjson
esjson.patch_stdlib()         # json.loads/load/dumps/dump now use esjson
```

Extras that are not part of the `json` API: `esjson.dumpb()` (`dumps()` as UTF-8 `bytes`; with `ensure_ascii=False`, a lone surrogate in a `str` is written as its three-byte `surrogatepass` sequence, which `json.loads` reads back but which is not valid UTF-8: see its [specification](docs/compatibility.md#dumpb)), `esjson.set_max_depth()` / `get_max_depth()`, `esjson.set_key_cache()` / `get_key_cache()` and `esjson.NATIVE` / `esjson.NATIVE_ERROR` (whether the native backend is in use, and why not; on other interpreters, or if the library cannot be loaded, esjson behaves exactly like `json`: see [docs/compatibility.md](docs/compatibility.md#native-backend-and-fallback)). The deliberate differences from the stdlib — a configurable nesting limit (default 1024), `dump()` writing in pieces of 64 KiB instead of token by token, and `loads` sharing one object between equal short string values of a document — are listed in [docs/compatibility.md](docs/compatibility.md).

## Benchmarks in detail

esjson's speed-up over the standard library and its rank among the 8–13 benchmarked tools (bold: among the three fastest), measured with [`bench/run.py`](bench/run.py) on two machines with fixed clocks: an AMD Ryzen 7 4800H (Zen 2, laptop, 2.9 GHz) and an Intel Xeon E5-2640 v4 (Broadwell, server, 2.4 GHz), CPython 3.14, esjson's development version after 0.3.0 (`04b97fc`, not released yet), every call on fresh inputs. Throughput in MB/s and memory for every library, methodology and how to reproduce: [docs/benchmarks.md](docs/benchmarks.md#results).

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

orjson, msgspec and yjson only serialize to `bytes`, so they appear only in the last rows, and the [compatibility table](#compatibility-in-detail) shows which libraries produce the same output as `json`. On both machines, esjson is 2.0–3.9× faster than `json` at decoding and 4.7–17× faster at encoding typical documents while producing identical results, and it is faster than `json` in every benchmark. Its `dumps()` is among the three fastest tools that produce a `str` in every benchmark; its `loads(str)` is the second fastest on `citm_catalog` and on mostly non-ASCII text, which it parses in the `str`'s own representation; and it is the fastest at serializing mostly non-ASCII text to `bytes`. The specialized libraries, none of which is a drop-in replacement, are still faster at decoding (up to 1.5× on large documents, 1.6× on small ones, 1.8× on mostly non-ASCII `bytes`) and mostly at encoding ASCII-heavy data (up to 1.5× to `str`, 1.7× to `bytes`), which is where the [planned optimizations](docs/benchmarks.md#planned-optimizations) go.

## Compatibility in detail

Measured with [`bench/compat_matrix.py`](bench/compat_matrix.py): each library is called through the stdlib API and must produce exactly what `json` produces.

| check | json 3.14 | esjson 0.3.0 | orjson 3.13.0 | ujson 6.1.0 | simplejson 4.3.0 | rapidjson 1.26 | fastsimdjson 2.2.0 | ssrjson 0.0.27 | yyjson 4.0.6 | pysimdjson 8.0.0 | pyrjson 0.4.0 | yjson 0.3.3 |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| `dumps()` output identical | ✅ | ✅ | ❌ | ❌ | ✅ | ❌ | ✅ | ❌ | ❌ | ✅ | ❌ | ❌ |
| `indent=2` | ✅ | ✅ | ❌ | ❌ | ✅ | ❌ | ✅ | ❌ | ❌ | ✅ | ❌ | ❌ |
| `sort_keys=True` | ✅ | ✅ | ❌ | ❌ | ✅ | ❌ | ✅ | ❌ | ❌ | ✅ | ❌ | ❌ |
| `ensure_ascii=False` | ✅ | ✅ | ❌ | ❌ | ✅ | ❌ | ✅ | ❌ | ❌ | ✅ | ❌ | ❌ |
| `separators=(',', ':')` | ✅ | ✅ | ❌ | ❌ | ✅ | ❌ | ✅ | ❌ | ❌ | ✅ | ❌ | ❌ |
| `default=` | ✅ | ✅ | ❌ | ❌ | ✅ | ❌ | ✅ | ❌ | ❌ | ✅ | ❌ | ❌ |
| `cls=` (JSONEncoder subclass) | ✅ | ✅ | ❌ | ❌ | ❌ | ❌ | ✅ | ❌ | ❌ | ✅ | ❌ | ❌ |
| non-str keys (`{1: 2}`) | ✅ | ✅ | ❌ | ❌ | ✅ | ❌ | ✅ | ❌ | ❌ | ✅ | ❌ | ❌ |
| NaN/Infinity output | ✅ | ✅ | ❌ | ❌ | ❌ | ❌ | ✅ | ❌ | ❌ | ✅ | ❌ | ❌ |
| `allow_nan=False` raises ValueError | ✅ | ✅ | ❌ | ❌ | ✅ | ✅ | ✅ | ❌ | ❌ | ✅ | ✅ | ❌ |
| unsupported type raises TypeError | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ❌ | ✅ | ✅ | ✅ | ✅ |
| `loads()` result identical | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ❌ | ✅ | ✅ | ✅ |
| `loads(bytes)` | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ❌ | ✅ | ✅ | ✅ |
| `loads` big int (> 64 bit) | ✅ | ✅ | ❌ | ✅ | ✅ | ✅ | ✅ | ❌ | ❌ | ❌ | ✅ | ❌ |
| `loads` NaN/Infinity | ✅ | ✅ | ❌ | ✅ | ❌ | ✅ | ✅ | ✅ | ❌ | ❌ | ❌ | ❌ |
| `object_hook=` | ✅ | ✅ | ❌ | ❌ | ✅ | ✅ | ❌ | ❌ | ❌ | ❌ | ❌ | ❌ |
| `object_pairs_hook=` | ✅ | ✅ | ❌ | ❌ | ✅ | ❌ | ❌ | ❌ | ❌ | ❌ | ❌ | ❌ |
| `parse_float=Decimal` | ✅ | ✅ | ❌ | ❌ | ✅ | ❌ | ❌ | ❌ | ❌ | ❌ | ❌ | ❌ |
| `parse_int=` | ✅ | ✅ | ❌ | ❌ | ✅ | ❌ | ❌ | ❌ | ❌ | ❌ | ❌ | ❌ |
| invalid input raises `json.JSONDecodeError` | ✅ | ✅ | ✅ | ❌ | ❌ | ❌ | ✅ | ❌ | ❌ | ❌ | ✅ | ✅ |
| lone surrogate `"\ud800"` | ✅ | ✅ | ❌ | ✅ | ✅ | ❌ | ✅ | ❌ | ❌ | ❌ | ❌ | ❌ |
| **passed** | **21/21** | **21/21** | **4/21** | **6/21** | **17/21** | **7/21** | **17/21** | **3/21** | **1/21** | **13/21** | **6/21** | **4/21** |

Measured on CPython 3.14 with the versions in [`bench/requirements.txt`](bench/requirements.txt) (2026-12-14).

No other library we found combines full stdlib compatibility with a Rust/memory-safe core; the closest drop-in candidates are `simplejson` (the stdlib's ancestor; Python with C speed-ups, not faster than `json` in our benchmarks) and `fastsimdjson` (C++ on simdjson; no decoding hooks). `orjson`, `msgspec`, `ujson`, `ssrjson`, `pyrjson` (Rust, like esjson) and `yjson` (Mojo) are fast but have their own APIs and output conventions (`dumps` returns compact UTF-8 `bytes` in orjson, msgspec, pyrjson and yjson).

## Security

esjson is designed for untrusted input: memory-safe core, iterative parser with depth limit, CPython's integer-digit limit, bounded key caches that compare full keys (never hashes alone), no parser differentials with the stdlib, fuzzing, ASan/UBSan, Miri. See [docs/security.md](docs/security.md). Please report vulnerabilities privately as described in [SECURITY.md](SECURITY.md).

## How it works

```mermaid
flowchart LR
    nPy["import esjson<br/>(Python package)"] -- "ctypes, once:<br/>C-API function table" --> nLib["libesjson<br/>(Rust cdylib)"]
    nLib -- "safe Rust calls" --> nCore["esjson-core<br/>(safe Rust)"]
    nLib -- "native builtin functions<br/>(PyCFunction_NewEx:<br/>C-extension call speed)" --> nPy
```

At import, `esjson` hands the library a table of CPython C-API function pointers via ctypes; the library then creates native builtin functions, so calls cost the same as a C extension's. The core parses iteratively and builds Python objects directly; `dumps` reproduces the C encoder's decisions exactly. Details: [docs/architecture.md](docs/architecture.md).

## C API

```c
#include "esjson.h"

esjson_doc *doc = NULL;
esjson_error err;
if (esjson_parse(text, len, NULL, &doc, &err) != ESJSON_OK) {
    fprintf(stderr, "%s at line %zu, column %zu\n",
            esjson_status_message(err.code), err.line, err.column);
}
size_t name = esjson_object_find(doc, esjson_doc_root(doc), "name", 4);
const char *s = esjson_get_string(doc, name, NULL);   /* NULL if not a string */
esjson_doc_free(doc);
```

Header: [crates/esjson-capi/include/esjson.h](crates/esjson-capi/include/esjson.h). Link with `-lesjson` (built by `cargo build --release`).

## Development

See [CONTRIBUTING.md](CONTRIBUTING.md). In short:

```sh
cargo build --release && cargo test --workspace
uv venv .venv && uv pip install -p .venv pytest hypothesis
.venv/bin/python -m pytest                     # differential tests vs. json
tests/c/run.sh                                 # C API, ASan + UBSan
python bench/run.py                            # benchmarks (see docs/benchmarks.md)
```

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option. Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in esjson shall be dual licensed as above, without any additional terms or conditions.

The float formatter in `crates/esjson-core/src/number.rs` is a port of the double-to-decimal conversion of [Żmij](https://github.com/vitaut/zmij), Copyright (c) 2025 - present, Victor Zverovich, used under the MIT license (the notice is in that file).
