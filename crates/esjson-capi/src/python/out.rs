//! The encoder's output buffer: written directly into the result object
//! once the output is large.
//!
//! Encoding into a `Vec` and copying the result into a new `bytes`/`str` at
//! the end needs twice the output's size at the peak. [`Out`] starts in the
//! thread's recycled `Vec` (small outputs, the common case, then cost one
//! short copy and no allocation for the buffer) and moves into the result
//! object once the output outgrows [`DIRECT_MIN`]: a `bytes` object for
//! `dumpb`, a compact ASCII `str` for `dumps`, grown by `_PyBytes_Resize` /
//! `PyUnicode_Resize` (a `realloc`; by half its size each time) and shortened
//! to the output's length at the end — in place, by setting its length field
//! (verified layouts), so the end of the block (at most a third of it) stays
//! allocated with the object: shrinking it with `realloc` let glibc trim its
//! heap, and the next call faulted every page in again (8× the kernel time).
//! The object stays private to the encoder until it is returned.

use core::ptr;

use esjson_core::Buf;

use super::api::{Api, Obj, Ssize};
use super::fast::{self, LAYOUT_STR};
use super::{PyErrSet, PyRef, PyResult, no_memory};

/// Outputs up to this size stay in the recycled `Vec`.
const DIRECT_MIN: usize = 64 * 1024;

/// What the output becomes.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Target {
    /// Only the `Vec` (`dump()`, which hands out pieces; or the resize
    /// functions or the `str` layout are not available).
    Vec,
    /// A `bytes` object (`dumpb`).
    Bytes,
    /// A `str` (`dumps`): a compact ASCII `str` holds the bytes.
    Str,
}

/// A byte buffer with the `Vec<u8>` operations the encoder uses, whose
/// memory is either the recycled `Vec`'s or the data of the result object.
///
/// Invariants: `ptr` points to `cap` writable bytes, of which the first
/// `len` are written; with `obj` NULL they are the spare capacity of `vec`
/// (whose own length stays 0), else the data of `obj`, a new object of this
/// call with exactly `cap` bytes (characters) that only `Out` refers to.
pub(super) struct Out<'a> {
    a: &'a Api,
    ptr: *mut u8,
    len: usize,
    cap: usize,
    vec: Vec<u8>,
    obj: Obj,
    target: Target,
}

impl<'a> Out<'a> {
    /// A buffer over the recycled `vec` (its contents are discarded).
    pub(super) fn new(a: &'a Api, mut vec: Vec<u8>, target: Target) -> Self {
        vec.clear();
        let target = match target {
            Target::Bytes if a.bytes_resize.is_some() => Target::Bytes,
            Target::Str if a.unicode_resize.is_some() && a.unicode_new.is_some() && a.layout.has(LAYOUT_STR) => {
                Target::Str
            }
            _ => Target::Vec,
        };
        Out { a, ptr: vec.as_mut_ptr(), len: 0, cap: vec.capacity(), vec, obj: ptr::null_mut(), target }
    }

    #[inline(always)]
    pub(super) fn len(&self) -> usize {
        self.len
    }

    #[inline(always)]
    pub(super) fn capacity(&self) -> usize {
        self.cap
    }

    /// Bytes of room after the written ones.
    #[inline(always)]
    pub(super) fn spare(&self) -> usize {
        self.cap - self.len
    }

    #[inline(always)]
    pub(super) fn as_mut_ptr(&mut self) -> *mut u8 {
        self.ptr
    }

    /// The written bytes.
    #[inline(always)]
    pub(super) fn bytes(&self) -> &[u8] {
        // SAFETY: the first `len` bytes at `ptr` are written (invariant).
        unsafe { core::slice::from_raw_parts(self.ptr, self.len) }
    }

    /// Sets the length.
    ///
    /// # Safety
    /// `len <= capacity()`, and the bytes up to `len` are written.
    #[inline(always)]
    pub(super) unsafe fn set_len(&mut self, len: usize) {
        debug_assert!(len <= self.cap);
        self.len = len;
    }

    /// Discards the written bytes (`dump()`, after a piece is written out).
    #[inline(always)]
    pub(super) fn clear(&mut self) {
        self.len = 0;
    }

    /// Makes room for `n` more bytes, fallibly (`MemoryError`).
    #[cold]
    #[inline(never)]
    pub(super) fn grow(&mut self, n: usize) -> PyResult<()> {
        let a = self.a;
        let Some(need) = self.len.checked_add(n).filter(|&k| k <= isize::MAX as usize) else {
            return Err(no_memory(a));
        };
        if need <= self.cap {
            return Ok(());
        }
        if !self.obj.is_null() {
            return self.resize_object(need.max(self.cap.saturating_add(self.cap / 2)).min(isize::MAX as usize));
        }
        if self.target == Target::Vec || need <= DIRECT_MIN {
            // SAFETY: the first `len` bytes of the spare capacity are
            // written (invariant), so they may become the Vec's contents
            // while it grows (and are copied if it moves); its length is
            // set back to 0 right after.
            unsafe { self.vec.set_len(self.len) };
            let r = self.vec.try_reserve(n);
            // SAFETY: 0 is always a valid length.
            unsafe { self.vec.set_len(0) };
            r.map_err(|_| no_memory(a))?;
            self.ptr = self.vec.as_mut_ptr();
            self.cap = self.vec.capacity();
            return Ok(());
        }
        // Into the result object, with room to grow.
        let cap = need.max(self.len.saturating_mul(2)).max(2 * DIRECT_MIN).min(isize::MAX as usize);
        // SAFETY: GIL held; new objects of `cap` bytes / ASCII characters
        // with uninitialized data, private to this call.
        let obj = unsafe {
            match self.target {
                Target::Bytes => (a.bytes_from_string_and_size)(ptr::null(), cap as Ssize),
                Target::Str => match a.unicode_new {
                    Some(new) => new(cap as Ssize, 127),
                    None => ptr::null_mut(),
                },
                Target::Vec => ptr::null_mut(),
            }
        };
        if obj.is_null() {
            return Err(PyErrSet);
        }
        // SAFETY: `obj` was just created with `cap` bytes of data.
        let p = unsafe { self.data(obj) };
        if p.is_null() {
            // SAFETY: our own new reference.
            unsafe { (a.decref)(obj) };
            return Err(PyErrSet);
        }
        // SAFETY: `len <= cap` written bytes move to the object's data
        // (distinct allocations).
        unsafe { ptr::copy_nonoverlapping(self.ptr, p, self.len) };
        self.obj = obj;
        self.ptr = p;
        self.cap = cap;
        Ok(())
    }

    /// The data of `obj` (a `bytes` or compact ASCII `str` this buffer
    /// created), or NULL with an exception set.
    ///
    /// # Safety
    /// `obj` is such an object.
    unsafe fn data(&self, obj: Obj) -> *mut u8 {
        let a = self.a;
        match self.target {
            // SAFETY: an exact bytes object.
            Target::Bytes => unsafe { (a.bytes_as_string)(obj) }.cast::<u8>(),
            // SAFETY: a compact ASCII str from PyUnicode_New(n, 127), n > 0,
            // whose layout is verified (`Out::new`).
            Target::Str => unsafe { fast::ascii_str_data_mut(&a.layout, obj) },
            Target::Vec => ptr::null_mut(),
        }
    }

    /// Resizes the result object to `cap` (> 0) bytes / characters.
    fn resize_object(&mut self, cap: usize) -> PyResult<()> {
        debug_assert!(cap >= self.len && cap > 0);
        let a = self.a;
        let mut o = self.obj;
        // SAFETY: GIL held; `o` is our only reference to a bytes/str object
        // of this call (reference count 1, never hashed or interned), as
        // both functions require for resizing in place.
        let r = unsafe {
            match (self.target, a.bytes_resize, a.unicode_resize) {
                (Target::Bytes, Some(f), _) => f(&mut o, cap as Ssize),
                (Target::Str, _, Some(f)) => f(&mut o, cap as Ssize),
                _ => -1,
            }
        };
        if r != 0 {
            if o.is_null() {
                // `_PyBytes_Resize` released the object on failure: back to
                // the (empty) Vec, so that the buffer stays consistent.
                self.obj = ptr::null_mut();
                self.ptr = self.vec.as_mut_ptr();
                self.cap = self.vec.capacity();
                self.len = 0;
            }
            return Err(PyErrSet);
        }
        self.obj = o;
        // SAFETY: `o` is the resized object.
        let p = unsafe { self.data(o) };
        if p.is_null() {
            return Err(PyErrSet);
        }
        self.ptr = p;
        self.cap = cap;
        Ok(())
    }

    /// Growth for the infallible `Buf` writes, which run within room made
    /// beforehand: not reached; if it were, running out of memory aborts,
    /// as a `Vec` does.
    #[cold]
    #[inline(never)]
    fn grow_or_abort(&mut self, n: usize) {
        if self.grow(n).is_err() {
            std::process::abort();
        }
    }

    /// The finished output as the result object: `bytes`, or a `str` from
    /// the bytes, which are ASCII if `ascii` (`ensure_ascii`), else UTF-8
    /// (WTF-8 with `surrogates`). Returns the recycled `Vec` as well.
    /// The recycled `Vec` back, the output discarded: after an error, or
    /// after `dump()` has handed out everything. No result object is made,
    /// so nothing can replace a pending exception (decoding a partial
    /// output with lone surrogates as UTF-8 failed and did).
    pub(super) fn into_buffer(mut self) -> Vec<u8> {
        core::mem::take(&mut self.vec)
    }

    pub(super) fn finish(mut self, ascii: bool, surrogates: bool) -> (PyResult<PyRef>, Vec<u8>) {
        let a = self.a;
        let result = (|| {
            if self.obj.is_null() {
                let b = self.bytes();
                // SAFETY: pointer/length of the written bytes; GIL held.
                return unsafe {
                    match self.target {
                        Target::Bytes => {
                            PyRef::owned((a.bytes_from_string_and_size)(b.as_ptr().cast(), b.len() as Ssize))
                        }
                        // dumps(): ASCII without a check if `ascii`.
                        _ if ascii && !b.is_empty() && a.layout.has(LAYOUT_STR) && a.unicode_new.is_some() => {
                            super::ascii_str(a, b)
                        }
                        _ => super::str_from(a, b, surrogates),
                    }
                };
            }
            if self.target == Target::Str && !ascii && (surrogates || !esjson_core::scan::is_ascii(self.bytes())) {
                // Not ASCII: the str is made from the bytes (UTF-8); the
                // object holding them is discarded unseen.
                return super::str_from(a, self.bytes(), surrogates);
            }
            if self.len < self.cap {
                if self.target == Target::Str || a.layout.has(fast::LAYOUT_BYTES) {
                    // Shortened in place: giving the end of the block back to
                    // the allocator (`realloc`) let glibc trim its heap, and
                    // the next call faulted every page in again.
                    // SAFETY: our object, unseen, with `cap > len` bytes of
                    // data at `ptr` (a str target has the verified layout).
                    unsafe {
                        fast::shorten_in_place(&a.layout, self.obj, self.ptr, self.len, self.target == Target::Str)
                    };
                } else {
                    self.resize_object(self.len.max(1))?;
                }
            }
            let o = core::mem::replace(&mut self.obj, ptr::null_mut());
            PyRef::owned(o)
        })();
        let vec = core::mem::take(&mut self.vec);
        (result, vec)
    }
}

impl Drop for Out<'_> {
    fn drop(&mut self) {
        if !self.obj.is_null() {
            // SAFETY: our own reference to an object nobody else has seen
            // (a bytes/str: no finalizer runs).
            unsafe { (self.a.decref)(self.obj) };
        }
    }
}

impl Buf for Out<'_> {
    #[inline(always)]
    fn len(&self) -> usize {
        self.len
    }

    #[inline(always)]
    fn push(&mut self, b: u8) {
        if self.cap == self.len {
            self.grow_or_abort(1);
        }
        // SAFETY: room for one byte after the written ones (checked).
        unsafe { self.ptr.add(self.len).write(b) };
        self.len += 1;
    }

    #[inline(always)]
    fn extend_from_slice(&mut self, s: &[u8]) {
        if self.cap - self.len < s.len() {
            self.grow_or_abort(s.len());
        }
        // SAFETY: room for `s` after the written ones (checked); `s` is not
        // part of this buffer's spare capacity (a shared borrow).
        unsafe { ptr::copy_nonoverlapping(s.as_ptr(), self.ptr.add(self.len), s.len()) };
        self.len += s.len();
    }

    #[inline(always)]
    fn truncate(&mut self, len: usize) {
        self.len = self.len.min(len);
    }

    #[inline(always)]
    fn resize(&mut self, len: usize, value: u8) {
        if len <= self.len {
            self.len = len;
            return;
        }
        let n = len - self.len;
        if self.cap - self.len < n {
            self.grow_or_abort(n);
        }
        // SAFETY: room for `n` bytes after the written ones (checked).
        unsafe { self.ptr.add(self.len).write_bytes(value, n) };
        self.len = len;
    }

    #[inline(always)]
    fn reserve(&mut self, additional: usize) {
        if self.cap - self.len < additional {
            self.grow_or_abort(additional);
        }
    }

    #[inline(always)]
    fn as_mut_slice(&mut self) -> &mut [u8] {
        // SAFETY: the first `len` bytes at `ptr` are written; `&mut self`
        // makes the borrow exclusive.
        unsafe { core::slice::from_raw_parts_mut(self.ptr, self.len) }
    }
}
