# Compatibility with the `json` module

`import esjson as json` is meant to be invisible: same functions, same keyword arguments, same output, same exceptions (`json.JSONDecodeError` is the stdlib's own class, so existing `except` clauses keep working).

## Supported Python versions

| CPython | status | notes |
|---|---|---|
| 3.15 (incl. 3.15t) | supported | `array_hook`, `frozendict` |
| 3.14 (incl. 3.14t) | supported | exception notes (`when serializing ...`) |
| 3.13 (incl. 3.13t) | supported | `Illegal trailing comma` messages |
| 3.12 | supported | |
| 3.11 | supported | |
| 3.10 | supported (CPython end-of-life since 2026-10) | |

Other Python implementations (PyPy, GraalPy) get the pure stdlib fallback (`esjson.NATIVE is False`), as do subinterpreters.

## Supported systems

The oldest systems on which the wheels run. Python itself may need a newer one.

| wheel | oldest system | needs from the system |
|---|---|---|
| `manylinux_2_28` (x86-64, ARM64) | Linux with glibc 2.28 (Debian 10, RHEL 8, Ubuntu 18.10) | glibc, `libgcc_s.so.1` |
| `musllinux_1_2` (x86-64, ARM64) | Linux with musl 1.2 (Alpine 3.13) | musl (`libgcc_s` is in the wheel) |
| `macosx_10_13_x86_64` | macOS 10.13 | `libSystem` |
| `macosx_11_0_arm64` | macOS 11.0 | `libSystem` |
| `win_amd64`, `win_arm64` | Windows 10 1809, Windows Server 2019 (10.0.17763) | `vcruntime140.dll`, which Python for Windows brings along |

Before each release, [crossbin](https://github.com/eseifert/crossbin) checks the built wheels against these limits ([`crossbin.toml`](../crossbin.toml)) and that no system is missing; the wheels of 0.3.0 pass. It reads the libraries without running them, so it has limits of its own: on Windows, some imported functions have no documented minimum version (58 in the two wheels of 0.3.0), and on macOS it cannot tell whether the oldest version has every system function that the library uses. The tests of the installed wheels run on the current systems of GitHub's runners only.

## What is identical

Verified by the differential test-suite (`tests/python`) on every version above, against the stdlib of the interpreter running the tests:

* `loads`/`load`: accepted syntax, `NaN`/`Infinity`, big integers (and the `int_max_str_digits` limit), floats (correctly rounded), escapes and lone surrogates, duplicate keys (last wins), `str`/`bytes`/`bytearray` input incl. UTF-8 BOM and UTF-16/32 detection, `strict=False`, all hooks (`object_hook`, `object_pairs_hook`, `parse_float`, `parse_int`, `parse_constant`, `array_hook`), `cls=`, `JSONDecoder.decode`/`raw_decode`, error messages and positions (`msg`, `pos`, `lineno`, `colno`).
* `dumps`/`dump`: byte-identical output for every combination of `skipkeys`, `ensure_ascii`, `check_circular`, `allow_nan`, `indent` (int or str), `separators`, `default` and `sort_keys`; float `repr`; subclasses of `str`/`int`/`float` (enums included, encoded by value), `list`/`tuple` subclasses (iterated via `__iter__`), `dict` subclasses (via `items()`), non-str keys, circular-reference detection, the exceptions and their messages, and `__notes__` on 3.14+.
* Introspection: `inspect.signature` of `dump`, `dumps`, `load`, `loads`, `JSONDecoder` and `JSONEncoder` (and their methods) equals the running stdlib's, including version-specific parameters (`array_hook` only from 3.15 on), in native and fallback mode; names, docstrings and `help()` work, `__all__` is the stdlib's, `JSONDecodeError` is the stdlib's class (`tests/python/test_introspection.py`). The type stubs follow the same versions.
* `cls=` with a `JSONEncoder` subclass that overrides `default` (or sets options in `__init__`) runs natively; subclasses that override `encode`/`iterencode`, and decoders that override `decode`/`raw_decode` or `scan_once`, are delegated to the stdlib implementation unchanged.

In addition, CPython's own `test_json` suite passes with esjson in place of the C implementation on every version above, including the free-threaded builds; run it with `python tests/cpython/run_test_json.py` (it downloads the suite for the running interpreter's version).

### CPython `test_json` results

The suite of the matching CPython release, with its `CTest` classes bound to esjson (the `PyTest` classes keep testing the stdlib's pure-Python implementation), run on 2026-12-14 at commit `7bfd5ba` on Linux x86-64:

| CPython | tests | result | skipped |
|---|---:|---|---|
| 3.10.20 | 170 | ✅ OK | 1 |
| 3.11.15 | 168 | ✅ OK | 1 |
| 3.12.13 | 180 | ✅ OK | 1 |
| 3.13.18 | 201 | ✅ OK | 1 |
| 3.14.10 | 225 | ✅ OK | 1 |
| 3.14.10 free-threaded | 225 | ✅ OK | 1 |
| 3.15.2 | 237 | ✅ OK | 1 |
| 3.15.2 free-threaded | 237 | ✅ OK | 1 |

The skipped test is `test_encode_basestring_ascii.TestCEncodeBasestringAscii.test_overflow`, a big-memory test of the stdlib's internal `encode_basestring_ascii` helper that needs 8 GiB (`-M` option of CPython's test runner); it does not involve esjson. The same suite also passed against an installed wheel (`ESJSON_TEST_INSTALLED=1`). CI repeats the run on Linux, macOS and Windows for every version.

You can check the matrix against other libraries yourself with `python bench/compat_matrix.py`.

## Deliberate differences

| | stdlib `json` | esjson |
|---|---|---|
| nesting depth | limited by the C stack / recursion limit (varies) | `RecursionError` beyond `esjson.get_max_depth()` (1024 by default; `esjson.set_max_depth(n)` to change) |
| `dump(obj, fp)` | one `fp.write()` call per token (200,001 calls for an 850 KB document); on an error, the document up to the failing value has been written | one `fp.write()` call per piece of at least 64 KiB (the last one may be smaller), each ending after a complete value, so a document under 64 KiB is written in one call; together the pieces are exactly `json.dump`'s text, and memory stays at about 64 KiB plus the largest single value instead of the whole document. On an error, what has been written is a prefix of what `json.dump` would have written (nothing for a document under 64 KiB); exceptions, messages and notes are `json.dump`'s, including those raised by `fp.write`. If `fp.write` changes the object being written, esjson stays memory-safe, but the result may differ from `json.dump`'s (which raises `RuntimeError` for a dict that changes size) |
| identity of equal string values from `loads` | every string value is a new object (`a[0] is a[1]` is `False` for `["ok", "ok"]`) | within one document of 4 KiB or more with UTF-8 input (`bytes`, ASCII `str`), equal ASCII values of 2 to 32 characters are one shared `str` object (`is` and `id()` can tell; `==`, hashing and every other operation are unaffected, as `str` is immutable). Keys are shared in both, as the stdlib's `memo` does |
| `RecursionError` message for too deep input | version dependent ("maximum recursion depth exceeded …" or "Stack overflow …") | names the esjson limit |

## Extensions

Not part of the `json` API, available as `esjson.<name>`:

* `dumpb(obj, **options) -> bytes` — `dumps` as UTF-8 `bytes`, without building the `str` first. ASCII with the default `ensure_ascii=True`; with `ensure_ascii=False`, a lone surrogate is written as its three-byte `surrogatepass` sequence, not valid UTF-8 but read back by `json.loads` ([specification](#dumpb)).
* `get_max_depth()`, `set_max_depth(n)` — the nesting limit.
* `get_key_cache()`, `set_key_cache(enabled)` — the process-wide cache of decoded object keys (see [security.md](security.md)).
* `patch_stdlib()` — replace `json.loads/load/dumps/dump` process-wide, for libraries that `import json` themselves.
* `NATIVE` — `True` when the native backend is in use; `NATIVE_ERROR` — why it is not (`None` when it is).

### dumpb

`esjson.dumpb(obj, *, skipkeys=False, ensure_ascii=True, check_circular=True, allow_nan=True, indent=None, separators=None, default=None, sort_keys=False)` returns exactly what `json.dumps(obj, **options).encode("utf-8", "surrogatepass")` returns, for the same options:

* The result is a `bytes` object. With `ensure_ascii=True` (the default, as in `dumps`) it is pure ASCII. With `ensure_ascii=False`, non-ASCII text is UTF-8; a lone surrogate (only possible in a `str` that contains one) is written as its three-byte sequence (`surrogatepass`), which is not valid UTF-8 but is read back unchanged by `json.loads` and `esjson.loads`. There is no byte order mark and no trailing newline.
* The options mean what they mean for `dumps`, with the same defaults. There is no `cls` and no `**kw`: any other argument raises `TypeError`, as for a Python function with this signature.
* Errors are those of `dumps` with the same options: the same exception types, messages and notes; `default` is called with the same objects in the same order.
* All of this holds with and without the native backend (`tests/python/test_dumpb.py`).

## Native backend and fallback

esjson has two modes. Which one is in use is decided once, at import, and does not change afterwards.

**Native mode** (`esjson.NATIVE is True`): `libesjson` does the work. Calls that need the reference implementation are delegated to the standard library's code, call by call, with identical results: decoder or encoder classes that override `decode`, `raw_decode`, `scan_once`, `encode` or `iterencode`; `bytes` in UTF-16 or UTF-32; invalid UTF-8; unknown keyword arguments (so that the stdlib raises its own `TypeError`). The deliberate differences listed above apply.

**Fallback mode** (`esjson.NATIVE is False`): every function behaves exactly like the standard library of the running interpreter, because it is that implementation; none of the deliberate differences apply (no depth limit of esjson's own, `dump()` writes chunk by chunk like `json.dump`). The extensions keep working: `dumpb()` returns `dumps(...)` encoded like it does in native mode (see `dumpb` above), `get_max_depth()` returns the configured limit, which is not enforced, `get_key_cache()` returns `False` (there is no cache), `set_key_cache()` does nothing, and `patch_stdlib()` installs functions that behave like the stdlib's. No warning is issued; `esjson.NATIVE_ERROR` says why the fallback is in use.

The fallback is used when the native backend cannot be loaded or must not be used:

| condition | `NATIVE_ERROR` (example) |
|---|---|
| not CPython (PyPy, GraalPy) | `esjson's native backend requires CPython` |
| inside a subinterpreter (the backend's state is process-wide) | `esjson's native backend is not available in subinterpreters` |
| no `libesjson` in the package (or the source checkout) | `libesjson not found` |
| the library cannot be loaded (`OSError`), was built for another ABI version, or the interpreter lacks a C-API function it needs | the loader's message |
| `ESJSON_DISABLE_NATIVE` is set | `disabled by ESJSON_DISABLE_NATIVE` |

Only the first library found is tried (`ESJSON_LIBRARY`, then the copy in the package, then a build in the source checkout); if it fails, esjson does not load another one. Two environment variables control the choice; like `ESJSON_LIBRARY` and `ESJSON_NO_FASTPATH`, they are ignored when Python runs with `-E` or `-I`:

* `ESJSON_DISABLE_NATIVE=1` — use the fallback (to compare behaviour, or to rule out the native backend while debugging).
* `ESJSON_REQUIRE_NATIVE=1` — raise `ImportError` at import (with the reason) instead of falling back, for deployments that must not lose the native backend silently.
