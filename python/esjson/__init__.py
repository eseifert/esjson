"""esjson — a fast, memory-safe drop-in replacement for :mod:`json`.

Usage::

    import esjson as json

    json.loads('{"a": [1, 2.5, null]}')
    json.dumps({"a": 1}, indent=2, sort_keys=True)

The API, the output and the exceptions are those of the standard library
(:func:`loads`, :func:`load`, :func:`dumps`, :func:`dump`,
:class:`JSONDecoder`, :class:`JSONEncoder`, :class:`JSONDecodeError`). The
work is done by a Rust core (``libesjson``) loaded with :mod:`ctypes`.
Calls whose behaviour depends on user code (custom ``cls`` overriding
``iterencode``/``raw_decode``/``scan_once``) and inputs that need the
reference implementation (UTF-16/32 bytes, invalid UTF-8) are delegated to
the standard library, so behaviour is identical in every case.

Without the native backend (other interpreters, subinterpreters, a library
that cannot be loaded, or ``ESJSON_DISABLE_NATIVE=1``) every function is the
standard library's; :data:`NATIVE` and :data:`NATIVE_ERROR` tell which mode
is in use and why (docs/compatibility.md).

Extensions (not part of the :mod:`json` API, so not in ``__all__``):
:func:`dumpb` (``dumps`` as UTF-8 ``bytes``; lone surrogates, possible with
``ensure_ascii=False``, as their ``surrogatepass`` bytes), :func:`get_max_depth` /
:func:`set_max_depth`, :func:`get_key_cache` / :func:`set_key_cache`,
:func:`patch_stdlib`, :data:`NATIVE` and :data:`NATIVE_ERROR`.

Differences from :mod:`json` in native mode (both deliberate, for safety):

* Nesting deeper than :func:`get_max_depth` (default 1024) raises
  :class:`RecursionError` instead of depending on the C stack.
* :func:`dump` writes pieces of at least 64 KiB (each ending after a complete
  value) instead of one per token; together they are :func:`json.dump`'s
  text, and after an error a prefix of it has been written.
"""

from __future__ import annotations

import json as _json
import sys as _sys

from . import _native

__all__ = ["dump", "dumps", "load", "loads", "JSONDecoder", "JSONDecodeError", "JSONEncoder"]
__version__ = "0.3.0"

JSONDecodeError = _json.JSONDecodeError
detect_encoding = _json.detect_encoding
# Aliases so that ``esjson.decoder.JSONDecodeError`` etc. keep working.
decoder = _json.decoder
encoder = _json.encoder
scanner = _json.scanner

#: True when the native backend is in use; False: every function behaves
#: exactly like the standard library's (see docs/compatibility.md).
NATIVE = _native.available
#: Why the native backend is not in use (``None`` when it is).
NATIVE_ERROR = None if NATIVE else str(_native.load_error)

_Signal = _native.Signal
if NATIVE:
    _f = _native.funcs
    _c_loads_default, _c_loads, _c_raw_decode = _f["loads_default"], _f["loads"], _f["raw_decode"]
    _c_dumps_default, _c_dumps = _f["dumps_default"], _f["dumps"]
    del _f
_StdEncoder = _json.JSONEncoder
_StdDecoder = _json.JSONDecoder
_c_scanner_type = getattr(_json.scanner, "c_make_scanner", None)
_default_parse_constant = _json.decoder.JSONDecoder().parse_constant
#: The installed stdlib supports ``array_hook`` (CPython >= 3.15).
_HAS_ARRAY_HOOK = "array_hook" in (_json.loads.__kwdefaults__ or {})

_MESSAGES = {
    1: "Expecting value",
    2: "Expecting property name enclosed in double quotes",
    3: "Expecting ':' delimiter",
    4: "Expecting ',' delimiter",
    5: "Illegal trailing comma before end of object",
    6: "Illegal trailing comma before end of array",
    7: "Unterminated string starting at",
    8: "Invalid control character at",
    9: "Invalid \\escape",
    10: "Invalid \\uXXXX escape",
    11: "Extra data",
}


def _probe_trailing_comma():
    try:
        _json.loads("[1,]")
    except JSONDecodeError as e:
        return not e.msg.startswith("Illegal trailing comma")
    return False  # pragma: no cover


_LEGACY_TRAILING_COMMA = _probe_trailing_comma()

# dumps flags (must match crates/esjson-capi/src/python/dumps.rs)
_D_ASCII, _D_ALLOW_NAN, _D_SORT_KEYS, _D_SKIPKEYS, _D_CHECK_CIRCULAR, _D_BYTES = 1, 2, 4, 8, 16, 32
_L_STRICT = 1


_max_depth = 1024  # the limit while the native backend is not in use


def get_max_depth() -> int:
    """Maximum nesting depth accepted by :func:`loads` and :func:`dumps`
    (enforced only by the native backend; see :data:`NATIVE`)."""
    return _native.funcs["get_max_depth"]() if NATIVE else _max_depth


def set_max_depth(depth: int) -> None:
    """Set the maximum nesting depth (process wide, at least 1). Without the
    native backend the value is kept but not enforced: the standard library
    applies its own limits."""
    global _max_depth
    if not isinstance(depth, int) or depth < 1:
        raise ValueError("depth must be a positive int")
    if NATIVE:
        _native.funcs["set_max_depth"](depth)
    else:
        _max_depth = depth


def get_key_cache() -> bool:
    """Whether the process-wide cache of decoded object keys is enabled
    (always False without the native backend, which has no such cache)."""
    return bool(_native.funcs["get_key_cache"]()) if NATIVE else False


def set_key_cache(enabled: bool) -> None:
    """Enable or disable the process-wide cache of decoded object keys.

    The cache (GIL builds only; at most 1024 keys of up to 64 bytes, each hit
    verified by a full comparison) lets documents with recurring keys share
    the key ``str`` objects. Disabling it also empties it; see
    docs/security.md for the trade-offs.
    """
    if NATIVE:
        _native.funcs["set_key_cache"](bool(enabled))


if NATIVE:
    import atexit as _atexit

    # Release the cached key objects while the interpreter is still alive.
    _atexit.register(_native.funcs["clear_key_cache"])


# --------------------------------------------------------------------------
# Decoding
# --------------------------------------------------------------------------

def _as_text(s):
    """The ``doc`` stdlib reports in errors (bytes are decoded first)."""
    if isinstance(s, str):
        return s
    return s.decode(detect_encoding(s), "surrogatepass")


def _decode_error(sig, s):
    code, pos, alt = sig.args
    doc = _as_text(s)
    if code == 100:
        return JSONDecodeError("Unexpected UTF-8 BOM (decode using utf-8-sig)", doc, 0)
    if code == 12:
        return RecursionError(
            f"maximum nesting depth ({get_max_depth()}) exceeded while decoding a JSON document"
        )
    if _LEGACY_TRAILING_COMMA and code in (5, 6):
        msg = _MESSAGES[2] if code == 5 else _MESSAGES[1]
        return JSONDecodeError(msg, doc, alt)
    msg = _MESSAGES.get(code)
    if msg is None:  # pragma: no cover - not produced by the parser
        return ValueError(f"esjson: unexpected status {code}")
    return JSONDecodeError(msg, doc, pos)


def _normalize_input(s):
    """Inputs the native code does not take directly, converted the way
    :func:`json.loads` converts them (raising the same exceptions)."""
    if isinstance(s, str):
        return str.__str__(s)  # str subclass -> exact str
    if not isinstance(s, (bytes, bytearray)):
        raise TypeError(f"the JSON object must be str, bytes or bytearray, not {s.__class__.__name__}")
    return s.decode(detect_encoding(s), "surrogatepass")


def _native_loads(s, flags, hooks):
    try:
        return _c_loads(s, flags, hooks)
    except _Signal as sig:
        if sig.args[0] != 0:
            raise _decode_error(sig, s) from None
    # Fallback: convert like the stdlib, then parse the resulting str.
    text = _normalize_input(s)
    try:
        return _c_loads(text, flags, hooks)
    except _Signal as sig:
        if sig.args[0] == 0:  # pragma: no cover - exact str never falls back
            raise SystemError("esjson: unexpected fallback") from None
        raise _decode_error(sig, text) from None


def _make_hooks(object_hook, object_pairs_hook, parse_float, parse_int, parse_constant, array_hook=None):
    if parse_float is float:
        parse_float = None
    if parse_int is int:
        parse_int = None
    if parse_constant == _default_parse_constant:
        parse_constant = None
    if (object_hook is None and object_pairs_hook is None and parse_float is None and parse_int is None
            and parse_constant is None and array_hook is None):
        return None
    return (object_hook, object_pairs_hook, parse_float, parse_int, parse_constant, array_hook)


def _scanner_config(dec):
    """(flags, hooks) of a decoder whose ``scan_once`` is the stdlib C
    scanner, read from the scanner itself (it snapshots the attributes when
    the decoder is created, so this is exactly what the stdlib would use);
    None if the decoder is customised beyond that."""
    sc = getattr(dec, "scan_once", None)
    if _c_scanner_type is None or type(sc) is not _c_scanner_type:
        return None
    hooks = _make_hooks(sc.object_hook, sc.object_pairs_hook, sc.parse_float, sc.parse_int, sc.parse_constant,
                        getattr(sc, "array_hook", None))
    return (_L_STRICT if sc.strict else 0), hooks


def _fast_decoder_class(cls):
    return (
        isinstance(cls, type)
        and issubclass(cls, _StdDecoder)
        and cls.decode in (_StdDecoder.decode, JSONDecoder.decode)
        and cls.raw_decode in (_StdDecoder.raw_decode, JSONDecoder.raw_decode)
    )


def _loads(s, cls, object_hook, parse_float, parse_int, parse_constant, object_pairs_hook, array_hook, kw):
    """The implementation of :func:`loads` (and :func:`load`), whose public
    signatures follow the running stdlib's (``array_hook`` from CPython 3.15
    on; before, it stays in ``kw`` and the stdlib classes reject it)."""
    if (cls is None and object_hook is None and parse_float is None and parse_int is None
            and parse_constant is None and object_pairs_hook is None and array_hook is None and not kw):
        if NATIVE:
            try:
                return _c_loads_default(s)
            except _Signal as sig:
                if sig.args[0] != 0:
                    raise _decode_error(sig, s) from None
            return _native_loads(_normalize_input(s), _L_STRICT, None)
        return _json.loads(s)

    if NATIVE and cls is None and set(kw) <= {"strict"}:
        hooks = _make_hooks(object_hook, object_pairs_hook, parse_float or float, parse_int or int,
                            parse_constant or _default_parse_constant, array_hook)
        flags = _L_STRICT if kw.get("strict", True) else 0
        return _native_loads(s, flags, hooks)

    # json.loads' own preprocessing, before the decoder class is involved:
    # a BOM in a str is an error, bytes are decoded.
    if isinstance(s, str):
        if s.startswith("\ufeff"):
            raise JSONDecodeError("Unexpected UTF-8 BOM (decode using utf-8-sig)", s, 0)
    else:
        s = _normalize_input(s)
    if cls is None:
        cls = JSONDecoder
    if object_hook is not None:
        kw["object_hook"] = object_hook
    if object_pairs_hook is not None:
        kw["object_pairs_hook"] = object_pairs_hook
    if parse_float is not None:
        kw["parse_float"] = parse_float
    if parse_int is not None:
        kw["parse_int"] = parse_int
    if parse_constant is not None:
        kw["parse_constant"] = parse_constant
    if array_hook is not None:
        kw["array_hook"] = array_hook
    if NATIVE and _fast_decoder_class(cls):
        dec = cls(**kw)
        cfg = _scanner_config(dec)
        if cfg is not None:
            return _native_loads(s, cfg[0], cfg[1])
        return dec.decode(_normalize_input(s))
    return cls(**kw).decode(s)


_LOADS_DOC = """Deserialize ``s`` (a ``str``, ``bytes`` or ``bytearray`` instance
    containing a JSON document) to a Python object. See :func:`json.loads`."""
_LOAD_DOC = """Deserialize ``fp`` (a ``.read()``-supporting file-like object) to a
    Python object. See :func:`json.load`."""

# Two definitions each, so that inspect.signature shows the stdlib's
# parameters (without importing inspect, which would double the import time).
if _HAS_ARRAY_HOOK:

    def loads(s, *, cls=None, object_hook=None, parse_float=None, parse_int=None,
              parse_constant=None, object_pairs_hook=None, array_hook=None, **kw):
        return _loads(s, cls, object_hook, parse_float, parse_int, parse_constant, object_pairs_hook,
                      array_hook, kw)

    def load(fp, *, cls=None, object_hook=None, parse_float=None, parse_int=None,
             parse_constant=None, object_pairs_hook=None, array_hook=None, **kw):
        return _loads(fp.read(), cls, object_hook, parse_float, parse_int, parse_constant, object_pairs_hook,
                      array_hook, kw)

else:

    def loads(s, *, cls=None, object_hook=None, parse_float=None, parse_int=None,
              parse_constant=None, object_pairs_hook=None, **kw):
        return _loads(s, cls, object_hook, parse_float, parse_int, parse_constant, object_pairs_hook, None, kw)

    def load(fp, *, cls=None, object_hook=None, parse_float=None, parse_int=None,
             parse_constant=None, object_pairs_hook=None, **kw):
        return _loads(fp.read(), cls, object_hook, parse_float, parse_int, parse_constant, object_pairs_hook,
                      None, kw)


loads.__doc__, load.__doc__ = _LOADS_DOC, _LOAD_DOC


class JSONDecoder(_StdDecoder):
    """:class:`json.JSONDecoder` with native ``decode``/``raw_decode``."""

    def decode(self, s, _w=_json.decoder.WHITESPACE.match):
        if NATIVE and type(s) is str and type(self).raw_decode in (_StdDecoder.raw_decode, JSONDecoder.raw_decode):
            cfg = _scanner_config(self)
            if cfg is not None:
                return _native_loads(s, cfg[0], cfg[1])
        return super().decode(s, _w)

    def raw_decode(self, s, idx=0):
        if NATIVE and type(s) is str and type(idx) is int and 0 <= idx:
            cfg = _scanner_config(self)
            if cfg is not None:
                if idx >= len(s):
                    raise JSONDecodeError("Expecting value", s, idx) from None
                try:
                    return _c_raw_decode(s, idx, cfg[0], cfg[1])
                except _Signal as sig:
                    if sig.args[0] != 0:
                        raise _decode_error(sig, s) from None
        return super().raw_decode(s, idx)


# --------------------------------------------------------------------------
# Encoding
# --------------------------------------------------------------------------

def _encode(obj, skipkeys, ensure_ascii, check_circular, allow_nan, indent,
            item_separator, key_separator, default, sort_keys, as_bytes=False, fp=None):
    """Native encoding with explicit encoder settings, or None when a
    setting has a type the native code does not take (the caller then uses
    the stdlib, which raises the appropriate error or handles it). With
    ``fp``, the document is written to ``fp.write`` in pieces of at least
    64 KiB and the result is True."""
    if indent is not None and not isinstance(indent, str):
        if not isinstance(indent, int):
            return None
        indent = " " * indent
    if not isinstance(item_separator, str) or not isinstance(key_separator, str):
        return None
    flags = (
        (_D_ASCII if ensure_ascii else 0)
        | (_D_ALLOW_NAN if allow_nan else 0)
        | (_D_SORT_KEYS if sort_keys else 0)
        | (_D_SKIPKEYS if skipkeys else 0)
        | (_D_CHECK_CIRCULAR if check_circular else 0)
        | (_D_BYTES if as_bytes else 0)
    )
    return _c_dumps(obj, (flags, indent, item_separator, key_separator, default, fp))


def _encode_with(enc, obj, as_bytes=False, fp=None):
    return _encode(obj, enc.skipkeys, enc.ensure_ascii, enc.check_circular, enc.allow_nan, enc.indent,
                   enc.item_separator, enc.key_separator, enc.default, enc.sort_keys, as_bytes, fp)


def _fast_encoder_class(cls):
    return (
        isinstance(cls, type)
        and issubclass(cls, _StdEncoder)
        and cls.encode in (_StdEncoder.encode, JSONEncoder.encode)
        and cls.iterencode is _StdEncoder.iterencode
    )


class JSONEncoder(_StdEncoder):
    """:class:`json.JSONEncoder` with a native ``encode``."""

    def encode(self, o):
        if NATIVE and type(self).iterencode is _StdEncoder.iterencode:
            r = _encode_with(self, o)
            if r is not None:
                return r
        return super().encode(o)


def dumps(obj, *, skipkeys=False, ensure_ascii=True, check_circular=True,
          allow_nan=True, cls=None, indent=None, separators=None,
          default=None, sort_keys=False, **kw):
    """Serialize ``obj`` to a JSON formatted ``str``. See :func:`json.dumps`."""
    if NATIVE and cls is None and not kw:
        if (not skipkeys and ensure_ascii and check_circular and allow_nan and indent is None
                and separators is None and default is None and not sort_keys):
            return _c_dumps_default(obj)
        if separators is not None:
            item_separator, key_separator = separators
        elif indent is not None:
            item_separator, key_separator = ",", ": "
        else:
            item_separator, key_separator = ", ", ": "
        r = _encode(obj, skipkeys, ensure_ascii, check_circular, allow_nan, indent,
                    item_separator, key_separator, default, sort_keys)
        if r is not None:
            return r
    if cls is None:
        cls = JSONEncoder
    enc = cls(skipkeys=skipkeys, ensure_ascii=ensure_ascii, check_circular=check_circular,
              allow_nan=allow_nan, indent=indent, separators=separators, default=default,
              sort_keys=sort_keys, **kw)
    if NATIVE and _fast_encoder_class(cls):
        r = _encode_with(enc, obj)
        if r is not None:
            return r
    return enc.encode(obj)


def dump(obj, fp, *, skipkeys=False, ensure_ascii=True, check_circular=True,
         allow_nan=True, cls=None, indent=None, separators=None,
         default=None, sort_keys=False, **kw):
    """Serialize ``obj`` as a JSON formatted stream to ``fp`` (a
    ``.write()``-supporting file-like object). See :func:`json.dump`.

    The text goes to ``fp.write`` in pieces of at least 64 KiB (the last one
    may be smaller), each ending after a complete value; together they are
    exactly what :func:`json.dump` writes. If encoding fails, the pieces
    written so far are a prefix of what :func:`json.dump` would have
    written (docs/compatibility.md)."""
    if cls is None:
        if NATIVE and not kw:
            if separators is not None:
                item_separator, key_separator = separators
            elif indent is not None:
                item_separator, key_separator = ",", ": "
            else:
                item_separator, key_separator = ", ", ": "
            if _encode(obj, skipkeys, ensure_ascii, check_circular, allow_nan, indent, item_separator,
                       key_separator, default, sort_keys, fp=fp) is not None:
                return
        cls = JSONEncoder
    enc = cls(skipkeys=skipkeys, ensure_ascii=ensure_ascii, check_circular=check_circular,
              allow_nan=allow_nan, indent=indent, separators=separators, default=default,
              sort_keys=sort_keys, **kw)
    if NATIVE and _fast_encoder_class(cls) and _encode_with(enc, obj, fp=fp) is not None:
        return
    # Like json.dump: chunk by chunk from iterencode (without the native
    # backend, for options the native code does not take, or for encoder
    # classes that need the reference implementation).
    for chunk in enc.iterencode(obj):
        fp.write(chunk)


# --------------------------------------------------------------------------
# Extensions (not part of the json API)
# --------------------------------------------------------------------------

def dumpb(obj, *, skipkeys=False, ensure_ascii=True, check_circular=True,
          allow_nan=True, indent=None, separators=None, default=None, sort_keys=False):
    """Return ``dumps(obj, **options).encode("utf-8", "surrogatepass")``
    without building the ``str`` first: the options of :func:`dumps` without
    ``cls``, the same exceptions (docs/compatibility.md#dumpb). ASCII with
    the default ``ensure_ascii=True``; with ``ensure_ascii=False``, a lone
    surrogate becomes its three-byte sequence, which is not valid UTF-8 but
    which :func:`json.loads` reads back."""
    if NATIVE:
        if separators is not None:
            item_separator, key_separator = separators
        elif indent is not None:
            item_separator, key_separator = ",", ": "
        else:
            item_separator, key_separator = ", ", ": "
        r = _encode(obj, skipkeys, ensure_ascii, check_circular, allow_nan, indent,
                    item_separator, key_separator, default, sort_keys, as_bytes=True)
        if r is not None:
            return r
    return dumps(obj, skipkeys=skipkeys, ensure_ascii=ensure_ascii, check_circular=check_circular,
                 allow_nan=allow_nan, indent=indent, separators=separators, default=default,
                 sort_keys=sort_keys).encode("utf-8", "surrogatepass")


if NATIVE:
    # The public loads/dumps/dumpb are native builtins that handle common
    # calls directly and forward everything else to the Python
    # implementations above (which stay available for that purpose).
    _native.fallback_loads, _native.fallback_dumps, _native.fallback_dumpb = loads, dumps, dumpb
    loads, dumps, dumpb = _native.funcs["entry_points"](_native)


def patch_stdlib() -> None:
    """Make the standard :mod:`json` module use esjson for ``loads``,
    ``load``, ``dumps`` and ``dump`` (affects every library in the process).
    """
    _json.loads, _json.load, _json.dumps, _json.dump = loads, load, dumps, dump
