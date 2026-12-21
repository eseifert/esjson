"""ctypes binding to ``libesjson``.

The shared library does not link against libpython. Instead, this module
hands it a table with the addresses of the CPython C-API functions it needs
(taken from :data:`ctypes.pythonapi`) and a few object pointers. All entry
points are called through :class:`ctypes.PyDLL`, i.e. with the GIL held,
and use ``py_object`` arguments/results, so no data is copied in Python.

If the library cannot be found or fails its self-checks, :data:`available`
is false and :mod:`esjson` transparently uses the standard library.
"""

from __future__ import annotations

import ctypes
import json as _json
import os
import sys
import sysconfig
from ctypes import c_int, c_size_t, c_ssize_t, c_uint32, c_void_p, py_object

__all__ = ["available", "load_error", "Signal"]

ABI_VERSION = 12
FLAG_FREE_THREADED = 1
FLAG_ADD_NOTES = 2
FLAG_EMPTY_DICT_SHORTCUT = 4
FLAG_DICT_ITEMS_SNAPSHOT = 8
FLAG_ARRAY_HOOK = 16


class Signal(Exception):
    """Private: raised by the native code to hand control back to Python.

    ``args`` is ``(code, char_pos, alt_char_pos)``; code 0 means "use the
    reference implementation", 100 "UTF-8 BOM", others are parse errors.
    """


# --------------------------------------------------------------------------
# Helpers called from native code
# --------------------------------------------------------------------------

class _NullWriter:
    def write(self, s):
        pass


def _raise(code, obj):
    """Raise the exact stdlib exception for an encoder error ``code``."""
    if code == 1:  # bad key type: let the stdlib format its exact message
        _json.dumps({obj: None})
        raise TypeError(f"keys must be str, int, float, bool or None, not {type(obj).__name__}")
    if code == 2:
        raise ValueError("Circular reference detected")
    if code == 3:  # non-finite float with allow_nan=False
        _json.dumps(obj, allow_nan=False)
        raise ValueError("Out of range float values are not JSON compliant: " + repr(obj))
    if code == 4:
        raise ValueError("items must return 2-tuples")
    if code == 5:
        raise RecursionError("maximum recursion depth exceeded while encoding a JSON object")
    if code == 9:  # bad key in dump(): json.dump's encoder names the type differently
        _json.dump({obj: None}, _NullWriter())
        raise TypeError(f"keys must be str, int, float, bool or None, not {type(obj).__name__}")
    if code == 8:  # the same in dump(): json.dump's encoder words it differently before 3.12
        _json.dump(obj, _NullWriter(), allow_nan=False)
        raise ValueError("Out of range float values are not JSON compliant: " + repr(obj))
    raise SystemError("esjson: internal error (please report this bug)")


def _type_name(tp):
    name = getattr(tp, "__fully_qualified_name__", None)
    if name is None:
        mod = getattr(tp, "__module__", "builtins")
        name = tp.__qualname__ if mod in ("builtins", "__main__") else f"{mod}.{tp.__qualname__}"
    return name


def _dump_key(key):
    """A dict key as json.dump's encoder (the pure-Python one) names it in
    notes: converted to its JSON text first, unlike json.dumps' C encoder."""
    if isinstance(key, str):
        return key
    if isinstance(key, float):
        if key != key:
            return "NaN"
        if key in (float("inf"), float("-inf")):
            return "Infinity" if key > 0 else "-Infinity"
        return float.__repr__(key)
    if key is True:
        return "true"
    if key is False:
        return "false"
    if key is None:
        return "null"
    if isinstance(key, int):
        return int.__repr__(key)
    return key


def _note(exc, kind, container, key):
    """Add a CPython 3.14 style note to ``exc``: kinds 0-2 as json.dumps' C
    encoder writes them, 3-5 as json.dump's pure-Python encoder does (the
    type's ``__name__``, the key converted to a string)."""
    if kind >= 3:
        kind -= 3
        name = type(container).__name__
        if kind == 1:
            key = _dump_key(key)
    else:
        name = _type_name(type(container))
    if kind == 0:
        exc.add_note(f"when serializing {name} item {key}")
    elif kind == 1:
        exc.add_note(f"when serializing {name} item {key!r}")
    else:
        exc.add_note(f"when serializing {name} object")


_default_default = _json.JSONEncoder().default

# --------------------------------------------------------------------------
# Function table
# --------------------------------------------------------------------------

_FUNCS = [
    ("incref", "Py_IncRef"),
    ("decref", "Py_DecRef"),
    ("err_occurred", "PyErr_Occurred"),
    ("err_set_object", "PyErr_SetObject"),
    ("err_clear", "PyErr_Clear"),
    ("unicode_from_string_and_size", "PyUnicode_FromStringAndSize"),
    ("unicode_decode_utf8", "PyUnicode_DecodeUTF8"),
    ("unicode_from_kind_and_data", "PyUnicode_FromKindAndData"),
    ("unicode_as_utf8_and_size", "PyUnicode_AsUTF8AndSize"),
    ("unicode_as_encoded_string", "PyUnicode_AsEncodedString"),
    ("bytes_from_string_and_size", "PyBytes_FromStringAndSize"),
    ("bytes_as_string", "PyBytes_AsString"),
    ("bytes_size", "PyBytes_Size"),
    ("long_from_long_long", "PyLong_FromLongLong"),
    ("long_from_string", "PyLong_FromString"),
    ("long_as_long_long_and_overflow", "PyLong_AsLongLongAndOverflow"),
    ("number_index", "PyNumber_Index"),
    ("object_str", "PyObject_Str"),
    ("float_from_double", "PyFloat_FromDouble"),
    ("float_as_double", "PyFloat_AsDouble"),
    ("list_new", "PyList_New"),
    ("list_append", "PyList_Append"),
    ("list_size", "PyList_Size"),
    ("list_get_item", "PyList_GetItem"),
    ("list_set_item", "PyList_SetItem"),
    ("list_sort", "PyList_Sort"),
    ("tuple_new", "PyTuple_New"),
    ("tuple_set_item", "PyTuple_SetItem"),
    ("tuple_size", "PyTuple_Size"),
    ("tuple_get_item", "PyTuple_GetItem"),
    ("dict_new", "PyDict_New"),
    ("dict_set_item", "PyDict_SetItem"),
    ("dict_next", "PyDict_Next"),
    ("dict_size", "PyDict_Size"),
    ("mapping_items", "PyMapping_Items"),
    ("sequence_list", "PySequence_List"),
    ("object_call_object", "PyObject_CallObject"),
    ("type_get_flags", "PyType_GetFlags"),
    ("type_is_subtype", "PyType_IsSubtype"),
    ("cfunction_new_ex", "PyCFunction_NewEx"),
    ("enter_recursive_call", "Py_EnterRecursiveCall"),
    ("leave_recursive_call", "Py_LeaveRecursiveCall"),
    ("gc_disable", "PyGC_Disable"),
    ("gc_enable", "PyGC_Enable"),
    ("object_call", "PyObject_Call"),
    ("object_is_true", "PyObject_IsTrue"),
    ("err_exception_matches", "PyErr_ExceptionMatches"),
    ("unicode_from_string", "PyUnicode_FromString"),
    ("object_get_attr_string", "PyObject_GetAttrString"),
    ("err_no_memory", "PyErr_NoMemory"),
]

_OBJECTS = [
    "none", "true_", "false_", "str_type", "bytes_type", "int_type", "float_type",
    "list_type", "tuple_type", "dict_type", "signal_type", "raise_fn", "note_fn", "default_fn",
]


_LAYOUT_OFFSETS = ["var_size", "list_items", "tuple_items", "float_value", "str_length", "str_state",
                   "str_ascii_data", "int_tag", "int_digit", "str_compact_data", "dict_used", "dict_keys",
                   "dict_values", "dk_log2_index_bytes", "dk_kind", "dk_nentries", "dk_indices"]


class _RawApi(ctypes.Structure):
    _fields_ = (
        [("struct_size", c_size_t), ("abi_version", c_uint32), ("flags", c_uint32), ("ob_type_offset", c_ssize_t)]
        + [(name, c_void_p) for name in _OBJECTS]
        + [("err_get_raised", c_void_p), ("err_set_raised", c_void_p), ("list_get_item_ref", c_void_p),
           ("frozendict_type", c_void_p), ("cs_begin", c_void_p), ("cs_end", c_void_p),
           ("unicode_new", c_void_p), ("layout_flags", c_uint32), ("str_ascii_mask", c_uint32),
           ("str_compact_mask", c_uint32), ("str_kind1_mask", c_uint32), ("str_kind2_mask", c_uint32),
           ("str_kind4_mask", c_uint32)]
        + [(name, c_ssize_t) for name in _LAYOUT_OFFSETS]
        + [("bytes_resize", c_void_p), ("unicode_resize", c_void_p)]
        + [(field, c_void_p) for field, _ in _FUNCS]
    )


class _ProbeDict(dict):
    def items(self):
        return [("k", 1)]


def _probe_stdlib():
    """Detect version-specific behaviour of the installed stdlib encoder so
    that esjson reproduces it exactly (it changes between patch releases)."""
    flags = 0
    try:
        _json.dumps([object()])
    except TypeError as e:
        if getattr(e, "__notes__", None):
            flags |= FLAG_ADD_NOTES
    if _json.dumps(_ProbeDict()) == "{}":
        flags |= FLAG_EMPTY_DICT_SHORTCUT
    probe = {"a": object(), "b": 0}

    def grow(_):
        probe["c"] = 0  # visible to PyDict_Next, not to an items() snapshot
        return None

    if '"c"' not in _json.dumps(probe, default=grow):
        flags |= FLAG_DICT_ITEMS_SNAPSHOT
    if "array_hook" in (_json.loads.__kwdefaults__ or {}):
        flags |= FLAG_ARRAY_HOOK
    return flags


def _func_addr(name):
    fn = getattr(ctypes.pythonapi, name, None)
    return None if fn is None else ctypes.cast(fn, c_void_p).value


def _ob_type_offset():
    """Locate ``ob_type`` in the object header of this interpreter build,
    verified on several (large) objects so that the probe reads stay in
    bounds."""
    samples = [list(range(8)), {"a": 1}, "x" * 200, 2**300, b"y" * 200, (1, 2, 3, 4, 5, 6, 7), 1.5j]
    found = []
    for off in range(0, 64, ctypes.sizeof(c_void_p)):
        if all(c_void_p.from_address(id(o) + off).value == id(type(o)) for o in samples):
            found.append(off)
    return found[0] if len(found) == 1 else None


# Fast-path layout flags (must match crates/esjson-capi/src/python/api.rs)
LAYOUT_LIST = 1      # PyListObject: ob_size, ob_item
LAYOUT_TUPLE = 2     # PyTupleObject: inline ob_item
LAYOUT_FLOAT = 4     # PyFloatObject: ob_fval
LAYOUT_STR = 8       # compact ASCII str: length, state bits, inline data
LAYOUT_INT = 16      # int value of up to two 30-bit digits
LAYOUT_INT_TAG = 32  # int uses lv_tag (3.12+) instead of a signed ob_size
LAYOUT_STR_KINDS = 64  # compact non-ASCII str: kind bits, inline UCS1/UCS2/UCS4 data
LAYOUT_BYTES = 128   # PyBytesObject: ob_size (the result of dumpb is sized in place)
LAYOUT_DICT = 256    # PyDictObject (GIL builds, 3.12+): ma_used, entries of combined tables


def _probe_layout(ob_type_offset):
    """Locate and verify the object fields used by the fast paths.

    Only the layout expected for the running CPython version is checked (no
    probing beyond object bounds); every fast path whose layout does not
    verify on all samples is left disabled, and the C-API functions are used
    instead. Returns a dict of offsets plus the LAYOUT_* flags.
    """
    P = ctypes.sizeof(c_void_p)
    rd_ptr = lambda addr: c_void_p.from_address(addr).value or 0  # noqa: E731
    rd_ssize = lambda addr: c_ssize_t.from_address(addr).value  # noqa: E731
    rd_u32 = lambda addr: ctypes.c_uint32.from_address(addr).value  # noqa: E731
    out = {"flags": 0, "var_size": 0, "list_items": 0, "tuple_items": 0, "float_value": 0, "str_length": 0,
           "str_state": 0, "str_ascii_mask": 0, "str_compact_mask": 0, "str_ascii_data": 0, "int_tag": 0,
           "int_digit": 0, "str_compact_data": 0, "str_kind1_mask": 0, "str_kind2_mask": 0, "str_kind4_mask": 0,
           "dict_used": 0, "dict_keys": 0, "dict_values": 0, "dk_log2_index_bytes": 0, "dk_kind": 0,
           "dk_nentries": 0, "dk_indices": 0}
    size_off = ob_type_offset + P
    out["var_size"] = size_off

    def check(fn):
        try:
            return bool(fn())
        except Exception:  # noqa: BLE001
            return False

    lists = [[object(), object(), object()], list(range(1000, 1040)), ["a", None, 1.5], [None]]
    if check(lambda: all(rd_ssize(id(lst) + size_off) == len(lst) for lst in lists + [[]])
             and all(all(rd_ptr(rd_ptr(id(lst) + size_off + P) + i * P) == id(x) for i, x in enumerate(lst))
                     for lst in lists)):
        out["list_items"] = size_off + P
        out["flags"] |= LAYOUT_LIST

    tuples = [(object(), object()), tuple(object() for _ in range(9)), ("x", 2, None), (1,)]
    t_items = size_off + (2 * P if sys.version_info >= (3, 14) else P)  # 3.14 added ob_hash
    if check(lambda: all(rd_ssize(id(t) + size_off) == len(t) for t in tuples)
             and all(all(rd_ptr(id(t) + t_items + i * P) == id(x) for i, x in enumerate(t)) for t in tuples)):
        out["tuple_items"] = t_items
        out["flags"] |= LAYOUT_TUPLE

    blobs = [b"", b"x", b"abc" * 100, bytes(range(256)), b"\0" * 4097]
    if check(lambda: all(rd_ssize(id(b) + size_off) == len(b) for b in blobs)):
        out["flags"] |= LAYOUT_BYTES

    floats = [0.0, -0.0, 1.5, -2.25e300, 5e-324, float("inf"), 1 / 3]
    if check(lambda: all(ctypes.c_double.from_address(id(f) + size_off).value.hex() == f.hex() for f in floats)):
        out["float_value"] = size_off
        out["flags"] |= LAYOUT_FLOAT

    # str: length, hash, state (4 bytes); data of compact ASCII strings
    # follows the header (3.10/3.11 have an extra wstr pointer).
    state_off = size_off + 2 * P
    data_off = state_off + 4
    data_off = (data_off + P - 1) // P * P + (P if sys.version_info < (3, 12) else 0)
    ascii = ["".join(["ab", "cd", str(i)]) * (i + 1) for i in range(12)] + ["".join(["x", "y"])]
    other = ["".join(["\u00e9", str(i)]) * (i + 1) for i in range(4)] + ["".join(["\u20ac", "x"]),
                                                                       "".join(["\U0001F600", "y"])]

    def str_layout():
        if not all(rd_ssize(id(t) + size_off) == len(t) for t in ascii + other):
            return False
        # The state bitfield is one 32-bit word, except on free-threaded MSVC
        # builds: there `interned` is an unsigned char and MSVC starts the
        # following unsigned-int bitfields in the next word.
        for st_off in (state_off, state_off + 4):
            if all(st_off + 4 <= sys.getsizeof(t) for t in ascii + other) and str_state(st_off):
                return True
        return False

    # The flags (interned, kind, compact, ascii, and ready or
    # statically_allocated) are the state word's low eight bits, or the low
    # 16 on free-threaded builds, where `interned` is a byte of its own; the
    # rest is padding that CPython leaves uninitialized.
    flag_bits = 0xFFFF if sysconfig.get_config_var("Py_GIL_DISABLED") else 0xFF

    def str_state(st_off):
        states_a = [rd_u32(id(t) + st_off) & flag_bits for t in ascii]
        states_o = [rd_u32(id(t) + st_off) & flag_bits for t in other]
        all_and = and_a = 0xFFFFFFFF
        or_o = 0
        for st in states_a + states_o:
            all_and &= st
        for st in states_a:
            and_a &= st
        for st in states_o:
            or_o |= st
        # Bits set in every sample: `compact` (plus `ready` before 3.12). They
        # are all required; requiring one too many only disables fast paths.
        compact = all_and
        ascii_bit = and_a & ~or_o
        if not 1 <= bin(compact).count("1") <= 2 or bin(ascii_bit).count("1") != 1:
            return False
        for t in ascii:
            raw = ctypes.string_at(id(t) + data_off, len(t) + 1)
            if raw != t.encode() + b"\0":
                return False
        out.update(str_length=size_off, str_state=st_off, str_ascii_mask=ascii_bit,
                   str_compact_mask=compact, str_ascii_data=data_off)
        return True

    if check(str_layout):
        out["flags"] |= LAYOUT_STR

    # Non-ASCII compact str: the 3-bit `kind` field (1, 2 or 4 bytes per
    # character) and the data, which follows PyCompactUnicodeObject
    # (utf8_length and utf8 after the ASCII header; wstr_length before 3.12).
    def kinds_layout():
        if not out["flags"] & LAYOUT_STR:
            return False
        latin1 = ["".join(["\u00e9", str(i)]) * (i + 1) for i in range(6)] + ["".join(["\u00ff", "\u0080"])]
        ucs2 = ["".join(["\u20ac", str(i)]) * (i + 1) for i in range(6)] + ["".join(["\u0100", "\uffff"])]
        ucs4 = ["".join(["\U0001F600", str(i)]) * (i + 1) for i in range(6)] + ["".join(["\U0010FFFF", "a"])]
        def st(t):
            return rd_u32(id(t) + out["str_state"]) & flag_bits
        def only(group, others):
            m = 0xFFFFFFFF
            for t in group:
                m &= st(t)
            for t in others:
                m &= ~st(t)
            return m
        k1 = only(ascii + latin1, ucs2 + ucs4)
        k2 = only(ucs2, ascii + latin1 + ucs4)
        k4 = only(ucs4, ascii + latin1 + ucs2)
        if any(bin(k).count("1") != 1 for k in (k1, k2, k4)):
            return False
        cdata = out["str_ascii_data"] + 2 * P + (P if sys.version_info < (3, 12) else 0)
        for group, ctype in ((latin1, ctypes.c_uint8), (ucs2, ctypes.c_uint16), (ucs4, ctypes.c_uint32)):
            for t in group:
                if st(t) & out["str_ascii_mask"] or (st(t) & out["str_compact_mask"]) != out["str_compact_mask"]:
                    return False
                units = (ctype * (len(t) + 1)).from_address(id(t) + cdata)
                if list(units) != [ord(c) for c in t] + [0]:
                    return False
        out.update(str_compact_data=cdata, str_kind1_mask=k1, str_kind2_mask=k2, str_kind4_mask=k4)
        return True

    if check(kinds_layout):
        out["flags"] |= LAYOUT_STR_KINDS

    # int: 30-bit digits after lv_tag (3.12+) or after a signed ob_size; ints
    # of up to two digits (below 2**60 in magnitude) are read in place.
    def int_layout():
        if sys.int_info.bits_per_digit != 30 or ctypes.sizeof(ctypes.c_uint32) != 4:
            return False
        tagged = sys.version_info >= (3, 12)
        digit_off = size_off + P
        compact = [0, 1, -1, 7, -7, 255, 256, 2**29, -(2**29), 2**30 - 1, -(2**30 - 1), 123456789, -987654321,
                   2**30, -(2**30), 2**30 + 12345, 1372701600000, -505874924095815681, 2**60 - 1, -(2**60 - 1)]
        big = [2**60, -(2**60), 2**62, -(2**62), 10**30]
        for v in [int(str(x)) for x in compact + big]:  # fresh objects, not cached small ints only
            tag = c_ssize_t.from_address(id(v) + size_off).value
            if tagged:
                ndigits, sign = tag >> 3, tag & 3
                negative = sign == 2
            else:
                ndigits, negative = abs(tag), tag < 0
            is_compact = ndigits <= 2
            if is_compact:
                digits = [rd_u32(id(v) + digit_off + 4 * i) for i in range(ndigits)]
                got = sum(d << (30 * i) for i, d in enumerate(digits))
                got = -got if negative else got
                if tagged and (sign == 1) != (v == 0):
                    return False
            if is_compact != (abs(v) < 2**60) or (is_compact and got != v):
                return False
        out.update(int_tag=size_off, int_digit=digit_off)
        out["flags"] |= LAYOUT_INT | (LAYOUT_INT_TAG if tagged else 0)
        return True

    check(int_layout)

    # dict (GIL builds of 3.12+, whose layout is the same up to 3.15):
    # ma_used, ma_keys and ma_values after the header and a 64-bit tag; the
    # keys object starts with dk_refcnt, the bytes dk_log2_size,
    # dk_log2_index_bytes and dk_kind, dk_version, dk_usable, dk_nentries,
    # and the index table, followed by the entries: (key, value) for
    # str-only tables (kind 1), (hash, key, value) for general ones (kind
    # 0). Only combined tables (ma_values NULL) are read in place. Verified
    # with one- and two-byte indices (four- and eight-byte ones, from about
    # 44,000 entries, follow the same rule; building such a sample would
    # cost several milliseconds at every import).
    def dict_layout():
        if sys.version_info < (3, 12) or sysconfig.get_config_var("Py_GIL_DISABLED") or P != 8:
            return False
        used, keys_off, values_off = size_off, size_off + 2 * P, size_off + 3 * P
        lg_ib, kind_off, nent_off, idx_off = 9, 10, 3 * P, 4 * P
        rd_u8 = lambda addr: ctypes.c_uint8.from_address(addr).value  # noqa: E731
        holes = {f"k{i}": i for i in range(40)}
        for i in range(0, 40, 3):
            del holes[f"k{i}"]
        ints = dict.fromkeys(range(150))
        del ints[7]
        samples = [({"a": 1}, 1), ({"".join(["key", str(i)]): [i] for i in range(100)}, 1), (holes, 1),
                   ({1: "x", 2.5: None, (1,): 0}, 0), (ints, 0), (dict.fromkeys(str(i) for i in range(400)), 1)]
        for d, kind in samples:
            if sys.getsizeof(d) < values_off + P or rd_ssize(id(d) + used) != len(d) or rd_ptr(id(d) + values_off):
                return False
            k = rd_ptr(id(d) + keys_off)
            if rd_u8(k + kind_off) != kind:
                return False
            n, ib = rd_ssize(k + nent_off), rd_u8(k + lg_ib)
            # Index bytes: 1 << dk_log2_size times 1, 2, 4 or 8.
            slots = 1 << rd_u8(k + 8)
            width = 1 if slots <= 0xFF else 2 if slots <= 0xFFFF else 4
            if not len(d) <= n <= slots or 1 << ib != slots * width:
                return False
            esize, koff = (2 * P, 0) if kind == 1 else (3 * P, P)
            entries = k + idx_off + (1 << ib)
            items = list(d.items())
            if n > 200:
                # Large tables (no deleted entries): every 97th entry and
                # the last, for a fast import.
                if n != len(d) or any(
                    (rd_ptr(entries + i * esize + koff), rd_ptr(entries + i * esize + koff + P))
                    != (id(items[i][0]), id(items[i][1]))
                    for i in [*range(0, n, 97), n - 1]
                ):
                    return False
                continue
            items = [(id(a), id(b)) for a, b in items]
            got = []
            for i in range(n):
                v = rd_ptr(entries + i * esize + koff + P)
                if v:
                    got.append((rd_ptr(entries + i * esize + koff), v))
            if got != items:
                return False
        out.update(dict_used=used, dict_keys=keys_off, dict_values=values_off, dk_log2_index_bytes=lg_ib,
                   dk_kind=kind_off, dk_nentries=nent_off, dk_indices=idx_off)
        out["flags"] |= LAYOUT_DICT
        return True

    check(dict_layout)
    return out


def _library_candidates():
    here = os.path.dirname(os.path.abspath(__file__))
    if sys.platform == "win32":
        name = "esjson.dll"
    elif sys.platform == "darwin":
        name = "libesjson.dylib"
    else:
        name = "libesjson.so"
    # Explicit override (ignored under -E / -I), then the packaged copy, then
    # a development build in the source checkout.
    if not sys.flags.ignore_environment:
        env = os.environ.get("ESJSON_LIBRARY")
        if env:
            yield os.path.abspath(env)
    yield os.path.join(here, name)
    root = os.path.dirname(os.path.dirname(here))
    if os.path.isfile(os.path.join(root, "Cargo.toml")):
        for profile in ("release", "debug"):
            yield os.path.join(root, "target", profile, name)


def _in_main_interpreter():
    """False inside a subinterpreter (the function table and helper objects
    are process-wide, so the native backend must not be shared)."""
    for name in ("_interpreters", "_xxsubinterpreters"):
        try:
            mod = __import__(name)
            cur, main = mod.get_current(), mod.get_main()
        except Exception:  # noqa: BLE001 - module/API differs between versions
            continue
        cur = cur[0] if isinstance(cur, tuple) else cur
        main = main[0] if isinstance(main, tuple) else main
        return int(cur) == int(main)
    return True


def _env(name):
    """An ESJSON_* switch: set to a non-empty value (ignored under -E/-I)."""
    return not sys.flags.ignore_environment and bool(os.environ.get(name))


def _load():
    if _env("ESJSON_DISABLE_NATIVE"):
        raise ImportError("disabled by ESJSON_DISABLE_NATIVE")
    if sys.implementation.name != "cpython":
        raise ImportError("esjson's native backend requires CPython")
    if not _in_main_interpreter():
        raise ImportError("esjson's native backend is not available in subinterpreters")
    path = next((p for p in _library_candidates() if os.path.isfile(p)), None)
    if path is None:
        raise ImportError("libesjson not found")
    lib = ctypes.PyDLL(path)

    size = c_size_t(0)
    lib.esjson_py_abi.argtypes = [ctypes.POINTER(c_size_t)]
    lib.esjson_py_abi.restype = c_uint32
    if lib.esjson_py_abi(ctypes.byref(size)) != ABI_VERSION or size.value != ctypes.sizeof(_RawApi):
        raise ImportError(f"libesjson ABI mismatch ({path})")

    offset = _ob_type_offset()
    if offset is None:
        raise ImportError("cannot locate ob_type in the object header")

    raw = _RawApi()
    raw.struct_size = ctypes.sizeof(_RawApi)
    raw.abi_version = ABI_VERSION
    flags = 0
    if sysconfig.get_config_var("Py_GIL_DISABLED"):
        flags |= FLAG_FREE_THREADED
    flags |= _probe_stdlib()
    raw.flags = flags
    raw.ob_type_offset = offset
    objects = {
        "none": None, "true_": True, "false_": False, "str_type": str, "bytes_type": bytes,
        "int_type": int, "float_type": float, "list_type": list, "tuple_type": tuple,
        "dict_type": dict, "signal_type": Signal, "raise_fn": _raise, "note_fn": _note,
        "default_fn": _default_default,
    }
    for name in _OBJECTS:
        setattr(raw, name, id(objects[name]))
    raw.err_get_raised = _func_addr("PyErr_GetRaisedException")
    raw.err_set_raised = _func_addr("PyErr_SetRaisedException")
    raw.list_get_item_ref = _func_addr("PyList_GetItemRef")
    fd = getattr(__import__("builtins"), "frozendict", None)
    raw.frozendict_type = id(fd) if isinstance(fd, type) else None
    if fd is not None:
        objects["frozendict_type"] = fd
    raw.cs_begin = _func_addr("PyCriticalSection_Begin")
    raw.cs_end = _func_addr("PyCriticalSection_End")
    raw.unicode_new = _func_addr("PyUnicode_New")
    if raw.unicode_new and not _env("ESJSON_NO_FASTPATH"):
        layout = _probe_layout(offset)
        raw.layout_flags = layout["flags"]
        raw.str_ascii_mask = layout["str_ascii_mask"]
        raw.str_compact_mask = layout["str_compact_mask"]
        raw.str_kind1_mask = layout["str_kind1_mask"]
        raw.str_kind2_mask = layout["str_kind2_mask"]
        raw.str_kind4_mask = layout["str_kind4_mask"]
        for name in _LAYOUT_OFFSETS:
            setattr(raw, name, layout[name])
    raw.bytes_resize = _func_addr("_PyBytes_Resize")
    raw.unicode_resize = _func_addr("PyUnicode_Resize")
    for field, sym in _FUNCS:
        addr = _func_addr(sym)
        if addr is None:
            raise ImportError(f"CPython symbol {sym} not available")
        setattr(raw, field, addr)

    lib.esjson_py_init.argtypes = [ctypes.POINTER(_RawApi), c_size_t]
    lib.esjson_py_init.restype = c_int
    if lib.esjson_py_init(ctypes.byref(raw), ctypes.sizeof(_RawApi)) != 0:
        raise ImportError("libesjson rejected the CPython function table")
    # Keep the helper objects alive (the library also holds references).
    lib._esjson_keepalive = objects

    lib.esjson_py_functions.argtypes = []
    lib.esjson_py_functions.restype = py_object
    names = ("loads_default", "loads", "raw_decode", "dumps_default", "dumps")
    funcs = dict(zip(names, lib.esjson_py_functions()))

    lib.esjson_py_set_max_depth.argtypes = [c_size_t]
    lib.esjson_py_set_max_depth.restype = None
    lib.esjson_py_get_max_depth.argtypes = []
    lib.esjson_py_get_max_depth.restype = c_size_t
    funcs["set_max_depth"] = lib.esjson_py_set_max_depth
    funcs["get_max_depth"] = lib.esjson_py_get_max_depth
    lib.esjson_py_clear_key_cache.argtypes = []
    lib.esjson_py_clear_key_cache.restype = None
    lib.esjson_py_set_key_cache.argtypes = [ctypes.c_bool]
    lib.esjson_py_set_key_cache.restype = None
    lib.esjson_py_get_key_cache.argtypes = []
    lib.esjson_py_get_key_cache.restype = ctypes.c_bool
    funcs["clear_key_cache"] = lib.esjson_py_clear_key_cache
    funcs["set_key_cache"] = lib.esjson_py_set_key_cache
    funcs["get_key_cache"] = lib.esjson_py_get_key_cache
    lib.esjson_py_entry_points.argtypes = [py_object]
    lib.esjson_py_entry_points.restype = py_object
    funcs["entry_points"] = lib.esjson_py_entry_points
    return path, funcs


try:
    library_path, funcs = _load()
    available = True
    load_error = None
except (ImportError, OSError, AttributeError) as exc:  # pragma: no cover - depends on platform
    library_path, funcs = None, {}
    available = False
    load_error = exc
    if _env("ESJSON_REQUIRE_NATIVE"):
        raise ImportError(f"esjson: the native backend is required (ESJSON_REQUIRE_NATIVE) but unavailable: {exc}") from exc
