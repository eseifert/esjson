//! # libesjson — C ABI
//!
//! A small, defensive C API over `esjson-core`:
//!
//! * a DOM (`esjson_parse` → `esjson_doc`), addressed by node indices that
//!   are bounds checked on every access (a bad index yields
//!   `ESJSON_TYPE_INVALID` / `ESJSON_INVALID_NODE`, never a wild read);
//! * serialization of DOM nodes (`esjson_serialize`);
//! * a streaming writer that can only emit well-formed JSON;
//! * validation without building anything (`esjson_validate`).
//!
//! Every function tolerates NULL pointers, never unwinds across the
//! boundary (panics become `ESJSON_E_INTERNAL`), and documents ownership.
//! The `esjson_py_*` symbols are the private bridge used by the Python
//! binding and are not part of the public C API.
//!
//! See `include/esjson.h` for the C declarations.

#![warn(missing_docs)]
#![allow(clippy::missing_safety_doc)]

#[allow(missing_docs, missing_debug_implementations)]
mod python;

use core::ffi::{c_char, c_int};
use core::ptr;
use std::panic::{AssertUnwindSafe, catch_unwind};

use esjson_core::dom::{Document, DomOptions, Kind, Node, WriteError, WriteOptions};
use esjson_core::format::Layout;
use esjson_core::parse::{self, Constant, ParseOptions, Sink, Str};
use esjson_core::{Error, ParseError, Writer};

/// Status codes (`esjson_status`). 1..=18 are `esjson_core::ErrorCode`.
pub const ESJSON_OK: c_int = 0;
/// A buffer could not be allocated (also returned by the serializers).
pub const ESJSON_E_OUT_OF_MEMORY: c_int = esjson_core::ErrorCode::OutOfMemory as c_int;
/// An argument is NULL or out of range.
pub const ESJSON_E_INVALID_ARGUMENT: c_int = 100;
/// The node does not have the requested type.
pub const ESJSON_E_TYPE: c_int = 101;
/// The value does not fit the requested C type.
pub const ESJSON_E_RANGE: c_int = 102;
/// Writer used out of order.
pub const ESJSON_E_STATE: c_int = 103;
/// NaN/Infinity while `ESJSON_WRITE_ALLOW_NAN` is not set.
pub const ESJSON_E_NONFINITE: c_int = 104;
/// A string passed to the writer is not valid UTF-8.
pub const ESJSON_E_UTF8: c_int = 105;
/// Nesting deeper than the configured maximum while writing.
pub const ESJSON_E_DEPTH: c_int = 106;
/// Internal error (a bug; please report it).
pub const ESJSON_E_INTERNAL: c_int = 199;

/// Sentinel returned for a missing node.
pub const ESJSON_INVALID_NODE: usize = usize::MAX;

/// Parse flag: accept `NaN`, `Infinity`, `-Infinity`.
pub const ESJSON_PARSE_ALLOW_NAN: u32 = 1;
/// Parse flag: accept raw control characters inside strings.
pub const ESJSON_PARSE_ALLOW_CONTROL_CHARS: u32 = 2;
/// Parse flag: accept lone surrogates (`"\ud800"`), stored as WTF-8.
pub const ESJSON_PARSE_ALLOW_LONE_SURROGATES: u32 = 4;
/// Parse flag: reject objects containing duplicate keys.
pub const ESJSON_PARSE_REJECT_DUPLICATE_KEYS: u32 = 8;

/// Write flag: escape all non-ASCII characters.
pub const ESJSON_WRITE_ENSURE_ASCII: u32 = 1;
/// Write flag: write NaN/Infinity tokens instead of failing.
pub const ESJSON_WRITE_ALLOW_NAN: u32 = 2;
/// Write flag: sort object members by key.
pub const ESJSON_WRITE_SORT_KEYS: u32 = 4;

/// Error details (`esjson_error`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct EsjsonError {
    /// Status code.
    pub code: c_int,
    /// Byte offset of the error.
    pub offset: usize,
    /// 1-based line.
    pub line: usize,
    /// 1-based column, in characters.
    pub column: usize,
}

/// Parse options (`esjson_parse_options`). Zero-initialised fields mean
/// "default"; `struct_size` must be `sizeof(esjson_parse_options)`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct EsjsonParseOptions {
    /// `sizeof(esjson_parse_options)`.
    pub struct_size: usize,
    /// `ESJSON_PARSE_*` flags.
    pub flags: u32,
    /// Maximum nesting depth (0 = default, 1024).
    pub max_depth: usize,
    /// Maximum digits of an integer literal (0 = default, 4300).
    pub max_int_digits: usize,
}

/// Write options (`esjson_write_options`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct EsjsonWriteOptions {
    /// `sizeof(esjson_write_options)`.
    pub struct_size: usize,
    /// `ESJSON_WRITE_*` flags.
    pub flags: u32,
    /// Indentation unit (NULL = single line).
    pub indent: *const c_char,
    /// Length of `indent`.
    pub indent_len: usize,
    /// Item separator (NULL = "," ).
    pub item_sep: *const c_char,
    /// Length of `item_sep`.
    pub item_sep_len: usize,
    /// Key separator (NULL = ":").
    pub key_sep: *const c_char,
    /// Length of `key_sep`.
    pub key_sep_len: usize,
    /// Maximum nesting depth (0 = default, 1024).
    pub max_depth: usize,
}

/// Opaque document handle (`esjson_doc`).
#[derive(Debug)]
pub struct EsjsonDoc {
    doc: Document,
}

/// Opaque writer handle (`esjson_writer`).
#[derive(Debug)]
pub struct EsjsonWriter {
    w: Writer,
}

fn ffi<T>(fallback: T, f: impl FnOnce() -> T) -> T {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or(fallback)
}

unsafe fn slice<'a>(p: *const c_char, len: usize) -> Option<&'a [u8]> {
    if len == 0 {
        return Some(&[]);
    }
    if p.is_null() || len > isize::MAX as usize {
        return None;
    }
    // SAFETY: caller guarantees `p` points to `len` readable bytes.
    Some(unsafe { core::slice::from_raw_parts(p.cast(), len) })
}

fn fill_error(err: *mut EsjsonError, input: &[u8], code: c_int, offset: usize) {
    if err.is_null() {
        return;
    }
    let offset = offset.min(input.len());
    let before = &input[..offset];
    let line = 1 + before.iter().filter(|&&b| b == b'\n').count();
    let line_start = before.iter().rposition(|&b| b == b'\n').map_or(0, |p| p + 1);
    let column = 1 + esjson_core::error::count_chars(&before[line_start..]);
    // SAFETY: non-null, caller-provided.
    unsafe { *err = EsjsonError { code, offset, line, column } };
}

unsafe fn dom_options(opts: *const EsjsonParseOptions) -> Option<DomOptions> {
    let mut o = DomOptions::default();
    if opts.is_null() {
        return Some(o);
    }
    // SAFETY: caller passes a valid pointer; struct_size checked first.
    let size = unsafe { ptr::read_unaligned(opts.cast::<usize>()) };
    if size != core::mem::size_of::<EsjsonParseOptions>() {
        return None;
    }
    // SAFETY: size verified.
    let opts = unsafe { &*opts };
    o.parse.allow_nan = opts.flags & ESJSON_PARSE_ALLOW_NAN != 0;
    o.parse.strict_strings = opts.flags & ESJSON_PARSE_ALLOW_CONTROL_CHARS == 0;
    o.allow_lone_surrogates = opts.flags & ESJSON_PARSE_ALLOW_LONE_SURROGATES != 0;
    o.reject_duplicate_keys = opts.flags & ESJSON_PARSE_REJECT_DUPLICATE_KEYS != 0;
    if opts.max_depth != 0 {
        o.parse.max_depth = opts.max_depth;
    }
    if opts.max_int_digits != 0 {
        o.max_int_digits = opts.max_int_digits;
    }
    Some(o)
}

/// Library version, e.g. `"0.1.0"` (static, NUL terminated).
#[unsafe(no_mangle)]
pub extern "C" fn esjson_version() -> *const c_char {
    concat!(env!("CARGO_PKG_VERSION"), "\0").as_ptr().cast()
}

/// Static description of a status code.
#[unsafe(no_mangle)]
pub extern "C" fn esjson_status_message(code: c_int) -> *const c_char {
    use esjson_core::ErrorCode as E;
    let s: &'static str = match code {
        ESJSON_OK => "OK\0",
        1 => "Expecting value\0",
        2 => "Expecting property name enclosed in double quotes\0",
        3 => "Expecting ':' delimiter\0",
        4 => "Expecting ',' delimiter\0",
        5 => "Illegal trailing comma before end of object\0",
        6 => "Illegal trailing comma before end of array\0",
        7 => "Unterminated string\0",
        8 => "Invalid control character\0",
        9 => "Invalid \\escape\0",
        10 => "Invalid \\uXXXX escape\0",
        11 => "Extra data\0",
        12 => "Maximum nesting depth exceeded\0",
        13 => "Invalid UTF-8\0",
        14 => "Unpaired UTF-16 surrogate in \\u escape\0",
        15 => "Duplicate object key\0",
        16 => "Input too large\0",
        17 => "Integer literal too long\0",
        18 => "Out of memory\0",
        ESJSON_E_INVALID_ARGUMENT => "Invalid argument\0",
        ESJSON_E_TYPE => "Wrong value type\0",
        ESJSON_E_RANGE => "Value out of range\0",
        ESJSON_E_STATE => "Writer call out of order\0",
        ESJSON_E_NONFINITE => "Non-finite float not allowed\0",
        ESJSON_E_UTF8 => "Invalid UTF-8 string\0",
        ESJSON_E_DEPTH => "Maximum nesting depth exceeded\0",
        _ => "Internal error\0",
    };
    let _ = E::ExpectingValue;
    s.as_ptr().cast()
}

/// Parses `len` bytes at `data` into a new document stored in `*out`.
/// `opts` and `err` may be NULL. Free the document with `esjson_doc_free`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn esjson_parse(
    data: *const c_char,
    len: usize,
    opts: *const EsjsonParseOptions,
    out: *mut *mut EsjsonDoc,
    err: *mut EsjsonError,
) -> c_int {
    ffi(ESJSON_E_INTERNAL, || {
        if out.is_null() {
            return ESJSON_E_INVALID_ARGUMENT;
        }
        // SAFETY: non-null.
        unsafe { *out = ptr::null_mut() };
        // SAFETY: caller contract.
        let (Some(input), Some(o)) = (unsafe { slice(data, len) }, unsafe { dom_options(opts) }) else {
            fill_error(err, &[], ESJSON_E_INVALID_ARGUMENT, 0);
            return ESJSON_E_INVALID_ARGUMENT;
        };
        match Document::parse(input, &o) {
            Ok(doc) => {
                // SAFETY: non-null.
                unsafe { *out = Box::into_raw(Box::new(EsjsonDoc { doc })) };
                fill_error(err, input, ESJSON_OK, 0);
                ESJSON_OK
            }
            Err(e) => {
                let code = e.code.as_u32() as c_int;
                fill_error(err, input, code, e.pos);
                code
            }
        }
    })
}

/// A sink that builds nothing: validation only.
struct NullSink;

impl Sink for NullSink {
    type Value = ();
    type Array = ();
    type Object = ();
    type Key = ();
    type Error = ParseError;
    fn null(&mut self) -> Result<(), ParseError> {
        Ok(())
    }
    fn boolean(&mut self, _: bool) -> Result<(), ParseError> {
        Ok(())
    }
    fn integer(&mut self, _: &[u8], _: Option<i64>) -> Result<(), ParseError> {
        Ok(())
    }
    fn float(&mut self, _: &parse::FloatLit<'_>) -> Result<(), ParseError> {
        Ok(())
    }
    fn constant(&mut self, _: Constant) -> Result<(), ParseError> {
        Ok(())
    }
    fn string(&mut self, s: Str<'_>, pos: usize) -> Result<(), ParseError> {
        if let Str::Utf8 { bytes, wtf8: true } = s {
            if core::str::from_utf8(bytes).is_err() {
                return Err(ParseError::new(esjson_core::ErrorCode::LoneSurrogate, pos));
            }
        }
        Ok(())
    }
    fn key(&mut self, s: Str<'_>, pos: usize) -> Result<(), ParseError> {
        self.string(s, pos)
    }
    fn begin_array(&mut self) -> Result<(), ParseError> {
        Ok(())
    }
    fn array_push(&mut self, _: &mut (), _: ()) -> Result<(), ParseError> {
        Ok(())
    }
    fn end_array(&mut self, _: ()) -> Result<(), ParseError> {
        Ok(())
    }
    fn begin_object(&mut self) -> Result<(), ParseError> {
        Ok(())
    }
    fn object_insert(&mut self, _: &mut (), _: (), _: ()) -> Result<(), ParseError> {
        Ok(())
    }
    fn end_object(&mut self, _: ()) -> Result<(), ParseError> {
        Ok(())
    }
}

/// Checks that `data` is a valid JSON document without building anything.
/// Honors `ESJSON_PARSE_ALLOW_NAN`, `_ALLOW_CONTROL_CHARS`,
/// `_ALLOW_LONE_SURROGATES` and `max_depth`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn esjson_validate(
    data: *const c_char,
    len: usize,
    opts: *const EsjsonParseOptions,
    err: *mut EsjsonError,
) -> c_int {
    ffi(ESJSON_E_INTERNAL, || {
        // SAFETY: caller contract.
        let (Some(input), Some(o)) = (unsafe { slice(data, len) }, unsafe { dom_options(opts) }) else {
            fill_error(err, &[], ESJSON_E_INVALID_ARGUMENT, 0);
            return ESJSON_E_INVALID_ARGUMENT;
        };
        if let Err(e) = core::str::from_utf8(input) {
            fill_error(err, input, 13, e.valid_up_to());
            return 13;
        }
        let popts = ParseOptions { input_is_wtf8: false, ..o.parse };
        let mut sink = NullSink;
        let r = parse::parse(input, &popts, &mut sink);
        let r = match r {
            Ok(()) => Ok(()),
            Err(Error::Parse(e)) => Err(e),
            Err(Error::Sink(e)) if o.allow_lone_surrogates && e.code == esjson_core::ErrorCode::LoneSurrogate => Ok(()),
            Err(Error::Sink(e)) => Err(e),
        };
        match r {
            Ok(()) => {
                fill_error(err, input, ESJSON_OK, 0);
                ESJSON_OK
            }
            Err(e) => {
                let code = e.code.as_u32() as c_int;
                fill_error(err, input, code, e.pos);
                code
            }
        }
    })
}

/// Frees a document (NULL is ignored). Node indices of the document become
/// meaningless; pointers returned by accessors become dangling.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn esjson_doc_free(doc: *mut EsjsonDoc) {
    if !doc.is_null() {
        // SAFETY: created by esjson_parse via Box::into_raw.
        let _ = catch_unwind(AssertUnwindSafe(|| drop(unsafe { Box::from_raw(doc) })));
    }
}

unsafe fn doc_ref<'a>(doc: *const EsjsonDoc) -> Option<&'a Document> {
    // SAFETY: caller passes a document from esjson_parse or NULL.
    unsafe { doc.as_ref() }.map(|d| &d.doc)
}

/// Root node of a document (`ESJSON_INVALID_NODE` for NULL).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn esjson_doc_root(doc: *const EsjsonDoc) -> usize {
    // SAFETY: caller contract.
    unsafe { doc_ref(doc) }.map_or(ESJSON_INVALID_NODE, Document::root)
}

/// Type of a node (`esjson_type`; 0 = invalid).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn esjson_get_type(doc: *const EsjsonDoc, node: usize) -> u32 {
    // SAFETY: caller contract.
    unsafe { doc_ref(doc) }.map_or(Kind::Invalid, |d| d.kind(node)) as u32
}

/// Reads a boolean.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn esjson_get_bool(doc: *const EsjsonDoc, node: usize, out: *mut bool) -> c_int {
    // SAFETY: caller contract.
    let Some(d) = (unsafe { doc_ref(doc) }) else {
        return ESJSON_E_INVALID_ARGUMENT;
    };
    if out.is_null() {
        return ESJSON_E_INVALID_ARGUMENT;
    }
    match d.node(node) {
        // SAFETY: non-null.
        Some(Node::Bool(b)) => unsafe {
            *out = *b;
            ESJSON_OK
        },
        Some(_) => ESJSON_E_TYPE,
        None => ESJSON_E_INVALID_ARGUMENT,
    }
}

/// Reads an integer. `ESJSON_E_RANGE` for integers beyond `int64_t` (use
/// `esjson_get_number_text`), `ESJSON_E_TYPE` for non-integers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn esjson_get_int64(doc: *const EsjsonDoc, node: usize, out: *mut i64) -> c_int {
    // SAFETY: caller contract.
    let Some(d) = (unsafe { doc_ref(doc) }) else {
        return ESJSON_E_INVALID_ARGUMENT;
    };
    if out.is_null() {
        return ESJSON_E_INVALID_ARGUMENT;
    }
    match d.node(node) {
        // SAFETY: non-null.
        Some(Node::Int(v)) => unsafe {
            *out = *v;
            ESJSON_OK
        },
        Some(Node::BigInt { .. }) => ESJSON_E_RANGE,
        Some(_) => ESJSON_E_TYPE,
        None => ESJSON_E_INVALID_ARGUMENT,
    }
}

/// Reads a number as `double` (integers are converted, big integers
/// rounded).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn esjson_get_double(doc: *const EsjsonDoc, node: usize, out: *mut f64) -> c_int {
    // SAFETY: caller contract.
    let Some(d) = (unsafe { doc_ref(doc) }) else {
        return ESJSON_E_INVALID_ARGUMENT;
    };
    if out.is_null() {
        return ESJSON_E_INVALID_ARGUMENT;
    }
    let v = match d.node(node) {
        Some(Node::Float(v)) => *v,
        Some(Node::Int(v)) => *v as f64,
        Some(Node::BigInt { .. }) => esjson_core::number::parse_f64(d.str_bytes(node).unwrap_or(b"x")),
        Some(_) => return ESJSON_E_TYPE,
        None => return ESJSON_E_INVALID_ARGUMENT,
    };
    // SAFETY: non-null.
    unsafe { *out = v };
    ESJSON_OK
}

/// String contents (UTF-8, NUL terminated; may contain embedded NULs, so
/// use `*len`). NULL if the node is not a string. Valid until the document
/// is freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn esjson_get_string(doc: *const EsjsonDoc, node: usize, len: *mut usize) -> *const c_char {
    // SAFETY: caller contract.
    let Some(d) = (unsafe { doc_ref(doc) }) else {
        return ptr::null();
    };
    if !matches!(d.node(node), Some(Node::Str { .. })) {
        return ptr::null();
    }
    match d.str_bytes_with_nul(node) {
        Some(b) => {
            if !len.is_null() {
                // SAFETY: non-null.
                unsafe { *len = b.len() - 1 };
            }
            b.as_ptr().cast()
        }
        None => ptr::null(),
    }
}

/// Decimal text of an integer that does not fit in `int64_t` (NUL
/// terminated). NULL for other nodes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn esjson_get_number_text(doc: *const EsjsonDoc, node: usize, len: *mut usize) -> *const c_char {
    // SAFETY: caller contract.
    let Some(d) = (unsafe { doc_ref(doc) }) else {
        return ptr::null();
    };
    if !matches!(d.node(node), Some(Node::BigInt { .. })) {
        return ptr::null();
    }
    match d.str_bytes_with_nul(node) {
        Some(b) => {
            if !len.is_null() {
                // SAFETY: non-null.
                unsafe { *len = b.len() - 1 };
            }
            b.as_ptr().cast()
        }
        None => ptr::null(),
    }
}

/// Number of elements/members of an array/object (0 for other nodes).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn esjson_length(doc: *const EsjsonDoc, node: usize) -> usize {
    // SAFETY: caller contract.
    unsafe { doc_ref(doc) }.and_then(|d| d.len(node)).unwrap_or(0)
}

/// Element `index` of an array, or `ESJSON_INVALID_NODE`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn esjson_array_get(doc: *const EsjsonDoc, node: usize, index: usize) -> usize {
    // SAFETY: caller contract.
    unsafe { doc_ref(doc) }.and_then(|d| d.array_get(node, index)).unwrap_or(ESJSON_INVALID_NODE)
}

/// Key of member `index` of an object (see `esjson_get_string`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn esjson_object_key(
    doc: *const EsjsonDoc,
    node: usize,
    index: usize,
    len: *mut usize,
) -> *const c_char {
    // SAFETY: caller contract.
    let Some(d) = (unsafe { doc_ref(doc) }) else {
        return ptr::null();
    };
    match d.object_entry(node, index) {
        // SAFETY: forwards the caller's pointers.
        Some((k, _)) => unsafe { esjson_get_string(doc, k, len) },
        None => ptr::null(),
    }
}

/// Value of member `index` of an object, or `ESJSON_INVALID_NODE`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn esjson_object_value(doc: *const EsjsonDoc, node: usize, index: usize) -> usize {
    // SAFETY: caller contract.
    unsafe { doc_ref(doc) }.and_then(|d| d.object_entry(node, index)).map_or(ESJSON_INVALID_NODE, |(_, v)| v)
}

/// Value of the last member named `key` (`key_len` bytes), or
/// `ESJSON_INVALID_NODE`. Linear in the number of members.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn esjson_object_find(
    doc: *const EsjsonDoc,
    node: usize,
    key: *const c_char,
    key_len: usize,
) -> usize {
    // SAFETY: caller contract.
    let (Some(d), Some(k)) = (unsafe { doc_ref(doc) }, unsafe { slice(key, key_len) }) else {
        return ESJSON_INVALID_NODE;
    };
    d.object_find(node, k).unwrap_or(ESJSON_INVALID_NODE)
}

/// Write options read from `EsjsonWriteOptions`; the strings are borrowed
/// from the caller for the duration of the call (nothing is copied).
struct WriteCfg<'a> {
    opts: WriteOptions,
    indent: Option<&'a [u8]>,
    item_sep: &'a [u8],
    key_sep: &'a [u8],
}

impl WriteCfg<'_> {
    fn layout(&self) -> Layout<'_> {
        Layout { indent: self.indent, item_sep: self.item_sep, key_sep: self.key_sep }
    }
}

/// # Safety
/// `o` is NULL or points to options whose strings stay valid for `'a`.
unsafe fn write_cfg<'a>(o: *const EsjsonWriteOptions) -> Option<WriteCfg<'a>> {
    let mut cfg = WriteCfg { opts: WriteOptions::default(), indent: None, item_sep: b",", key_sep: b":" };
    if o.is_null() {
        return Some(cfg);
    }
    // SAFETY: caller passes a valid pointer; struct_size checked first.
    let size = unsafe { ptr::read_unaligned(o.cast::<usize>()) };
    if size != core::mem::size_of::<EsjsonWriteOptions>() {
        return None;
    }
    // SAFETY: size verified.
    let o = unsafe { &*o };
    cfg.opts.ascii_only = o.flags & ESJSON_WRITE_ENSURE_ASCII != 0;
    cfg.opts.allow_nan = o.flags & ESJSON_WRITE_ALLOW_NAN != 0;
    cfg.opts.sort_keys = o.flags & ESJSON_WRITE_SORT_KEYS != 0;
    if o.max_depth != 0 {
        cfg.opts.max_depth = o.max_depth;
    }
    if !o.indent.is_null() {
        // SAFETY: caller contract.
        cfg.indent = Some(unsafe { slice(o.indent, o.indent_len) }?);
    }
    if !o.item_sep.is_null() {
        // SAFETY: caller contract.
        cfg.item_sep = unsafe { slice(o.item_sep, o.item_sep_len) }?;
    }
    if !o.key_sep.is_null() {
        // SAFETY: caller contract.
        cfg.key_sep = unsafe { slice(o.key_sep, o.key_sep_len) }?;
    }
    Some(cfg)
}

/// Hands a copy of `v` to C: NUL terminated, freed with `esjson_free`.
/// `ESJSON_E_OUT_OF_MEMORY` (and `*out` unchanged) if the copy cannot be
/// allocated.
fn export_buffer(v: &[u8], out: *mut *mut c_char, out_len: *mut usize) -> c_int {
    let len = v.len();
    let Some(total) = len.checked_add(1 + HEADER) else {
        return ESJSON_E_OUT_OF_MEMORY;
    };
    // Header with the allocation size, so esjson_free needs no length. The
    // allocation has exactly `total` bytes (try_reserve_exact on an empty
    // vector), so into_boxed_slice does not reallocate.
    let mut buf = Vec::new();
    if buf.try_reserve_exact(total).is_err() {
        return ESJSON_E_OUT_OF_MEMORY;
    }
    buf.extend_from_slice(&total.to_ne_bytes());
    buf.extend_from_slice(v);
    buf.push(0);
    let boxed = buf.into_boxed_slice();
    let p = Box::into_raw(boxed) as *mut u8;
    // SAFETY: out/out_len are non-null (checked by callers); the data
    // starts after the header.
    unsafe {
        *out = p.add(HEADER).cast();
        if !out_len.is_null() {
            *out_len = len;
        }
    }
    ESJSON_OK
}

const HEADER: usize = core::mem::size_of::<usize>();

/// Frees a buffer returned by `esjson_serialize` / `esjson_writer_finish`
/// (NULL is ignored).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn esjson_free(p: *mut c_char) {
    if p.is_null() {
        return;
    }
    // SAFETY: `p` was produced by export_buffer: the allocation starts
    // HEADER bytes earlier and its first word holds the total size.
    unsafe {
        let base = (p as *mut u8).sub(HEADER);
        let mut sz = [0u8; HEADER];
        ptr::copy_nonoverlapping(base, sz.as_mut_ptr(), HEADER);
        let total = usize::from_ne_bytes(sz);
        drop(Box::from_raw(ptr::slice_from_raw_parts_mut(base, total)));
    }
}

fn write_status(e: WriteError) -> c_int {
    match e {
        WriteError::InvalidNode => ESJSON_E_INVALID_ARGUMENT,
        WriteError::NonFinite => ESJSON_E_NONFINITE,
        WriteError::DepthLimit => ESJSON_E_DEPTH,
        WriteError::InvalidState => ESJSON_E_STATE,
        WriteError::InvalidUtf8 => ESJSON_E_UTF8,
        WriteError::OutOfMemory => ESJSON_E_OUT_OF_MEMORY,
        _ => ESJSON_E_INTERNAL,
    }
}

/// Serializes `node` of `doc`. On success `*out` holds a NUL terminated
/// buffer of `*out_len` bytes; free it with `esjson_free`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn esjson_serialize(
    doc: *const EsjsonDoc,
    node: usize,
    opts: *const EsjsonWriteOptions,
    out: *mut *mut c_char,
    out_len: *mut usize,
) -> c_int {
    ffi(ESJSON_E_INTERNAL, || {
        if out.is_null() {
            return ESJSON_E_INVALID_ARGUMENT;
        }
        // SAFETY: non-null.
        unsafe { *out = ptr::null_mut() };
        // SAFETY: caller contract.
        let (Some(d), Some(cfg)) = (unsafe { doc_ref(doc) }, unsafe { write_cfg(opts) }) else {
            return ESJSON_E_INVALID_ARGUMENT;
        };
        match d.serialize(node, &cfg.layout(), &cfg.opts) {
            Ok(v) => export_buffer(&v, out, out_len),
            Err(e) => write_status(e),
        }
    })
}

/// Creates a streaming writer (`opts` may be NULL: compact output).
/// Returns NULL on invalid options or when out of memory. Free with
/// `esjson_writer_free`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn esjson_writer_new(opts: *const EsjsonWriteOptions) -> *mut EsjsonWriter {
    ffi(ptr::null_mut(), || {
        // SAFETY: caller contract.
        let Some(cfg) = (unsafe { write_cfg(opts) }) else {
            return ptr::null_mut();
        };
        match Writer::try_new(cfg.opts, cfg.indent, cfg.item_sep, cfg.key_sep) {
            Ok(w) => Box::into_raw(Box::new(EsjsonWriter { w })),
            Err(_) => ptr::null_mut(),
        }
    })
}

/// Frees a writer (NULL is ignored).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn esjson_writer_free(w: *mut EsjsonWriter) {
    if !w.is_null() {
        // SAFETY: created by esjson_writer_new.
        let _ = catch_unwind(AssertUnwindSafe(|| drop(unsafe { Box::from_raw(w) })));
    }
}

fn with_writer(w: *mut EsjsonWriter, f: impl FnOnce(&mut Writer) -> Result<(), WriteError>) -> c_int {
    ffi(ESJSON_E_INTERNAL, || {
        // SAFETY: caller passes a writer from esjson_writer_new or NULL.
        let Some(w) = (unsafe { w.as_mut() }) else {
            return ESJSON_E_INVALID_ARGUMENT;
        };
        match f(&mut w.w) {
            Ok(()) => ESJSON_OK,
            Err(e) => write_status(e),
        }
    })
}

/// Writes `null`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn esjson_writer_null(w: *mut EsjsonWriter) -> c_int {
    with_writer(w, Writer::null)
}
/// Writes `true`/`false`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn esjson_writer_bool(w: *mut EsjsonWriter, v: bool) -> c_int {
    with_writer(w, |w| w.boolean(v))
}
/// Writes a signed integer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn esjson_writer_int64(w: *mut EsjsonWriter, v: i64) -> c_int {
    with_writer(w, |w| w.int(v))
}
/// Writes an unsigned integer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn esjson_writer_uint64(w: *mut EsjsonWriter, v: u64) -> c_int {
    with_writer(w, |w| w.uint(v))
}
/// Writes a double (shortest round-trip form).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn esjson_writer_double(w: *mut EsjsonWriter, v: f64) -> c_int {
    with_writer(w, |w| w.float(v))
}
/// Writes a string of `len` UTF-8 bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn esjson_writer_string(w: *mut EsjsonWriter, s: *const c_char, len: usize) -> c_int {
    // SAFETY: caller contract.
    let Some(s) = (unsafe { slice(s, len) }) else {
        return ESJSON_E_INVALID_ARGUMENT;
    };
    with_writer(w, |w| w.string(s))
}
/// Writes an object key of `len` UTF-8 bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn esjson_writer_key(w: *mut EsjsonWriter, s: *const c_char, len: usize) -> c_int {
    // SAFETY: caller contract.
    let Some(s) = (unsafe { slice(s, len) }) else {
        return ESJSON_E_INVALID_ARGUMENT;
    };
    with_writer(w, |w| w.key(s))
}
/// Begins an array.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn esjson_writer_begin_array(w: *mut EsjsonWriter) -> c_int {
    with_writer(w, Writer::begin_array)
}
/// Ends an array.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn esjson_writer_end_array(w: *mut EsjsonWriter) -> c_int {
    with_writer(w, Writer::end_array)
}
/// Begins an object.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn esjson_writer_begin_object(w: *mut EsjsonWriter) -> c_int {
    with_writer(w, Writer::begin_object)
}
/// Ends an object.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn esjson_writer_end_object(w: *mut EsjsonWriter) -> c_int {
    with_writer(w, Writer::end_object)
}

/// Takes the finished document (`ESJSON_E_STATE` if incomplete). On
/// success `*out` must be freed with `esjson_free`; the writer can then
/// only be freed. If the copy cannot be allocated
/// (`ESJSON_E_OUT_OF_MEMORY`), the document stays in the writer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn esjson_writer_finish(
    w: *mut EsjsonWriter,
    out: *mut *mut c_char,
    out_len: *mut usize,
) -> c_int {
    if out.is_null() {
        return ESJSON_E_INVALID_ARGUMENT;
    }
    // SAFETY: non-null.
    unsafe { *out = ptr::null_mut() };
    with_writer(w, |w| {
        let v = w.output().ok_or(WriteError::InvalidState)?;
        if export_buffer(v, out, out_len) != ESJSON_OK {
            // The document stays in the writer: finish can be retried.
            return Err(WriteError::OutOfMemory);
        }
        w.take_output();
        Ok(())
    })
}
