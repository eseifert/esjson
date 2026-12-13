# esjson

**A fast, memory-safe drop-in replacement for Python's `json` module.**

```python
import esjson as json          # that's it

json.loads('{"a": [1, 2.5, null]}')
json.dumps(data, indent=2, sort_keys=True, default=str)
```

* **Drop-in**: same functions, keyword arguments, output and exceptions as the standard library — including `cls=`, every hook, `indent`, `separators`, `ensure_ascii`, `NaN` handling, big integers and error positions. Verified by differential tests against the stdlib of every supported CPython version and by CPython's own `test_json` suite, which passes on 3.10–3.15 ([results](docs/compatibility.md#cpython-test_json-results)).
* **Fast**: 2–8× faster than `json` on typical documents, with identical results (details and the one exception below).
* **Safe**: the parser/serializer core is Rust with `#![forbid(unsafe_code)]`; hostile nesting, huge numbers and adversarial keys are bounded; fuzzed and sanitizer-tested.
* **One wheel for every Python**: the Rust library is loaded through ctypes and never links libpython, so one binary per platform serves CPython 3.10–3.15, including free-threaded (`3.14t`, `3.15t`) builds.
* **Also a C library**: `libesjson` with a small, defensive C API.

> Status: **alpha** (0.1.0). The API is the stdlib's and will not change; internals and the C API may.

## Installation

```sh
pip install esjson            # once published
pip install .                 # from a source checkout (needs a Rust toolchain)
```

## Usage

Replace `import json` with `import esjson as json`. To make *other* libraries that `import json` use esjson too:

```python
import esjson
esjson.patch_stdlib()         # json.loads/load/dumps/dump now use esjson
```

Extras that are not part of the `json` API: `esjson.dumpb()` (returns UTF-8 `bytes`), `esjson.set_max_depth()` / `get_max_depth()`, `esjson.set_key_cache()` / `get_key_cache()` and `esjson.NATIVE`. The two deliberate differences from the stdlib — a configurable nesting limit (default 1024) and `dump()` writing the document in one call — are listed in [docs/compatibility.md](docs/compatibility.md).

## Performance

Throughput (MB/s of JSON text; `small`: time per call) and speed-up over the standard library, measured with [`bench/run.py`](bench/run.py) on an AMD Ryzen 7 4800H (fixed 2.9 GHz) with CPython 3.14. Methodology, memory measurements, all libraries and how to reproduce: [docs/benchmarks.md](docs/benchmarks.md).

**`loads(str)`** — MB/s of JSON text (small.json: time per call), speed-up vs `json`

| library | twitter | citm_catalog | canada | records | unicode | small |
|---|---:|---:|---:|---:|---:|---:|
| json | 117 (1.0×) | 131 (1.0×) | 38 (1.0×) | 55 (1.0×) | 257 (1.0×) | 4,407 ns (1.0×) |
| esjson | 244 (2.1×) | 261 (2.0×) | 142 (3.7×) | 109 (2.0×) | 172 (0.7×) | 2,672 ns (1.6×) |
| orjson | 344 (2.9×) | 328 (2.5×) | 162 (4.2×) | 105 (1.9×) | 137 (0.5×) | 1,214 ns (3.6×) |
| msgspec | 249 (2.1×) | 247 (1.9×) | 137 (3.6×) | 121 (2.2×) | 169 (0.7×) | 1,169 ns (3.8×) |
| fastsimdjson | 423 (3.6×) | 376 (2.9×) | 195 (5.1×) | 183 (3.3×) | 307 (1.2×) | 1,065 ns (4.1×) |
| ssrjson | 282 (2.4×) | 303 (2.3×) | 155 (4.1×) | 123 (2.2×) | 666 (2.6×) | 918 ns (4.8×) |

**`dumps()` → `str`** — MB/s of JSON text (small.json: time per call), speed-up vs `json`

| library | twitter | citm_catalog | canada | records | unicode | small |
|---|---:|---:|---:|---:|---:|---:|
| json | 201 (1.0×) | 232 (1.0×) | 24 (1.0×) | 60 (1.0×) | 146 (1.0×) | 5,772 ns (1.0×) |
| esjson | 527 (2.6×) | 593 (2.6×) | 181 (7.4×) | 237 (4.0×) | 147 (1.0×) | 1,453 ns (4.0×) |
| fastsimdjson | 840 (4.2×) | 917 (4.0×) | 376 (15.4×) | 405 (6.7×) | 302 (2.1×) | 803 ns (7.2×) |
| ssrjson | 485 (2.4×) | 2,087 (9.0×) | 500 (20.4×) | 580 (9.7×) | 658 (4.5×) | 473 ns (12.2×) |

orjson and msgspec only serialize to `bytes`; the `bytes` comparison is in [docs/benchmarks.md](docs/benchmarks.md#results), and the [comparison below](#comparison-with-other-libraries) shows which libraries produce the same output as `json`. esjson is 2–8× faster than `json` while producing identical results. Decoding is close to orjson and msgspec with no more memory than `json`; the specialized libraries are still 1.1–1.7× faster at decoding and 2.5–4.5× faster at encoding, which is where the next optimizations go (see [planned optimizations](docs/benchmarks.md#planned-optimizations)). The one case slower than `json` is decoding text that consists mostly of non-ASCII characters (0.7× from a `str`, 0.9× from `bytes`), caused by UTF-8 transcoding that the stable C API imposes; see the [benchmark notes](docs/benchmarks.md#reading-the-numbers).

## Comparison with other libraries

Measured with [`bench/compat_matrix.py`](bench/compat_matrix.py): each library is called through the stdlib API and must produce exactly what `json` produces.

| check | json 3.14 | esjson 0.1.0 | orjson 3.13.0 | ujson 6.1.0 | simplejson 4.3.0 | rapidjson 1.26 | fastsimdjson 2.2.0 | ssrjson 0.0.27 | yyjson 4.0.6 | pysimdjson 8.0.0 |
|---|---|---|---|---|---|---|---|---|---|---|
| `dumps()` output identical | ✅ | ✅ | ❌ | ❌ | ✅ | ❌ | ✅ | ❌ | ❌ | ✅ |
| `indent=2` | ✅ | ✅ | ❌ | ❌ | ✅ | ❌ | ✅ | ❌ | ❌ | ✅ |
| `sort_keys=True` | ✅ | ✅ | ❌ | ❌ | ✅ | ❌ | ✅ | ❌ | ❌ | ✅ |
| `ensure_ascii=False` | ✅ | ✅ | ❌ | ❌ | ✅ | ❌ | ✅ | ❌ | ❌ | ✅ |
| `separators=(',', ':')` | ✅ | ✅ | ❌ | ❌ | ✅ | ❌ | ✅ | ❌ | ❌ | ✅ |
| `default=` | ✅ | ✅ | ❌ | ❌ | ✅ | ❌ | ✅ | ❌ | ❌ | ✅ |
| `cls=` (JSONEncoder subclass) | ✅ | ✅ | ❌ | ❌ | ❌ | ❌ | ✅ | ❌ | ❌ | ✅ |
| non-str keys (`{1: 2}`) | ✅ | ✅ | ❌ | ❌ | ✅ | ❌ | ✅ | ❌ | ❌ | ✅ |
| NaN/Infinity output | ✅ | ✅ | ❌ | ❌ | ❌ | ❌ | ✅ | ❌ | ❌ | ✅ |
| `allow_nan=False` raises ValueError | ✅ | ✅ | ❌ | ❌ | ✅ | ✅ | ✅ | ❌ | ❌ | ✅ |
| unsupported type raises TypeError | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ❌ | ✅ | ✅ |
| `loads()` result identical | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ❌ | ✅ |
| `loads(bytes)` | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ❌ | ✅ |
| `loads` big int (> 64 bit) | ✅ | ✅ | ❌ | ✅ | ✅ | ✅ | ✅ | ❌ | ❌ | ❌ |
| `loads` NaN/Infinity | ✅ | ✅ | ❌ | ✅ | ❌ | ✅ | ✅ | ✅ | ❌ | ❌ |
| `object_hook=` | ✅ | ✅ | ❌ | ❌ | ✅ | ✅ | ❌ | ❌ | ❌ | ❌ |
| `object_pairs_hook=` | ✅ | ✅ | ❌ | ❌ | ✅ | ❌ | ❌ | ❌ | ❌ | ❌ |
| `parse_float=Decimal` | ✅ | ✅ | ❌ | ❌ | ✅ | ❌ | ❌ | ❌ | ❌ | ❌ |
| `parse_int=` | ✅ | ✅ | ❌ | ❌ | ✅ | ❌ | ❌ | ❌ | ❌ | ❌ |
| invalid input raises `json.JSONDecodeError` | ✅ | ✅ | ✅ | ❌ | ❌ | ❌ | ✅ | ❌ | ❌ | ❌ |
| lone surrogate `"\ud800"` | ✅ | ✅ | ❌ | ✅ | ✅ | ❌ | ✅ | ❌ | ❌ | ❌ |
| **passed** | **21/21** | **21/21** | **4/21** | **6/21** | **17/21** | **7/21** | **17/21** | **3/21** | **1/21** | **13/21** |

Measured on CPython 3.14 with the versions in [`bench/requirements.txt`](bench/requirements.txt) (2026-12-13).

No other library we found combines full stdlib compatibility with a Rust/memory-safe core; the closest drop-in candidates are `simplejson` (the stdlib's ancestor; Python with C speed-ups, not faster than `json` in our benchmarks) and `fastsimdjson` (C++ on simdjson; no decoding hooks). `orjson`, `msgspec`, `ujson` and `ssrjson` are fast but have their own APIs and output conventions.

## Security

esjson is designed for untrusted input: memory-safe core, iterative parser with depth limit, CPython's integer-digit limit, bounded key caches that compare full keys (never hashes alone), no parser differentials with the stdlib, fuzzing, ASan/UBSan, Miri. See [docs/security.md](docs/security.md). Please report vulnerabilities privately as described in [SECURITY.md](SECURITY.md).

## How it works

```
import esjson ── ctypes (once) ──► libesjson (Rust, cdylib) ──► esjson-core (safe Rust)
      ▲                                │
      └── builtin functions ◄──────────┘  (PyCFunction_NewEx: C-extension call speed)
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
