//! The C API through its exported entry points, used the way C callers use
//! them: arbitrary documents and options (wrong struct sizes, NULL
//! pointers, odd separators and limits), arbitrary node ids, indices and
//! keys, and arbitrary writer call sequences with arbitrary strings.
//!
//! Nothing may crash or trip AddressSanitizer, no call may report an
//! internal error (a caught panic), every status must be a documented one,
//! and every buffer handed out must be NUL terminated, valid UTF-8 and
//! parse again. Input layout: one byte with the length of the script, the
//! script (choices for options and operations), then the JSON text.
#![no_main]
use core::ffi::{CStr, c_char, c_int};
use core::ptr;

use esjson::*;
use libfuzzer_sys::fuzz_target;

/// Choices read from the script; zeros once it is exhausted.
struct Script<'a>(&'a [u8]);

impl Script<'_> {
    fn byte(&mut self) -> u8 {
        let (b, rest) = self.0.split_first().map_or((0, &[][..]), |(b, r)| (*b, r));
        self.0 = rest;
        b
    }
    fn bytes(&mut self, max: usize) -> &[u8] {
        let n = (self.byte() as usize).min(max).min(self.0.len());
        let (b, rest) = self.0.split_at(n);
        self.0 = rest;
        b
    }
    /// Node ids and indices: small values, special values or arbitrary.
    fn index(&mut self, known: &[usize]) -> usize {
        match self.byte() % 8 {
            0 => usize::MAX,
            1 => usize::MAX - 1,
            2 => 1 << 40,
            3 | 4 => known.get(self.byte() as usize % known.len().max(1)).copied().unwrap_or(0),
            _ => self.byte() as usize,
        }
    }
}

/// A status must be a documented one, and never an internal error.
fn status(st: c_int) -> c_int {
    assert!(
        st == ESJSON_OK || (1..=ESJSON_E_OUT_OF_MEMORY).contains(&st) || (ESJSON_E_INVALID_ARGUMENT..=ESJSON_E_DEPTH).contains(&st),
        "undocumented status {st}"
    );
    st
}

/// True if output written with these options must be JSON: indentation of
/// whitespace, separators of whitespace around `,` and `:` (like
/// `json.dumps`, the writers accept any separators).
///
/// # Safety
/// The option pointers are valid for their lengths.
unsafe fn standard(o: Option<&EsjsonWriteOptions>) -> bool {
    let Some(o) = o else { return true };
    // SAFETY: as above.
    let bytes = |p: *const c_char, n: usize| if p.is_null() { None } else { Some(unsafe { core::slice::from_raw_parts(p.cast::<u8>(), n) }) };
    let ws = |b: &u8| b" \t\n\r".contains(b);
    let sep = |b: Option<&[u8]>, c: u8| b.is_none_or(|b| b.iter().filter(|&&x| x == c).count() == 1 && b.iter().all(|x| *x == c || ws(x)));
    bytes(o.indent, o.indent_len).is_none_or(|b| b.iter().all(ws))
        && sep(bytes(o.item_sep, o.item_sep_len), b',')
        && sep(bytes(o.key_sep, o.key_sep_len), b':')
}

/// Checks a buffer handed out by the library: NUL terminated at `len`, and
/// (with `json`) valid UTF-8 and JSON that parses. Frees it.
///
/// # Safety
/// `p` points to `len + 1` readable bytes.
unsafe fn check_output(p: *mut c_char, len: usize, json: bool) {
    assert!(!p.is_null());
    // SAFETY: the library hands out `len` bytes plus a NUL.
    let bytes = unsafe { core::slice::from_raw_parts(p.cast::<u8>(), len + 1) };
    assert_eq!(bytes[len], 0, "missing NUL terminator");
    let text = &bytes[..len];
    if !json {
        // SAFETY: from the library.
        unsafe { esjson_free(p) };
        return;
    }
    assert!(core::str::from_utf8(text).is_ok(), "output is not UTF-8");
    let opts = EsjsonParseOptions {
        struct_size: size_of::<EsjsonParseOptions>(),
        flags: ESJSON_PARSE_ALLOW_NAN,
        max_depth: 1 << 20,
        max_int_digits: 0,
    };
    let mut doc = ptr::null_mut();
    // SAFETY: valid buffers.
    let st = unsafe { esjson_parse(text.as_ptr().cast(), len, &opts, &mut doc, ptr::null_mut()) };
    assert_eq!(st, ESJSON_OK, "output does not parse: {:?}", String::from_utf8_lossy(text));
    // SAFETY: from esjson_parse / NULL; from the library.
    unsafe {
        esjson_doc_free(doc);
        esjson_free(p);
    }
}

/// Parse options from the script (sometimes NULL or with a wrong size).
fn parse_options(s: &mut Script<'_>) -> Option<EsjsonParseOptions> {
    let b = s.byte();
    (b & 0x80 == 0).then(|| EsjsonParseOptions {
        struct_size: if b & 0x40 != 0 { 3 } else { size_of::<EsjsonParseOptions>() },
        flags: u32::from(b & 0x0F),
        max_depth: [0, 1, 2, 8][usize::from(s.byte() % 4)],
        max_int_digits: [0, 1, 20, 4300][usize::from(s.byte() % 4)],
    })
}

/// Write options from the script; the separators point into `text`.
fn write_options(s: &mut Script<'_>, text: &[u8]) -> Option<EsjsonWriteOptions> {
    let b = s.byte();
    let piece = |s: &mut Script<'_>| -> (*const c_char, usize) {
        match s.byte() % 4 {
            0 => (ptr::null(), 0),
            1 => (ptr::null(), 3), // NULL with a length: invalid
            _ => {
                let start = (s.byte() as usize).min(text.len());
                let len = (s.byte() as usize % 4).min(text.len() - start);
                (text[start..].as_ptr().cast(), len)
            }
        }
    };
    let (indent, indent_len) = piece(s);
    let (item_sep, item_sep_len) = piece(s);
    let (key_sep, key_sep_len) = piece(s);
    (b & 0x80 == 0).then(|| EsjsonWriteOptions {
        struct_size: if b & 0x40 != 0 { 1 } else { size_of::<EsjsonWriteOptions>() },
        flags: u32::from(b & 0x07),
        indent,
        indent_len,
        item_sep,
        item_sep_len,
        key_sep,
        key_sep_len,
        max_depth: [0, 1, 3, 64][usize::from(s.byte() % 4)],
    })
}

fn opt_ptr<T>(o: &Option<T>) -> *const T {
    o.as_ref().map_or(ptr::null(), |o| o as *const T)
}

/// Reads and checks a string the library returns (`len` bytes plus NUL).
///
/// # Safety
/// `p` is NULL or valid for `len + 1` bytes while the document lives.
unsafe fn check_string(p: *const c_char, len: usize) {
    if !p.is_null() {
        // SAFETY: as above.
        let bytes = unsafe { core::slice::from_raw_parts(p.cast::<u8>(), len + 1) };
        assert_eq!(bytes[len], 0);
    }
}

fn documents(s: &mut Script<'_>, text: &[u8]) {
    let popts = parse_options(s);
    let with_err = s.byte() & 1 == 0;
    let mut err = EsjsonError::default();
    let err_ptr = if with_err { &mut err as *mut EsjsonError } else { ptr::null_mut() };
    let mut doc = ptr::null_mut();
    // SAFETY: valid buffers and options (or NULL).
    let st = status(unsafe { esjson_parse(text.as_ptr().cast(), text.len(), opt_ptr(&popts), &mut doc, err_ptr) });
    // SAFETY: as above.
    let vst = status(unsafe { esjson_validate(text.as_ptr().cast(), text.len(), opt_ptr(&popts), ptr::null_mut()) });
    if st == ESJSON_OK {
        assert!(!doc.is_null());
        // validate checks a subset of parse's rules.
        assert_eq!(vst, ESJSON_OK, "parsed but does not validate");
    } else {
        assert!(doc.is_null());
    }
    if with_err {
        assert_eq!(err.code, st);
        assert!(err.offset <= text.len() && err.line >= 1 && err.column >= 1);
    }
    // Invalid arguments are reported, not dereferenced.
    // SAFETY: NULL pointers are allowed and must be rejected.
    unsafe {
        assert_eq!(esjson_parse(text.as_ptr().cast(), text.len(), ptr::null(), ptr::null_mut(), ptr::null_mut()), ESJSON_E_INVALID_ARGUMENT);
        let mut d = ptr::null_mut();
        assert_eq!(esjson_parse(ptr::null(), 1, ptr::null(), &mut d, ptr::null_mut()), ESJSON_E_INVALID_ARGUMENT);
        assert!(d.is_null());
        assert_eq!(esjson_get_type(ptr::null(), 0), 0);
        assert_eq!(esjson_doc_root(ptr::null()), ESJSON_INVALID_NODE);
    }
    if doc.is_null() {
        return;
    }
    // SAFETY: a live document from esjson_parse.
    let root = unsafe { esjson_doc_root(doc) };
    let mut known = vec![root];
    for _ in 0..64 {
        let op = s.byte();
        let node = s.index(&known);
        let index = s.index(&[0, 1, 2]);
        let mut len = usize::MAX;
        // SAFETY: a live document; out pointers are valid locals.
        unsafe {
            match op % 13 {
                0 => assert!(esjson_get_type(doc, node) <= 7),
                1 => {
                    let mut b = false;
                    status(esjson_get_bool(doc, node, &mut b));
                }
                2 => {
                    let mut i = 0i64;
                    status(esjson_get_int64(doc, node, &mut i));
                }
                3 => {
                    let mut f = 0f64;
                    status(esjson_get_double(doc, node, &mut f));
                }
                4 => check_string(esjson_get_string(doc, node, &mut len), len),
                5 => check_string(esjson_get_number_text(doc, node, &mut len), len),
                6 => {
                    let _ = esjson_length(doc, node);
                }
                7 => known.push(esjson_array_get(doc, node, index)),
                8 => check_string(esjson_object_key(doc, node, index, &mut len), len),
                9 => known.push(esjson_object_value(doc, node, index)),
                10 => {
                    let key = s.bytes(16);
                    known.push(esjson_object_find(doc, node, key.as_ptr().cast(), key.len()));
                }
                11 => {
                    let wopts = write_options(s, text);
                    let mut out = ptr::null_mut();
                    let mut out_len = 0;
                    let st = status(esjson_serialize(doc, node, opt_ptr(&wopts), &mut out, &mut out_len));
                    if st == ESJSON_OK {
                        check_output(out, out_len, standard(wopts.as_ref()));
                    } else {
                        assert!(out.is_null());
                    }
                }
                _ => {
                    // Accessors with NULL out pointers.
                    assert!(status(esjson_get_bool(doc, node, ptr::null_mut())) != ESJSON_OK);
                    let _ = esjson_get_string(doc, node, ptr::null_mut());
                }
            }
        }
        known.retain(|&n| n != ESJSON_INVALID_NODE);
        known.truncate(32);
    }
    // SAFETY: from esjson_parse, freed once.
    unsafe { esjson_doc_free(doc) };
}

fn writer(s: &mut Script<'_>, text: &[u8]) {
    let wopts = write_options(s, text);
    // SAFETY: options (or NULL) with separators pointing into `text`.
    let w = unsafe { esjson_writer_new(opt_ptr(&wopts)) };
    if w.is_null() {
        return;
    }
    let mut finished = false;
    for _ in 0..64 {
        let op = s.byte();
        // SAFETY: a live writer; string pointers into `text` or NULL.
        unsafe {
            let st = match op % 12 {
                0 => esjson_writer_null(w),
                1 => esjson_writer_bool(w, op & 0x80 != 0),
                2 => esjson_writer_int64(w, i64::from(s.byte() as i8) << (s.byte() % 64)),
                3 => esjson_writer_uint64(w, u64::MAX >> (s.byte() % 64)),
                4 => esjson_writer_double(w, [0.5, -0.0, f64::NAN, f64::INFINITY, 1e300, 5e-324][usize::from(s.byte() % 6)]),
                5 | 6 => {
                    let start = (s.byte() as usize).min(text.len());
                    let len = (s.byte() as usize).min(text.len() - start);
                    let (p, len) = if op & 0x80 != 0 { (ptr::null(), len.max(1)) } else { (text[start..].as_ptr().cast(), len) };
                    if op % 12 == 5 { esjson_writer_string(w, p, len) } else { esjson_writer_key(w, p, len) }
                }
                7 => esjson_writer_begin_array(w),
                8 => esjson_writer_end_array(w),
                9 => esjson_writer_begin_object(w),
                10 => esjson_writer_end_object(w),
                _ => {
                    let mut out = ptr::null_mut();
                    let mut out_len = 0;
                    let st = esjson_writer_finish(w, &mut out, &mut out_len);
                    if st == ESJSON_OK && !finished {
                        check_output(out, out_len, standard(wopts.as_ref()));
                        finished = true;
                    } else if st == ESJSON_OK {
                        esjson_free(out);
                    } else {
                        assert!(out.is_null());
                    }
                    st
                }
            };
            status(st);
        }
    }
    // SAFETY: from esjson_writer_new, freed once.
    unsafe { esjson_writer_free(w) };
}

fuzz_target!(|data: &[u8]| {
    let Some((&n, rest)) = data.split_first() else { return };
    let (script, text) = rest.split_at((n as usize).min(rest.len()));
    let mut s = Script(script);
    for code in [s.byte() as c_int, ESJSON_E_OUT_OF_MEMORY, -1, 1000] {
        // SAFETY: always a static NUL-terminated string.
        assert!(!unsafe { CStr::from_ptr(esjson_status_message(code)) }.to_bytes().is_empty());
    }
    documents(&mut s, text);
    writer(&mut s, text);
    // SAFETY: NULL is accepted by every free function.
    unsafe {
        esjson_free(ptr::null_mut());
        esjson_doc_free(ptr::null_mut());
        esjson_writer_free(ptr::null_mut());
    }
});
