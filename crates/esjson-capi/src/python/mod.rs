//! Bridge between the safe core and CPython objects, driven by ctypes.
//!
//! This is the only part of esjson that deals with raw pointers. The rules:
//!
//! * Every entry point is called with the GIL held and returns either a new
//!   reference or NULL with a Python exception set (ctypes `py_object`
//!   restype semantics).
//! * Owned references are always wrapped in [`PyRef`] so that every exit
//!   path (including errors and panics) releases them.
//! * Borrowed references obtained while iterating containers are converted
//!   to owned ones *before* any code that could run Python code (and so
//!   mutate the container) is executed, mirroring CPython's own fix for
//!   gh-142831.
//! * Input buffers are only borrowed from immutable objects (`str`, `bytes`)
//!   that the caller keeps alive for the whole call.

pub mod api;
mod dumps;
mod entry;
pub mod fast;
mod loads;
mod out;

use core::ffi::c_char;
use core::ptr::NonNull;

pub use api::{Api, Obj, Ssize, api};

/// Marker: a Python exception is set.
#[derive(Debug, Clone, Copy)]
pub struct PyErrSet;

/// Result of a CPython operation.
pub type PyResult<T> = Result<T, PyErrSet>;

/// An owned (strong) reference.
pub struct PyRef(NonNull<api::PyObject>);

impl PyRef {
    /// Takes ownership of a new reference; NULL means "exception set".
    #[inline(always)]
    pub fn owned(p: Obj) -> PyResult<PyRef> {
        NonNull::new(p).map(PyRef).ok_or(PyErrSet)
    }

    /// Creates an owned reference from a borrowed one.
    ///
    /// # Safety
    /// `p` must be a valid, non-NULL object pointer.
    #[inline(always)]
    pub unsafe fn borrowed(a: &Api, p: Obj) -> PyRef {
        // SAFETY: caller guarantees validity; GIL held.
        unsafe { (a.incref)(p) };
        // SAFETY: caller guarantees non-NULL.
        PyRef(unsafe { NonNull::new_unchecked(p) })
    }

    /// Takes ownership of a reference that the caller owns.
    ///
    /// # Safety
    /// `p` is a valid, non-NULL object pointer whose reference the caller
    /// owns (and hands over).
    #[inline(always)]
    pub unsafe fn borrowed_steal(p: Obj) -> PyRef {
        // SAFETY: caller guarantees non-NULL.
        PyRef(unsafe { NonNull::new_unchecked(p) })
    }

    /// The raw pointer (still owned by `self`).
    #[inline(always)]
    pub fn as_ptr(&self) -> Obj {
        self.0.as_ptr()
    }

    /// Releases ownership without decrementing (for "steal" APIs).
    #[inline(always)]
    pub fn into_raw(self) -> Obj {
        let p = self.0.as_ptr();
        core::mem::forget(self);
        p
    }
}

impl Drop for PyRef {
    #[inline(always)]
    fn drop(&mut self) {
        if let Some(a) = api() {
            // SAFETY: we own one reference; GIL held for all esjson calls.
            unsafe { (a.decref)(self.0.as_ptr()) }
        }
    }
}

/// `type(o)` (borrowed), read from the object header.
///
/// # Safety
/// `o` must be a valid object pointer.
#[inline(always)]
pub unsafe fn type_of(a: &Api, o: Obj) -> Obj {
    // SAFETY: `ob_type_offset` was verified at import time to locate
    // `ob_type` in the object header of this interpreter build.
    unsafe { *(o as *const u8).offset(a.ob_type_offset).cast::<Obj>() }
}

/// Builds a tuple from owned references.
pub fn tuple(a: &Api, items: Vec<PyRef>) -> PyResult<PyRef> {
    // SAFETY: GIL held; PyTuple_SetItem steals each reference.
    unsafe {
        let t = PyRef::owned((a.tuple_new)(items.len() as Ssize))?;
        for (i, it) in items.into_iter().enumerate() {
            if (a.tuple_set_item)(t.as_ptr(), i as Ssize, it.into_raw()) != 0 {
                return Err(PyErrSet);
            }
        }
        Ok(t)
    }
}

/// `callable(*args)`.
pub fn call(a: &Api, callable: Obj, args: Vec<PyRef>) -> PyResult<PyRef> {
    let t = tuple(a, args)?;
    // SAFETY: valid callable and tuple; GIL held.
    PyRef::owned(unsafe { (a.object_call_object)(callable, t.as_ptr()) })
}

/// A new `int`.
pub fn int(a: &Api, v: i64) -> PyResult<PyRef> {
    // SAFETY: GIL held.
    PyRef::owned(unsafe { (a.long_from_long_long)(v) })
}

/// A new `str` from UTF-8 (or, with `surrogates`, WTF-8) bytes.
pub fn str_from(a: &Api, s: &[u8], surrogates: bool) -> PyResult<PyRef> {
    // ASCII (the common case): allocate the compact str and copy the bytes,
    // skipping CPython's UTF-8 decoder. Length 0/1 keep CPython's cached
    // singletons.
    if !surrogates && s.len() >= 2 && a.layout.has(fast::LAYOUT_STR) && esjson_core::scan::is_ascii(s) {
        // SAFETY: ASCII.
        return unsafe { ascii_str(a, s) };
    }
    // SAFETY: pointer/length describe a live slice; GIL held.
    unsafe {
        if surrogates {
            PyRef::owned((a.unicode_decode_utf8)(s.as_ptr().cast(), s.len() as Ssize, c"surrogatepass".as_ptr()))
        } else {
            PyRef::owned((a.unicode_from_string_and_size)(s.as_ptr().cast(), s.len() as Ssize))
        }
    }
}

/// A new `str` from ASCII bytes: the compact str is allocated and the bytes
/// are copied (no decoder), if the `str` layout is verified and
/// `PyUnicode_New` is available; else through the UTF-8 decoder. Length 0
/// and 1 give CPython's cached singletons.
///
/// # Safety
/// `s` is ASCII.
pub unsafe fn ascii_str(a: &Api, s: &[u8]) -> PyResult<PyRef> {
    debug_assert!(esjson_core::scan::is_ascii(s));
    if let (true, true, Some(new)) = (s.len() >= 2, a.layout.has(fast::LAYOUT_STR), a.unicode_new) {
        // SAFETY: GIL held; a new, unshared compact ASCII str of `s.len()`
        // bytes whose data we fill before anyone can see it (PyUnicode_New
        // already wrote the terminating NUL); the bytes are ASCII (caller).
        unsafe {
            let o = PyRef::owned(new(s.len() as Ssize, 127))?;
            copy_bytes(s.as_ptr(), fast::ascii_str_data_mut(&a.layout, o.as_ptr()), s.len());
            return Ok(o);
        }
    }
    // SAFETY: pointer/length describe a live slice; GIL held.
    PyRef::owned(unsafe { (a.unicode_from_string_and_size)(s.as_ptr().cast(), s.len() as Ssize) })
}

/// `copy_nonoverlapping(src, dst, n)` that copies strings of 2 to 32 bytes
/// (most keys and values) with two overlapping fixed-size copies instead of
/// a call to `memcpy`.
///
/// # Safety
/// As `copy_nonoverlapping`: `n` readable bytes at `src`, `n` writable bytes
/// at `dst`, not overlapping.
#[inline(always)]
unsafe fn copy_bytes(src: *const u8, dst: *mut u8, n: usize) {
    // SAFETY: every copy below reads and writes within the first `n` bytes
    // (the two halves overlap when `n` is not the size of both together).
    unsafe {
        let copy2 = |at: usize, len: usize| {
            let (a, b) = (src.add(at), dst.add(at));
            match len {
                16 => b.cast::<[u8; 16]>().write_unaligned(a.cast::<[u8; 16]>().read_unaligned()),
                8 => b.cast::<[u8; 8]>().write_unaligned(a.cast::<[u8; 8]>().read_unaligned()),
                4 => b.cast::<[u8; 4]>().write_unaligned(a.cast::<[u8; 4]>().read_unaligned()),
                _ => b.cast::<[u8; 2]>().write_unaligned(a.cast::<[u8; 2]>().read_unaligned()),
            }
        };
        let w = match n {
            16..=32 => 16,
            8..=15 => 8,
            4..=7 => 4,
            2..=3 => 2,
            _ => return core::ptr::copy_nonoverlapping(src, dst, n),
        };
        copy2(0, w);
        copy2(n - w, w);
    }
}

/// Raises the private `_Signal(code, pos, alt_pos)` exception that the
/// Python layer turns into `JSONDecodeError`/`RecursionError` or a fallback.
pub fn signal(a: &Api, code: u32, pos: usize, alt_pos: usize) -> PyErrSet {
    let args = (|| tuple(a, vec![int(a, code as i64)?, int(a, pos as i64)?, int(a, alt_pos as i64)?]))();
    if let Ok(t) = args {
        // SAFETY: valid type and tuple; GIL held.
        unsafe { (a.err_set_object)(a.signal_type, t.as_ptr()) };
    }
    PyErrSet
}

/// Error kinds raised through the Python helper `_raise(code, obj)`; the
/// helper formats the exact stdlib message.
#[derive(Clone, Copy)]
#[repr(i64)]
pub enum RaiseCode {
    /// TypeError: keys must be str, int, float, bool or None, not X
    BadKey = 1,
    /// ValueError: Circular reference detected
    Circular = 2,
    /// ValueError: Out of range float values are not JSON compliant: X
    NonFinite = 3,
    /// ValueError: items must return 2-tuples
    BadItems = 4,
    /// RecursionError while encoding
    EncodeDepth = 5,
    /// SystemError: internal error (a Rust panic was caught)
    Panic = 6,
    /// TypeError: a private entry point was called with bad arguments
    BadCall = 7,
    /// [`RaiseCode::NonFinite`] in `dump()`, whose stdlib counterpart (the
    /// pure-Python encoder) words it differently before CPython 3.12
    NonFiniteDump = 8,
    /// [`RaiseCode::BadKey`] in `dump()` (json.dump's encoder names the type
    /// by `__name__`, not fully qualified)
    BadKeyDump = 9,
}

/// Raises `MemoryError` (without allocating, unlike [`raise`]) and returns
/// the marker: for buffers whose size depends on the input or output, which
/// are allocated fallibly instead of aborting the process.
#[cold]
#[inline(never)]
pub fn no_memory(a: &Api) -> PyErrSet {
    // SAFETY: GIL held; PyErr_NoMemory sets MemoryError and returns NULL.
    unsafe { (a.err_no_memory)() };
    PyErrSet
}

/// Raises an exception through the Python helper and returns the marker.
pub fn raise(a: &Api, code: RaiseCode, obj: Option<Obj>) -> PyErrSet {
    // SAFETY: valid objects; GIL held.
    let o = unsafe { PyRef::borrowed(a, obj.unwrap_or(a.none)) };
    if let Ok(code) = int(a, code as i64) {
        // The helper always raises; a non-NULL result would be a bug in it.
        let _ = call(a, a.raise_fn, vec![code, o]);
    }
    PyErrSet
}

/// The bytes of a `str` as UTF-8, or as WTF-8 (with `true`) when it
/// contains lone surrogates. The returned slice borrows either the string's
/// cached UTF-8 buffer or the returned bytes object.
pub struct StrData {
    ptr: *const u8,
    len: usize,
    _keep: Option<PyRef>,
    /// The data contains encoded surrogates.
    pub surrogates: bool,
}

impl StrData {
    /// The bytes. Valid while `self` and the source `str` are alive.
    pub fn bytes(&self) -> &[u8] {
        if self.len == 0 {
            return &[];
        }
        // SAFETY: ptr/len come from CPython and describe a buffer owned by
        // the source str (kept alive by the caller) or by `_keep`.
        unsafe { core::slice::from_raw_parts(self.ptr, self.len) }
    }
}

/// Gets the UTF-8 (or WTF-8) bytes of a `str` (or subclass) object.
///
/// # Safety
/// `o` must be a valid `str` instance that outlives the returned value.
pub unsafe fn str_data(a: &Api, o: Obj) -> PyResult<StrData> {
    let mut n: Ssize = 0;
    // SAFETY: valid str; GIL held.
    let p = unsafe { (a.unicode_as_utf8_and_size)(o, &mut n) };
    if !p.is_null() {
        return Ok(StrData { ptr: p.cast(), len: n as usize, _keep: None, surrogates: false });
    }
    // Lone surrogates cannot be encoded as UTF-8; use surrogatepass like the
    // stdlib does when it reads such strings.
    // SAFETY: GIL held; clears the UnicodeEncodeError we just caused.
    unsafe { (a.err_clear)() };
    // SAFETY: valid str; GIL held.
    let b = PyRef::owned(unsafe { (a.unicode_as_encoded_string)(o, c"utf-8".as_ptr(), c"surrogatepass".as_ptr()) })?;
    // SAFETY: `b` is a bytes object.
    let (p, n) = unsafe { ((a.bytes_as_string)(b.as_ptr()), (a.bytes_size)(b.as_ptr())) };
    if p.is_null() || n < 0 {
        return Err(PyErrSet);
    }
    Ok(StrData { ptr: p.cast::<u8>() as *const u8, len: n as usize, _keep: Some(b), surrogates: true })
}

/// Runs `f`, converting a Rust panic into a Python `SystemError` so that no
/// unwinding ever crosses the C boundary.
pub fn guard(f: impl FnOnce(&'static Api) -> PyResult<PyRef>) -> Obj {
    let Some(a) = api() else {
        return core::ptr::null_mut();
    };
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(a))) {
        Ok(Ok(r)) => r.into_raw(),
        Ok(Err(PyErrSet)) => core::ptr::null_mut(),
        Err(_) => {
            // SAFETY: GIL held.
            if unsafe { (a.err_occurred)() }.is_null() {
                raise(a, RaiseCode::Panic, None);
            }
            core::ptr::null_mut()
        }
    }
}

/// `PyMethodDef` (stable ABI layout).
#[repr(C)]
struct MethodDef {
    name: *const c_char,
    meth: *const core::ffi::c_void,
    flags: core::ffi::c_int,
    doc: *const c_char,
}

const METH_O: core::ffi::c_int = 0x0008;
const METH_FASTCALL: core::ffi::c_int = 0x0080;
const METH_KEYWORDS: core::ffi::c_int = 0x0002;

/// `METH_FASTCALL | METH_KEYWORDS` implementation signature.
pub type MethFastKw = unsafe extern "C" fn(Obj, *const Obj, Ssize, Obj) -> Obj;

/// Creates the public entry points `(loads, dumps, dumpb)` as builtin
/// functions bound to `module` (`esjson._native`), whose attributes
/// `fallback_loads/dumps/dumpb` are the Python implementations that the
/// builtins forward unusual calls to (see `entry.rs`).
///
/// # Safety
/// GIL held; `esjson_py_init` succeeded; `module` is a module object.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn esjson_py_entry_points(module: Obj) -> Obj {
    guard(|a| {
        if module.is_null() || module == a.none {
            return Err(raise(a, RaiseCode::BadCall, None));
        }
        let loads_doc =
            if a.flags & api::FLAG_ARRAY_HOOK != 0 { entry::LOADS_DOC_ARRAY_HOOK } else { entry::LOADS_DOC };
        let defs: [(&'static core::ffi::CStr, MethFastKw, &'static [u8]); 3] = [
            (c"loads", entry::loads_entry, loads_doc),
            (c"dumps", entry::dumps_entry, entry::DUMPS_DOC),
            (c"dumpb", entry::dumpb_entry, entry::DUMPB_DOC),
        ];
        let slf_module = module;
        // SAFETY: NUL-terminated literal.
        let name_obj = PyRef::owned(unsafe { (a.unicode_from_string)(c"esjson".as_ptr()) })?;
        let mut funcs = Vec::with_capacity(3);
        for (name, meth, doc) in defs {
            let def = Box::leak(Box::new(MethodDef {
                name: name.as_ptr(),
                meth: meth as *const core::ffi::c_void,
                flags: METH_FASTCALL | METH_KEYWORDS,
                doc: doc.as_ptr().cast(),
            }));
            // SAFETY: valid, 'static method definition; GIL held.
            let f = PyRef::owned(unsafe {
                (a.cfunction_new_ex)((def as *mut MethodDef).cast(), slf_module, name_obj.as_ptr())
            })?;
            funcs.push(f);
        }
        tuple(a, funcs)
    })
}

/// `METH_O` implementation signature.
pub type MethO = unsafe extern "C" fn(Obj, Obj) -> Obj;
/// `METH_FASTCALL` implementation signature.
pub type MethFast = unsafe extern "C" fn(Obj, *const Obj, Ssize) -> Obj;

/// The positional arguments of a METH_FASTCALL call.
///
/// # Safety
/// `args`/`nargs` must come from CPython's vectorcall protocol.
pub unsafe fn fast_args<'a>(args: *const Obj, nargs: Ssize) -> &'a [Obj] {
    if args.is_null() || nargs <= 0 {
        return &[];
    }
    // SAFETY: CPython passes `nargs` valid (borrowed) object pointers.
    unsafe { core::slice::from_raw_parts(args, nargs as usize) }
}

/// Reads an `int` argument.
pub fn arg_i64(a: &Api, o: Obj) -> PyResult<i64> {
    // SAFETY: live object.
    if unsafe { type_of(a, o) } != a.int_type {
        return Err(raise(a, RaiseCode::BadCall, None));
    }
    let mut overflow = 0;
    // SAFETY: exact int.
    let v = unsafe { (a.long_as_long_long_and_overflow)(o, &mut overflow) };
    if overflow != 0 {
        return Err(raise(a, RaiseCode::BadCall, None));
    }
    Ok(v)
}

/// Creates the builtin function objects through which Python calls into
/// esjson: `(loads_default, loads, raw_decode, dumps_default, dumps)`.
///
/// These are ordinary `builtin_function_or_method` objects (made with
/// `PyCFunction_NewEx`), so calls use CPython's native calling convention
/// instead of libffi: ~10x less call overhead than a ctypes function.
///
/// # Safety
/// GIL held; `esjson_py_init` succeeded.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn esjson_py_functions() -> Obj {
    guard(|a| {
        let defs: [(&'static core::ffi::CStr, *const core::ffi::c_void, core::ffi::c_int); 5] = [
            (c"loads_default", loads::loads_default as MethO as *const _, METH_O),
            (c"loads", loads::loads as MethFast as *const _, METH_FASTCALL),
            (c"raw_decode", loads::raw_decode as MethFast as *const _, METH_FASTCALL),
            (c"dumps_default", dumps::dumps_default as MethO as *const _, METH_O),
            (c"dumps", dumps::dumps as MethFast as *const _, METH_FASTCALL),
        ];
        let mut funcs = Vec::with_capacity(defs.len());
        for (name, meth, flags) in defs {
            // The definition must outlive the function object: leak it (a
            // few bytes, once per import).
            let def = Box::leak(Box::new(MethodDef { name: name.as_ptr(), meth, flags, doc: core::ptr::null() }));
            // SAFETY: valid, 'static method definition; GIL held.
            let f = PyRef::owned(unsafe {
                (a.cfunction_new_ex)((def as *mut MethodDef).cast(), core::ptr::null_mut(), core::ptr::null_mut())
            })?;
            funcs.push(f);
        }
        tuple(a, funcs)
    })
}
