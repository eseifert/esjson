//! The public entry points `esjson.loads`, `esjson.dumps` and
//! `esjson.dumpb` as native builtin functions (`METH_FASTCALL |
//! METH_KEYWORDS`).
//!
//! Each builtin handles the common calls itself — positional document,
//! keyword arguments with simple values — and forwards everything else
//! unchanged to the Python implementation in `esjson/__init__.py`. The
//! builtins are bound to the `esjson._native` module (so they print as
//! `<built-in function loads>`); the Python implementations are its
//! attributes `fallback_loads`, `fallback_dumps` and `fallback_dumpb`. Forwarding keeps the behaviour identical for
//! unusual arguments (custom `cls`, hooks, invalid option types, keyword
//! `s=`/`obj=`, ...) and for every error, while the frequent calls skip the
//! Python wrapper entirely.

use core::ffi::{c_char, c_int};

use super::api::{Obj, Ssize};
use super::{Api, PyErrSet, PyRef, PyResult, fast_args, guard, str_data, tuple, type_of};

const TPFLAGS_LONG_SUBCLASS: u64 = 1 << 24;
const TPFLAGS_TUPLE_SUBCLASS: u64 = 1 << 26;
const TPFLAGS_UNICODE_SUBCLASS: u64 = 1 << 28;

/// Largest `indent=<int>` handled natively (larger values go through the
/// Python implementation, which behaves exactly like the stdlib).
const MAX_NATIVE_INDENT: i64 = 1 << 16;

/// The arguments of a vectorcall.
struct Call<'a> {
    pos: &'a [Obj],
    names: Vec<Obj>,
    values: &'a [Obj],
}

unsafe fn call_args<'a>(a: &Api, args: *const Obj, nargs: Ssize, kwnames: Obj) -> Call<'a> {
    let nargs = nargs & !(1 << (Ssize::BITS - 1)); // PY_VECTORCALL_ARGUMENTS_OFFSET
    let nkw = if kwnames.is_null() {
        0
    } else {
        // SAFETY: CPython passes a tuple of str (or NULL).
        unsafe { (a.tuple_size)(kwnames) }.max(0)
    };
    // SAFETY: vectorcall: `nargs + nkw` valid pointers.
    let all = unsafe { fast_args(args, nargs + nkw) };
    // SAFETY: `kwnames` is a tuple of `nkw` str objects (borrowed).
    let names: Vec<Obj> = (0..nkw).map(|i| unsafe { (a.tuple_get_item)(kwnames, i) }).collect();
    let split = (nargs as usize).min(all.len());
    Call { pos: &all[..split], names, values: &all[split..] }
}

/// `module.<attr>(*pos, **kw)` with the arguments of the current call.
fn forward(a: &Api, module: Obj, attr: &core::ffi::CStr, call: &Call<'_>) -> PyResult<PyRef> {
    // SAFETY: valid module object; NUL-terminated name.
    let f = PyRef::owned(unsafe { (a.object_get_attr_string)(module, attr.as_ptr()) })?;
    let f = f.as_ptr();
    // SAFETY: borrowed argument references are valid for the whole call.
    let pos: Vec<PyRef> = call.pos.iter().map(|&o| unsafe { PyRef::borrowed(a, o) }).collect();
    let args = tuple(a, pos)?;
    let kwargs = if call.names.is_empty() {
        None
    } else {
        // SAFETY: GIL held.
        let d = PyRef::owned(unsafe { (a.dict_new)() })?;
        for (&k, &v) in call.names.iter().zip(call.values) {
            // SAFETY: valid objects.
            if unsafe { (a.dict_set_item)(d.as_ptr(), k, v) } != 0 {
                return Err(PyErrSet);
            }
        }
        Some(d)
    };
    let kw = kwargs.as_ref().map_or(core::ptr::null_mut(), PyRef::as_ptr);
    // SAFETY: valid callable (kept alive by the module attribute lookup
    // result above), tuple and dict (or NULL).
    PyRef::owned(unsafe { (a.object_call)(f, args.as_ptr(), kw) })
}

fn name_of(a: &Api, o: Obj) -> Option<Vec<u8>> {
    // SAFETY: kwnames items are str objects.
    unsafe { str_data(a, o) }.ok().map(|d| d.bytes().to_vec())
}

/// `o` is an instance of `exact` or of a subclass (identified by its
/// `Py_TPFLAGS_*_SUBCLASS` bit). `o` must be a live object (all callers
/// pass call arguments, which CPython keeps alive).
fn has_type(a: &Api, o: Obj, exact: Obj, subclass_flag: u64) -> bool {
    // SAFETY: live object (see above).
    let t = unsafe { type_of(a, o) };
    if t == exact {
        return true;
    }
    // SAFETY: `t` is the object's type.
    let flags = unsafe { (a.type_get_flags)(t) } as u64;
    flags & subclass_flag != 0
}

fn is_str(a: &Api, o: Obj) -> bool {
    has_type(a, o, a.str_type, TPFLAGS_UNICODE_SUBCLASS)
}

/// Python truthiness (`bool(o)`), cheap for the common singletons.
fn truthy(a: &Api, o: Obj) -> PyResult<bool> {
    if o == a.true_ {
        return Ok(true);
    }
    if o == a.false_ || o == a.none {
        return Ok(false);
    }
    // SAFETY: valid object; may run __bool__ like the stdlib does.
    match unsafe { (a.object_is_true)(o) } {
        r if r < 0 => Err(PyErrSet),
        r => Ok(r != 0),
    }
}

fn is_signal(a: &Api) -> bool {
    // SAFETY: GIL held.
    unsafe { (a.err_exception_matches)(a.signal_type) != 0 }
}

/// `esjson.loads(s, *, cls=None, object_hook=None, ..., **kw)`.
pub(super) unsafe extern "C" fn loads_entry(slf: Obj, args: *const Obj, nargs: Ssize, kwnames: Obj) -> Obj {
    guard(|a| {
        // SAFETY: vectorcall arguments.
        let call = unsafe { call_args(a, args, nargs, kwnames) };
        let native = call.pos.len() == 1
            && call.names.iter().zip(call.values).all(|(&k, &v)| {
                v == a.none
                    && name_of(a, k).is_some_and(|n| {
                        matches!(
                            &n[..],
                            b"cls"
                                | b"object_hook"
                                | b"parse_float"
                                | b"parse_int"
                                | b"parse_constant"
                                | b"object_pairs_hook"
                                | b"array_hook"
                        )
                    })
            });
        if native {
            match super::loads::loads_impl(a, call.pos[0], super::loads::LOAD_STRICT, core::ptr::null_mut()) {
                Ok(v) => return Ok(v),
                Err(e) if !is_signal(a) => return Err(e),
                // Errors, unusual inputs: the Python implementation reproduces
                // the stdlib's exact behaviour.
                Err(_) => {
                    // SAFETY: GIL held.
                    unsafe { (a.err_clear)() }
                }
            }
        }
        forward(a, slf, c"fallback_loads", &call)
    })
}

/// Options of a native `dumps`/`dumpb` call.
struct DumpArgs {
    flags: u32,
    indent: Option<Vec<u8>>,
    item_sep: Vec<u8>,
    key_sep: Vec<u8>,
    default: Obj,
}

/// Parses the keyword arguments of `dumps`/`dumpb`; None means "use the
/// Python implementation".
fn dump_args(a: &Api, call: &Call<'_>, base_flags: u32) -> PyResult<Option<DumpArgs>> {
    use super::dumps::{D_ALLOW_NAN, D_ASCII, D_CHECK_CIRCULAR, D_SKIPKEYS, D_SORT_KEYS};
    if call.pos.len() != 1 {
        return Ok(None);
    }
    let mut flags = base_flags | D_ASCII | D_ALLOW_NAN | D_CHECK_CIRCULAR;
    let mut indent: Option<Vec<u8>> = None;
    let mut separators = None;
    let mut default = a.none;
    for (&k, &v) in call.names.iter().zip(call.values) {
        let Some(name) = name_of(a, k) else { return Ok(None) };
        let set = |flags: &mut u32, bit: u32, on: bool| {
            if on { *flags |= bit } else { *flags &= !bit }
        };
        match &name[..] {
            b"skipkeys" => set(&mut flags, D_SKIPKEYS, truthy(a, v)?),
            b"ensure_ascii" => set(&mut flags, D_ASCII, truthy(a, v)?),
            b"check_circular" => set(&mut flags, D_CHECK_CIRCULAR, truthy(a, v)?),
            b"allow_nan" => set(&mut flags, D_ALLOW_NAN, truthy(a, v)?),
            b"sort_keys" => set(&mut flags, D_SORT_KEYS, truthy(a, v)?),
            b"cls" if v == a.none => {}
            b"default" => default = v,
            b"indent" => {
                if v == a.none {
                    indent = None;
                } else if is_str(a, v) {
                    // SAFETY: str instance.
                    indent = Some(unsafe { str_data(a, v) }?.bytes().to_vec());
                } else {
                    if !has_type(a, v, a.int_type, TPFLAGS_LONG_SUBCLASS) {
                        return Ok(None);
                    }
                    let mut overflow: c_int = 0;
                    // SAFETY: int instance.
                    let n = unsafe { (a.long_as_long_long_and_overflow)(v, &mut overflow) };
                    if overflow != 0 || n > MAX_NATIVE_INDENT {
                        return Ok(None);
                    }
                    indent = Some(vec![b' '; n.max(0) as usize]); // ' ' * n
                }
            }
            b"separators" => {
                if v == a.none {
                    separators = None;
                    continue;
                }
                if !has_type(a, v, a.tuple_type, TPFLAGS_TUPLE_SUBCLASS) {
                    return Ok(None);
                }
                // SAFETY: tuple instance.
                if unsafe { (a.tuple_size)(v) } != 2 {
                    return Ok(None);
                }
                // SAFETY: 2-tuple.
                let (i, k) = unsafe { ((a.tuple_get_item)(v, 0), (a.tuple_get_item)(v, 1)) };
                if !is_str(a, i) || !is_str(a, k) {
                    return Ok(None);
                }
                // SAFETY: str instances.
                separators = Some(unsafe { (str_data(a, i)?.bytes().to_vec(), str_data(a, k)?.bytes().to_vec()) });
            }
            _ => return Ok(None),
        }
    }
    let (item_sep, key_sep) = separators.unwrap_or_else(|| {
        if indent.is_some() { (b",".to_vec(), b": ".to_vec()) } else { (b", ".to_vec(), b": ".to_vec()) }
    });
    Ok(Some(DumpArgs { flags, indent, item_sep, key_sep, default }))
}

fn dump_entry(slf: Obj, args: *const Obj, nargs: Ssize, kwnames: Obj, base_flags: u32) -> Obj {
    let fallback = if base_flags & super::dumps::D_BYTES != 0 { c"fallback_dumpb" } else { c"fallback_dumps" };
    guard(|a| {
        // SAFETY: vectorcall arguments.
        let call = unsafe { call_args(a, args, nargs, kwnames) };
        match dump_args(a, &call, base_flags)? {
            Some(d) => super::dumps::dumps_impl(
                a,
                call.pos[0],
                d.flags,
                d.indent.as_deref(),
                &d.item_sep,
                &d.key_sep,
                d.default,
            ),
            None => forward(a, slf, fallback, &call),
        }
    })
}

/// `esjson.dumps(obj, *, skipkeys=False, ensure_ascii=True, ...)`.
pub(super) unsafe extern "C" fn dumps_entry(slf: Obj, args: *const Obj, nargs: Ssize, kwnames: Obj) -> Obj {
    dump_entry(slf, args, nargs, kwnames, 0)
}

/// `esjson.dumpb(obj, *, ...)`: like `dumps`, returns `bytes`.
pub(super) unsafe extern "C" fn dumpb_entry(slf: Obj, args: *const Obj, nargs: Ssize, kwnames: Obj) -> Obj {
    dump_entry(slf, args, nargs, kwnames, super::dumps::D_BYTES)
}

/// Docstrings with `__text_signature__` (so `inspect.signature` works).
pub(super) const LOADS_DOC: &[u8] = b"loads($module, s, *, cls=None, object_hook=None, parse_float=None, parse_int=None, parse_constant=None, object_pairs_hook=None, array_hook=None, **kw)\n--\n\nDeserialize ``s`` (a ``str``, ``bytes`` or ``bytearray`` instance containing a JSON document) to a Python object. See :func:`json.loads`.\0";
pub(super) const DUMPS_DOC: &[u8] = b"dumps($module, obj, *, skipkeys=False, ensure_ascii=True, check_circular=True, allow_nan=True, cls=None, indent=None, separators=None, default=None, sort_keys=False, **kw)\n--\n\nSerialize ``obj`` to a JSON formatted ``str``. See :func:`json.dumps`.\0";
pub(super) const DUMPB_DOC: &[u8] = b"dumpb($module, obj, *, skipkeys=False, ensure_ascii=True, check_circular=True, allow_nan=True, indent=None, separators=None, default=None, sort_keys=False)\n--\n\nLike :func:`dumps` but returns UTF-8 encoded ``bytes``.\0";

#[allow(dead_code)]
fn _assert_c_char(_: c_char) {}
