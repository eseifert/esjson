//! The CPython function table handed to us by the ctypes binding.
//!
//! libesjson does not link against libpython. At import time the Python
//! package collects the addresses of the (stable ABI) C-API functions it
//! needs from `ctypes.pythonapi`, plus a few object pointers, and passes them
//! to [`esjson_py_init`]. One binary therefore works with every CPython
//! version and build the package supports.
//!
//! All functions here must only be called while holding the GIL (ctypes
//! `PyDLL` functions are called with the GIL held) or, on free-threaded
//! builds, while attached to the interpreter.

use core::ffi::{c_char, c_int, c_ulong, c_void};
use core::ptr;
use core::sync::atomic::{AtomicPtr, AtomicUsize, Ordering};

/// Opaque `PyObject`.
pub type PyObject = c_void;
/// `PyObject *`
pub type Obj = *mut PyObject;
/// `Py_ssize_t`
pub type Ssize = isize;

/// Version of the table layout; bump on any change to [`RawApi`].
pub const ABI_VERSION: u32 = 12;

/// Flag: free-threaded CPython build (no GIL); containers are snapshotted
/// before iteration in `dumps`.
pub const FLAG_FREE_THREADED: u32 = 1;
/// Flag: add `__notes__` to encoding errors like CPython >= 3.14.
pub const FLAG_ADD_NOTES: u32 = 2;
/// Flag: the stdlib writes `{}` for *any* empty dict, including subclasses
/// whose `items()` would return something (CPython before gh-110941).
pub const FLAG_EMPTY_DICT_SHORTCUT: u32 = 4;
/// Flag: the stdlib iterates exact dicts through a `dict.items()` snapshot
/// (CPython < 3.12) instead of `PyDict_Next`.
pub const FLAG_DICT_ITEMS_SNAPSHOT: u32 = 8;
/// Flag: the stdlib's `loads` has the `array_hook` parameter (CPython >=
/// 3.15), so the builtin `loads` shows it in its signature too.
pub const FLAG_ARRAY_HOOK: u32 = 16;

macro_rules! api_table {
    ($( $field:ident : fn($($arg:ty),*) $(-> $ret:ty)? ),* $(,)?) => {
        /// The table exactly as laid out by the ctypes `Structure` in
        /// `esjson/_native.py`. Function pointers may be NULL here; they are
        /// checked before use.
        #[repr(C)]
        pub struct RawApi {
            pub struct_size: usize,
            pub abi_version: u32,
            pub flags: u32,
            pub ob_type_offset: Ssize,
            pub none: Obj,
            pub true_: Obj,
            pub false_: Obj,
            pub str_type: Obj,
            pub bytes_type: Obj,
            pub int_type: Obj,
            pub float_type: Obj,
            pub list_type: Obj,
            pub tuple_type: Obj,
            pub dict_type: Obj,
            pub signal_type: Obj,
            pub raise_fn: Obj,
            pub note_fn: Obj,
            pub default_fn: Obj,
            pub err_get_raised: Option<unsafe extern "C" fn() -> Obj>,
            pub err_set_raised: Option<unsafe extern "C" fn(Obj)>,
            pub list_get_item_ref: Option<unsafe extern "C" fn(Obj, Ssize) -> Obj>,
            /// `frozendict` (CPython >= 3.15) or NULL.
            pub frozendict_type: Obj,
            /// `PyCriticalSection_Begin`/`End` (required on free-threaded builds).
            pub cs_begin: Option<unsafe extern "C" fn(*mut c_void, Obj)>,
            pub cs_end: Option<unsafe extern "C" fn(*mut c_void)>,
            /// `PyUnicode_New` (used with `LAYOUT_STR`).
            pub unicode_new: Option<unsafe extern "C" fn(Ssize, u32) -> Obj>,
            pub layout_flags: u32,
            pub str_ascii_mask: u32,
            pub str_compact_mask: u32,
            pub str_kind1_mask: u32,
            pub str_kind2_mask: u32,
            pub str_kind4_mask: u32,
            pub var_size: Ssize,
            pub list_items: Ssize,
            pub tuple_items: Ssize,
            pub float_value: Ssize,
            pub str_length: Ssize,
            pub str_state: Ssize,
            pub str_ascii_data: Ssize,
            pub int_tag: Ssize,
            pub int_digit: Ssize,
            pub str_compact_data: Ssize,
            pub dict_used: Ssize,
            pub dict_keys: Ssize,
            pub dict_values: Ssize,
            pub dk_log2_index_bytes: Ssize,
            pub dk_kind: Ssize,
            pub dk_nentries: Ssize,
            pub dk_indices: Ssize,
            /// `_PyBytes_Resize` and `PyUnicode_Resize`, or NULL: `dumps`
            /// writes large outputs directly into the result object.
            pub bytes_resize: Option<unsafe extern "C" fn(*mut Obj, Ssize) -> c_int>,
            pub unicode_resize: Option<unsafe extern "C" fn(*mut Obj, Ssize) -> c_int>,
            $( pub $field: Option<unsafe extern "C" fn($($arg),*) $(-> $ret)?>, )*
        }

        /// Validated table: every required function is present.
        pub struct Api {
            pub flags: u32,
            pub ob_type_offset: Ssize,
            pub none: Obj,
            pub true_: Obj,
            pub false_: Obj,
            pub str_type: Obj,
            pub bytes_type: Obj,
            pub int_type: Obj,
            pub float_type: Obj,
            pub list_type: Obj,
            pub tuple_type: Obj,
            pub dict_type: Obj,
            pub signal_type: Obj,
            pub raise_fn: Obj,
            pub note_fn: Obj,
            pub default_fn: Obj,
            pub err_get_raised: Option<unsafe extern "C" fn() -> Obj>,
            pub err_set_raised: Option<unsafe extern "C" fn(Obj)>,
            pub list_get_item_ref: Option<unsafe extern "C" fn(Obj, Ssize) -> Obj>,
            /// `frozendict` (CPython >= 3.15) or NULL.
            pub frozendict_type: Obj,
            /// `PyCriticalSection_Begin`/`End` (required on free-threaded builds).
            pub cs_begin: Option<unsafe extern "C" fn(*mut c_void, Obj)>,
            pub cs_end: Option<unsafe extern "C" fn(*mut c_void)>,
            pub unicode_new: Option<unsafe extern "C" fn(Ssize, u32) -> Obj>,
            pub bytes_resize: Option<unsafe extern "C" fn(*mut Obj, Ssize) -> c_int>,
            pub unicode_resize: Option<unsafe extern "C" fn(*mut Obj, Ssize) -> c_int>,
            /// Verified object layout for the fast paths (see `fast.rs`).
            pub layout: super::fast::Layout,
            $( pub $field: unsafe extern "C" fn($($arg),*) $(-> $ret)?, )*
        }

        impl Api {
            fn from_raw(raw: &RawApi) -> Option<Api> {
                let objs = [raw.none, raw.true_, raw.false_, raw.str_type, raw.bytes_type, raw.int_type,
                    raw.float_type, raw.list_type, raw.tuple_type, raw.dict_type, raw.signal_type,
                    raw.raise_fn, raw.note_fn, raw.default_fn];
                if objs.iter().any(|p| p.is_null()) {
                    return None;
                }
                if raw.flags & FLAG_FREE_THREADED != 0
                    && (raw.list_get_item_ref.is_none() || raw.cs_begin.is_none() || raw.cs_end.is_none())
                {
                    return None;
                }
                if raw.ob_type_offset < 0 || raw.ob_type_offset > 256 || raw.ob_type_offset % 8 != 0 {
                    return None;
                }
                Some(Api {
                    flags: raw.flags,
                    ob_type_offset: raw.ob_type_offset,
                    none: raw.none,
                    true_: raw.true_,
                    false_: raw.false_,
                    str_type: raw.str_type,
                    bytes_type: raw.bytes_type,
                    int_type: raw.int_type,
                    float_type: raw.float_type,
                    list_type: raw.list_type,
                    tuple_type: raw.tuple_type,
                    dict_type: raw.dict_type,
                    signal_type: raw.signal_type,
                    raise_fn: raw.raise_fn,
                    note_fn: raw.note_fn,
                    default_fn: raw.default_fn,
                    err_get_raised: raw.err_get_raised,
                    err_set_raised: raw.err_set_raised,
                    list_get_item_ref: raw.list_get_item_ref,
                    frozendict_type: raw.frozendict_type,
                    cs_begin: raw.cs_begin,
                    cs_end: raw.cs_end,
                    unicode_new: raw.unicode_new,
                    bytes_resize: raw.bytes_resize,
                    unicode_resize: raw.unicode_resize,
                    layout: super::fast::Layout::from_raw(raw),
                    $( $field: raw.$field?, )*
                })
            }
        }
    };
}

api_table! {
    incref: fn(Obj),
    decref: fn(Obj),
    err_occurred: fn() -> Obj,
    err_set_object: fn(Obj, Obj),
    err_clear: fn(),
    unicode_from_string_and_size: fn(*const c_char, Ssize) -> Obj,
    unicode_decode_utf8: fn(*const c_char, Ssize, *const c_char) -> Obj,
    unicode_from_kind_and_data: fn(c_int, *const c_void, Ssize) -> Obj,
    unicode_as_utf8_and_size: fn(Obj, *mut Ssize) -> *const c_char,
    unicode_as_encoded_string: fn(Obj, *const c_char, *const c_char) -> Obj,
    bytes_from_string_and_size: fn(*const c_char, Ssize) -> Obj,
    bytes_as_string: fn(Obj) -> *mut c_char,
    bytes_size: fn(Obj) -> Ssize,
    long_from_long_long: fn(i64) -> Obj,
    long_from_string: fn(*const c_char, *mut *mut c_char, c_int) -> Obj,
    long_as_long_long_and_overflow: fn(Obj, *mut c_int) -> i64,
    number_index: fn(Obj) -> Obj,
    object_str: fn(Obj) -> Obj,
    float_from_double: fn(f64) -> Obj,
    float_as_double: fn(Obj) -> f64,
    list_new: fn(Ssize) -> Obj,
    list_append: fn(Obj, Obj) -> c_int,
    list_size: fn(Obj) -> Ssize,
    list_get_item: fn(Obj, Ssize) -> Obj,
    list_set_item: fn(Obj, Ssize, Obj) -> c_int,
    list_sort: fn(Obj) -> c_int,
    tuple_new: fn(Ssize) -> Obj,
    tuple_set_item: fn(Obj, Ssize, Obj) -> c_int,
    tuple_size: fn(Obj) -> Ssize,
    tuple_get_item: fn(Obj, Ssize) -> Obj,
    dict_new: fn() -> Obj,
    dict_set_item: fn(Obj, Obj, Obj) -> c_int,
    dict_next: fn(Obj, *mut Ssize, *mut Obj, *mut Obj) -> c_int,
    dict_size: fn(Obj) -> Ssize,
    mapping_items: fn(Obj) -> Obj,
    sequence_list: fn(Obj) -> Obj,
    object_call_object: fn(Obj, Obj) -> Obj,
    type_get_flags: fn(Obj) -> c_ulong,
    type_is_subtype: fn(Obj, Obj) -> c_int,
    cfunction_new_ex: fn(*mut c_void, Obj, Obj) -> Obj,
    enter_recursive_call: fn(*const c_char) -> c_int,
    leave_recursive_call: fn(),
    gc_disable: fn() -> c_int,
    gc_enable: fn() -> c_int,
    object_call: fn(Obj, Obj, Obj) -> Obj,
    object_is_true: fn(Obj) -> c_int,
    err_exception_matches: fn(Obj) -> c_int,
    unicode_from_string: fn(*const c_char) -> Obj,
    object_get_attr_string: fn(Obj, *const c_char) -> Obj,
    err_no_memory: fn() -> Obj,
}

// SAFETY: the table only holds addresses of functions and of immortal (or
// deliberately leaked, see `esjson_py_init`) objects. It is never mutated
// after publication; CPython calls through it are serialized by the GIL.
unsafe impl Sync for Api {}
// SAFETY: as above.
unsafe impl Send for Api {}

static API: AtomicPtr<Api> = AtomicPtr::new(ptr::null_mut());

/// Incremented by every successful `esjson_py_init`; caches tag their
/// entries with it so that objects of an earlier interpreter are never used.
static GENERATION: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// The current interpreter generation (see [`GENERATION`]).
pub fn generation() -> u32 {
    GENERATION.load(Ordering::Acquire)
}

/// Maximum nesting depth for the Python entry points.
pub static MAX_DEPTH: AtomicUsize = AtomicUsize::new(esjson_core::parse::DEFAULT_MAX_DEPTH);

/// The published table, if `esjson_py_init` succeeded.
#[inline(always)]
pub fn api() -> Option<&'static Api> {
    let p = API.load(Ordering::Acquire);
    // SAFETY: a published table is leaked and never freed (see init).
    unsafe { p.as_ref() }
}

/// Installs the CPython function table. Returns 0 on success, -1 if the
/// table is malformed (wrong size/version, missing functions).
///
/// # Safety
/// `raw` must point to a `RawApi` filled in from the running interpreter,
/// and the caller must hold the GIL. Object pointers in it must stay valid
/// for the life of the process (they are increfed here to guarantee it).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn esjson_py_init(raw: *const RawApi, size: usize) -> c_int {
    let r = std::panic::catch_unwind(|| {
        if raw.is_null() || size != core::mem::size_of::<RawApi>() {
            return -1;
        }
        // SAFETY: non-null and of the right size; the caller fills it in.
        let raw = unsafe { &*raw };
        if raw.struct_size != size || raw.abi_version != ABI_VERSION {
            return -1;
        }
        let Some(api) = Api::from_raw(raw) else {
            return -1;
        };
        // Keep the helper objects alive forever: the table is never freed.
        for o in [api.signal_type, api.raise_fn, api.note_fn, api.default_fn] {
            // SAFETY: valid object pointers, GIL held.
            unsafe { (api.incref)(o) };
        }
        // Leak deliberately: readers may still hold a reference to an older
        // table (re-initialisation after `importlib.reload`).
        let p = Box::into_raw(Box::new(api));
        GENERATION.fetch_add(1, Ordering::AcqRel);
        API.store(p, Ordering::Release);
        0
    });
    r.unwrap_or(-1)
}

/// Sets the maximum nesting depth used by `loads`/`dumps` (minimum 1).
#[unsafe(no_mangle)]
pub extern "C" fn esjson_py_set_max_depth(depth: usize) {
    MAX_DEPTH.store(depth.max(1), Ordering::Relaxed);
}

/// Returns the maximum nesting depth used by `loads`/`dumps`.
#[unsafe(no_mangle)]
pub extern "C" fn esjson_py_get_max_depth() -> usize {
    MAX_DEPTH.load(Ordering::Relaxed)
}

/// Returns [`ABI_VERSION`] and the expected size of the table.
///
/// # Safety
/// `size_out` must be NULL or valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn esjson_py_abi(size_out: *mut usize) -> u32 {
    if !size_out.is_null() {
        // SAFETY: caller passes a valid pointer or NULL.
        unsafe { *size_out = core::mem::size_of::<RawApi>() };
    }
    ABI_VERSION
}
