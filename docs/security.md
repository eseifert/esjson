# Security design

To report a vulnerability, see [SECURITY.md](../SECURITY.md).

## Threat model

esjson is typically used to parse JSON received from untrusted parties (HTTP bodies, message queues, files) and to serialize application data. We assume:

* **Input documents are hostile**: arbitrary bytes, arbitrary size, crafted to crash the process, exhaust CPU/memory, or be interpreted differently by esjson than by other parsers.
* **Python objects passed to `dumps` are trusted code**, but may be self-referential, huge, or mutated concurrently (other threads, or `default=` callbacks).
* **The installation is trusted**: whoever can replace files in `site-packages` already controls the process.

Goals, in order: no memory-safety violation; never accept or produce something the stdlib would not (no parser differentials); bounded, input-proportional resource use; clear errors.

## Measures

### Memory safety

* **The parser and serializer core (`esjson-core`) contains no `unsafe` code** (`#![forbid(unsafe_code)]`): every buffer access is bounds checked. Word-at-a-time scanning uses safe integer arithmetic on checked slices.
* `unsafe` is confined to the FFI layer (`esjson-capi`): the public C API (`src/lib.rs`, pointer/length validation) and the CPython bridge (`src/python/`). Every `unsafe` block carries a `SAFETY:` comment (enforced by `clippy::undocumented_unsafe_blocks`).
* CPython references are owned by an RAII type (`PyRef`) that releases them on every path, including errors and panics.
* Borrowed references are used only where no Python code can run before the last use; anything else is converted to an owned reference first. The encoder's lean path borrows nested lists and dicts too, and makes all of them (and the keys that lead to them) owned before any step that may run Python code.
* Fast paths read a few object fields directly (list items, float value, compact `str` data, small `int` value, the entries of combined dict tables) instead of calling C-API functions. Their offsets are verified on the running interpreter at import, only the layout expected for that CPython version is checked, every read follows an exact type check, and any mismatch disables the fast path (see [architecture.md](architecture.md#fast-paths-verified-object-layouts)). `ESJSON_NO_FASTPATH=1` turns them off; CI runs the tests both ways.
* Panics never cross the C boundary: every exported function that does real work runs under `catch_unwind` (a panic becomes `ESJSON_E_INTERNAL` / `SystemError`); for the trivial accessors, Rust guarantees that a panic reaching an `extern "C"` boundary aborts instead of unwinding (they only use non-panicking, checked lookups).
* Release builds keep integer-overflow checks enabled (`overflow-checks = true`).
* Inputs are only borrowed from immutable objects (`str`, `bytes`) kept alive by the caller; `bytearray` input is copied before parsing, so a hook cannot resize the buffer under the parser.
* Free-threaded builds: lists are read with `PyList_GetItemRef`, dicts under `PyCriticalSection` — concurrent mutation cannot cause use-after-free (the 3.14 stdlib encoder itself takes no locks there: on free-threaded CPython 3.14 it crashes when another thread changes the object being serialized, and so does esjson in fallback mode, which is the stdlib; 3.15 does not).

### Resource limits

| limit | default | behaviour |
|---|---|---|
| nesting depth (`loads`, `dumps`) | 1024 (`esjson.set_max_depth`) | `RecursionError`; the parser is iterative, so even a 10 MB `[[[[…` costs only a linear scan |
| C stack (`dumps`) | CPython's own check | `Py_EnterRecursiveCall`, like the stdlib encoder |
| integer digits | `sys.get_int_max_str_digits()` (4300) | `ValueError`, same as `int()`; prevents quadratic conversion (CVE-2020-10735) |
| key cache | 1024 slots × keys ≤ 64 bytes, per call; plus one process-wide cache of the same size (GIL builds, inputs ≤ 64 KiB) | direct mapped: O(1) per key even for colliding keys (no hash flooding); every hit is verified by comparing the full key (length and first 16 bytes as words in the slot, longer keys byte by byte) |
| value cache (`loads`) | 1024 slots × ASCII values of 2–32 bytes, per call, documents ≥ 4 KiB with UTF-8 input | direct mapped (O(1) per value), every hit verified by comparing the full bytes with the cached object's own characters; released at the end of the call |
| circular references | ancestor set: linear scan for 32 levels, hash set beyond | O(1) per container even for deep structures |
| memory | what the allocator grants | `MemoryError` (C API: `ESJSON_E_OUT_OF_MEMORY`) instead of aborting the process |

The C API additionally offers `max_int_digits`, a duplicate-key check (`ESJSON_PARSE_REJECT_DUPLICATE_KEYS`) and rejects lone surrogates and NaN by default (strict RFC 8259); input larger than 2 GiB is rejected.

Memory use is proportional to the input: building Python objects for a large valid document needs a multiple of its size (as with every JSON library). **Limit the input size in your application** (e.g. the HTTP body size). `dumps` builds its whole output (from 64 KiB on directly in the result object, so it is not held twice); `dump` keeps only about 64 KiB of it (plus the largest single value), handing the rest to `fp.write` as it goes.

Running out of memory raises `MemoryError` (C API: `ESJSON_E_OUT_OF_MEMORY`) instead of aborting the process, which is Rust's default reaction to a failed allocation. Every buffer whose size depends on the input or output grows fallibly (`try_reserve`, or CPython's resize functions for a `dumps` output in its result object): the `dumps` output, the parser's scratch buffers and container stack, the `loads` value stack, the nodes and strings of a C API document, and the output of the C API's serializer and streaming writer. The writers make room before each write, using upper bounds of what the core writers append (unit tests check that the writers never grow a buffer reserved with these bounds); strings longer than 16 KiB are escaped piece by piece, so the room made never exceeds what is written by more than about 100 KB. A streaming-writer call that runs out of memory leaves the writer unchanged. Tests run `dumps` and `loads` under an address-space limit (`RLIMIT_AS`), and the C API under AddressSanitizer with allocations above 64 MiB failing. Only allocations of small fixed size (for example a writer or document handle) still abort when the allocator fails.

### No parser differentials

esjson accepts exactly what `json.loads` accepts and produces exactly what `json.dumps` produces; differences between parsers are a known source of vulnerabilities (e.g. a gateway and a service reading different values from the same document).

* Grammar, escapes, surrogate handling, number syntax, duplicate keys (last wins), whitespace and BOM handling mirror CPython's `_json.c`.
* Version-specific stdlib behaviour is **probed at import**, not assumed.
* `bytes` input is never accepted unless the stdlib would decode it: without hooks, its UTF-8 is checked by CPython's strict decoder as each string is created, and any parse failure validates the whole input before an error is chosen, so invalid UTF-8 always raises the stdlib's `UnicodeDecodeError`; with hooks, the input is validated before parsing (see [architecture.md](architecture.md#decoding-loads)). Differential tests cover invalid bytes before, inside and after syntax errors, keys, cached keys and encoded surrogates.
* Differential tests against the stdlib of the running interpreter (`tests/python`): curated edge cases, every option combination, and Hypothesis property tests over random text, random bytes and random object trees. Floats are checked bit-exactly on millions of values.
* No key confusion: a cached key is only reused after comparing its full bytes, never on a hash match (hash-only key caches are how key-confusion bugs arise in other libraries, e.g. orjson's key-cache poisoning reported by Trail of Bits in December 2026). A regression test decodes two keys with the same 64-bit cache hash, within one document and across calls. The process-wide key cache (CPython builds with a GIL, documents up to 64 KiB) holds only `str` objects, is cleared at interpreter exit, and can be switched off with `esjson.set_key_cache(False)`. It is shared state: the time to decode a document can reveal whether one of its keys was decoded recently in the same process — a timing side channel of a few nanoseconds per key, comparable to CPU caches. Disable it if that matters for you; nothing else is shared between calls.

### Testing

* `cargo test` (core and C API), Miri on the core in CI.
* C API tests compiled with AddressSanitizer and UndefinedBehaviorSanitizer (`tests/c/run.sh`), including running out of memory: allocations above 64 MiB fail, and every call must report `ESJSON_E_OUT_OF_MEMORY`, leak nothing and leave writers usable.
* Fuzzing with cargo-fuzz/libFuzzer (`fuzz/`): parser (with every option combination), the code-unit parser against the UTF-8 parser (same values and error positions for Latin-1, UCS-2 and UCS-4 input; arbitrary UCS-2 with lone surrogates), serialize→parse fixed points, streaming writer state machine, float formatting/parsing against std, and the C API through its exported functions as a C caller uses them (arbitrary options with wrong struct sizes and NULL pointers, arbitrary node ids, indices and keys, writer call sequences with arbitrary bytes; every status must be documented, every returned buffer NUL terminated and, with standard separators, valid JSON). Fuzzing builds escape long strings in 64-byte pieces, so short inputs cover the piecewise path. CI runs a smoke pass on every change.
* Python tests on CPython 3.10–3.15 including free-threaded builds, on Linux, macOS and Windows, with and without the layout fast paths and (GIL builds) under CPython's debug allocator (`PYTHONMALLOC=debug`, which makes uses of freed objects crash), plus CPython's own `test_json` suite run against esjson (`tests/cpython/run_test_json.py`).

### Library loading

`_native.py` loads `libesjson` only from an absolute path inside the installed package (or, in a source checkout, from its `target/` directory) — never through the dynamic loader's search path or the current directory. The `ESJSON_LIBRARY` override is ignored when Python runs with `-E`/`-I`. The library verifies the ABI version and the size of the function table before using it, and refuses an incomplete table. Inside subinterpreters the native backend is disabled (stdlib fallback). Whenever the backend cannot be used, esjson falls back to the standard library without a warning (`esjson.NATIVE_ERROR` gives the reason); `ESJSON_REQUIRE_NATIVE=1` turns this into an `ImportError` at import, and `ESJSON_DISABLE_NATIVE=1` forces the fallback (both ignored under `-E`/`-I`; see [compatibility.md](compatibility.md#native-backend-and-fallback)).

### Supply chain

* Rust dependencies: none at runtime. The tests use `ryu` (by the serde maintainer) as the reference for float formatting. `cargo-deny` checks licenses, advisories and sources in CI; `Cargo.lock` is committed and builds use `--locked`.
* GitHub Actions are pinned to commit SHAs with read-only default permissions and no persisted checkout credentials; zizmor audits every workflow change in CI. Dependabot proposes updates after a 7-day cooldown.
* Releases are built and published only by CI, from a tag whose signature GitHub verified ([releasing.md](releasing.md)). PyPI and crates.io uploads use trusted publishing (OIDC, no stored API tokens); PyPI uploads carry attestations. Only the first crates.io upload (0.1.0), which had to create the crates, used a short-lived scoped token.
* Before anything is published, every wheel is checked for its shared library and CPU architecture (`scripts/check_wheel.py`), checked with crossbin for the oldest systems it runs on (the pinned action downloads the program from its GitHub release and verifies it with the checksum published there; the job has read-only permissions) and tested after installation on the oldest, newest and free-threaded CPython of each platform: the test suite (also without the native backend), CPython's `test_json`, and the 21 compatibility checks published in the README (`bench/compat_matrix.py --check`).
* Benchmark-only Python dependencies are pinned with hashes (`bench/requirements.txt`) and never installed with esjson.

## Known limitations

* Subinterpreters use the stdlib fallback.
* The C API's DOM keeps the whole document in memory; for streaming output use the writer API.
* `loads` and `dumps` read strings in their own representation and add nothing to them. Without the layout fast paths (`ESJSON_NO_FASTPATH=1`, or a layout that fails verification) they use `PyUnicode_AsUTF8AndSize`, which keeps a UTF-8 copy inside each non-ASCII `str` it is called on (as other libraries do).
