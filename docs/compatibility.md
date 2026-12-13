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

## What is identical

Verified by the differential test-suite (`tests/python`) on every version above, against the stdlib of the interpreter running the tests:

* `loads`/`load`: accepted syntax, `NaN`/`Infinity`, big integers (and the `int_max_str_digits` limit), floats (correctly rounded), escapes and lone surrogates, duplicate keys (last wins), `str`/`bytes`/`bytearray` input incl. UTF-8 BOM and UTF-16/32 detection, `strict=False`, all hooks (`object_hook`, `object_pairs_hook`, `parse_float`, `parse_int`, `parse_constant`, `array_hook`), `cls=`, `JSONDecoder.decode`/`raw_decode`, error messages and positions (`msg`, `pos`, `lineno`, `colno`).
* `dumps`/`dump`: byte-identical output for every combination of `skipkeys`, `ensure_ascii`, `check_circular`, `allow_nan`, `indent` (int or str), `separators`, `default` and `sort_keys`; float `repr`; subclasses of `str`/`int`/`float` (enums included, encoded by value), `list`/`tuple` subclasses (iterated via `__iter__`), `dict` subclasses (via `items()`), non-str keys, circular-reference detection, the exceptions and their messages, and `__notes__` on 3.14+.
* `cls=` with a `JSONEncoder` subclass that overrides `default` (or sets options in `__init__`) runs natively; subclasses that override `encode`/`iterencode`, and decoders that override `decode`/`raw_decode` or `scan_once`, are delegated to the stdlib implementation unchanged.

In addition, CPython's own `test_json` suite passes with esjson in place of the C implementation on every version above, including the free-threaded builds; run it with `python tests/cpython/run_test_json.py` (it downloads the suite for the running interpreter's version).

You can check the matrix against other libraries yourself with `python bench/compat_matrix.py`.

## Deliberate differences

| | stdlib `json` | esjson |
|---|---|---|
| nesting depth | limited by the C stack / recursion limit (varies) | `RecursionError` beyond `esjson.get_max_depth()` (1024 by default; `esjson.set_max_depth(n)` to change) |
| `dump(obj, fp)` | many `fp.write()` calls, partial output on error | one `fp.write()` call with the whole document, nothing written on error |
| `RecursionError` message for too deep input | version dependent ("maximum recursion depth exceeded …" or "Stack overflow …") | names the esjson limit |

## Extensions

Not part of the `json` API, available as `esjson.<name>`:

* `dumpb(obj, **options) -> bytes` — like `dumps` but returns UTF-8 `bytes` (saves building the `str`).
* `get_max_depth()`, `set_max_depth(n)` — the nesting limit.
* `patch_stdlib()` — replace `json.loads/load/dumps/dump` process-wide, for libraries that `import json` themselves.
* `NATIVE` — `True` when the Rust backend is active.
