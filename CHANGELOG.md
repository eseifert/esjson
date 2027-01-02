# Changelog

All notable changes to this project are documented here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses [Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added

- `bench/summarize.py --score`: one overall speed score per tool (geometric mean of speed-ups over `json`); table in docs/benchmarks.md.
- Oldest supported systems documented (glibc 2.28, musl 1.2, macOS 10.13/11.0, Windows 10 1809); crossbin checks every release's wheels for them.
- Benchmarks by document size, 16 B to 4 MiB (`bench/run.py --datasets sizes`, `bench/summarize.py --sizes`).

### Changed

- `loads` finds and looks up short keys with a few word operations: `small.json` 16%, `citm_catalog.json` 8–10%, `records.json` 6–11% faster.
- `loads` of a non-ASCII `str` scans strings 8 (UCS-4) or 16 (UCS-2) characters per step: `twitter.json` as `str` 18% fewer instructions, 2% faster.
- `dumps`/`dumpb` write lists of scalars and dict members with scalar values in tight loops: `twitter.json` 5%, `small.json` 4–7%, `records.json` 3–6% faster.
- `dumps` checks long strings for escapes and its output for non-ASCII 32–64 bytes per step; short integers come from a table.
- `loads` borrows cached keys and values and `None`/`True`/`False` instead of counting references: 3–6% faster (`twitter.json`, `records.json`, small documents).
- `loads`, `dumps` and `dumpb` read keyword arguments with less work: 15–45 ns less per call (`indent=2` 45 ns).
- `dumps`/`dumpb` format floats with Żmij (one product instead of three) and write them from registers: `canada.json` 9% fewer instructions, 4–5% faster.
- `dumps`/`dumpb` write outputs above 64 KiB directly into the result object: about half the peak memory (records.json 12.1 → 6.8 MB); `twitter.json` 25% faster.
- `dumps`/`dumpb` encode nested lists and dicts in a lean loop (borrowed references, empty ones like scalars): `citm_catalog.json` 34%, `small.json` 18%, `canada.json` 14% faster.
- `dumps`/`dumpb` read the entries of exact dicts in place (verified layout, 3.12+): `citm_catalog.json` 13%, `twitter.json` 4% faster.
- `dumps`/`dumpb` check nested containers for cycles through a filter and keep less state per container: `records.json` 5%, `canada.json` 3% faster.
- `dumps`/`dumpb` read ints below 2⁶⁰ in place (before: below 2³⁰): `records.json` 13%, `citm_catalog.json` 5% faster.
- `dumps`/`dumpb` keep the written form of repeated dict keys for the rest of a call: `records.json` 7%, `twitter.json` 2% faster.
- `dumps`/`dumpb` lose fewer written keys to collisions and stop keeping them where keys do not repeat: `twitter.json` 3%, such documents 18–28% faster.
- `dumps`/`dumpb` write each `\uXXXX` escape with one store from a table of hex pairs: `unicode.json` 5–9%, `twitter.json` 5–7% faster.

### Fixed

- `dumps`/`dumpb` with `ensure_ascii=False`: an error after a lone surrogate raised `SystemError` instead of the error (without the layout fast paths).

## [0.3.0] - 2026-12-14

### Added

- `dumpb` is specified: exactly `dumps(...).encode("utf-8", "surrogatepass")`, same options (no `cls`) and errors (docs/compatibility.md).
- `esjson.NATIVE_ERROR`: why the native backend is not in use (`None` when it is).
- `ESJSON_DISABLE_NATIVE=1` forces the stdlib fallback; `ESJSON_REQUIRE_NATIVE=1` makes a missing native backend an `ImportError`.

### Changed

- `dump()` writes pieces of at least 64 KiB as it encodes (memory: ~64 KiB instead of the document) instead of one `write` at the end.
- `loads` shares one `str` between equal short ASCII values of documents from 4 KiB (records: 13% less memory, 5% faster); equal values may now be one object.
- Without the native backend, `dump()` writes chunk by chunk like `json.dump`, and `get_max_depth()` returns the configured limit (not enforced).
- `loads` of `bytes` is up to 33% faster on non-ASCII text: UTF-8 is checked while strings are created instead of in a separate pass.
- `loads` reads up to eight digits of a number per step, also the last ones (`canada.json` 4% fewer instructions).
- `dumps`/`dumpb` format floats faster (`canada.json` 6%, `records.json` 4.5%): fewer mispredicted branches.
- `dumps`/`dumpb` have less overhead per container (`small.json` 5.7%, `twitter.json` 4.8% fewer cycles).

### Fixed

- `dump()` writes `{}`/`[]` for empty dict and list subclasses like `json.dump`, whatever their `items()`/`__iter__` return.
- `dump()` raises `json.dump`'s messages and notes, which differ from `json.dumps`' for non-finite floats (3.10, 3.11), key types and notes (3.14+).
- `dumpb(obj, cls=None)` raises `TypeError` with the native backend too: `dumpb` has no `cls` parameter.
- `inspect.signature` of `loads` and `load` (and the type stubs) show `array_hook` only where the stdlib has it (CPython 3.15+).
- `dumpb` has the same signature with and without the native backend (no return annotation).
- `loads` with a custom decoder class reports a BOM and wrong input types like `json.loads` (it said "Expecting value").

## [0.2.0] - 2026-12-13

### Fixed

- Running out of memory in `loads`, `dumps` and `dumpb` raises `MemoryError` instead of aborting the process.

### Added

- C API: status `ESJSON_E_OUT_OF_MEMORY` (18) when parsing, serializing or a writer call runs out of memory.
- `esjson-core`: `try_write_str`, `try_write_units` and `try_write_str_utf8` make room fallibly, long strings piece by piece.
- `esjson-core`: `Writer::try_new` and `Writer::output`.

### Changed

- `esjson-core`: `WriteError` has a new variant `OutOfMemory` and is `#[non_exhaustive]` (exhaustive matches must add an arm).
- `dumps`/`dumpb` are 3–19% faster on typical documents (benchmark): short keys with both separators at once, faster integers, escape checks and lists.

## [0.1.0] - 2026-12-13

### Added

- `esjson-core`: memory-safe JSON parser and serializer in Rust with `#![forbid(unsafe_code)]` and stdlib-compatible grammar and errors.
- `esjson-core`: iterative parser with a nesting limit (default 1024), so hostile input cannot overflow the stack.
- `esjson-core`: Eisel–Lemire float parsing and Schubfach float formatting identical to Python's `repr`; no runtime dependencies.
- `esjson-core`: compact index-addressed DOM and a streaming writer that can only emit well-formed JSON.
- `libesjson` C API (`esjson.h`): parse, validate, bounds-checked node access, serialize, streaming writer.
- Python package `esjson`: drop-in replacement for `json` with identical output, exceptions and keyword arguments.
- Python package: one `py3-none` wheel per platform for CPython 3.10–3.15, including free-threaded builds.
- Python extensions: `dumpb()`, `get_max_depth()`/`set_max_depth()`, `patch_stdlib()`, `NATIVE`.
- `loads`, `dumps` and `dumpb` are native builtins that handle common calls without a Python wrapper.
- Process-wide cache of decoded keys for documents up to 64 KiB (GIL builds); `set_key_cache()`/`get_key_cache()`.
- Fast paths that read list, tuple, float, str and int fields directly, using layouts verified at import.
- `ESJSON_NO_FASTPATH=1` disables the layout fast paths (the C-API functions are used instead).
- `dumps` encodes non-ASCII strings from their Latin-1/UCS-2/UCS-4 storage, without caching UTF-8 copies in them.
- `loads` parses a `str` in its own Latin-1/UCS-2/UCS-4 storage instead of encoding it to UTF-8 first (non-ASCII text up to 4× faster).
- Differential tests against the stdlib, C API tests under ASan/UBSan and cargo-fuzz targets.
- CPython's own `test_json` suite runs against esjson (`tests/cpython/run_test_json.py`) and passes on 3.10–3.15.
- Reproducible benchmarks (throughput and peak memory) and a drop-in compatibility matrix.
- Wheels for Linux (glibc and musl), macOS and Windows on x86-64 and ARM64; other platforms build from the sdist with a Rust toolchain.
- Rust crates `esjson-core` and `esjson-capi` on crates.io.

[Unreleased]: https://github.com/eseifert/esjson/compare/v0.3.0...HEAD
[0.3.0]: https://github.com/eseifert/esjson/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/eseifert/esjson/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/eseifert/esjson/releases/tag/v0.1.0
