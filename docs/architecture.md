# Architecture

```mermaid
flowchart TB
    nUser["Python code: import esjson as json"]
    subgraph gPkg ["Python package (python/esjson)"]
        nInit["<b>__init__.py</b><br/>stdlib-compatible API: loads, dumps, load, dump,<br/>JSONDecoder, JSONEncoder, argument handling,<br/>delegation for custom classes, JSONDecodeError"]
        nNative["<b>_native.py</b><br/>ctypes bootstrap: finds libesjson, collects the<br/>C-API function table, probes the installed<br/>stdlib and object layouts, installs everything"]
    end
    subgraph gLib ["libesjson (crates/esjson-capi, Rust cdylib)"]
        nCApi["<b>src/lib.rs</b><br/>public C API (esjson.h):<br/>DOM, serializer, writer"]
        nBridge["<b>src/python/</b><br/>CPython bridge: builds and reads Python objects<br/>through the function table (no libpython link)"]
    end
    subgraph gCore ["esjson-core (crates/esjson-core, Rust, forbid unsafe_code)"]
        nParse["<b>parse.rs</b><br/>iterative parser, generic<br/>over Sink and code unit"]
        nNumber["<b>number.rs</b><br/>Eisel–Lemire parsing,<br/>Żmij formatting"]
        nEscape["<b>escape.rs</b>, <b>utf8.rs</b><br/>stdlib-identical escaping"]
        nScan["<b>scan.rs</b><br/>SWAR scanners"]
        nDom["<b>dom.rs</b>, <b>writer.rs</b><br/>arena DOM, streaming writer"]
    end
    nUser --> nInit
    nNative -- "ctypes, once at import:<br/>C-API function table" --> nBridge
    nBridge -- "builtin functions<br/>(METH_O / FASTCALL)" --> nInit
    nCApi -- "safe Rust calls" --> gCore
    nBridge -- "safe Rust calls" --> gCore
```

## Why ctypes, and how it can still be fast

A conventional extension module is compiled against one CPython version's headers and loaded by the import system. esjson instead ships a plain shared library, `libesjson`, that **does not link against libpython at all**:

1. At import, `_native.py` loads the library with `ctypes.PyDLL` (absolute path inside the package; never a search path) and checks its ABI version.
2. It fills a `#[repr(C)]` table (`RawApi` in `src/python/api.rs`) with the addresses of ~45 stable C-API functions (`PyDict_SetItem`, `PyUnicode_FromStringAndSize`, ...) taken from `ctypes.pythonapi`, plus a few object pointers (`None`, `str`, ...) and small Python helpers.
3. `esjson_py_init` validates the table (size, version, no NULL entries) and publishes it; `esjson_py_functions` then creates ordinary *builtin function objects* (`PyCFunction_NewEx` with `METH_O`/`METH_FASTCALL`).

From then on Python calls esjson exactly like a C extension — through CPython's native calling convention, not through libffi. A ctypes call costs ~550 ns; a builtin function call ~30 ns, which matters for small documents.

The public `esjson.loads`, `esjson.dumps` and `esjson.dumpb` are such builtins themselves (`METH_FASTCALL | METH_KEYWORDS`, `src/python/entry.rs`): they parse the keyword arguments in Rust and handle the common calls without any Python code in between. Anything they do not handle — a custom `cls`, hooks, `strict=`, keyword-passed documents, unusual option types, every error — is forwarded unchanged to the Python implementation in `__init__.py`, so behaviour stays identical to the stdlib.

Consequences:

* **One binary per platform for every CPython version** (3.10–3.15, GIL and free-threaded). Wheels are tagged `py3-none-<platform>`.
* No C compiler or Python headers are needed to build; only `cargo`.
* The C API in `esjson.h` is independent of Python and usable from any language.

## Decoding (`loads`)

`esjson_core::parse` is an **iterative** recursive-descent parser: nesting is kept in an explicit stack, so hostile input can never overflow the native stack; `max_depth` (default 1024) bounds it. The parser is generic over a `Sink` trait; the Python sink (`src/python/loads.rs`) creates objects directly while parsing (no intermediate tree).

The parser is also generic over the input's code unit. `bytes` input is parsed as UTF-8 (`parse`). A `str` is parsed in its own representation (`parse_units`): CPython stores every compact `str` as ASCII/Latin-1 bytes, UCS-2 or UCS-4 units, and esjson reads that storage through the verified layout (see below) instead of encoding the whole document to UTF-8 first. The grammar is all ASCII, so the same code serves every width; error positions are character indices. Without the layout fast paths, a non-ASCII `str` is encoded with `PyUnicode_AsUTF8AndSize` and parsed as UTF-8.

* strings: from UTF-8, `PyUnicode_FromStringAndSize` (CPython validates/decodes; ASCII strings are copied into a new compact `str` directly); strings with lone surrogates (`"\ud800"`) are WTF-8 encoded and decoded with `surrogatepass`, exactly as the stdlib produces them. From code units, `PyUnicode_FromKindAndData`, which picks the narrowest representation; lone surrogates of the input stay as they are and escaped ones are added as code points, never combined with their neighbours (as in the stdlib);
* integers: `PyLong_FromLongLong`, or `PyLong_FromString` for big values — which enforces `sys.get_int_max_str_digits()` like `int()` does;
* floats: the parser collects the significand and exponent while scanning; Clinger's fast path or Eisel–Lemire computes the correctly rounded value without re-parsing (std's algorithm is the fallback for > 19 digits);
* object keys: a key cache (1024 direct-mapped slots, keys up to 64 bytes) reuses `str` objects for repeated keys — like the stdlib's `memo` — and saves allocations and hashing. Keys are looked up by their UTF-8 bytes, also when the input is a `str` (ASCII keys need no conversion). A slot holds the key's length and its first 16 bytes as two machine words (zero-padded), so a hit on a key of up to 16 bytes is a comparison of two words, and longer keys are also compared byte by byte: a hit always requires the full key to be equal. Keys of up to 15 bytes without escapes (nearly all keys) are found by the parser with two 8-byte loads (16 code units for a `str` in Latin-1, UCS-2 or UCS-4, ASCII keys only) and handed to the cache as those words, without a scanning loop or another pass over the key; short string values are scanned the same way. Large documents use a cache that lives for one call; documents up to 64 KiB use a process-wide one on GIL builds, so that many small documents with the same keys (API payloads) share the key objects. The shared cache is only touched while no Python code can run (no hooks, GC paused), is cleared at interpreter exit, ignores entries of an earlier interpreter (generation counter), and can be disabled with `esjson.set_key_cache(False)`;
* short string values: in documents of 4 KiB or more with UTF-8 input, ASCII values of 2 to 32 bytes go through a per-call value cache (direct mapped like the key cache; a slot holds the hash and the object, and a hit compares the bytes with the cached object's own characters), so repeated values (enumerations, language codes, units) share one `str`: in `records.json` 59% of all string values are repeats, and peak memory drops 13%. The stdlib creates a new object for every value; this difference is documented in [compatibility.md](compatibility.md#deliberate-differences);
* references: the values and keys handed from the parser to the sink are owned or *borrowed*. Cache entries and `None`/`True`/`False` are borrowed (no reference count update, which is a call into libpython for esjson): `PyDict_SetItem` takes its own references, so a dict member costs no update of ours, and only list items, which the list steals, get one (when they are pushed). A borrowed value is attached before the next string is parsed, so the value cache can release an entry it evicts at once. A borrowed key is used until its member is inserted, after its value, which may evict it: the key caches keep evicted keys in a per-parse list, released afterwards (if that list cannot grow, the key is not evicted and the new one is not cached); the process-wide key cache stays locked for the whole parse;
* the cyclic GC is paused while a document is built (it can find nothing in a fresh acyclic tree) — only when no user hooks run and the GIL makes the pause invisible to other threads (never on free-threaded builds).

`json.loads` decodes `bytes` input completely before parsing. esjson does not check the UTF-8 of `bytes` input in a separate pass when no hooks are given: outside strings only ASCII is valid JSON, and every string is created by CPython's strict UTF-8 decoder, the ASCII copy (which checks for ASCII) or a key-cache hit (equal to the bytes of an existing `str`), so valid output implies valid input. Only when parsing fails is the whole input validated, so that the stdlib's error wins: invalid UTF-8 goes to the stdlib (its `UnicodeDecodeError`), input with UTF-8 encoded surrogates (which the strict decoder rejects, `surrogatepass` accepts) is parsed again as WTF-8, and only valid input reports the parse error. With hooks the input is validated first, so that no hook runs for input the stdlib rejects. The separate pass took a third of the time for non-ASCII text.

Errors are reported as `(code, char position)` through a private exception; `__init__.py` turns them into `json.JSONDecodeError` with the stdlib's exact message and position. Inputs the native code does not take (UTF-16/32 bytes, invalid UTF-8, `str` subclasses, `bytearray`) are first normalized exactly the way `json.loads` does, so the stdlib's own exceptions surface.

## Encoding (`dumps`)

`src/python/dumps.rs` walks the objects recursively — guarded exactly like CPython's own encoder by `Py_EnterRecursiveCall` (a real C-stack check on 3.14+) and additionally by `max_depth`. It reproduces the C encoder's decisions in the same order: exact types first, then `str`/`int`/`float` subclasses (encoded by value, never via `__repr__`), list/tuple subclasses via `__iter__`, dict subclasses via `items()`, `frozendict` (3.15), otherwise `default()`.

Reference discipline: exact `str`/`int`/`float`/`bool`/`None` children are written from borrowed references (their encoding cannot run Python code, so nothing can mutate the container meanwhile); every other child becomes an owned reference before user code can run (the stdlib fixed the same class of bug in gh-142831).

The common case of `dumps`/`dumpb` — single-line output with separators of one or two bytes, no `sort_keys`, a GIL build with the verified layouts and a stdlib that iterates exact dicts with `PyDict_Next` (3.12+) — takes the lean encoder (`src/python/dumps/lean.rs`). It walks exact lists and dicts with the output position in a local variable, writes empty lists and dicts like scalars, and encodes nested containers from borrowed references, so a container costs little more than its brackets. Nothing it does itself can run Python code; every other step (an item that the general encoder handles, an error or note) first makes all containers being encoded, and the keys that lead to them, owned references (`own_ancestors`), which are released as their containers or members end. After such a step, list sizes and item arrays are read again for every item, and dicts are iterated like `PyDict_Next`, which reads the current table, as in the general encoder (their entries are read in place, see below). From the 8th dict of a call on, the written form of short ASCII keys is cached by object address (128 slots, two possible ones per key; dropped for a while if the keys of a document hardly repeat); an entry counts only until the next step that may run Python code or the next release of a reference by the lean encoder (no object can be freed or made at that address in between). The lean containers are the first entries of the circular-reference markers, so the general encoder, entered from a lean container, sees them as ancestors; containers 32 levels deep or deeper take the general encoder.

`dump()` uses the same encoder with the target file: between the items of lists, tuples and dicts, once at least 64 KiB are buffered, the buffer goes to `fp.write` as a `str` and is reused, so memory stays at about 64 KiB plus the largest single value (11 MB less for `records.json`). `write` is Python code like `default()`: it runs only where no borrowed reference is held, list sizes are read again afterwards, and its exceptions pass through without notes. Containers are checked for emptiness first, as `json.dump`'s encoder does (`if not obj`: an empty subclass is `{}` or `[]` whatever its `items()` or `__iter__` return; `json.dumps`' C encoder no longer does so from CPython 3.14.11). Errors and notes use `json.dump`'s wording, which before CPython 3.12 (non-finite floats) and in 3.14+ notes (the type's `__name__`, non-`str` keys as their JSON text) differs from `json.dumps`'.

Output buffer (`src/python/out.rs`): the encoder starts in the thread's recycled buffer (kept between calls up to 1 MiB), so small outputs cost one short copy into the result and no allocation for the buffer. Once a `dumps`/`dumpb` output passes 64 KiB, it moves into the result object itself — a `bytes` object for `dumpb`, a compact ASCII `str` for `dumps` (only with the verified `str` layout) — which grows by half its size each time through `_PyBytes_Resize`/`PyUnicode_Resize` (a `realloc`) and is shortened to the output's length at the end by setting its length field (verified layouts), so the output is never held twice. The end of the block (at most a third of it, never written, so not resident unless the allocator reused memory) stays allocated with the object: shrinking it with `realloc` let glibc trim its heap after every call, and the next call faulted all of its pages in again. The object stays private until it is returned. A `dumps` output that is not ASCII (`ensure_ascii=False` with non-ASCII text, or a non-ASCII `indent` or separator) is decoded from these bytes into a new `str`, as before; an ASCII one needs no check under `ensure_ascii=True` with ASCII separators. The core's writers append through the `esjson_core::Buf` trait, which both the `Vec` and this buffer implement.

Scalars in a row are written in tight loops for single-line output (`dumps`/`dumpb`): the items of an exact list with at least four items from its start until the first item of another kind, and dict members with a short ASCII key and such a value. `None`, `True`, `False`, exact ints read in place, finite exact floats and short ASCII strings are formatted into a zeroed window of the output buffer's spare capacity at a position kept in a local variable, and the buffer's length is set when the run ends: updating the `Vec`'s length for every write costs a store and a load through memory per write, and these chain from item to item. Other scalars that run no Python code (big ints, other strings) take the general steps within the run; anything else ends it. The windows are reserved and zeroed before they are written, and the length only ever covers written bytes.

Strings are escaped by `esjson_core::escape` (word-at-a-time scanning; long runs of escapes such as CJK text under `ensure_ascii=True` are handled in a tight loop). Floats use Żmij (V. Zverovich, 2025; a variant of R. Giulietti's Schubfach, ported from its reference implementation, MIT license): it yields the shortest digits that round-trip, closest to the exact value — the same digits as CPython's `repr` — as an integer and an exponent, with one 64×128-bit product (Schubfach needs three) that gives the shorter candidate and, from its fraction, the rounded extra digit. For a normal non-integer double the digits are then always 16 or 17 (with zeros at the end); fixed notation is written from registers: the first digit, and the other 16 as one 128-bit word into which the decimal point is inserted with a mask and a shift. Tests compare the digits with Ryu and with Schubfach (the previous implementation, kept as a test reference: equal on ten billion random doubles), and the float fuzz target with the standard library.

## Fast paths: verified object layouts

Calling a C-API function for every list item, number and string costs more than the work itself on small values. C extensions avoid that by reading a few object fields directly through CPython's headers; esjson, which has no headers, does the same with offsets that `_native.py` derives from the running interpreter's version and **verifies on sample objects at import** (`_probe_layout`):

| fast path | fields | used for |
|---|---|---|
| list | `ob_size`, `ob_item` | iterating exact lists in `dumps` (GIL builds), filling new lists in `loads` |
| tuple | `ob_size`, inline items (`ob_hash` precedes them since 3.14) | iterating exact tuples |
| float | `ob_fval` | encoding exact floats |
| str | length, the `compact`/`ascii`/`kind` state bits, inline data (ASCII, Latin-1, UCS-2, UCS-4) | parsing `str` documents and encoding strings straight from their storage (no UTF-8 copy is created or cached in the object) and creating new ASCII strings (`PyUnicode_New` + copy) |
| int | up to two 30-bit digits after `lv_tag` (3.12+) or the signed `ob_size` (before) | encoding exact ints below 2⁶⁰ in magnitude |
| bytes | `ob_size` | shortening the result of `dumpb` to its length in place (and the str's length for `dumps`) |
| dict | `ma_used`, `ma_keys`, `ma_values`; of the keys object `dk_log2_index_bytes`, `dk_kind`, `dk_nentries` and the entries after the index table (GIL builds of 3.12+, the same layout up to 3.15) | iterating the combined tables of exact dicts in the lean encoder like `_PyDict_Next` (split tables and unknown kinds use `PyDict_Next`) |

Only the layout expected for the running version is checked (no probing beyond object bounds); a fast path whose layout does not verify on every sample stays disabled and the C-API function is used. Reads only happen on objects of a checked exact type; the only writes fill a list that was just created and is not yet visible to anyone, and set the length (and terminating NUL) of a `dumps`/`dumpb` result before it is returned. On free-threaded builds, lists are still read through `PyList_GetItemRef` (other threads may resize them), and dicts are never read in place. A dict's table is read once per dict, and again after every step of the lean encoder that may have run Python code (which may have changed or replaced it). `ESJSON_NO_FASTPATH=1` (ignored under `-E`/`-I`) disables all fast paths; CI runs the test-suite both ways.

## Matching the installed stdlib

Behaviour of the stdlib `json` changes between versions *and patch releases*. Instead of hard-coding version checks, `_native.py` and `__init__.py` probe the installed stdlib at import time:

| probe | behaviour |
|---|---|
| exception notes on errors | 3.14+: `when serializing list item 0` notes |
| `{}` for empty dict subclasses | empty-dict shortcut before/after gh-110941 |
| exact dicts via `items()` snapshot | < 3.12; `PyDict_Next` afterwards |
| trailing-comma messages | 3.13+: `Illegal trailing comma ...` |
| `array_hook` / `frozendict` | 3.15+ |

## Free-threaded CPython (3.13t+)

* `loads` reads only immutable inputs (`str`, `bytes`; `bytearray` is copied first) and builds private objects; the key cache is per call (the process-wide cache is not used without a GIL).
* `dumps` iterates lists with `PyList_GetItemRef` (atomic strong references, size re-read every step) and dicts inside `PyCriticalSection_Begin/End` (CPython's per-object lock), so concurrent mutation by other threads cannot cause use-after-free.
* esjson is not an extension module, so importing it never re-enables the GIL.

The experimental JIT only affects Python bytecode; esjson needs nothing special for it.

## Subinterpreters

Not supported: the function table and helper objects are process-wide. Use esjson from the main interpreter.
