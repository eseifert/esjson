//! Fast paths that read a few fields of CPython objects directly instead of
//! calling C-API functions for every element (what C extensions get from
//! CPython's headers).
//!
//! The offsets are *not* hard-coded: `esjson/_native.py` derives them from
//! the running interpreter's version and verifies them on sample objects at
//! import (`_probe_layout`). A fast path whose layout does not verify stays
//! disabled and the C-API function is used. All accesses are reads of
//! objects whose exact type was checked first, except `list_store`, which
//! fills a list that was just created and is not visible to anyone else.
//! `ESJSON_NO_FASTPATH=1` disables all of them (tests run both ways).

use super::api::{Obj, RawApi, Ssize};

/// `LAYOUT_*` flags (must match `_native.py`).
pub const LAYOUT_LIST: u32 = 1;
pub const LAYOUT_TUPLE: u32 = 2;
pub const LAYOUT_FLOAT: u32 = 4;
pub const LAYOUT_STR: u32 = 8;
pub const LAYOUT_INT: u32 = 16;
pub const LAYOUT_INT_TAG: u32 = 32;
pub const LAYOUT_STR_KINDS: u32 = 64;
/// `ob_size` of `bytes` objects (at the verified `var_size` offset).
pub const LAYOUT_BYTES: u32 = 128;

/// Verified field offsets (bytes from the object start).
#[derive(Clone, Copy, Debug, Default)]
pub struct Layout {
    pub flags: u32,
    var_size: Ssize,
    list_items: Ssize,
    tuple_items: Ssize,
    float_value: Ssize,
    str_length: Ssize,
    str_state: Ssize,
    str_ascii_data: Ssize,
    str_ascii_mask: u32,
    str_compact_mask: u32,
    int_tag: Ssize,
    int_digit: Ssize,
    str_compact_data: Ssize,
    str_kind1_mask: u32,
    str_kind2_mask: u32,
    str_kind4_mask: u32,
}

/// Offsets must be small, positive and aligned for the field they locate.
fn sane(off: Ssize, align: Ssize) -> bool {
    (8..=256).contains(&off) && off % align == 0
}

impl Layout {
    pub fn from_raw(raw: &RawApi) -> Layout {
        let mut l = Layout {
            flags: raw.layout_flags,
            var_size: raw.var_size,
            list_items: raw.list_items,
            tuple_items: raw.tuple_items,
            float_value: raw.float_value,
            str_length: raw.str_length,
            str_state: raw.str_state,
            str_ascii_data: raw.str_ascii_data,
            str_ascii_mask: raw.str_ascii_mask,
            str_compact_mask: raw.str_compact_mask,
            int_tag: raw.int_tag,
            int_digit: raw.int_digit,
            str_compact_data: raw.str_compact_data,
            str_kind1_mask: raw.str_kind1_mask,
            str_kind2_mask: raw.str_kind2_mask,
            str_kind4_mask: raw.str_kind4_mask,
        };
        let p = core::mem::size_of::<usize>() as Ssize;
        // Defensive re-validation of what Python sent; drop anything odd.
        if !sane(l.var_size, p) || !sane(l.list_items, p) {
            l.flags &= !LAYOUT_LIST;
        }
        if !sane(l.var_size, p) || !sane(l.tuple_items, p) {
            l.flags &= !LAYOUT_TUPLE;
        }
        if !sane(l.float_value, 8) {
            l.flags &= !LAYOUT_FLOAT;
        }
        if !sane(l.str_length, p)
            || !sane(l.str_state, 4)
            || !sane(l.str_ascii_data, p)
            || l.str_ascii_mask.count_ones() != 1
            || l.str_compact_mask == 0
            || raw.unicode_new.is_none()
        {
            l.flags &= !LAYOUT_STR;
        }
        let kinds = [l.str_kind1_mask, l.str_kind2_mask, l.str_kind4_mask];
        if l.flags & LAYOUT_STR == 0
            || !sane(l.str_compact_data, p)
            || kinds.iter().any(|k| k.count_ones() != 1)
            || kinds[0] & kinds[1] != 0
            || kinds[1] & kinds[2] != 0
            || kinds[0] & kinds[2] != 0
        {
            l.flags &= !LAYOUT_STR_KINDS;
        }
        if !sane(l.int_tag, p) || !sane(l.int_digit, 4) {
            l.flags &= !(LAYOUT_INT | LAYOUT_INT_TAG);
        }
        l
    }

    #[inline(always)]
    pub fn has(&self, f: u32) -> bool {
        self.flags & f != 0
    }
}

/// Reads a `T` at byte offset `off` of object `o`.
///
/// # Safety
/// `o` is a live object whose layout contains a `T` at `off` (verified).
#[inline(always)]
unsafe fn field<T: Copy>(o: Obj, off: Ssize) -> T {
    // SAFETY: caller guarantees the field exists and is aligned.
    unsafe { core::ptr::read((o as *const u8).offset(off).cast::<T>()) }
}

/// Number of items of an exact list (`LAYOUT_LIST`).
///
/// # Safety
/// `o` is an exact list; GIL held (no concurrent mutation).
#[inline(always)]
pub unsafe fn list_len(l: &Layout, o: Obj) -> Ssize {
    // SAFETY: verified ob_size offset.
    unsafe { field::<Ssize>(o, l.var_size) }
}

/// Item `i` of an exact list (borrowed), `i < list_len`.
///
/// # Safety
/// As `list_len`, and `0 <= i < list_len(o)` read immediately before.
#[inline(always)]
pub unsafe fn list_item(l: &Layout, o: Obj, i: Ssize) -> Obj {
    // SAFETY: verified ob_item offset; index in range.
    unsafe { *field::<*const Obj>(o, l.list_items).offset(i) }
}

/// Stores `item` (a stolen reference) at index `i` of a list created by
/// `PyList_New(n)` that nobody else has seen yet (`PyList_SET_ITEM`).
///
/// # Safety
/// `o` is a new list of length > `i`; slot `i` is still NULL.
#[inline(always)]
pub unsafe fn list_store(l: &Layout, o: Obj, i: Ssize, item: Obj) {
    // SAFETY: verified ob_item offset; index in range of the new list.
    unsafe { *field::<*mut Obj>(o, l.list_items).offset(i) = item }
}

/// Item `i` of an exact tuple (borrowed).
///
/// # Safety
/// `o` is an exact tuple and `0 <= i < len(o)`.
#[inline(always)]
pub unsafe fn tuple_item(l: &Layout, o: Obj, i: Ssize) -> Obj {
    // SAFETY: verified inline ob_item offset; index in range.
    unsafe { field::<Obj>(o, l.tuple_items + i * core::mem::size_of::<Obj>() as Ssize) }
}

/// Number of items of an exact tuple.
///
/// # Safety
/// `o` is an exact tuple.
#[inline(always)]
pub unsafe fn tuple_len(l: &Layout, o: Obj) -> Ssize {
    // SAFETY: verified ob_size offset.
    unsafe { field::<Ssize>(o, l.var_size) }
}

/// Value of an exact float (`LAYOUT_FLOAT`).
///
/// # Safety
/// `o` is an exact float.
#[inline(always)]
pub unsafe fn float_value(l: &Layout, o: Obj) -> f64 {
    // SAFETY: verified ob_fval offset.
    unsafe { field::<f64>(o, l.float_value) }
}

/// The bytes of an exact `str` that is compact ASCII, else None.
///
/// # Safety
/// `o` is an exact str that outlives the returned slice.
#[inline(always)]
pub unsafe fn ascii_str<'a>(l: &Layout, o: Obj) -> Option<&'a [u8]> {
    // SAFETY: verified state offset (u32).
    let state = unsafe { field::<u32>(o, l.str_state) };
    let need = l.str_ascii_mask | l.str_compact_mask;
    if state & need != need {
        return None;
    }
    // SAFETY: verified length offset.
    let len = unsafe { field::<Ssize>(o, l.str_length) };
    if len < 0 {
        return None;
    }
    // SAFETY: compact ASCII data of `len` bytes follows the header.
    Some(unsafe { core::slice::from_raw_parts((o as *const u8).offset(l.str_ascii_data), len as usize) })
}

/// The characters of an exact `str`, if it is compact.
#[derive(Clone, Copy, Debug)]
pub enum StrView<'a> {
    /// Compact ASCII (also valid UTF-8).
    Ascii(&'a [u8]),
    /// Latin-1 code units (some above 0x7F).
    Ucs1(&'a [u8]),
    /// UCS-2 code units (may include lone surrogates).
    Ucs2(&'a [u16]),
    /// UCS-4 code points (may include lone surrogates).
    Ucs4(&'a [u32]),
}

impl StrView<'_> {
    /// The most bytes the escaping writers append for these characters,
    /// their working space included (`escape::max_str_len`/`max_units_len`).
    #[inline(always)]
    pub fn max_escaped_len(&self) -> usize {
        match self {
            StrView::Ascii(b) => esjson_core::escape::max_str_len(b.len()),
            StrView::Ucs1(u) => esjson_core::escape::max_units_len(u.len()),
            StrView::Ucs2(u) => esjson_core::escape::max_units_len(u.len()),
            StrView::Ucs4(u) => esjson_core::escape::max_units_len(u.len()),
        }
    }
}

/// The characters of an exact compact `str` (`LAYOUT_STR_KINDS`), else None.
///
/// # Safety
/// `o` is an exact str that outlives the returned view.
#[inline(always)]
pub unsafe fn str_view<'a>(l: &Layout, o: Obj) -> Option<StrView<'a>> {
    // SAFETY: verified state offset (u32).
    let state = unsafe { field::<u32>(o, l.str_state) };
    if state & l.str_compact_mask != l.str_compact_mask {
        return None;
    }
    // SAFETY: verified length offset.
    let len = unsafe { field::<Ssize>(o, l.str_length) };
    if len < 0 {
        return None;
    }
    let len = len as usize;
    // SAFETY: compact strings store `len` code units of the object's kind
    // inline after the header (offsets verified at import); the data is
    // aligned for its unit size (16-byte aligned objects, pointer-aligned
    // offsets). This covers all arms below.
    unsafe {
        if state & l.str_ascii_mask != 0 {
            return Some(StrView::Ascii(core::slice::from_raw_parts((o as *const u8).offset(l.str_ascii_data), len)));
        }
        let data = (o as *const u8).offset(l.str_compact_data);
        if state & l.str_kind1_mask != 0 {
            Some(StrView::Ucs1(core::slice::from_raw_parts(data, len)))
        } else if state & l.str_kind2_mask != 0 {
            Some(StrView::Ucs2(core::slice::from_raw_parts(data.cast::<u16>(), len)))
        } else if state & l.str_kind4_mask != 0 {
            Some(StrView::Ucs4(core::slice::from_raw_parts(data.cast::<u32>(), len)))
        } else {
            None
        }
    }
}

/// Data pointer of a new compact ASCII str from `PyUnicode_New(n, 127)`.
///
/// # Safety
/// `o` was just created by `PyUnicode_New(len, 127)` with `len > 0` and is
/// not visible to anyone else.
#[inline(always)]
pub unsafe fn ascii_str_data_mut(l: &Layout, o: Obj) -> *mut u8 {
    // SAFETY: verified data offset of compact ASCII strings.
    unsafe { (o as *mut u8).offset(l.str_ascii_data) }
}

/// Shortens a `bytes` object (`LAYOUT_BYTES`) or a compact ASCII `str`
/// (`LAYOUT_STR`) that the caller created and nobody else has seen to `len`
/// bytes/characters in place: the length field and the terminating NUL
/// (the allocation keeps its size; no `realloc`).
///
/// # Safety
/// `o` is such an object with room for more than `len` bytes of data at
/// `data`, which is its data pointer.
#[inline]
pub unsafe fn shorten_in_place(l: &Layout, o: Obj, data: *mut u8, len: usize, is_str: bool) {
    let off = if is_str { l.str_length } else { l.var_size };
    // SAFETY: verified length offset of the object's type; `data` has room
    // beyond `len` (caller).
    unsafe {
        (o as *mut u8).offset(off).cast::<Ssize>().write(len as Ssize);
        data.add(len).write(0);
    }
}

/// Value of an exact int that fits in one 30-bit digit, else None.
///
/// # Safety
/// `o` is an exact int.
#[inline(always)]
pub unsafe fn small_int(l: &Layout, o: Obj) -> Option<i64> {
    // SAFETY: verified offsets of lv_tag/ob_size and the first digit.
    let tag = unsafe { field::<Ssize>(o, l.int_tag) };
    if l.flags & LAYOUT_INT_TAG != 0 {
        // 3.12+: lv_tag = ndigits << 3 | sign (0 positive, 1 zero, 2 negative)
        let ndigits = (tag as usize) >> 3;
        if ndigits > 1 {
            return None;
        }
        let sign = tag & 3;
        if sign == 1 || ndigits == 0 {
            return Some(0);
        }
        // SAFETY: one digit present.
        let d = unsafe { field::<u32>(o, l.int_digit) } as i64;
        Some(if sign == 2 { -d } else { d })
    } else {
        // < 3.12: ob_size = signed number of digits
        if !(-1..=1).contains(&tag) {
            return None;
        }
        if tag == 0 {
            return Some(0);
        }
        // SAFETY: one digit present.
        let d = unsafe { field::<u32>(o, l.int_digit) } as i64;
        Some(if tag < 0 { -d } else { d })
    }
}
