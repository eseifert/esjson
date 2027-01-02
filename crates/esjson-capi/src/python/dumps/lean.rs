//! The lean encoder: `dumps`/`dumpb` in the common configuration (output to
//! a buffer on one line, separators of one or two bytes, no `sort_keys`, a
//! GIL build, verified layouts, a stdlib that iterates exact dicts with
//! `PyDict_Next`), over exact lists and dicts and the scalars that
//! [`scalar_window`] takes.
//!
//! It writes at an output position kept in a local variable (the `Out`'s
//! length is only set around the general steps) and costs per container
//! little more than its brackets: empty lists and dicts are written like
//! scalars, and nested containers are encoded from *borrowed* references.
//!
//! Borrowing a container is sound only while no Python code can run, and
//! nothing the lean encoder does itself runs Python code: a failed
//! allocation raises `MemoryError` through `PyErr_NoMemory`, which on 3.12+
//! takes a preallocated instance (or the interpreter's last-resort one) and
//! so cannot start the garbage collector (growing the buffer for container
//! items owns the ancestors all the same, which costs nothing measurable).
//! Every other step (an item the general encoder handles, an error, a note)
//! first calls [`Encoder::own_ancestors`], which makes the lean containers being
//! encoded, and the keys that lead to them, owned references; each is
//! released when its container or member is done. A release that frees an
//! object can run Python code (finalizers), but only for an owned
//! container, whose ancestors are then owned too (`own_ancestors` owns all
//! of them at once, and they are still being encoded). Keys kept this way
//! are exact `str`, whose release runs no Python code.
//!
//! After a general step, a container may have changed: list sizes and item
//! arrays are read again for every item, and dicts are iterated like
//! `PyDict_Next` (which reads the current table, as in the general path):
//! with a verified layout (`LAYOUT_DICT`), the entries of a combined table
//! are read in place through a cursor that is made again after every step
//! that may have run Python code (`lean_epoch`), else with `PyDict_Next`.
//!
//! The lean containers are the first `lean_n` entries of `markers` (also
//! without `check_circular`, which only adds the check), so the general
//! encoder, entered from a lean container, sees them as ancestors. Only
//! those are owned by `own_ancestors`: after an error, `markers` may still
//! hold entries of the general encoder (it does not pop them on errors),
//! such as `default()` results that are already freed. Lean levels end
//! at `LEAN_DEPTH` (below `SHALLOW_DEPTH`, so they never need
//! `Py_EnterRecursiveCall`, and below `MARKER_SCAN`): deeper containers
//! take the general path.

use super::*;

// Output positions and item counters use wrapping arithmetic: a position
// never exceeds the buffer's capacity (at most `isize::MAX`) and grows only
// within room made before, and counters stay below a list's size, so none can
// overflow; the release build's overflow checks cost an instruction each in
// the item steps.

/// Containers at this depth or deeper are encoded by the general path.
const LEAN_DEPTH: usize = if SHALLOW_DEPTH < MARKER_SCAN { SHALLOW_DEPTH } else { MARKER_SCAN };
const _: () = assert!(LEAN_DEPTH <= u32::BITS as usize);

/// Room checked before each list item: a separator, a scalar's window.
const LIST_W: usize = 48;
const _: () = assert!(2 + number::MAX_NUMBER_LEN <= LIST_W);
/// Room checked before each dict member: a key's window, a scalar's window.
const DICT_W: usize = 96;
const _: () = assert!(escape::MAX_SHORT_KEY_LEN + number::MAX_NUMBER_LEN <= DICT_W);

/// What [`Encoder::lean_other_key`] did.
enum OtherKey {
    /// Wrote the key; the value follows at this position.
    Written(usize),
    /// Wrote the member (or skipped it: false) up to this position.
    Member(usize, bool),
}

impl<'a> Encoder<'a> {
    /// Whether this call can use the lean encoder (see the module docs).
    pub(super) fn lean_ok(a: &Api, flags: u32, fp: Obj, short_seps: bool) -> bool {
        let l = &a.layout;
        fp.is_null()
            && short_seps
            && flags & D_SORT_KEYS == 0
            && a.flags & (FLAG_FREE_THREADED | FLAG_DICT_ITEMS_SNAPSHOT) == 0
            && l.has(LAYOUT_LIST)
            && l.has(LAYOUT_INT)
            && l.has(LAYOUT_FLOAT)
            && l.has(LAYOUT_STR)
            && l.has(LAYOUT_STR_KINDS)
    }

    /// Encodes the document `o` (owned by the caller) with the lean encoder,
    /// with at least `ITEM_ROOM` bytes of room.
    pub(super) fn lean_value(&mut self, o: Obj) -> PyResult<()> {
        let a = self.a;
        // SAFETY: live object.
        let t = unsafe { type_of(a, o) };
        let pos = self.out.len();
        let end = if t == a.list_type {
            // SAFETY: exact list on a GIL build, verified layout.
            if unsafe { fast::list_len(&a.layout, o) } == 0 {
                return self.value(o);
            }
            self.lean_list(o, pos)?
        } else if t == a.dict_type {
            self.lean_dict(o, pos)?
        } else {
            return self.value(o);
        };
        // SAFETY: the lean writers return a position up to which all bytes
        // are written, within the capacity.
        unsafe { self.out.set_len(end) };
        Ok(())
    }

    /// Makes room for `n` bytes at `pos`.
    #[inline(always)]
    fn lean_room(&mut self, pos: usize, n: usize) -> PyResult<()> {
        // `pos` never exceeds the capacity.
        if self.out.capacity().wrapping_sub(pos) < n { self.lean_grow(pos, n) } else { Ok(()) }
    }

    /// Grows the buffer for `n` bytes at `pos`, which becomes the length.
    /// The ancestors are owned first (rare; see the module docs).
    #[cold]
    #[inline(never)]
    fn lean_grow(&mut self, pos: usize, n: usize) -> PyResult<()> {
        self.own_ancestors();
        // SAFETY: all bytes up to `pos` are written (callers' invariant).
        unsafe { self.out.set_len(pos) };
        self.grow(n)
    }

    /// A zeroed window of `N` bytes of spare capacity at `pos`.
    ///
    /// # Safety
    /// There are at least `N` bytes of capacity from `pos` on, and
    /// nothing else refers to the spare capacity while the window is used.
    #[inline(always)]
    unsafe fn lean_window<const N: usize>(&mut self, pos: usize) -> &mut [u8; N] {
        // SAFETY: caller; zeroed before the reference is made.
        unsafe {
            let p = self.out.as_mut_ptr().add(pos);
            p.write_bytes(0, N);
            &mut *p.cast::<[u8; N]>()
        }
    }

    /// Writes one byte at `pos` (room made by the caller).
    #[inline(always)]
    fn lean_byte(&mut self, pos: usize, b: u8) {
        debug_assert!(pos < self.out.capacity());
        // SAFETY: the caller made room for it.
        unsafe { self.out.as_mut_ptr().add(pos).write(b) };
    }

    /// Makes the lean containers being encoded and their current keys owned
    /// references (see the module docs). Called before anything that may
    /// run Python code.
    #[cold]
    #[inline(never)]
    fn own_ancestors(&mut self) {
        let a = self.a;
        // The general encoder's view of the lean levels.
        self.depth = self.lean_n;
        self.n_markers = self.lean_n;
        // Dict cursors are read again after this point.
        self.lean_epoch = self.lean_epoch.wrapping_add(1);
        for i in 0..self.lean_n {
            let bit = 1u32 << i;
            if self.lean_owned & bit == 0 {
                // SAFETY: a container being encoded, alive (borrowed from
                // its owned parent, or the caller's argument); GIL held.
                unsafe { (a.incref)(self.markers[i] as Obj) };
                self.lean_owned |= bit;
            }
            let k = self.lean_keys[i];
            if !k.is_null() && self.lean_owned_keys & bit == 0 {
                // SAFETY: as above (the key is held by the dict).
                unsafe { (a.incref)(k) };
                self.lean_owned_keys |= bit;
            }
        }
    }

    /// Enters the lean container `o` at level `idx` (`markers[idx]`);
    /// returns the filter of the ancestors, for [`Self::lean_pop`].
    ///
    /// The ancestors are only scanned for `o` (with `check_circular`) if `o`'s
    /// bit is set in a 64-bit filter of their addresses, nearly never for
    /// documents without cycles. `depth` and `n_markers` (both `lean_n` here)
    /// are only set for the general encoder, by `own_ancestors`.
    #[inline(always)]
    fn lean_push(&mut self, o: Obj, idx: usize) -> PyResult<u64> {
        let filter = self.lean_filter;
        // A bit chosen by a hash of the address.
        let bit = 1u64 << (addr_hash(o) % 64);
        if filter & bit != 0 && self.flag(D_CHECK_CIRCULAR) && self.markers[..idx].contains(&(o as usize)) {
            return Err(self.lean_circular());
        }
        self.lean_filter = filter | bit;
        self.markers[idx] = o as usize;
        self.lean_keys[idx] = core::ptr::null_mut();
        self.lean_n = idx + 1;
        Ok(filter)
    }

    #[cold]
    #[inline(never)]
    fn lean_circular(&mut self) -> PyErrSet {
        self.own_ancestors();
        raise(self.a, RaiseCode::Circular, None)
    }

    /// Leaves the lean container `o` at level `idx` (`filter` from
    /// [`Self::lean_push`]).
    #[inline(always)]
    fn lean_pop(&mut self, o: Obj, idx: usize, filter: u64) {
        self.lean_n = idx;
        self.lean_filter = filter;
        let bit = 1u32 << idx;
        if self.lean_owned & bit != 0 {
            self.lean_owned &= !bit;
            // Objects may be freed (and others made by finalizers).
            self.lean_epoch = self.lean_epoch.wrapping_add(1);
            // SAFETY: the reference taken by `own_ancestors`; the ancestors
            // are owned too, should Python code run.
            unsafe { (self.a.decref)(o) };
        }
    }

    /// Ends the use of the key at level `idx` (owned or not).
    #[inline(always)]
    fn lean_release_key(&mut self, idx: usize) {
        let bit = 1u32 << idx;
        if self.lean_owned_keys & bit != 0 {
            self.lean_owned_keys &= !bit;
            // The key may be freed.
            self.lean_epoch = self.lean_epoch.wrapping_add(1);
            // SAFETY: the reference taken by `own_ancestors` (an exact str).
            unsafe { (self.a.decref)(self.lean_keys[idx]) };
        }
        self.lean_keys[idx] = core::ptr::null_mut();
    }

    /// Adds the note of a failed item to the pending exception.
    #[cold]
    #[inline(never)]
    fn lean_note(&mut self, container: Obj, what: Note<'_>) {
        self.own_ancestors();
        self.note(container, what);
    }

    /// The general path for the item `r` (borrowed from a lean container),
    /// at `pos`, after its separator; returns the new position.
    #[cold]
    #[inline(never)]
    fn lean_general(&mut self, r: Obj, pos: usize) -> PyResult<usize> {
        self.own_ancestors();
        // SAFETY: all bytes up to `pos` are written.
        unsafe { self.out.set_len(pos) };
        self.room(ITEM_ROOM)?;
        // SAFETY: alive (held by its container, owned now); owned before
        // any Python code can run.
        let item = unsafe { PyRef::borrowed(self.a, r) };
        self.value(item.as_ptr())?;
        Ok(self.out.len())
    }

    /// An item that [`scalar_window`] declined, borrowed from a lean
    /// container, at `pos` (after its separator, with at least
    /// `number::MAX_NUMBER_LEN` bytes of room); returns the new position.
    #[inline(always)]
    fn lean_item(&mut self, r: Obj, pos: usize) -> PyResult<usize> {
        let a = self.a;
        let l = &a.layout;
        // SAFETY: live object.
        let t = unsafe { type_of(a, r) };
        if t == a.list_type {
            // SAFETY: exact list on a GIL build, verified layout.
            if unsafe { fast::list_len(l, r) } == 0 {
                // SAFETY: room made by the caller.
                unsafe { self.out.as_mut_ptr().add(pos).cast::<[u8; 2]>().write_unaligned(*b"[]") };
                return Ok(pos.wrapping_add(2));
            }
            return self.lean_list(r, pos);
        }
        if t == a.dict_type {
            return self.lean_dict(r, pos);
        }
        if t == a.str_type {
            // Strings that are long, not ASCII or need escapes: no Python
            // code runs while they are written.
            // SAFETY: exact str, alive for this call.
            if let Some(v) = unsafe { fast::str_view(l, r) } {
                // SAFETY: all bytes up to `pos` are written.
                unsafe { self.out.set_len(pos) };
                self.write_str_view(v)?;
                return Ok(self.out.len());
            }
        }
        self.lean_general(r, pos)
    }

    /// Encodes the non-empty exact list `o` (alive, possibly borrowed) at
    /// `pos`; returns the position after it.
    #[inline(never)]
    fn lean_list(&mut self, o: Obj, pos: usize) -> PyResult<usize> {
        let idx = self.lean_n;
        // The depth is the number of lean levels.
        if idx >= LEAN_DEPTH || idx >= self.max_depth {
            return self.lean_general(o, pos);
        }
        let filter = self.lean_push(o, idx)?;
        let r = self.lean_list_items(o, pos);
        self.lean_pop(o, idx, filter);
        r
    }

    #[inline(always)]
    fn lean_list_items(&mut self, o: Obj, mut pos: usize) -> PyResult<usize> {
        let a = self.a;
        let l = &a.layout;
        let ascii = self.flag(D_ASCII);
        let Some(seps) = self.short_seps else { unreachable!() };
        let (sep, sep_len) = seps.item();
        self.lean_room(pos, LIST_W)?;
        self.lean_byte(pos, b'[');
        pos = pos.wrapping_add(1);
        let mut i: Ssize = 0;
        loop {
            // Read again for every item: a general step may change the list.
            // SAFETY: exact list on a GIL build, verified layout.
            if i >= unsafe { fast::list_len(l, o) } {
                break;
            }
            self.lean_room(pos, LIST_W)?;
            // SAFETY: index in range (size read just now); borrowed item.
            let r = unsafe { fast::list_item(l, o, i) };
            // SAFETY: `LIST_W` bytes of room at `pos` (just made).
            let w: &mut [u8; LIST_W] = unsafe { self.lean_window(pos) };
            // The separator is written first; it counts only with the item.
            w[..2].copy_from_slice(&sep);
            let s = if i > 0 { sep_len } else { 0 };
            let Some(v) = w[s..].first_chunk_mut() else { unreachable!() };
            if let Some(len) = scalar_window(a, ascii, r, v) {
                pos = pos.wrapping_add(s + len);
                i = i.wrapping_add(1);
                continue;
            }
            match self.lean_item(r, pos.wrapping_add(s)) {
                Ok(p) => pos = p,
                Err(e) => {
                    self.lean_note(o, Note::ListItem(i));
                    return Err(e);
                }
            }
            i = i.wrapping_add(1);
        }
        self.lean_room(pos, 1)?;
        self.lean_byte(pos, b']');
        Ok(pos.wrapping_add(1))
    }

    /// A cursor over the entries of the exact dict `d`, if it can be read
    /// in place (`LAYOUT_DICT`).
    ///
    /// # Safety
    /// `d` is an exact dict; GIL held.
    #[inline(always)]
    unsafe fn lean_cursor(&self, d: Obj) -> Option<fast::DictCursor> {
        let l = &self.a.layout;
        // SAFETY: caller.
        if l.has(LAYOUT_DICT) { unsafe { fast::dict_cursor(l, d) } } else { None }
    }

    /// The next member of `d` from position `it`: from `cursor`, else
    /// `PyDict_Next` (which reads the current table).
    ///
    /// # Safety
    /// `d` is an exact dict; GIL held; `cursor` is None or was made for
    /// `d` with no Python code run since (`lean_epoch` unchanged).
    #[inline(always)]
    unsafe fn lean_dict_next(&self, d: Obj, cursor: &Option<fast::DictCursor>, it: &mut Ssize) -> Option<(Obj, Obj)> {
        if let Some(c) = cursor {
            // SAFETY: caller.
            return unsafe { c.next(it) };
        }
        let mut k: Obj = core::ptr::null_mut();
        let mut v: Obj = core::ptr::null_mut();
        // SAFETY: caller.
        (unsafe { (self.a.dict_next)(d, it, &mut k, &mut v) } != 0).then_some((k, v))
    }

    /// Encodes the exact dict `d` (alive, possibly borrowed) at `pos`, with
    /// at least `number::MAX_NUMBER_LEN` bytes of room; returns the position
    /// after it.
    #[inline(never)]
    fn lean_dict(&mut self, d: Obj, pos: usize) -> PyResult<usize> {
        let a = self.a;
        // SAFETY: exact dict; GIL held.
        let len = unsafe { if a.layout.has(LAYOUT_DICT) { fast::dict_len(&a.layout, d) } else { (a.dict_size)(d) } };
        if len == 0 {
            // SAFETY: room made by the caller.
            unsafe { self.out.as_mut_ptr().add(pos).cast::<[u8; 2]>().write_unaligned(*b"{}") };
            return Ok(pos.wrapping_add(2));
        }
        let idx = self.lean_n;
        if idx >= LEAN_DEPTH || idx >= self.max_depth {
            return self.lean_general(d, pos);
        }
        let filter = self.lean_push(d, idx)?;
        let r = self.lean_members(d, idx, pos);
        self.lean_release_key(idx);
        self.lean_pop(d, idx, filter);
        r
    }

    #[inline(always)]
    fn lean_members(&mut self, d: Obj, idx: usize, mut pos: usize) -> PyResult<usize> {
        let a = self.a;
        let l = &a.layout;
        let ascii = self.flag(D_ASCII);
        let Some(seps) = self.short_seps else { unreachable!() };
        self.lean_room(pos, DICT_W)?;
        self.lean_byte(pos, b'{');
        pos = pos.wrapping_add(1);
        let mut first = true;
        let mut it: Ssize = 0;
        // Keys are cached from the 8th dict of a call on (small documents
        // would only pay for it); without memory, the keys are written
        // without it (tried again 8 dicts later).
        if self.key_cache.is_none() {
            self.key_cache_in = self.key_cache_in.wrapping_sub(1);
            if self.key_cache_in == 0 {
                self.key_cache_in = KEY_CACHE_AFTER;
                self.key_cache = KeyCache::new(self.dict_items);
            }
        }
        // The table is read once, and again after any step that may have
        // run Python code (all of them go through `own_ancestors`, which
        // advances `lean_epoch`).
        let mut epoch = self.lean_epoch;
        // SAFETY: exact dict on a GIL build.
        let mut cursor = unsafe { self.lean_cursor(d) };
        loop {
            self.lean_room(pos, DICT_W)?;
            if self.lean_epoch != epoch {
                epoch = self.lean_epoch;
                // SAFETY: as above.
                cursor = unsafe { self.lean_cursor(d) };
            }
            // SAFETY: exact dict on a GIL build; the cursor is current.
            // Borrowed key and value.
            let (k, v) = match unsafe { self.lean_dict_next(d, &cursor, &mut it) } {
                Some(kv) => kv,
                None => break,
            };
            const K: usize = escape::MAX_SHORT_KEY_LEN;
            // SAFETY: `DICT_W` bytes of room at `pos` (just made); the
            // window is the output buffer's spare capacity, which nothing
            // used below (the key cache, the epoch) shares.
            let kw: &mut [u8; K] = unsafe { zeroed_window(self.out.as_mut_ptr().add(pos)) };
            let short = match self.key_cache.as_ref().and_then(|c| c.find(k, self.lean_epoch)) {
                Some(s) => Some(s.write(kw, &seps, first)),
                None => {
                    // SAFETY: live object.
                    let short = if unsafe { type_of(a, k) } == a.str_type {
                        // SAFETY: exact str, kept alive by the dict; no
                        // Python code runs while its bytes are used.
                        match unsafe { fast::ascii_str(l, k) } {
                            Some(b) => escape::format_short_key(kw, &seps, first, b, ascii),
                            None => None,
                        }
                    } else {
                        None
                    };
                    if let Some(n) = short {
                        self.key_cache_insert(k, &kw[..n], first, &seps);
                    }
                    short
                }
            };
            pos = match short {
                Some(klen) => pos.wrapping_add(klen),
                None => match self.lean_other_key(d, k, v, first, pos)? {
                    OtherKey::Written(p) => p,
                    OtherKey::Member(p, written) => {
                        pos = p;
                        first &= !written;
                        continue;
                    }
                },
            };
            first = false;
            const V: usize = number::MAX_NUMBER_LEN;
            // SAFETY: at least `V` bytes of room at `pos`: `klen + V <=
            // DICT_W` after a short key, `ITEM_ROOM` after a long one.
            let vw: &mut [u8; V] = unsafe { self.lean_window(pos) };
            if let Some(vlen) = scalar_window(a, ascii, v, vw) {
                pos = pos.wrapping_add(vlen);
                continue;
            }
            // The key is needed for a note if the value fails.
            self.lean_keys[idx] = k;
            match self.lean_item(v, pos) {
                Ok(p) => pos = p,
                Err(e) => {
                    self.own_ancestors();
                    // SAFETY: owned by `own_ancestors` (an exact str).
                    let ko = unsafe { PyRef::borrowed(a, k) };
                    self.note(d, Note::DictItem(&ko));
                    return Err(e);
                }
            }
            self.lean_release_key(idx);
        }
        self.dict_items = self.dict_items.wrapping_add(it as u32);
        self.lean_room(pos, 1)?;
        self.lean_byte(pos, b'}');
        Ok(pos.wrapping_add(1))
    }

    /// A key that `format_short_key` declined. `str` keys (long, not ASCII,
    /// or with escapes; no Python code runs) are written here with the
    /// separators around them like `key`, and the value is left to the
    /// caller, with `ITEM_ROOM` bytes of room; other keys take the general
    /// steps for the whole member.
    #[cold]
    #[inline(never)]
    fn lean_other_key(&mut self, d: Obj, k: Obj, v: Obj, first: bool, pos: usize) -> PyResult<OtherKey> {
        let a = self.a;
        // SAFETY: live object; exact str, alive for this call.
        let view = if unsafe { type_of(a, k) } == a.str_type { unsafe { fast::str_view(&a.layout, k) } } else { None };
        let Some(view) = view else {
            let (p, written) = self.lean_general_member(d, k, v, first, pos)?;
            return Ok(OtherKey::Member(p, written));
        };
        // SAFETY: all bytes up to `pos` are written.
        unsafe { self.out.set_len(pos) };
        if !first {
            // Within the member's room (`DICT_W`).
            self.separator()?;
        }
        self.write_str_view(view)?;
        self.room(ITEM_ROOM)?;
        self.key_separator()?;
        Ok(OtherKey::Written(self.out.len()))
    }

    /// A member whose key is not a `str` with a compact representation,
    /// written by the general steps (`key`, which skips it with `skipkeys`,
    /// and `member`); returns the new position and whether it was written.
    #[cold]
    #[inline(never)]
    fn lean_general_member(&mut self, d: Obj, k: Obj, v: Obj, first: bool, pos: usize) -> PyResult<(usize, bool)> {
        self.own_ancestors();
        // SAFETY: all bytes up to `pos` are written.
        unsafe { self.out.set_len(pos) };
        self.room(ITEM_ROOM)?;
        let written = self.key(k, first)?;
        if written {
            self.member(d, k, v)?;
        }
        Ok((self.out.len(), written))
    }
}

/// A hash of an object's address: objects of one size lie at multiples of
/// that size, so the address is multiplied and the high bits folded into the
/// low ones (a multiplication alone, taking the top bits, repeated every
/// three objects of 48 bytes).
#[inline(always)]
fn addr_hash(o: Obj) -> u64 {
    let x = ((o as u64) >> 4).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    x ^ (x >> 29)
}

/// A zeroed window of `N` bytes at `p`.
///
/// # Safety
/// `p` points to `N` writable bytes that nothing else refers to while the
/// window is used.
#[inline(always)]
unsafe fn zeroed_window<'w, const N: usize>(p: *mut u8) -> &'w mut [u8; N] {
    // SAFETY: caller; zeroed before the reference is made.
    unsafe {
        p.write_bytes(0, N);
        &mut *p.cast::<[u8; N]>()
    }
}

/// Per-call cache of the written form (`"key": ` without the separator
/// before it) of short ASCII `str` keys, by object address. An entry is used
/// only in the epoch (`lean_epoch`) it was made in: no object can be freed
/// or made within an epoch (every step that may run Python code, and every
/// release by the lean encoder, starts a new one), so an address of that
/// epoch still names the same, unchanged (immutable) `str`.
///
/// A key has two possible slots, from different bits of its hash. If both
/// are taken, they are replaced in turn: keys repeat in cycles (the members
/// of one record after another), where replacing the older entry would evict
/// each key just before its next use.
pub(super) struct KeyCache {
    /// `KEY_SLOTS` slots.
    slots: Vec<KeySlot>,
    /// Replace the second slot next (if both are taken).
    second: bool,
    /// Keys entered since the last check whether the cache pays for itself,
    /// and `Encoder::dict_items` at that check.
    entered: u32,
    items: u32,
}

/// The cache is made at this dict of a call.
pub(super) const KEY_CACHE_AFTER: u32 = 8;
/// Each time `KEY_CHECK` keys were entered, the cache is dropped for
/// `KEY_CACHE_PAUSE` dicts if the dicts finished meanwhile had fewer than
/// `KEY_MIN_ITEMS` items (less than three keys found per key entered):
/// entering a key costs about three times what finding one saves.
const KEY_CHECK: u32 = 256;
const KEY_MIN_ITEMS: u32 = 4 * KEY_CHECK;
const KEY_CACHE_PAUSE: u32 = 1024;

const KEY_SLOTS: usize = 128;

#[derive(Clone, Copy)]
struct KeySlot {
    key: usize,
    epoch: u64,
    len: u8,
    text: [u8; KEY_TEXT],
}

/// `"` key (at most 32 bytes) `"` and a key separator of up to two bytes.
const KEY_TEXT: usize = 36;

impl KeyCache {
    /// None if the memory cannot be had (then keys are written without it).
    fn new(items: u32) -> Option<KeyCache> {
        let mut slots = Vec::new();
        slots.try_reserve_exact(KEY_SLOTS).ok()?;
        slots.resize(KEY_SLOTS, KeySlot { key: 0, epoch: 0, len: 0, text: [0; KEY_TEXT] });
        Some(KeyCache { slots, second: false, entered: 0, items })
    }

    /// The two slots of `k` (rarely the same one).
    #[inline(always)]
    fn slots_of(k: Obj) -> (usize, usize) {
        let h = addr_hash(k) as usize;
        (h % KEY_SLOTS, (h / KEY_SLOTS) % KEY_SLOTS)
    }

    /// The entry of `k` made in `epoch`.
    #[inline(always)]
    fn find(&self, k: Obj, epoch: u64) -> Option<&KeySlot> {
        let (i, j) = Self::slots_of(k);
        let s = &self.slots[i];
        if s.key == k as usize && s.epoch == epoch {
            return Some(s);
        }
        let s = &self.slots[j];
        if s.key == k as usize && s.epoch == epoch { Some(s) } else { None }
    }

    /// The slot for a new entry of `k`: one without an entry of `epoch`, or
    /// the first and the second in turn.
    #[inline(always)]
    fn slot_for(&mut self, k: Obj, epoch: u64) -> &mut KeySlot {
        let (i, j) = Self::slots_of(k);
        let n = if self.slots[i].epoch != epoch || self.slots[i].key == 0 {
            i
        } else if self.slots[j].epoch != epoch || self.slots[j].key == 0 {
            j
        } else {
            self.second = !self.second;
            if self.second { j } else { i }
        };
        &mut self.slots[n]
    }
}

impl KeySlot {
    /// Writes the cached key like `format_short_key`.
    #[inline(always)]
    fn write(&self, w: &mut [u8; escape::MAX_SHORT_KEY_LEN], seps: &escape::ShortSeps, first: bool) -> usize {
        let (sep, sep_len) = seps.item();
        w[..2].copy_from_slice(&sep);
        let p = if first { 0 } else { sep_len };
        let Some(dst) = w[p..].first_chunk_mut::<KEY_TEXT>() else { unreachable!() };
        *dst = self.text;
        p + usize::from(self.len)
    }
}

impl Encoder<'_> {
    /// Records the written key `k` (`text`, which starts with the item
    /// separator unless `first`) if there is a cache.
    #[inline(always)]
    fn key_cache_insert(&mut self, k: Obj, text: &[u8], first: bool, seps: &escape::ShortSeps) {
        let epoch = self.lean_epoch;
        let Some(c) = self.key_cache.as_mut() else { return };
        let skip = if first { 0 } else { seps.item().1 };
        let t = &text[skip..];
        let s = c.slot_for(k, epoch);
        s.key = k as usize;
        s.epoch = epoch;
        s.len = t.len() as u8;
        s.text[..t.len()].copy_from_slice(t);
        c.entered = c.entered.wrapping_add(1);
        if c.entered == KEY_CHECK {
            if self.dict_items.wrapping_sub(c.items) < KEY_MIN_ITEMS {
                self.key_cache = None;
                self.key_cache_in = KEY_CACHE_PAUSE;
            } else {
                c.entered = 0;
                c.items = self.dict_items;
            }
        }
    }
}
