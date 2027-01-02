//! `json.dumps` for CPython: an encoder over Python objects that reproduces
//! the output, the error messages and (on 3.14+) the exception notes of
//! CPython's C encoder.
//!
//! The encoder is recursive, guarded exactly like CPython's own encoder:
//! every container level and every `default()` result goes through
//! `Py_EnterRecursiveCall` (which on 3.14+ checks the real remaining C
//! stack) *and* through esjson's own depth limit (`MAX_DEPTH`). Recursion is
//! used for speed (return addresses predict perfectly; an explicit frame
//! stack costs an indirect branch per step).
//!
//! Reference discipline: a child is encoded from a *borrowed* reference only
//! if it is an exact `str`/`int`/`float`/`bool`/`None` whose encoding cannot
//! run Python code (so nothing can mutate the container meanwhile). Every
//! other child is turned into an owned reference first, like CPython does
//! since gh-142831. The lean encoder (`lean`), used for the common
//! configurations, also borrows nested lists and dicts, and owns them before
//! any step that may run Python code.

use core::cell::RefCell;
use core::ffi::c_int;
use core::sync::atomic::Ordering;
use std::collections::HashSet;

use esjson_core::format::Layout;
use esjson_core::{Buf, escape, number};

use super::api::{
    FLAG_ADD_NOTES, FLAG_DICT_ITEMS_SNAPSHOT, FLAG_EMPTY_DICT_SHORTCUT, FLAG_FREE_THREADED, MAX_DEPTH, Obj, Ssize,
};
use super::fast::{
    self, LAYOUT_DICT, LAYOUT_FLOAT, LAYOUT_INT, LAYOUT_LIST, LAYOUT_STR, LAYOUT_STR_KINDS, LAYOUT_TUPLE, StrView,
};
use super::out::{Out, Target};
use super::{
    Api, PyErrSet, PyRef, PyResult, RaiseCode, arg_i64, call, fast_args, guard, int, raise, str_data, type_of,
};

mod lean;

/// Dumps flags (must match `esjson/__init__.py`).
pub(super) const D_ASCII: u32 = 1;
pub(super) const D_ALLOW_NAN: u32 = 2;
pub(super) const D_SORT_KEYS: u32 = 4;
pub(super) const D_SKIPKEYS: u32 = 8;
pub(super) const D_CHECK_CIRCULAR: u32 = 16;
pub(super) const D_BYTES: u32 = 32;

const TPFLAGS_LONG_SUBCLASS: u64 = 1 << 24;
const TPFLAGS_LIST_SUBCLASS: u64 = 1 << 25;
const TPFLAGS_TUPLE_SUBCLASS: u64 = 1 << 26;
const TPFLAGS_UNICODE_SUBCLASS: u64 = 1 << 28;
const TPFLAGS_DICT_SUBCLASS: u64 = 1 << 29;

/// Recursion levels below this depth skip `Py_EnterRecursiveCall`.
const SHALLOW_DEPTH: usize = 32;

/// Number of ancestors checked by linear scan before the hash set is used.
const MARKER_SCAN: usize = 32;

/// Output room made at the start of every list or dict item (and of the
/// document): enough for everything of bounded size that one item writes
/// without checking — a separator and a key separator of up to two bytes,
/// the window of a short key (`MAX_SHORT_KEY_LEN`), one literal or number
/// (`MAX_NUMBER_LEN`), an opening bracket or the brackets of an empty
/// container. Everything else (strings, longer separators, indentation, big
/// integers, closing brackets) makes its own room first.
const ITEM_ROOM: usize = 256;
const _: () = assert!(2 + escape::MAX_SHORT_KEY_LEN + 2 + number::MAX_NUMBER_LEN + 2 <= ITEM_ROOM);

/// Largest output buffer kept around between calls.
const KEEP_BUFFER: usize = 1 << 20;

/// `dump()` hands the output to `fp.write` in pieces of at least this many
/// bytes (the last one may be smaller), each ending after a complete value.
const CHUNK: usize = 64 * 1024;

thread_local! {
    static BUFFER: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// Note kinds understood by the Python helper `_note`.
enum Note<'k> {
    ListItem(Ssize),
    DictItem(&'k PyRef),
    Object,
}

struct Encoder<'a> {
    a: &'a Api,
    out: Out<'a>,
    flags: u32,
    indent: Option<&'a [u8]>,
    item_sep: &'a [u8],
    key_sep: &'a [u8],
    default: Obj,
    /// Ids of the containers / default() inputs being encoded (ancestors of
    /// the current value), in nesting order. Checked linearly for the first
    /// MARKER_SCAN entries; deeper entries are also kept in `deep_markers`
    /// so the check stays O(1) for adversarially deep structures.
    markers: [usize; MARKER_SCAN],
    n_markers: usize,
    deep_markers: Option<HashSet<usize>>,
    surrogates: bool,
    /// Separators for [`escape::write_short_key`] (single-line output with
    /// separators of one or two bytes).
    short_seps: Option<escape::ShortSeps>,
    max_depth: usize,
    /// Current recursion depth (containers and default() results).
    depth: usize,
    /// Indentation level: number of open containers.
    level: usize,
    /// The file of `dump()` (its `write` method is looked up for every
    /// piece, like `json.dump` does), or NULL for `dumps()`/`dumpb()`.
    fp: Obj,
    /// `fp.write` failed: its exception passes through without notes.
    write_failed: bool,
    /// The layouts [`scalar_window`] reads are verified.
    fast_scalars: bool,
    /// The lean encoder is used (see `lean`).
    lean: bool,
    /// Number of lean levels (containers of the lean encoder being encoded,
    /// the first entries of `markers`).
    lean_n: usize,
    /// Per lean level (`markers` index): the key of the member being
    /// encoded, if its value is a lean container, else NULL.
    lean_keys: [Obj; MARKER_SCAN],
    /// Lean levels whose container (bit `i`) or key is an owned reference.
    lean_owned: u32,
    lean_owned_keys: u32,
    /// Advanced by every lean step that may run Python code.
    lean_epoch: u64,
    /// One bit per lean level's container (see `lean_push`).
    lean_filter: u64,
    /// Written keys (see `lean::KeyCache`), made from the 8th dict on.
    key_cache: Option<lean::KeyCache>,
    /// The cache is made at the dict that counts this down to 0.
    key_cache_in: u32,
    /// Items of the dicts finished by the lean encoder (wraps).
    dict_items: u32,
}

/// The room function for the core's `try_` string writers: makes room for
/// `n` more bytes, fallibly (piece by piece for long strings, so a long
/// string never reserves much more than it needs).
#[inline(always)]
fn make_room(out: &mut Out<'_>, n: usize) -> PyResult<()> {
    if out.spare() >= n { Ok(()) } else { out.grow(n) }
}

/// Writes the most common scalars into `v` — `None`, `True`, `False`, exact
/// ints read in place, finite exact floats and short exact ASCII strings
/// that need no escaping — and returns the length; `None` (nothing useful
/// written) for anything else. Needs the layouts of `Encoder::fast_scalars`;
/// `r` is kept alive by the caller, and nothing here runs Python code.
#[inline(always)]
fn scalar_window(a: &Api, ascii: bool, r: Obj, v: &mut number::NumberWindow) -> Option<usize> {
    let l = &a.layout;
    if r == a.none {
        v[..4].copy_from_slice(b"null");
        return Some(4);
    }
    if r == a.true_ {
        v[..4].copy_from_slice(b"true");
        return Some(4);
    }
    if r == a.false_ {
        v[..5].copy_from_slice(b"false");
        return Some(5);
    }
    // SAFETY: live object.
    let t = unsafe { type_of(a, r) };
    if t == a.int_type {
        // SAFETY: exact int, verified layout.
        return Some(number::format_i64(v, unsafe { fast::small_int(l, r) }?));
    }
    if t == a.float_type {
        // SAFETY: exact float, verified ob_fval offset.
        let x = unsafe { fast::float_value(l, r) };
        return x.is_finite().then(|| number::format_f64_repr(v, x));
    }
    if t == a.str_type {
        // SAFETY: exact str, kept alive by the caller; no Python code runs
        // while its bytes are used.
        let b = unsafe { fast::ascii_str(l, r) }?;
        return escape::format_short_str(v.first_chunk_mut()?, b, ascii);
    }
    None
}

impl<'a> Encoder<'a> {
    #[inline(always)]
    fn flag(&self, f: u32) -> bool {
        self.flags & f != 0
    }

    #[inline(always)]
    fn layout(&self) -> Layout<'a> {
        Layout { indent: self.indent, item_sep: self.item_sep, key_sep: self.key_sep }
    }

    /// Makes room for `n` more bytes of output. Every write is covered by a
    /// call with an upper bound of what it appends (including the fixed-size
    /// windows of the core writers), either its own or the one of its item
    /// (`ITEM_ROOM`), so the writes themselves never reallocate; growing
    /// here is fallible and raises `MemoryError` instead of aborting.
    #[inline(always)]
    fn room(&mut self, n: usize) -> PyResult<()> {
        // Spare capacity (cannot underflow; unchecked like Vec's own check).
        if self.out.spare() >= n { Ok(()) } else { self.grow(n) }
    }

    #[cold]
    #[inline(never)]
    fn grow(&mut self, n: usize) -> PyResult<()> {
        self.out.grow(n)
    }

    /// Appends the first `n` bytes of `b` (a separator or a literal) with
    /// one fixed-size store, within the room made for them. Written by
    /// hand: as a call to `extend_from_slice` (`append_elements` and
    /// `memcpy`), which LLVM chose for some layouts of the list loop, these
    /// few bytes cost more than the item they separate.
    #[inline(always)]
    fn put_small<const N: usize>(&mut self, b: &[u8; N], n: usize) {
        debug_assert!(n <= N);
        let len = self.out.len();
        if self.out.capacity() - len >= N {
            // SAFETY: `N` bytes of spare capacity after the length (checked);
            // the first `n` of them are written by this store, so the new
            // length covers initialized bytes only.
            unsafe {
                self.out.as_mut_ptr().add(len).cast::<[u8; N]>().write_unaligned(*b);
                self.out.set_len(len + n.min(N));
            }
        } else {
            // Not reached: every write has its room (`room`).
            self.out.extend_from_slice(&b[..n.min(N)]);
        }
    }

    #[inline(always)]
    fn newline(&mut self, level: usize) -> PyResult<()> {
        if let Some(ind) = self.indent {
            self.room(ind.len().saturating_mul(level).saturating_add(1))?;
            let l = self.layout();
            l.newline(&mut self.out, level);
        }
        Ok(())
    }

    /// The key separator (`": "` or `":"` nearly always): fixed-size
    /// writes instead of a variable-length copy.
    #[inline(always)]
    fn key_separator(&mut self) -> PyResult<()> {
        match self.key_sep {
            [a] => self.out.push(*a),
            [a, b] => self.put_small(&[*a, *b], 2),
            sep => {
                self.room(sep.len())?;
                self.out.extend_from_slice(sep);
            }
        }
        Ok(())
    }

    #[inline(always)]
    fn separator(&mut self) -> PyResult<()> {
        match self.item_sep {
            [a] => self.out.push(*a),
            [a, b] => self.put_small(&[*a, *b], 2),
            sep => {
                self.room(sep.len())?;
                self.out.extend_from_slice(sep);
            }
        }
        self.newline(self.level)
    }

    // ---------------------------------------------------------------- scalars

    /// Writes a `str` (or subclass) as a JSON string.
    #[inline]
    fn write_str(&mut self, o: Obj) -> PyResult<()> {
        // SAFETY: `o` is a str instance kept alive by the caller.
        let d = unsafe { str_data(self.a, o) }?;
        let ascii = self.flag(D_ASCII);
        if d.surrogates && !ascii {
            self.surrogates = true;
        }
        escape::try_write_str(&mut self.out, d.bytes(), ascii, make_room)
    }

    /// Writes an exact `str` from its internal representation when the
    /// layout is verified (no UTF-8 conversion, nothing cached in the
    /// object), else through `PyUnicode_AsUTF8AndSize`.
    #[inline(always)]
    fn write_exact_str(&mut self, p: Obj) -> PyResult<()> {
        let l = &self.a.layout;
        let ascii = self.flag(D_ASCII);
        if l.has(LAYOUT_STR_KINDS) {
            // SAFETY: exact str, alive for this call.
            if let Some(v) = unsafe { fast::str_view(l, p) } {
                return self.write_str_view(v);
            }
        } else if l.has(LAYOUT_STR) {
            // SAFETY: exact str, alive for this call.
            if let Some(b) = unsafe { fast::ascii_str(l, p) } {
                return escape::try_write_str(&mut self.out, b, ascii, make_room);
            }
        }
        self.write_str(p)
    }

    /// Writes the characters of a compact `str` (runs no Python code).
    #[inline(always)]
    fn write_str_view(&mut self, v: StrView<'_>) -> PyResult<()> {
        let ascii = self.flag(D_ASCII);
        match v {
            StrView::Ascii(b) => escape::try_write_str(&mut self.out, b, ascii, make_room),
            StrView::Ucs1(u) => escape::try_write_units(&mut self.out, u, ascii, make_room).map(|_| ()),
            StrView::Ucs2(u) => {
                self.surrogates |= escape::try_write_units(&mut self.out, u, ascii, make_room)?;
                Ok(())
            }
            StrView::Ucs4(u) => {
                self.surrogates |= escape::try_write_units(&mut self.out, u, ascii, make_room)?;
                Ok(())
            }
        }
    }

    /// Writes an `int` (or subclass) like `int.__repr__`.
    fn write_int(&mut self, o: Obj) -> PyResult<()> {
        let a = self.a;
        let mut overflow: c_int = 0;
        // SAFETY: int instance; GIL held.
        let v = unsafe { (a.long_as_long_long_and_overflow)(o, &mut overflow) };
        if overflow == 0 {
            // SAFETY: GIL held.
            if v == -1 && !unsafe { (a.err_occurred)() }.is_null() {
                return Err(PyErrSet);
            }
            self.room(number::MAX_NUMBER_LEN)?;
            number::write_i64(&mut self.out, v);
            return Ok(());
        }
        // Big int: int.__repr__ of the exact int value. PyNumber_Index
        // returns an exact int for int subclasses (3.10+), so an overridden
        // __repr__/__str__ is never called, like the stdlib.
        // SAFETY: GIL held.
        let exact = PyRef::owned(unsafe { (a.number_index)(o) })?;
        // SAFETY: GIL held. Honors sys.get_int_max_str_digits().
        let s = PyRef::owned(unsafe { (a.object_str)(exact.as_ptr()) })?;
        // SAFETY: `s` is an exact str (ASCII digits).
        let d = unsafe { str_data(a, s.as_ptr()) }?;
        self.room(d.bytes().len())?;
        self.out.extend_from_slice(d.bytes());
        Ok(())
    }

    /// Writes a `float` (or subclass) like the stdlib encoder.
    fn write_float(&mut self, o: Obj) -> PyResult<()> {
        let a = self.a;
        // SAFETY: float instance; GIL held.
        let v = unsafe { (a.float_as_double)(o) };
        // SAFETY: GIL held.
        if v == -1.0 && !unsafe { (a.err_occurred)() }.is_null() {
            return Err(PyErrSet);
        }
        if !v.is_finite() && !self.flag(D_ALLOW_NAN) {
            return Err(raise(a, self.non_finite(), Some(o)));
        }
        self.room(number::MAX_NUMBER_LEN)?;
        number::write_f64_repr(&mut self.out, v);
        Ok(())
    }

    /// Writes `p` directly if it is an exact scalar whose encoding cannot
    /// run Python code (so `p` may be a borrowed reference). Returns false
    /// if the general path is needed.
    #[inline(always)]
    fn try_inline(&mut self, p: Obj) -> PyResult<bool> {
        // Literals and numbers fit in the item's room (strings make their own).
        let a = self.a;
        if p == a.none {
            self.put_small(b"null", 4);
            return Ok(true);
        }
        if p == a.true_ {
            self.put_small(b"true", 4);
            return Ok(true);
        }
        if p == a.false_ {
            self.put_small(b"false", 5);
            return Ok(true);
        }
        // SAFETY: live object.
        let t = unsafe { type_of(a, p) };
        let l = &a.layout;
        if t == a.str_type {
            self.write_exact_str(p)?;
            return Ok(true);
        }
        if t == a.int_type {
            if l.has(LAYOUT_INT) {
                // SAFETY: exact int.
                if let Some(v) = unsafe { fast::small_int(l, p) } {
                    number::write_i64(&mut self.out, v);
                    return Ok(true);
                }
            }
            let mut overflow: c_int = 0;
            // SAFETY: exact int; GIL held.
            let v = unsafe { (a.long_as_long_long_and_overflow)(p, &mut overflow) };
            if overflow != 0 {
                return Ok(false);
            }
            // SAFETY: GIL held.
            if v == -1 && !unsafe { (a.err_occurred)() }.is_null() {
                return Err(PyErrSet);
            }
            number::write_i64(&mut self.out, v);
            return Ok(true);
        }
        if t == a.float_type {
            let v = if l.has(LAYOUT_FLOAT) {
                // SAFETY: exact float, verified ob_fval offset.
                unsafe { fast::float_value(l, p) }
            } else {
                // SAFETY: exact float; cannot fail.
                unsafe { (a.float_as_double)(p) }
            };
            if !v.is_finite() && !self.flag(D_ALLOW_NAN) {
                return Ok(false); // error path: the message is formatted in Python
            }
            number::write_f64_repr(&mut self.out, v);
            return Ok(true);
        }
        Ok(false)
    }

    // ------------------------------------------------------------ bookkeeping

    #[inline]
    fn enter_marker(&mut self, o: Obj) -> PyResult<bool> {
        if !self.flag(D_CHECK_CIRCULAR) {
            return Ok(false);
        }
        let id = o as usize;
        let n = self.n_markers;
        if n < MARKER_SCAN {
            // The containers being encoded are the first `n` markers.
            if self.markers[..n].contains(&id) {
                return Err(raise(self.a, RaiseCode::Circular, None));
            }
            self.markers[n] = id;
            self.n_markers = n + 1;
            return Ok(true);
        }
        self.enter_deep_marker(id)
    }

    #[cold]
    fn enter_deep_marker(&mut self, id: usize) -> PyResult<bool> {
        if self.markers.contains(&id) || self.deep_markers.as_ref().is_some_and(|d| d.contains(&id)) {
            return Err(raise(self.a, RaiseCode::Circular, None));
        }
        self.deep_markers.get_or_insert_with(HashSet::new).insert(id);
        self.n_markers += 1;
        Ok(true)
    }

    #[inline(always)]
    fn leave_marker(&mut self, o: Obj, marker: bool) {
        if marker {
            // Markers are strictly nested: the last one is ours.
            self.n_markers -= 1;
            if self.n_markers >= MARKER_SCAN {
                self.leave_deep_marker(o);
            }
        }
    }

    #[cold]
    fn leave_deep_marker(&mut self, o: Obj) {
        if let Some(d) = self.deep_markers.as_mut() {
            d.remove(&(o as usize));
        }
    }

    /// `not o` for a container subclass (may run Python code: `__bool__`,
    /// `__len__`; the caller owns `o`).
    fn is_empty(&self, o: Obj) -> PyResult<bool> {
        // SAFETY: live object; GIL held.
        match unsafe { (self.a.object_is_true)(o) } {
            0 => Ok(true),
            1 => Ok(false),
            _ => Err(PyErrSet),
        }
    }

    /// The error code for a non-finite float with `allow_nan=False`: `dump()`
    /// reproduces `json.dump`'s message, `dumps()` that of `json.dumps`.
    fn non_finite(&self) -> RaiseCode {
        if self.fp.is_null() { RaiseCode::NonFinite } else { RaiseCode::NonFiniteDump }
    }

    /// For `dump()`: writes the output so far to `fp` once there is at least
    /// [`CHUNK`]. Called between the items of containers, where no borrowed
    /// reference is held and the caller re-reads sizes afterwards: `write` is
    /// Python code and may change any object (as `default` may).
    #[inline(always)]
    fn maybe_flush(&mut self) -> PyResult<()> {
        if !self.fp.is_null() && self.out.len() >= CHUNK { self.write_out() } else { Ok(()) }
    }

    /// `fp.write(<the output so far as str>)`, then empties the buffer.
    #[cold]
    #[inline(never)]
    fn write_out(&mut self) -> PyResult<()> {
        let a = self.a;
        let r = (|| {
            let chunk = super::str_from(a, self.out.bytes(), self.surrogates)?;
            // SAFETY: live object (the caller's argument); NUL-terminated name.
            let write = PyRef::owned(unsafe { (a.object_get_attr_string)(self.fp, c"write".as_ptr()) })?;
            call(a, write.as_ptr(), vec![chunk])
        })();
        if r.is_err() {
            self.write_failed = true;
            return Err(PyErrSet);
        }
        self.out.clear();
        self.surrogates = false;
        Ok(())
    }

    /// Enters one recursion level (esjson's limit + CPython's C stack guard).
    /// The first `SHALLOW_DEPTH` levels use at most a few KiB of stack, so
    /// CPython's check is only consulted beyond them.
    fn enter(&mut self) -> PyResult<()> {
        if self.depth >= self.max_depth {
            return Err(raise(self.a, RaiseCode::EncodeDepth, None));
        }
        if self.depth >= SHALLOW_DEPTH {
            // SAFETY: GIL held; paired with `leave` (same depth threshold).
            if unsafe { (self.a.enter_recursive_call)(c" while encoding a JSON object".as_ptr()) } != 0 {
                return Err(PyErrSet);
            }
        }
        self.depth += 1;
        Ok(())
    }

    fn leave(&mut self) {
        self.depth -= 1;
        if self.depth >= SHALLOW_DEPTH {
            // SAFETY: paired with the successful `enter` at this depth.
            unsafe { (self.a.leave_recursive_call)() };
        }
    }

    /// Adds a CPython 3.14 style note ("when serializing list item 0") to
    /// the pending exception.
    #[cold]
    fn note(&self, container: Obj, what: Note<'_>) {
        let a = self.a;
        // json.dump's own write calls are outside the encoder: no notes.
        if a.flags & FLAG_ADD_NOTES == 0 || self.write_failed {
            return;
        }
        let (Some(get), Some(set)) = (a.err_get_raised, a.err_set_raised) else {
            return;
        };
        let args = (|| -> PyResult<(i64, PyRef)> {
            Ok(match what {
                Note::ListItem(i) => (0, int(a, i as i64)?),
                Note::DictItem(k) => (1, k.clone_ref(a)),
                // SAFETY: None is valid.
                Note::Object => (2, unsafe { PyRef::borrowed(a, a.none) }),
            })
        })();
        let Ok((kind, key)) = args else { return };
        // dump(): the wording of json.dump's encoder (see `_note`).
        let kind = if self.fp.is_null() { kind } else { kind + 3 };
        // SAFETY: GIL held; an exception is set.
        let exc = unsafe { get() };
        if exc.is_null() {
            return;
        }
        let r = (|| {
            // SAFETY: valid objects.
            let (exc_ref, cont) = unsafe { (PyRef::borrowed(a, exc), PyRef::borrowed(a, container)) };
            call(a, a.note_fn, vec![exc_ref, int(a, kind)?, cont, key])
        })();
        if r.is_err() {
            // SAFETY: GIL held; drop the helper's own error.
            unsafe { (a.err_clear)() };
        }
        // SAFETY: steals our reference to `exc`.
        unsafe { set(exc) };
    }

    // ----------------------------------------------------------------- values

    /// Encodes `o`, which the caller keeps alive (an owned reference, or a
    /// borrowed one that no Python code can release meanwhile).
    fn value(&mut self, o: Obj) -> PyResult<()> {
        if self.try_inline(o)? {
            return Ok(());
        }
        self.value_not_inline(o)
    }

    /// [`Self::value`] for an object that [`Self::try_inline`] declined.
    fn value_not_inline(&mut self, o: Obj) -> PyResult<()> {
        let a = self.a;
        // SAFETY: live object.
        let t = unsafe { type_of(a, o) };
        // Containers first: exact ints and floats reach this point only when
        // they are big or not finite.
        if t == a.list_type {
            return self.seq(o, true, true);
        }
        if t == a.dict_type {
            return self.dict(o, true);
        }
        if t == a.int_type {
            return self.write_int(o);
        }
        if t == a.float_type {
            return self.write_float(o);
        }
        if t == a.tuple_type {
            return self.seq(o, true, false);
        }
        // Subclasses, in the order CPython's encoder checks them.
        // SAFETY: `t` is a type object.
        let tf = unsafe { (a.type_get_flags)(t) } as u64;
        if tf & TPFLAGS_UNICODE_SUBCLASS != 0 {
            return self.write_str(o);
        }
        if tf & TPFLAGS_LONG_SUBCLASS != 0 {
            return self.write_int(o);
        }
        // SAFETY: both are type objects.
        if unsafe { (a.type_is_subtype)(t, a.float_type) } != 0 {
            return self.write_float(o);
        }
        if tf & TPFLAGS_LIST_SUBCLASS != 0 {
            return self.seq(o, false, true);
        }
        if tf & TPFLAGS_TUPLE_SUBCLASS != 0 {
            return self.seq(o, false, false);
        }
        if tf & TPFLAGS_DICT_SUBCLASS != 0 {
            return self.dict(o, false);
        }
        // CPython >= 3.15: frozendict is encoded like dict (PyAnyDict_Check).
        let fd = a.frozendict_type;
        if !fd.is_null() {
            if t == fd {
                return self.dict(o, true);
            }
            // SAFETY: both are type objects.
            if unsafe { (a.type_is_subtype)(t, fd) } != 0 {
                return self.dict(o, false);
            }
        }
        self.with_default(o)
    }

    /// Unsupported object: encode `default(o)` instead.
    fn with_default(&mut self, o: Obj) -> PyResult<()> {
        let a = self.a;
        let marker = self.enter_marker(o)?;
        // SAFETY: `o` is alive (caller); owned for the call.
        let new = call(a, self.default, vec![unsafe { PyRef::borrowed(a, o) }])?;
        self.enter()?;
        let r = self.value(new.as_ptr());
        self.leave();
        if r.is_err() {
            self.note(o, Note::Object);
            return r;
        }
        self.leave_marker(o, marker);
        Ok(())
    }

    /// Encodes a list/tuple (or subclass, materialized via `__iter__` like
    /// `PySequence_Fast`).
    fn seq(&mut self, o: Obj, exact: bool, is_list: bool) -> PyResult<()> {
        let a = self.a;
        let l = &a.layout;
        if exact && is_list && l.has(LAYOUT_LIST) && a.flags & FLAG_FREE_THREADED == 0 {
            return self.list_fast(o);
        }
        // dump(): json.dump's encoder starts with `if not lst`, before it
        // iterates (an empty subclass is `[]`, whatever its __iter__ yields).
        if !exact && !self.fp.is_null() && self.is_empty(o)? {
            self.out.extend_from_slice(b"[]");
            return Ok(());
        }
        // Subclasses are materialized through __iter__ (like PySequence_Fast);
        // exact lists/tuples are read in place: the caller keeps `o` alive.
        let materialized = if exact {
            None
        } else {
            // SAFETY: GIL held.
            Some(PyRef::owned(unsafe { (a.sequence_list)(o) })?)
        };
        let is_list = is_list || materialized.is_some();
        let p = materialized.as_ref().map_or(o, PyRef::as_ptr);
        let free_threaded = a.flags & FLAG_FREE_THREADED != 0;
        let fast_list = is_list && l.has(LAYOUT_LIST) && !free_threaded;
        let fast_tuple = !is_list && l.has(LAYOUT_TUPLE);
        let size = |p| {
            // SAFETY: list/tuple; GIL held (fast_list implies a GIL build).
            unsafe {
                if fast_list {
                    fast::list_len(l, p)
                } else if fast_tuple {
                    fast::tuple_len(l, p)
                } else if is_list {
                    (a.list_size)(p)
                } else {
                    (a.tuple_size)(p)
                }
            }
        };
        let n = size(p);
        if n < 0 {
            return Err(PyErrSet);
        }
        if n == 0 {
            self.out.extend_from_slice(b"[]");
            return Ok(());
        }
        self.enter()?;
        let marker = match self.enter_marker(o) {
            Ok(m) => m,
            Err(e) => {
                self.leave();
                return Err(e);
            }
        };
        self.out.push(b'[');
        self.level += 1;
        let mut i: Ssize = 0;
        let mut result = self.newline(self.level);
        let ft_list = is_list && free_threaded;
        // Re-read the size each step: default() may shrink the list.
        while result.is_ok() && i < size(p) {
            if let Err(e) = self.room(ITEM_ROOM) {
                result = Err(e);
                break;
            }
            if ft_list {
                // No GIL: other threads may mutate the list at any time.
                // PyList_GetItemRef returns a strong reference atomically
                // (NULL + IndexError if the list shrank meanwhile).
                let Some(get_ref) = a.list_get_item_ref else { unreachable!() };
                // SAFETY: list instance; checked API.
                let item = unsafe { get_ref(p, i) };
                let item = match PyRef::owned(item) {
                    Ok(item) => item,
                    Err(_) => {
                        // Shrunk concurrently: stop like a shorter list.
                        // SAFETY: drop the IndexError.
                        unsafe { (a.err_clear)() };
                        break;
                    }
                };
                if i > 0 {
                    if let Err(e) = self.separator() {
                        result = Err(e);
                        break;
                    }
                }
                if let Err(e) = self.value(item.as_ptr()) {
                    self.note(o, Note::ListItem(i));
                    result = Err(e);
                    break;
                }
                i += 1;
                // dump(): before the size is read again (write may shrink the list).
                if let Err(e) = self.maybe_flush() {
                    result = Err(e);
                    break;
                }
                continue;
            }
            // SAFETY: index in range (size re-read above); borrowed item.
            let r = unsafe {
                if fast_list {
                    fast::list_item(l, p, i)
                } else if fast_tuple {
                    fast::tuple_item(l, p, i)
                } else if is_list {
                    (a.list_get_item)(p, i)
                } else {
                    (a.tuple_get_item)(p, i)
                }
            };
            if r.is_null() {
                result = Err(PyErrSet);
                break;
            }
            if i > 0 {
                if let Err(e) = self.separator() {
                    result = Err(e);
                    break;
                }
            }
            let step = match self.try_inline(r) {
                Ok(true) => Ok(()),
                Ok(false) => {
                    // SAFETY: owned before any Python code can run.
                    let item = unsafe { PyRef::borrowed(a, r) };
                    self.value_not_inline(item.as_ptr())
                }
                Err(e) => Err(e),
            };
            if let Err(e) = step {
                self.note(o, Note::ListItem(i));
                result = Err(e);
                break;
            }
            i += 1;
            // dump(): before the size is read again (write may shrink the list).
            if let Err(e) = self.maybe_flush() {
                result = Err(e);
                break;
            }
        }
        self.level -= 1;
        self.leave();
        result?;
        self.leave_marker(o, marker);
        self.newline(self.level)?;
        self.room(1)?;
        self.out.push(b']');
        Ok(())
    }

    /// Writes the items of the exact list `o` from index `i` on, with their
    /// separators, while they are exact scalars whose encoding runs no Python
    /// code (`None`, `True`, `False`, `str`, `int`, `float`); stops at the
    /// first other item (or the end) and returns its index. Only for single-
    /// line output to a buffer (`dump()` flushes between items in the
    /// general loop).
    ///
    /// A tight loop for the common lists of scalars: the list cannot change
    /// meanwhile (no Python code runs), so its size is read once, and the
    /// output position is a local variable instead of the `Vec`'s length,
    /// which would be stored and loaded again for every write (these round
    /// trips through memory chain from item to item). Each item is written
    /// into a zeroed window of the spare capacity ([`scalar_window`]); the
    /// length is set when the run ends or takes the general path for an
    /// item (big ints, non-finite floats, strings that are long, non-ASCII
    /// or need escapes).
    ///
    /// Not inlined: it runs at most once per list, and inlined into `list_fast` it
    /// made LLVM call `extend_from_slice` out of line in the general loop.
    #[inline(never)]
    fn scalar_run(&mut self, o: Obj, i: Ssize) -> PyResult<Ssize> {
        const W: usize = 48;
        const _: () = assert!(2 + number::MAX_NUMBER_LEN <= W);
        let Some(seps) = self.short_seps else { return Ok(i) };
        if !self.fp.is_null() || !self.fast_scalars {
            return Ok(i);
        }
        let a = self.a;
        let l = &a.layout;
        let (sep, sep_len) = seps.item();
        let ascii = self.flag(D_ASCII);
        // SAFETY: exact list on a GIL build, verified layout (caller).
        let n = unsafe { fast::list_len(l, o) };
        let mut k = i;
        // Invariant: the bytes from the `Vec`'s length up to `pos` are
        // written (initialized) and belong to the output.
        let mut pos = self.out.len();
        let result = loop {
            if k >= n {
                break Ok(());
            }
            if self.out.capacity() - pos < W {
                // SAFETY: the invariant.
                unsafe { self.out.set_len(pos) };
                if let Err(e) = self.grow(W) {
                    break Err(e);
                }
            }
            // SAFETY: index in range; a borrowed item, kept alive by the
            // list, which cannot change while only such items are written.
            let r = unsafe { fast::list_item(l, o, k) };
            // SAFETY: there are at least `W` bytes of spare capacity at
            // `pos` (checked above); they are zeroed before the reference
            // is made, and nothing else refers to the spare capacity while
            // it is used (`self.out` is not touched until the next step).
            let w: &mut [u8; W] = unsafe {
                let p = self.out.as_mut_ptr().add(pos);
                p.write_bytes(0, W);
                &mut *p.cast::<[u8; W]>()
            };
            // The separator is written first; it counts only with the item.
            w[..2].copy_from_slice(&sep);
            let s = if k > 0 { sep_len } else { 0 };
            let Some(v) = w[s..].first_chunk_mut() else { unreachable!() };
            if let Some(len) = scalar_window(a, ascii, r, v) {
                pos += s + len;
                k += 1;
                continue;
            }
            // SAFETY: live object.
            let t = unsafe { type_of(a, r) };
            if !(t == a.str_type || t == a.int_type || t == a.float_type) {
                break Ok(());
            }
            if t == a.str_type {
                // ASCII strings of any length without anything to escape:
                // copied directly.
                // SAFETY: exact str, kept alive by the list; no Python code
                // runs while its bytes are used.
                let b = unsafe { fast::ascii_str(l, r) }.unwrap_or_default();
                if !b.is_empty()
                    && b.len() <= escape::PIECE
                    && esjson_core::scan::escape_special(b, 0, ascii) == b.len()
                {
                    let need = s + b.len() + 2;
                    if self.out.capacity() - pos < need {
                        // SAFETY: the invariant.
                        unsafe { self.out.set_len(pos) };
                        if let Err(e) = self.grow(need) {
                            break Err(e);
                        }
                    }
                    // SAFETY: `need` bytes of spare capacity at `pos`, all
                    // written here (separator, quotes, the string).
                    unsafe {
                        let p = self.out.as_mut_ptr().add(pos);
                        core::ptr::copy_nonoverlapping(sep.as_ptr(), p, s);
                        *p.add(s) = b'"';
                        core::ptr::copy_nonoverlapping(b.as_ptr(), p.add(s + 1), b.len());
                        *p.add(s + 1 + b.len()) = b'"';
                    }
                    pos += need;
                    k += 1;
                    continue;
                }
            }
            // Other exact scalars: the general steps (no Python code runs).
            // SAFETY: the invariant.
            unsafe { self.out.set_len(pos) };
            if let Err(e) = self.room(ITEM_ROOM) {
                break Err(e);
            }
            if k > 0 {
                if let Err(e) = self.separator() {
                    break Err(e);
                }
            }
            // SAFETY: owned before anything else happens (an error message
            // may be formatted by Python code).
            let item = unsafe { PyRef::borrowed(a, r) };
            if let Err(e) = self.value(item.as_ptr()) {
                self.note(o, Note::ListItem(k));
                break Err(e);
            }
            pos = self.out.len();
            k += 1;
        };
        // SAFETY: the invariant (after the general steps, `pos` is the
        // length; on their errors it is at most the length).
        unsafe { self.out.set_len(pos.min(self.out.capacity())) };
        result.map(|()| k)
    }

    /// [`Self::seq`] for an exact list on a GIL build with a verified
    /// layout (the common case): size and items are read in place, without
    /// the variants of the general path.
    fn list_fast(&mut self, o: Obj) -> PyResult<()> {
        let a = self.a;
        let l = &a.layout;
        // SAFETY: exact list (caller) on a GIL build, verified layout.
        let len = |o| unsafe { fast::list_len(l, o) };
        if len(o) == 0 {
            self.out.extend_from_slice(b"[]");
            return Ok(());
        }
        self.enter()?;
        let marker = match self.enter_marker(o) {
            Ok(m) => m,
            Err(e) => {
                self.leave();
                return Err(e);
            }
        };
        self.out.push(b'[');
        self.level += 1;
        let mut i: Ssize = 0;
        let mut result = self.newline(self.level);
        // Lists of scalars (from a few items on; short ones, such as
        // coordinate pairs, take the loop below) start with a run; lists are
        // mostly of one kind, so the loop below takes everything after it.
        if result.is_ok() && len(o) >= 4 {
            match self.scalar_run(o, 0) {
                Ok(k) => i = k,
                Err(e) => result = Err(e),
            }
        }
        // Re-read the size each step: default() may shrink the list.
        while result.is_ok() && i < len(o) {
            if let Err(e) = self.room(ITEM_ROOM) {
                result = Err(e);
                break;
            }
            // SAFETY: index in range (size read just now); borrowed item.
            let r = unsafe { fast::list_item(l, o, i) };
            if r.is_null() {
                result = Err(PyErrSet);
                break;
            }
            if i > 0 {
                if let Err(e) = self.separator() {
                    result = Err(e);
                    break;
                }
            }
            let step = match self.try_inline(r) {
                Ok(true) => Ok(()),
                Ok(false) => {
                    // SAFETY: owned before any Python code can run.
                    let item = unsafe { PyRef::borrowed(a, r) };
                    self.value_not_inline(item.as_ptr())
                }
                Err(e) => Err(e),
            };
            if let Err(e) = step {
                self.note(o, Note::ListItem(i));
                result = Err(e);
                break;
            }
            i += 1;
            // dump(): before the size is read again (write may shrink the list).
            if let Err(e) = self.maybe_flush() {
                result = Err(e);
                break;
            }
        }
        self.level -= 1;
        self.leave();
        result?;
        self.leave_marker(o, marker);
        self.newline(self.level)?;
        self.room(1)?;
        self.out.push(b']');
        Ok(())
    }

    /// Converts a dict key to its JSON string form and writes it with the
    /// preceding separator. Returns false if the key is skipped. Runs no
    /// user code except on the error path (which aborts the encoding).
    ///
    /// Short ASCII `str` keys without escapes (nearly all keys) are written
    /// together with both separators here; everything else in `key_slow`.
    #[inline(always)]
    fn key(&mut self, k: Obj, first: bool) -> PyResult<bool> {
        let a = self.a;
        let l = &a.layout;
        let ascii = self.flag(D_ASCII);
        if let Some(seps) = &self.short_seps {
            // SAFETY: live object.
            let t = unsafe { type_of(a, k) };
            if t == a.str_type && l.has(LAYOUT_STR) {
                // SAFETY: exact str, kept alive by the dict; no Python code
                // runs while its bytes are used.
                if let Some(b) = unsafe { fast::ascii_str(l, k) } {
                    // The window fits in the item's room.
                    if escape::write_short_key(&mut self.out, seps, first, b, ascii) {
                        return Ok(true);
                    }
                }
            }
        }
        self.key_slow(k, first)
    }

    #[inline(never)]
    fn key_slow(&mut self, k: Obj, first: bool) -> PyResult<bool> {
        let a = self.a;
        // SAFETY: live object.
        let t = unsafe { type_of(a, k) };
        if t == a.str_type {
            if !first {
                self.separator()?;
            } else {
                self.newline(self.level)?;
            }
            self.write_exact_str(k)?;
            self.key_separator()?;
            return Ok(true);
        }
        // SAFETY: type object.
        let tf = unsafe { (a.type_get_flags)(t) } as u64;
        let mut text = Vec::new();
        let is_str = tf & TPFLAGS_UNICODE_SUBCLASS != 0;
        if is_str {
            // written below
        } else if t == a.float_type
            // SAFETY: both are type objects.
            || unsafe { (a.type_is_subtype)(t, a.float_type) } != 0
        {
            // SAFETY: float instance.
            let v = unsafe { (a.float_as_double)(k) };
            // SAFETY: GIL held.
            if v == -1.0 && !unsafe { (a.err_occurred)() }.is_null() {
                return Err(PyErrSet);
            }
            if !v.is_finite() && !self.flag(D_ALLOW_NAN) {
                return Err(raise(a, self.non_finite(), Some(k)));
            }
            number::write_f64_repr(&mut text, v);
        } else if k == a.true_ {
            text.extend_from_slice(b"true");
        } else if k == a.false_ {
            text.extend_from_slice(b"false");
        } else if k == a.none {
            text.extend_from_slice(b"null");
        } else if t == a.int_type || tf & TPFLAGS_LONG_SUBCLASS != 0 {
            // Written at the end of the output, then moved into `text`.
            let start = self.out.len();
            let r = self.write_int(k);
            text.extend_from_slice(&self.out.bytes()[start..]);
            self.out.truncate(start);
            r?;
        } else if self.flag(D_SKIPKEYS) {
            return Ok(false);
        } else {
            return Err(raise(a, if self.fp.is_null() { RaiseCode::BadKey } else { RaiseCode::BadKeyDump }, Some(k)));
        }
        if !first {
            self.separator()?;
        } else {
            self.newline(self.level)?;
        }
        if is_str {
            self.write_str(k)?;
        } else {
            self.room(text.len() + 2)?;
            self.out.push(b'"');
            self.out.extend_from_slice(&text);
            self.out.push(b'"');
        }
        self.key_separator()?;
        Ok(true)
    }

    /// Encodes the value of a dict member (borrowed `k`/`v` kept alive by
    /// the dict or items list until user code can run).
    #[inline]
    fn member(&mut self, container: Obj, k: Obj, v: Obj) -> PyResult<()> {
        let a = self.a;
        match self.try_inline(v) {
            Ok(true) => Ok(()),
            Ok(false) => {
                // SAFETY: owned before any Python code can run.
                let (ko, vo) = unsafe { (PyRef::borrowed(a, k), PyRef::borrowed(a, v)) };
                let r = self.value_not_inline(vo.as_ptr());
                if r.is_err() {
                    self.note(container, Note::DictItem(&ko));
                }
                r
            }
            Err(e) => {
                // SAFETY: no Python code ran since the key was read.
                let ko = unsafe { PyRef::borrowed(a, k) };
                self.note(container, Note::DictItem(&ko));
                Err(e)
            }
        }
    }

    fn dict(&mut self, o: Obj, exact: bool) -> PyResult<()> {
        let a = self.a;
        let empty = if !self.fp.is_null() && !exact {
            // dump(): json.dump's encoder starts with `if not dct`, which
            // is false for an empty subclass whatever its items() returns.
            self.is_empty(o)?
        } else {
            // SAFETY: dict instance; GIL held.
            (exact || a.flags & FLAG_EMPTY_DICT_SHORTCUT != 0) && unsafe { (a.dict_size)(o) } == 0
        };
        if empty {
            self.out.extend_from_slice(b"{}");
            return Ok(());
        }
        self.enter()?;
        let r = self.dict_body(o, exact);
        self.leave();
        r
    }

    // Kept out of `dict`: inlined there, LLVM turns the fixed-size writes of
    // the key loop into memcpy calls (13% more instructions on citm_catalog).
    #[inline(never)]
    fn dict_body(&mut self, o: Obj, exact: bool) -> PyResult<()> {
        let a = self.a;
        let marker = self.enter_marker(o)?;
        // `o` is kept alive by the caller (an owned reference) while user code
        // runs; no extra reference is needed here.
        let mut first = true;
        if self.flag(D_SORT_KEYS) || !exact || a.flags & FLAG_DICT_ITEMS_SNAPSHOT != 0 {
            // SAFETY: GIL held.
            let items = PyRef::owned(unsafe { (a.mapping_items)(o) })?;
            // SAFETY: `items` is a list (PyMapping_Items guarantees it).
            if self.flag(D_SORT_KEYS) && unsafe { (a.list_sort)(items.as_ptr()) } != 0 {
                return Err(PyErrSet);
            }
            self.out.push(b'{');
            self.level += 1;
            let ip = items.as_ptr();
            let mut i = 0;
            let result = loop {
                // dump(): between members, before the next one is read.
                if let Err(e) = self.maybe_flush() {
                    break Err(e);
                }
                if let Err(e) = self.room(ITEM_ROOM) {
                    break Err(e);
                }
                // SAFETY: list; GIL held.
                if i >= unsafe { (a.list_size)(ip) } {
                    break Ok(());
                }
                // SAFETY: index in range.
                let it = unsafe { (a.list_get_item)(ip, i) };
                i += 1;
                if it.is_null() {
                    break Err(PyErrSet);
                }
                // The items list may be user-visible (a subclass' items() can
                // return a list it keeps): own the pair while using it.
                // SAFETY: valid object.
                let pair = unsafe { PyRef::borrowed(a, it) };
                // SAFETY: live object; type checked before tuple access.
                let is_pair = unsafe {
                    let t = type_of(a, it);
                    (t == a.tuple_type || (a.type_get_flags)(t) as u64 & TPFLAGS_TUPLE_SUBCLASS != 0)
                        && (a.tuple_size)(it) == 2
                };
                if !is_pair {
                    break Err(raise(a, RaiseCode::BadItems, None));
                }
                // SAFETY: 2-tuple kept alive by `pair`.
                let (k, v) = unsafe { ((a.tuple_get_item)(it, 0), (a.tuple_get_item)(it, 1)) };
                match self.key(k, first) {
                    Ok(false) => continue,
                    Ok(true) => first = false,
                    Err(e) => break Err(e),
                }
                if let Err(e) = self.member(o, k, v) {
                    break Err(e);
                }
                drop(pair);
            };
            self.level -= 1;
            result?;
        } else {
            let d = o;
            self.out.push(b'{');
            self.level += 1;
            let mut pos: Ssize = 0;
            // Free-threaded builds: hold the dict's critical section while
            // iterating (CPython's per-object lock; re-entrant for this
            // thread and suspended while it blocks, so callbacks cannot
            // deadlock). Other threads cannot mutate the dict meanwhile.
            let _cs = CriticalSection::enter(a, d);
            // Members with a short key and a value that `scalar_window` takes
            // (most members) are written in one zeroed window of the spare
            // capacity at a local position, like the items of
            // `scalar_run`: the `Vec`'s length is only set before the general
            // steps of other members and at the end. Single-line output to a
            // buffer only.
            let fast = self.fp.is_null() && self.fast_scalars && self.short_seps.is_some();
            let ascii = self.flag(D_ASCII);
            let l = &a.layout;
            // Invariant: the bytes from the `Vec`'s length up to `out_pos` are
            // written (initialized) and belong to the output.
            let mut out_pos = self.out.len();
            let result = loop {
                if fast {
                    const W: usize = 96;
                    const _: () = assert!(escape::MAX_SHORT_KEY_LEN + number::MAX_NUMBER_LEN <= W);
                    if self.out.capacity() - out_pos < W {
                        // SAFETY: the invariant.
                        unsafe { self.out.set_len(out_pos) };
                        if let Err(e) = self.grow(W) {
                            break Err(e);
                        }
                    }
                    let mut k: Obj = core::ptr::null_mut();
                    let mut v: Obj = core::ptr::null_mut();
                    // SAFETY: exact dict (or private copy); GIL held.
                    if unsafe { (a.dict_next)(d, &mut pos, &mut k, &mut v) } == 0 {
                        break Ok(());
                    }
                    let Some(seps) = self.short_seps else { unreachable!() };
                    const K: usize = escape::MAX_SHORT_KEY_LEN;
                    // The key's window first (the value's below, if needed).
                    // SAFETY: at least `W` bytes of spare capacity at
                    // `out_pos` (checked above); the first `K` are zeroed
                    // before the reference is made, and nothing else refers to
                    // the spare capacity while it is used.
                    let kw: &mut [u8; K] = unsafe {
                        let p = self.out.as_mut_ptr().add(out_pos);
                        p.write_bytes(0, K);
                        &mut *p.cast::<[u8; K]>()
                    };
                    // SAFETY: live object.
                    let short = if unsafe { type_of(a, k) } == a.str_type {
                        // SAFETY: exact str, kept alive by the dict; no Python
                        // code runs while its bytes are used.
                        match unsafe { fast::ascii_str(l, k) } {
                            Some(b) => escape::format_short_key(kw, &seps, first, b, ascii),
                            None => None,
                        }
                    } else {
                        None
                    };
                    if let Some(klen) = short {
                        first = false;
                        // Containers (common values) skip the value's window.
                        // SAFETY: live object.
                        let vt = unsafe { type_of(a, v) };
                        if vt != a.dict_type && vt != a.list_type {
                            const V: usize = number::MAX_NUMBER_LEN;
                            // SAFETY: `klen + V <= W` bytes of spare capacity
                            // at `out_pos`; zeroed before the reference is
                            // made (the key's window is no longer used).
                            let vw: &mut [u8; V] = unsafe {
                                let p = self.out.as_mut_ptr().add(out_pos + klen);
                                p.write_bytes(0, V);
                                &mut *p.cast::<[u8; V]>()
                            };
                            if let Some(vlen) = scalar_window(a, ascii, v, vw) {
                                out_pos += klen + vlen;
                                continue;
                            }
                        }
                        // The key is written; the value takes the general path.
                        out_pos += klen;
                        // SAFETY: the invariant.
                        unsafe { self.out.set_len(out_pos) };
                        if let Err(e) = self.room(ITEM_ROOM) {
                            break Err(e);
                        }
                        if let Err(e) = self.member(o, k, v) {
                            break Err(e);
                        }
                        out_pos = self.out.len();
                        continue;
                    }
                    // Other keys: the general steps.
                    // SAFETY: the invariant.
                    unsafe { self.out.set_len(out_pos) };
                    if let Err(e) = self.room(ITEM_ROOM) {
                        break Err(e);
                    }
                    match self.key(k, first) {
                        Ok(false) => continue,
                        Ok(true) => first = false,
                        Err(e) => break Err(e),
                    }
                    if let Err(e) = self.member(o, k, v) {
                        break Err(e);
                    }
                    out_pos = self.out.len();
                    continue;
                }
                // dump(): between members, before the next one is read.
                if let Err(e) = self.maybe_flush() {
                    break Err(e);
                }
                if let Err(e) = self.room(ITEM_ROOM) {
                    break Err(e);
                }
                let mut k: Obj = core::ptr::null_mut();
                let mut v: Obj = core::ptr::null_mut();
                // SAFETY: exact dict (or private copy); GIL held.
                if unsafe { (a.dict_next)(d, &mut pos, &mut k, &mut v) } == 0 {
                    break Ok(());
                }
                match self.key(k, first) {
                    Ok(false) => continue,
                    Ok(true) => first = false,
                    Err(e) => break Err(e),
                }
                if let Err(e) = self.member(o, k, v) {
                    break Err(e);
                }
            };
            if fast {
                // SAFETY: the invariant: after the last member all bytes up
                // to `out_pos` are written; after an error it is at most the
                // length (set before the step that failed).
                unsafe { self.out.set_len(out_pos) };
            }
            self.level -= 1;
            result?;
        }
        self.leave_marker(o, marker);
        if !first {
            self.newline(self.level)?;
        }
        self.room(1)?;
        self.out.push(b'}');
        Ok(())
    }
}

/// RAII guard for `PyCriticalSection_Begin/End` (no-op with the GIL).
struct CriticalSection<'a> {
    a: &'a Api,
    // PyCriticalSection is two pointers in CPython 3.13-3.15; keep ample
    // room. Boxed so its address is stable while CPython links it into the
    // thread state.
    storage: Option<Box<[usize; 8]>>,
}

impl<'a> CriticalSection<'a> {
    fn enter(a: &'a Api, o: Obj) -> Self {
        if a.flags & FLAG_FREE_THREADED == 0 {
            return CriticalSection { a, storage: None };
        }
        let (Some(begin), Some(_)) = (a.cs_begin, a.cs_end) else {
            return CriticalSection { a, storage: None };
        };
        let mut storage = Box::new([0usize; 8]);
        // SAFETY: valid object; storage outlives the section (ended in Drop).
        unsafe { begin(storage.as_mut_ptr().cast(), o) };
        CriticalSection { a, storage: Some(storage) }
    }
}

impl Drop for CriticalSection<'_> {
    fn drop(&mut self) {
        if let (Some(storage), Some(end)) = (self.storage.as_mut(), self.a.cs_end) {
            // SAFETY: paired with the begin above, same storage.
            unsafe { end(storage.as_mut_ptr().cast()) };
        }
    }
}

impl PyRef {
    /// A new strong reference to the same object.
    #[inline(always)]
    pub fn clone_ref(&self, a: &Api) -> PyRef {
        // SAFETY: self is a valid owned reference.
        unsafe { PyRef::borrowed(a, self.as_ptr()) }
    }
}

/// Encodes `obj`: returns the `str` (or `bytes` with `D_BYTES`), or, with a
/// file `fp` (not NULL), writes it to `fp.write` in pieces of at least
/// [`CHUNK`] bytes (the last one may be smaller) and returns `True`.
#[allow(clippy::too_many_arguments)]
pub(super) fn dumps_impl<'a>(
    a: &'a Api,
    obj: Obj,
    flags: u32,
    indent: Option<&'a [u8]>,
    item_sep: &'a [u8],
    key_sep: &'a [u8],
    default: Obj,
    fp: Obj,
) -> PyResult<PyRef> {
    let default = if default.is_null() || default == a.none { a.default_fn } else { default };
    // dump() hands out pieces; dumps() and dumpb() build their result in
    // place once it is large (see `Out`).
    let target = if !fp.is_null() {
        Target::Vec
    } else if flags & D_BYTES != 0 {
        Target::Bytes
    } else {
        Target::Str
    };
    let out = Out::new(a, BUFFER.with(|b| b.take()), target);
    let short_seps = if indent.is_none() { escape::ShortSeps::new(item_sep, key_sep) } else { None };
    let mut enc = Encoder {
        a,
        out,
        flags,
        indent,
        item_sep,
        key_sep,
        default,
        markers: [0; MARKER_SCAN],
        n_markers: 0,
        deep_markers: None,
        surrogates: false,
        short_seps,
        max_depth: MAX_DEPTH.load(Ordering::Relaxed),
        depth: 0,
        level: 0,
        fp,
        write_failed: false,
        fast_scalars: a.layout.has(LAYOUT_INT) && a.layout.has(LAYOUT_FLOAT) && a.layout.has(LAYOUT_STR),
        lean: Encoder::lean_ok(a, flags, fp, short_seps.is_some()),
        lean_n: 0,
        lean_keys: [core::ptr::null_mut(); MARKER_SCAN],
        lean_owned: 0,
        lean_owned_keys: 0,
        lean_epoch: 0,
        lean_filter: 0,
        key_cache: None,
        key_cache_in: lean::KEY_CACHE_AFTER,
        dict_items: 0,
    };
    // Start at a power of two: the writers reserve fixed-size windows (up to
    // 40 bytes), and growing an empty buffer to such an odd size first would
    // make every later doubling end at an odd size too (e.g. 4.375 instead of
    // 4 MiB), which made glibc return the freed buffer to the OS after every
    // large call and page it in again (1,000 page faults per call measured
    // for canada.json).
    // Also the room of the top-level value (ITEM_ROOM).
    enc.out.grow(4096)?;
    let result = if enc.lean { enc.lean_value(obj) } else { enc.value(obj) };
    let (result, mut buffer) = match result {
        Ok(()) if !fp.is_null() => {
            let r = enc.write_out().map(|()| {
                // SAFETY: True is a valid object.
                unsafe { PyRef::borrowed(a, a.true_) }
            });
            (r, enc.out.into_buffer())
        }
        Ok(()) => {
            // ensure_ascii escapes everything else, but the indentation and
            // separators are written as given.
            let ascii = flags & D_ASCII != 0
                && indent.is_none_or(|i| i.is_ascii())
                && item_sep.is_ascii()
                && key_sep.is_ascii();
            enc.out.finish(ascii, enc.surrogates)
        }
        Err(e) => (Err(e), enc.out.into_buffer()),
    };
    if buffer.capacity() <= KEEP_BUFFER {
        buffer.clear();
        BUFFER.with(|b| *b.borrow_mut() = buffer);
    }
    result
}

/// `dumps_default(obj)` (METH_O): `json.dumps(obj)` with stdlib defaults.
pub(super) unsafe extern "C" fn dumps_default(_slf: Obj, obj: Obj) -> Obj {
    guard(|a| {
        let flags = D_ASCII | D_ALLOW_NAN | D_CHECK_CIRCULAR;
        dumps_impl(a, obj, flags, None, b", ", b": ", core::ptr::null_mut(), core::ptr::null_mut())
    })
}

/// `dumps(obj, config)` (METH_FASTCALL) where `config` is the tuple
/// `(flags, indent, item_separator, key_separator, default, fp)`: `indent`
/// is None or a str, the separators are str, `default` is None or a
/// callable, and `fp` is None or, for `dump()`, the file to write to (then
/// the result is True; `D_BYTES` must not be set).
pub(super) unsafe extern "C" fn dumps(_slf: Obj, args: *const Obj, nargs: Ssize) -> Obj {
    guard(|a| {
        // SAFETY: vectorcall arguments.
        let &[obj, cfg] = (unsafe { fast_args(args, nargs) }) else {
            return Err(raise(a, RaiseCode::BadCall, None));
        };
        // SAFETY: live object; exact tuple checked before item access. The
        // tuple (owned by the caller for the whole call) keeps its items alive.
        let items: [Obj; 6] = unsafe {
            if type_of(a, cfg) != a.tuple_type || (a.tuple_size)(cfg) != 6 {
                return Err(raise(a, RaiseCode::BadCall, None));
            }
            core::array::from_fn(|i| (a.tuple_get_item)(cfg, i as Ssize))
        };
        let [flags, indent, item_sep, key_sep, default, fp] = items;
        let flags = arg_i64(a, flags)? as u32;
        let fp = if fp == a.none { core::ptr::null_mut() } else { fp };
        if !fp.is_null() && flags & D_BYTES != 0 {
            return Err(raise(a, RaiseCode::BadCall, None));
        }
        let is_str = |o: Obj| {
            // SAFETY: live object.
            let t = unsafe { type_of(a, o) };
            // SAFETY: type object.
            t == a.str_type || unsafe { (a.type_get_flags)(t) } as u64 & TPFLAGS_UNICODE_SUBCLASS != 0
        };
        if !is_str(item_sep) || !is_str(key_sep) || !(indent == a.none || is_str(indent)) {
            return Err(raise(a, RaiseCode::BadCall, None));
        }
        // SAFETY: str instances kept alive by `cfg` for the whole call.
        let (ind, isep, ksep) = unsafe {
            let ind = if indent == a.none { None } else { Some(str_data(a, indent)?) };
            (ind, str_data(a, item_sep)?, str_data(a, key_sep)?)
        };
        dumps_impl(a, obj, flags, ind.as_ref().map(|d| d.bytes()), isep.bytes(), ksep.bytes(), default, fp)
    })
}
