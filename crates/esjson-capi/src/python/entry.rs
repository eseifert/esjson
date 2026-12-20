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
    a: &'a Api,
    pos: &'a [Obj],
    /// The keyword names (a tuple of `str`, or NULL), one per `values` item.
    kwnames: Obj,
    values: &'a [Obj],
}

impl Call<'_> {
    /// The keyword arguments as (name, value), borrowed from the call
    /// (read from `kwnames` in place: no allocation per call).
    fn keywords(&self) -> impl Iterator<Item = (Obj, Obj)> + '_ {
        let (a, names) = (self.a, self.kwnames);
        self.values.iter().enumerate().map(move |(i, &v)| {
            let l = &a.layout;
            // SAFETY: `kwnames` is a tuple with one name per keyword value
            // (vectorcall), alive for the call; `i` is in range.
            let k = unsafe {
                if l.has(super::fast::LAYOUT_TUPLE) {
                    super::fast::tuple_item(l, names, i as Ssize)
                } else {
                    (a.tuple_get_item)(names, i as Ssize)
                }
            };
            (k, v)
        })
    }
}

unsafe fn call_args<'a>(a: &'a Api, args: *const Obj, nargs: Ssize, kwnames: Obj) -> Call<'a> {
    let nargs = nargs & !(1 << (Ssize::BITS - 1)); // PY_VECTORCALL_ARGUMENTS_OFFSET
    let nkw = if kwnames.is_null() {
        0
    } else {
        // SAFETY: CPython passes a tuple of str (or NULL).
        unsafe { (a.tuple_size)(kwnames) }.max(0)
    };
    // SAFETY: vectorcall: `nargs + nkw` valid pointers.
    let all = unsafe { fast_args(args, nargs + nkw) };
    let split = (nargs as usize).min(all.len());
    Call { a, pos: &all[..split], kwnames, values: &all[split..] }
}

/// `module.<attr>(*pos, **kw)` with the arguments of the current call.
fn forward(a: &Api, module: Obj, attr: &core::ffi::CStr, call: &Call<'_>) -> PyResult<PyRef> {
    // SAFETY: valid module object; NUL-terminated name.
    let f = PyRef::owned(unsafe { (a.object_get_attr_string)(module, attr.as_ptr()) })?;
    let f = f.as_ptr();
    // SAFETY: borrowed argument references are valid for the whole call.
    let pos: Vec<PyRef> = call.pos.iter().map(|&o| unsafe { PyRef::borrowed(a, o) }).collect();
    let args = tuple(a, pos)?;
    let kwargs = if call.values.is_empty() {
        None
    } else {
        // SAFETY: GIL held.
        let d = PyRef::owned(unsafe { (a.dict_new)() })?;
        for (k, v) in call.keywords() {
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

/// Calls `f` with the UTF-8 bytes of a keyword name (a `str` kept alive by
/// the call): read in place for an exact ASCII `str` with the verified
/// layout (nearly every name), else through [`str_data`]; `None` if the name
/// cannot be read.
fn with_name<R>(a: &Api, k: Obj, f: impl FnOnce(&[u8]) -> R) -> Option<R> {
    let l = &a.layout;
    // SAFETY: live object (a call argument name).
    if l.has(super::fast::LAYOUT_STR) && unsafe { type_of(a, k) } == a.str_type {
        // SAFETY: exact str kept alive by the call; no Python code runs while
        // its bytes are used.
        if let Some(b) = unsafe { super::fast::ascii_str(l, k) } {
            return Some(f(b));
        }
    }
    // SAFETY: as above.
    let d = unsafe { str_data(a, k) }.ok()?;
    Some(f(d.bytes()))
}

fn name_is_loads_option(a: &Api, o: Obj) -> bool {
    with_name(a, o, |name| {
        matches!(
            name,
            b"cls"
                | b"object_hook"
                | b"parse_float"
                | b"parse_int"
                | b"parse_constant"
                | b"object_pairs_hook"
                | b"array_hook"
        )
    })
    .unwrap_or(false)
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
        let native = call.pos.len() == 1 && call.keywords().all(|(k, v)| v == a.none && name_is_loads_option(a, k));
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

/// A separator/indent: a constant or the bytes of an argument `str`.
enum Bytes {
    Static(&'static [u8]),
    Owned(Vec<u8>),
    Str(super::StrData),
}

impl Bytes {
    fn get(&self) -> &[u8] {
        match self {
            Bytes::Static(b) => b,
            Bytes::Owned(v) => v,
            Bytes::Str(d) => d.bytes(),
        }
    }
}

/// `indent=<int>` up to this many spaces needs no allocation.
static SPACES: [u8; 64] = [b' '; 64];

/// The keyword arguments of `dumps`/`dumpb`.
#[derive(Clone, Copy)]
enum DumpOption {
    Skipkeys,
    EnsureAscii,
    CheckCircular,
    AllowNan,
    SortKeys,
    Cls,
    Default,
    Indent,
    Separators,
    Other,
}

impl DumpOption {
    fn of(name: &[u8]) -> DumpOption {
        match name {
            b"skipkeys" => DumpOption::Skipkeys,
            b"ensure_ascii" => DumpOption::EnsureAscii,
            b"check_circular" => DumpOption::CheckCircular,
            b"allow_nan" => DumpOption::AllowNan,
            b"sort_keys" => DumpOption::SortKeys,
            b"cls" => DumpOption::Cls,
            b"default" => DumpOption::Default,
            b"indent" => DumpOption::Indent,
            b"separators" => DumpOption::Separators,
            _ => DumpOption::Other,
        }
    }
}

/// Options of a native `dumps`/`dumpb` call.
struct DumpArgs {
    flags: u32,
    indent: Option<Bytes>,
    item_sep: Bytes,
    key_sep: Bytes,
    default: Obj,
}

/// Parses the keyword arguments of `dumps`/`dumpb`; None means "use the
/// Python implementation". The returned strings borrow the call's
/// arguments, which CPython keeps alive for the duration of the call.
fn dump_args(a: &Api, call: &Call<'_>, base_flags: u32) -> PyResult<Option<DumpArgs>> {
    use super::dumps::{D_ALLOW_NAN, D_ASCII, D_CHECK_CIRCULAR, D_SKIPKEYS, D_SORT_KEYS};
    if call.pos.len() != 1 {
        return Ok(None);
    }
    let mut flags = base_flags | D_ASCII | D_ALLOW_NAN | D_CHECK_CIRCULAR;
    let mut indent: Option<Bytes> = None;
    let mut separators: Option<(Bytes, Bytes)> = None;
    let mut default = a.none;
    for (k, v) in call.keywords() {
        let Some(name) = with_name(a, k, DumpOption::of) else { return Ok(None) };
        let set = |flags: &mut u32, bit: u32, on: bool| {
            if on { *flags |= bit } else { *flags &= !bit }
        };
        match name {
            DumpOption::Skipkeys => set(&mut flags, D_SKIPKEYS, truthy(a, v)?),
            DumpOption::EnsureAscii => set(&mut flags, D_ASCII, truthy(a, v)?),
            DumpOption::CheckCircular => set(&mut flags, D_CHECK_CIRCULAR, truthy(a, v)?),
            DumpOption::AllowNan => set(&mut flags, D_ALLOW_NAN, truthy(a, v)?),
            DumpOption::SortKeys => set(&mut flags, D_SORT_KEYS, truthy(a, v)?),
            // dumpb has no cls parameter: forwarded, so that the Python
            // implementation raises the TypeError of its signature.
            DumpOption::Cls if v == a.none && base_flags & super::dumps::D_BYTES == 0 => {}
            DumpOption::Default => default = v,
            DumpOption::Indent => {
                if v == a.none {
                    indent = None;
                } else if is_str(a, v) {
                    // SAFETY: str instance kept alive by the call.
                    indent = Some(Bytes::Str(unsafe { str_data(a, v) }?));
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
                    // ' ' * n
                    let n = n.max(0) as usize;
                    indent =
                        Some(if n <= SPACES.len() { Bytes::Static(&SPACES[..n]) } else { Bytes::Owned(vec![b' '; n]) });
                }
            }
            DumpOption::Separators => {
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
                // SAFETY: 2-tuple, kept alive by the call.
                let (i, k) = unsafe { ((a.tuple_get_item)(v, 0), (a.tuple_get_item)(v, 1)) };
                if !is_str(a, i) || !is_str(a, k) {
                    return Ok(None);
                }
                // SAFETY: str instances kept alive by the tuple.
                separators = Some(unsafe { (Bytes::Str(str_data(a, i)?), Bytes::Str(str_data(a, k)?)) });
            }
            _ => return Ok(None),
        }
    }
    let (item_sep, key_sep) = separators.unwrap_or(if indent.is_some() {
        (Bytes::Static(b","), Bytes::Static(b": "))
    } else {
        (Bytes::Static(b", "), Bytes::Static(b": "))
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
                d.indent.as_ref().map(Bytes::get),
                d.item_sep.get(),
                d.key_sep.get(),
                d.default,
                core::ptr::null_mut(),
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

/// Docstrings with `__text_signature__` (so `inspect.signature` works); the
/// signatures are those of the running stdlib's functions (tested).
pub(super) const LOADS_DOC: &[u8] = b"loads($module, s, *, cls=None, object_hook=None, parse_float=None, parse_int=None, parse_constant=None, object_pairs_hook=None, **kw)\n--\n\nDeserialize ``s`` (a ``str``, ``bytes`` or ``bytearray`` instance containing a JSON document) to a Python object. See :func:`json.loads`.\0";
/// [`LOADS_DOC`] where the stdlib has `array_hook` ([`FLAG_ARRAY_HOOK`]).
///
/// [`FLAG_ARRAY_HOOK`]: super::api::FLAG_ARRAY_HOOK
pub(super) const LOADS_DOC_ARRAY_HOOK: &[u8] = b"loads($module, s, *, cls=None, object_hook=None, parse_float=None, parse_int=None, parse_constant=None, object_pairs_hook=None, array_hook=None, **kw)\n--\n\nDeserialize ``s`` (a ``str``, ``bytes`` or ``bytearray`` instance containing a JSON document) to a Python object. See :func:`json.loads`.\0";
pub(super) const DUMPS_DOC: &[u8] = b"dumps($module, obj, *, skipkeys=False, ensure_ascii=True, check_circular=True, allow_nan=True, cls=None, indent=None, separators=None, default=None, sort_keys=False, **kw)\n--\n\nSerialize ``obj`` to a JSON formatted ``str``. See :func:`json.dumps`.\0";
pub(super) const DUMPB_DOC: &[u8] = b"dumpb($module, obj, *, skipkeys=False, ensure_ascii=True, check_circular=True, allow_nan=True, indent=None, separators=None, default=None, sort_keys=False)\n--\n\nReturn ``dumps(obj, **options).encode(\"utf-8\", \"surrogatepass\")`` without building the ``str`` first: the options of :func:`dumps` without ``cls``, the same exceptions (docs/compatibility.md#dumpb). ASCII with the default ``ensure_ascii=True``; with ``ensure_ascii=False``, a lone surrogate becomes its three-byte sequence, which is not valid UTF-8 but which :func:`json.loads` reads back.\0";

#[allow(dead_code)]
fn _assert_c_char(_: c_char) {}
