//! `json.loads` for CPython: the core parser driving a sink that builds
//! Python objects directly.

use core::ffi::{c_char, c_int};
use core::sync::atomic::Ordering;

use esjson_core::error::count_chars;
use esjson_core::parse::{self, Constant, FloatLit, ParseOptions, Sink, Str, validate_wtf8};
use esjson_core::{Error, ErrorCode};

use super::api::{FLAG_FREE_THREADED, MAX_DEPTH, Obj, Ssize};
use super::fast::{self, StrView};
use super::{
    Api, PyErrSet, PyRef, PyResult, RaiseCode, arg_i64, call, fast_args, guard, int, no_memory, raise, signal,
    str_data, str_from, tuple, type_of,
};

/// Signal codes beyond `ErrorCode`.
const SIG_FALLBACK: u32 = 0;
const SIG_BOM: u32 = 100;

/// Loads flag: reject control characters in strings (stdlib `strict=True`).
pub(super) const LOAD_STRICT: u32 = 1;

const KEY_CACHE_SLOTS: usize = 1024;
const KEY_CACHE_MAX_LEN: usize = 64;
/// ASCII string values of 2 to this many bytes go through [`ValueCache`].
const VALUE_CACHE_MAX_LEN: usize = 32;
/// UTF-8 inputs from this size on use [`ValueCache`].
const VALUE_CACHE_MIN_INPUT: usize = 4096;

/// Per-call cache of object keys (like the stdlib's `memo`, which also
/// makes equal keys share one str object).
///
/// Direct mapped (no probing, no chains): a colliding key simply replaces
/// the slot, so adversarial keys cannot cause more than O(1) work per
/// lookup. A hit is only taken after comparing the **full key**, never on a
/// hash match alone: a slot holds the key's length and its first 16 bytes
/// as two words (zero-padded, so for keys of up to 16 bytes the words are
/// the whole key), and longer keys are compared with their copy in the
/// arena as well. Nothing survives the call: no state is shared between
/// documents, threads or interpreters.
#[derive(Default)]
struct KeyCache {
    slots: Vec<KeySlot>,
    /// Keys longer than 16 bytes (shorter ones are complete in their slot).
    arena: Vec<u8>,
    used: Vec<u16>,
}

#[derive(Clone, Copy)]
struct KeySlot {
    words: [u64; 2],
    len: u32,
    /// Arena offset of a key longer than 16 bytes.
    off: u32,
    /// The str object, or NULL.
    obj: Obj,
}

const EMPTY_KEY_SLOT: KeySlot = KeySlot { words: [0; 2], len: 0, off: 0, obj: core::ptr::null_mut() };

/// Buffers of a finished call, recycled by the next one on this thread:
/// the key cache (cleared: it holds no references) and the array values.
type Spare = (KeyCache, Vec<PyRef>);

thread_local! {
    /// Buffers recycled between calls (allocation only; no objects).
    static SPARE: core::cell::Cell<Option<Spare>> =
        const { core::cell::Cell::new(None) };
    /// The value cache's table, recycled separately: only documents that use
    /// the cache touch it, so small ones pay nothing for it.
    static SPARE_STRINGS: core::cell::Cell<Option<ValueCache>> =
        const { core::cell::Cell::new(None) };
}

/// A reference handed between the parser and the sink: owned (released on
/// drop), or borrowed from an object that stays alive while the reference is
/// used: a cache entry or `None`/`True`/`False`. Borrowing saves the
/// reference count updates (calls into libpython) for every key and short
/// value that a cache provides and for those singletons: `PyDict_SetItem`
/// takes its own references, so a dict member needs none of ours. List items
/// are made owned when they are pushed (the list steals them).
///
/// A borrowed key is used until its member is inserted, while the member's
/// value is parsed, which may evict it from its cache: evicted keys are only
/// released after the parse (`PySink::dead`). A borrowed value is used only
/// until it is attached, before the next string is parsed, so the value
/// cache releases what it evicts at once. The low bit of the pointer marks
/// a borrowed reference (objects are at least 8-byte aligned).
struct Val(usize);

impl Val {
    #[inline(always)]
    fn owned(r: PyRef) -> Val {
        Val(r.into_raw() as usize)
    }

    /// # Safety
    /// `p` is a valid object that stays alive until the parse ends.
    #[inline(always)]
    unsafe fn borrowed(p: Obj) -> Val {
        debug_assert!(!p.is_null() && p as usize & 1 == 0);
        Val(p as usize | 1)
    }

    #[inline(always)]
    fn as_ptr(&self) -> Obj {
        (self.0 & !1) as Obj
    }

    /// An owned reference, for an API that steals it.
    #[inline(always)]
    fn into_raw(self, a: &Api) -> Obj {
        let p = self.as_ptr();
        if self.0 & 1 != 0 {
            // SAFETY: a valid object (borrowed: alive until the parse ends).
            unsafe { (a.incref)(p) };
        }
        core::mem::forget(self);
        p
    }

    #[inline(always)]
    fn into_owned(self, a: &Api) -> PyRef {
        let p = self.into_raw(a);
        // SAFETY: non-NULL (a Val always holds an object), and owned now.
        unsafe { PyRef::borrowed_steal(p) }
    }
}

impl Drop for Val {
    #[inline(always)]
    fn drop(&mut self) {
        if self.0 & 1 == 0 {
            // Owned: release it (through the PyRef that it was).
            // SAFETY: an owned, valid object reference.
            drop(unsafe { PyRef::borrowed_steal(self.0 as Obj) });
        }
    }
}

/// Up to 8 bytes of `s` as an integer, for hashing only (not injective):
/// fixed-size, possibly overlapping loads instead of a variable-length copy.
#[inline(always)]
fn load8(s: &[u8]) -> u64 {
    let n = s.len();
    if n >= 8 {
        let mut w = [0u8; 8];
        w.copy_from_slice(&s[..8]);
        u64::from_le_bytes(w)
    } else if n >= 4 {
        let mut lo = [0u8; 4];
        let mut hi = [0u8; 4];
        lo.copy_from_slice(&s[..4]);
        hi.copy_from_slice(&s[n - 4..]);
        u64::from(u32::from_le_bytes(lo)) | (u64::from(u32::from_le_bytes(hi)) << 32)
    } else if n > 0 {
        u64::from(s[0]) | (u64::from(s[n / 2]) << 8) | (u64::from(s[n - 1]) << 16)
    } else {
        0
    }
}

/// Mixes the first and last 8 bytes and the length of a string value;
/// only used to pick a slot and to skip comparisons (correctness never
/// depends on it).
#[inline(always)]
fn hash_bytes(s: &[u8]) -> u64 {
    let a = load8(s);
    let b = load8(&s[s.len().saturating_sub(8)..]);
    (a ^ b.rotate_left(29) ^ (s.len() as u64)).wrapping_mul(0x9E37_79B9_7F4A_7C15)
}

/// The first 16 bytes of a key as two little-endian words, with zeros after
/// a shorter key: the form in which the parser hands over short keys
/// ([`Sink::short_key`]).
#[inline(always)]
fn key_words(s: &[u8]) -> [u64; 2] {
    let mut b = [0u8; 16];
    let n = s.len().min(16);
    b[..n].copy_from_slice(&s[..n]);
    let (lo, hi) = b.split_at(8);
    [u64::from_le_bytes(lo.try_into().unwrap_or_default()), u64::from_le_bytes(hi.try_into().unwrap_or_default())]
}

/// The key cache slot of a key (both caches): only picks the slot;
/// correctness never depends on it.
#[inline(always)]
fn key_slot(words: [u64; 2], len: usize) -> usize {
    // Both halves of the product: short keys differ in few low bits.
    let p = u128::from(words[0] ^ words[1].rotate_left(29) ^ len as u64) * 0x9E37_79B9_7F4A_7C15;
    ((p >> 64) as u64 ^ p as u64) as usize & (KEY_CACHE_SLOTS - 1)
}

impl KeyCache {
    #[inline(always)]
    fn get_or_create(&mut self, a: &Api, s: &[u8], dead: &mut Vec<Obj>) -> PyResult<Val> {
        self.lookup(a, s, key_words(s), dead)
    }

    /// `words` are [`key_words`] of `s`. A cached key is borrowed: the cache
    /// keeps it, and keeps evicted keys in `dead` until the parse ends.
    #[inline(always)]
    fn lookup(&mut self, a: &Api, s: &[u8], words: [u64; 2], dead: &mut Vec<Obj>) -> PyResult<Val> {
        if self.slots.len() != KEY_CACHE_SLOTS {
            self.slots.clear();
            self.slots.resize(KEY_CACHE_SLOTS, EMPTY_KEY_SLOT);
        }
        let i = key_slot(words, s.len());
        let e = self.slots[i];
        // Equal length and words: equal keys of up to 16 bytes; longer ones
        // are compared completely with their arena copy.
        if !e.obj.is_null()
            && e.words == words
            && e.len as usize == s.len()
            && (s.len() <= 16 || self.arena.get(e.off as usize..e.off as usize + s.len()) == Some(s))
        {
            // SAFETY: the cache holds a strong reference to `obj` until the
            // parse ends.
            return Ok(unsafe { Val::borrowed(e.obj) });
        }
        self.insert(a, s, words, i, dead)
    }

    /// A miss: creates the `str` and puts it into slot `i`.
    #[inline(never)]
    fn insert(&mut self, a: &Api, s: &[u8], words: [u64; 2], i: usize, dead: &mut Vec<Obj>) -> PyResult<Val> {
        let k = str_from(a, s, false)?;
        let mut off = 0;
        if s.len() > 16 {
            // The arena grows with the input; if it cannot, the key is
            // simply not cached.
            if self.arena.len() + s.len() > u32::MAX as usize || self.arena.try_reserve(s.len()).is_err() {
                return Ok(Val::owned(k));
            }
            off = self.arena.len() as u32;
        }
        let old = self.slots[i].obj;
        if !old.is_null() && dead.try_reserve(1).is_err() {
            // The evicted key may still be borrowed: if it cannot be kept,
            // it stays and this one is not cached.
            return Ok(Val::owned(k));
        }
        if s.len() > 16 {
            self.arena.extend_from_slice(s);
        }
        if old.is_null() {
            self.used.push(i as u16);
        } else {
            // Released after the parse (it may be borrowed).
            dead.push(old);
        }
        let p = k.into_raw(); // the cache's reference
        self.slots[i] = KeySlot { words, len: s.len() as u32, off, obj: p };
        // SAFETY: the cache holds it until the parse ends.
        Ok(unsafe { Val::borrowed(p) })
    }

    /// Releases all references (only the occupied slots are visited).
    fn clear(&mut self, a: &Api) {
        for &i in &self.used {
            let slot = &mut self.slots[i as usize];
            if !slot.obj.is_null() {
                // SAFETY: the cache owns one reference per occupied slot.
                unsafe { (a.decref)(slot.obj) };
                slot.obj = core::ptr::null_mut();
            }
        }
        self.used.clear();
        self.arena.clear();
    }
}

/// Per-call cache of short ASCII string values (2 to `VALUE_CACHE_MAX_LEN`
/// bytes), so that repeated values (enumerations, language codes, units)
/// share one `str` object and need no new allocation.
///
/// The stdlib creates a new `str` for every string value, so equal values
/// of one document are separate objects there and may be one object here
/// (`is` and `id()` can tell; documented in docs/compatibility.md).
///
/// Same lookup rules as [`KeyCache`] (direct mapped, a hit only after
/// comparing the full bytes, nothing survives the call), but a slot holds
/// only the hash and the object, and a hit is compared with the object's
/// own characters: copying every value into an arena, as the key cache
/// does, made decoding slower through the extra memory traffic. Only used
/// with the verified `str` layout (`LAYOUT_STR`), for UTF-8 input (`bytes`,
/// ASCII `str`) of at least `VALUE_CACHE_MIN_INPUT` bytes.
#[derive(Default)]
struct ValueCache {
    slots: Vec<(u64, Obj)>, // (hash, compact ASCII str or NULL)
    used: Vec<u16>,
}

impl ValueCache {
    /// `s` is ASCII and 2 to `VALUE_CACHE_MAX_LEN` bytes long, and the
    /// `str` layout is verified.
    #[inline(always)]
    fn get_or_create(&mut self, a: &Api, s: &[u8]) -> PyResult<Val> {
        if self.slots.len() != KEY_CACHE_SLOTS {
            self.slots.clear();
            self.slots.resize(KEY_CACHE_SLOTS, (0, core::ptr::null_mut()));
        }
        let hash = hash_bytes(s);
        let i = (hash >> 54) as usize & (KEY_CACHE_SLOTS - 1);
        let (h, obj) = self.slots[i];
        // Full comparison with the cached string's own characters.
        // SAFETY: the cache holds a strong reference to a compact ASCII str
        // it created.
        if !obj.is_null() && h == hash && unsafe { super::fast::ascii_str(&a.layout, obj) } == Some(s) {
            // SAFETY: as above, until the parse ends.
            return Ok(unsafe { Val::borrowed(obj) });
        }
        self.insert(a, s, i, hash, obj)
    }

    /// A miss: creates the `str` and puts it into slot `i`, which holds
    /// `obj` (or NULL). Kept out of [`Self::get_or_create`], which is inlined
    /// into the parser's main loop: there, the extra code pushed more of the
    /// loop's hot code out of the CPU's micro-op cache (Zen 2, `canada.json`:
    /// 25% more micro-ops from the decoder, 4% more cycles; see
    /// docs/benchmarks.md).
    #[inline(never)]
    fn insert(&mut self, a: &Api, s: &[u8], i: usize, hash: u64, obj: Obj) -> PyResult<Val> {
        let k = str_from(a, s, false)?;
        if obj.is_null() {
            self.used.push(i as u16);
        } else {
            // SAFETY: release the evicted entry's reference (a str: no
            // finalizer can run). No borrowed value can use it: the parser
            // attaches every value (a dict member, or an owned list item)
            // before it parses the next string.
            unsafe { (a.decref)(obj) };
        }
        let p = k.into_raw(); // the cache's reference
        self.slots[i] = (hash, p);
        // SAFETY: the cache holds it until the parse ends.
        Ok(unsafe { Val::borrowed(p) })
    }

    /// Releases all references (only the occupied slots are visited).
    fn clear(&mut self, a: &Api) {
        for &i in &self.used {
            let slot = &mut self.slots[i as usize];
            // SAFETY: the cache owns one reference per occupied slot.
            unsafe { (a.decref)(slot.1) };
            slot.1 = core::ptr::null_mut();
        }
        self.used.clear();
    }
}

/// Process-wide key cache (CPython builds with a GIL only).
///
/// Same lookup rules as [`KeyCache`] (direct mapped, full byte comparison
/// before every hit), but it survives between calls, so documents with the
/// same keys (API payloads, records) reuse the `str` objects instead of
/// allocating them for every document. It holds at most
/// `KEY_CACHE_SLOTS` strings of at most `KEY_CACHE_MAX_LEN` bytes.
///
/// It is only used for parses without user hooks on GIL builds, and the
/// mutex is taken with `try_lock`: if Python code runs during a parse (a
/// finalizer started by a GC pass) and calls `loads` again, or another
/// thread does while the GIL is released, that call cannot get the lock
/// and uses its per-call cache — no blocking, no shared mutation. The
/// Python package clears the cache at interpreter exit; entries from an
/// earlier interpreter (embedding: `Py_Finalize` + `Py_Initialize`) are
/// recognized by their generation and never touched.
struct GlobalKeys {
    slots: Vec<GlobalSlot>,
    /// Interpreter generation, refreshed whenever the lock is taken.
    generation: u32,
}

/// Inputs from this size on pause the cyclic GC while being parsed.
const GC_PAUSE_MIN_INPUT: usize = 4096;

/// Inputs up to this size use the process-wide key cache.
const GLOBAL_KEYS_MAX_INPUT: usize = 64 * 1024;

/// 32 bytes per slot: the key's length and first 16 bytes as in
/// [`KeyCache`] (the whole key for up to 16 bytes); a longer key is also
/// compared with the cached object's own UTF-8 bytes (full comparison).
#[derive(Clone, Copy)]
struct GlobalSlot {
    words: [u64; 2],
    len: u32,
    generation: u32,
    obj: Obj,
}

// SAFETY: only accessed under the mutex, with the GIL held.
unsafe impl Send for GlobalKeys {}

static GLOBAL_KEYS: std::sync::Mutex<GlobalKeys> =
    std::sync::Mutex::new(GlobalKeys { slots: Vec::new(), generation: 0 });

/// Global key cache enabled (`esjson.set_key_cache`).
pub(super) static GLOBAL_KEYS_ENABLED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(true);

impl GlobalKeys {
    #[inline(always)]
    fn get_or_create(&mut self, a: &Api, s: &[u8], dead: &mut Vec<Obj>) -> PyResult<Val> {
        self.lookup(a, s, key_words(s), dead)
    }

    /// `words` are [`key_words`] of `s`. A cached key is borrowed: the
    /// cache, locked for the whole parse, keeps it, and evicted keys stay in
    /// `dead` until the parse ends.
    #[inline(always)]
    fn lookup(&mut self, a: &Api, s: &[u8], words: [u64; 2], dead: &mut Vec<Obj>) -> PyResult<Val> {
        if self.slots.len() != KEY_CACHE_SLOTS {
            let empty = GlobalSlot { words: [0; 2], len: 0, generation: 0, obj: core::ptr::null_mut() };
            self.slots = vec![empty; KEY_CACHE_SLOTS];
        }
        let i = key_slot(words, s.len());
        let e = self.slots[i];
        if !e.obj.is_null() && e.generation == self.generation && e.words == words && e.len as usize == s.len() {
            // Equal length and words: equal keys of up to 16 bytes. Longer
            // ones are compared completely with the cached string's bytes.
            // SAFETY: the cache holds a strong reference to an exact str.
            if s.len() <= 16 || unsafe { fast_or_utf8(a, e.obj) } == Some(s) {
                // SAFETY: as above, until the parse ends.
                return Ok(unsafe { Val::borrowed(e.obj) });
            }
        }
        self.insert(a, s, words, i, dead)
    }

    /// A miss: creates the `str` and puts it into slot `i`.
    #[inline(never)]
    fn insert(&mut self, a: &Api, s: &[u8], words: [u64; 2], i: usize, dead: &mut Vec<Obj>) -> PyResult<Val> {
        let generation = self.generation;
        let slot = &mut self.slots[i];
        let live = !slot.obj.is_null() && slot.generation == generation;
        let k = str_from(a, s, false)?;
        if live {
            if dead.try_reserve(1).is_err() {
                // The evicted key may still be borrowed: it stays.
                return Ok(Val::owned(k));
            }
            // Released after the parse (it may be borrowed).
            dead.push(slot.obj);
        }
        let p = k.into_raw(); // the cache's reference
        *slot = GlobalSlot { words, len: s.len() as u32, generation, obj: p };
        // SAFETY: the cache holds it until the parse ends (or longer).
        Ok(unsafe { Val::borrowed(p) })
    }

    fn clear(&mut self, a: &Api) {
        let generation = super::api::generation();
        for slot in &mut self.slots {
            if !slot.obj.is_null() && slot.generation == generation {
                // SAFETY: the cache owns one reference per live slot.
                unsafe { (a.decref)(slot.obj) };
            }
            slot.obj = core::ptr::null_mut();
        }
    }
}

/// The UTF-8 bytes of a cached key: directly for compact ASCII strings,
/// else through `PyUnicode_AsUTF8AndSize` (cached in the object).
///
/// # Safety
/// `o` is a live exact str; the slice must not outlive it.
unsafe fn fast_or_utf8<'a>(a: &Api, o: Obj) -> Option<&'a [u8]> {
    if a.layout.has(super::fast::LAYOUT_STR) {
        // SAFETY: forwarded caller guarantee.
        if let Some(b) = unsafe { super::fast::ascii_str(&a.layout, o) } {
            return Some(b);
        }
    }
    let mut n: Ssize = 0;
    // SAFETY: exact str; the UTF-8 buffer is owned by the object.
    let p = unsafe { (a.unicode_as_utf8_and_size)(o, &mut n) };
    if p.is_null() {
        // SAFETY: GIL held; a lookup failure only means "no hit".
        unsafe { (a.err_clear)() };
        return None;
    }
    // SAFETY: pointer/length from CPython, owned by `o`.
    Some(unsafe { core::slice::from_raw_parts(p.cast::<u8>(), n as usize) })
}

/// Releases the process-wide key cache (called at interpreter exit and by
/// `esjson.set_key_cache(False)`).
///
/// # Safety
/// GIL held.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn esjson_py_clear_key_cache() {
    let Some(a) = super::api() else { return };
    if let Ok(mut g) = GLOBAL_KEYS.try_lock() {
        g.clear(a);
    }
}

/// Enables or disables the process-wide key cache.
///
/// # Safety
/// GIL held.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn esjson_py_set_key_cache(enabled: bool) {
    GLOBAL_KEYS_ENABLED.store(enabled, core::sync::atomic::Ordering::Relaxed);
    if !enabled {
        // SAFETY: forwarded caller guarantee.
        unsafe { esjson_py_clear_key_cache() };
    }
}

/// Returns whether the process-wide key cache is enabled.
#[unsafe(no_mangle)]
pub extern "C" fn esjson_py_get_key_cache() -> bool {
    GLOBAL_KEYS_ENABLED.load(core::sync::atomic::Ordering::Relaxed)
}

/// Optional hooks; `None` means "stdlib default behaviour".
#[derive(Clone, Copy)]
struct Hooks {
    object_hook: Option<Obj>,
    pairs_hook: Option<Obj>,
    parse_float: Option<Obj>,
    parse_int: Option<Obj>,
    parse_constant: Option<Obj>,
    array_hook: Option<Obj>,
}

impl Hooks {
    fn is_none(&self) -> bool {
        self.object_hook.is_none()
            && self.pairs_hook.is_none()
            && self.parse_float.is_none()
            && self.parse_int.is_none()
            && self.parse_constant.is_none()
            && self.array_hook.is_none()
    }

    const NONE: Hooks = Hooks {
        object_hook: None,
        pairs_hook: None,
        parse_float: None,
        parse_int: None,
        parse_constant: None,
        array_hook: None,
    };

    /// Reads `(object_hook, object_pairs_hook, parse_float, parse_int,
    /// parse_constant, array_hook)` (each callable or None) from a tuple, or
    /// no hooks for `None`.
    unsafe fn from_tuple(a: &Api, t: Obj) -> PyResult<Hooks> {
        if t.is_null() || t == a.none {
            return Ok(Hooks::NONE);
        }
        // SAFETY: caller passes a live object; exact-type check below.
        if unsafe { type_of(a, t) } != a.tuple_type || unsafe { (a.tuple_size)(t) } != 6 {
            return Err(signal(a, SIG_FALLBACK, 0, 0));
        }
        let get = |i| {
            // SAFETY: tuple of size 6; borrowed item kept alive by the tuple
            // (which the caller keeps alive).
            let o = unsafe { (a.tuple_get_item)(t, i) };
            if o.is_null() || o == a.none { None } else { Some(o) }
        };
        Ok(Hooks {
            object_hook: get(0),
            pairs_hook: get(1),
            parse_float: get(2),
            parse_int: get(3),
            parse_constant: get(4),
            array_hook: get(5),
        })
    }
}

struct PySink<'a> {
    a: &'a Api,
    hooks: Hooks,
    keys: KeyCache,
    /// Short ASCII string values, if the document uses the value cache.
    strings: Option<ValueCache>,
    global_keys: Option<std::sync::MutexGuard<'static, GlobalKeys>>,
    cbuf: Vec<u8>,
    /// Values of the arrays under construction (owned: the list steals them).
    values: Vec<PyRef>,
    /// Keys evicted from the key caches during the parse, released when it
    /// ends: the key of a member is borrowed while its value is parsed,
    /// which may evict it (see `Val`).
    dead: Vec<Obj>,
}

impl Drop for PySink<'_> {
    fn drop(&mut self) {
        self.values.clear();
        for &o in &self.dead {
            // SAFETY: the caches' references to evicted entries (str
            // objects: no finalizer can run).
            unsafe { (self.a.decref)(o) };
        }
        self.keys.clear(self.a);
        if let Some(mut strings) = self.strings.take() {
            strings.clear(self.a);
            SPARE_STRINGS.with(|c| c.set(Some(strings)));
        }
        self.values.clear();
        if self.keys.arena.capacity() <= 1 << 20 && self.values.capacity() <= 1 << 20 {
            let spare = (core::mem::take(&mut self.keys), core::mem::take(&mut self.values));
            SPARE.with(|c| c.set(Some(spare)));
        }
    }
}

impl<'a> PySink<'a> {
    fn new(a: &'a Api, hooks: Hooks) -> Self {
        let (keys, values) = SPARE.with(|c| c.take()).unwrap_or_default();
        PySink { a, hooks, keys, strings: None, global_keys: None, cbuf: Vec::new(), values, dead: Vec::new() }
    }
}

impl PySink<'_> {
    fn text(&self, s: &[u8]) -> PyResult<PyRef> {
        str_from(self.a, s, false)
    }

    #[inline(always)]
    fn key_utf8(&mut self, s: &[u8], wtf8: bool) -> PyResult<Val> {
        if !wtf8 && s.len() <= KEY_CACHE_MAX_LEN {
            if let Some(g) = self.global_keys.as_mut() {
                return g.get_or_create(self.a, s, &mut self.dead);
            }
            self.keys.get_or_create(self.a, s, &mut self.dead)
        } else {
            str_from(self.a, s, wtf8).map(Val::owned)
        }
    }

    /// A key given as code units: it goes through the key cache under its
    /// UTF-8 encoding, exactly like a key of UTF-8 input (so equal keys of
    /// one document share one str object, as with the stdlib's memo).
    #[inline(never)]
    fn key_units<T: Copy + Into<u32>>(&mut self, u: &[T], kind: c_int) -> PyResult<Val> {
        if u.len() <= KEY_CACHE_MAX_LEN {
            let mut buf = [0u8; KEY_CACHE_MAX_LEN];
            let mut high = 0u32;
            for (b, &c) in buf.iter_mut().zip(u) {
                let c: u32 = c.into();
                high |= c;
                *b = c as u8;
            }
            if high < 0x80 {
                // ASCII (nearly all keys): the units are the UTF-8 bytes.
                return self.key_utf8(&buf[..u.len()], false);
            }
            let mut utf8 = core::mem::take(&mut self.cbuf);
            utf8.clear();
            let surrogates = esjson_core::utf8::encode(&mut utf8, u);
            let r = self.key_utf8(&utf8, surrogates);
            self.cbuf = utf8;
            return r;
        }
        str_from_kind(self.a, kind, u).map(Val::owned)
    }

    /// A string value given as UTF-8: short ASCII ones through the value
    /// cache.
    #[inline(always)]
    fn string_utf8(&mut self, s: &[u8], wtf8: bool) -> PyResult<Val> {
        // Strings of one character are CPython's cached singletons anyway.
        if let Some(c) = self.strings.as_mut() {
            if !wtf8 && (2..=VALUE_CACHE_MAX_LEN).contains(&s.len()) && esjson_core::scan::is_ascii(s) {
                return c.get_or_create(self.a, s);
            }
        }
        str_from(self.a, s, wtf8).map(Val::owned)
    }
}

/// A new `str` from Latin-1 (`kind` 1), UCS-2 (2) or UCS-4 (4) code units;
/// CPython picks the narrowest representation.
#[inline(never)]
fn str_from_kind<T>(a: &Api, kind: c_int, u: &[T]) -> PyResult<PyRef> {
    debug_assert_eq!(core::mem::size_of::<T>(), kind as usize);
    // SAFETY: `u` holds `u.len()` units of `kind`'s width; GIL held. Code
    // points never exceed U+10FFFF (they come from a str or from \u escapes).
    PyRef::owned(unsafe { (a.unicode_from_kind_and_data)(kind, u.as_ptr().cast(), u.len() as Ssize) })
}

impl<'a> Sink for PySink<'a> {
    type Value = Val;
    type Array = usize;
    type Object = PyRef;
    type Key = Val;
    type Error = PyErrSet;

    #[inline]
    fn null(&mut self) -> PyResult<Val> {
        // SAFETY: None is never released while the interpreter runs.
        Ok(unsafe { Val::borrowed(self.a.none) })
    }

    #[inline]
    fn boolean(&mut self, v: bool) -> PyResult<Val> {
        let o = if v { self.a.true_ } else { self.a.false_ };
        // SAFETY: True/False are never released while the interpreter runs.
        Ok(unsafe { Val::borrowed(o) })
    }

    #[inline(always)]
    fn integer(&mut self, raw: &[u8], value: Option<i64>) -> PyResult<Val> {
        if let Some(h) = self.hooks.parse_int {
            let s = self.text(raw)?;
            return call(self.a, h, vec![s]).map(Val::owned);
        }
        if let Some(v) = value {
            return int(self.a, v).map(Val::owned);
        }
        // Big integer: CPython enforces sys.get_int_max_str_digits() here,
        // exactly like stdlib's int(literal).
        self.cbuf.clear();
        if self.cbuf.try_reserve(raw.len() + 1).is_err() {
            return Err(no_memory(self.a));
        }
        self.cbuf.extend_from_slice(raw);
        self.cbuf.push(0);
        // SAFETY: NUL-terminated ASCII digits; GIL held.
        PyRef::owned(unsafe {
            (self.a.long_from_string)(self.cbuf.as_ptr() as *const c_char, core::ptr::null_mut(), 10)
        })
        .map(Val::owned)
    }

    #[inline(always)]
    fn float(&mut self, lit: &FloatLit<'_>) -> PyResult<Val> {
        if let Some(h) = self.hooks.parse_float {
            let s = self.text(lit.raw)?;
            return call(self.a, h, vec![s]).map(Val::owned);
        }
        // SAFETY: GIL held.
        PyRef::owned(unsafe { (self.a.float_from_double)(lit.value()) }).map(Val::owned)
    }

    fn constant(&mut self, c: Constant) -> PyResult<Val> {
        if let Some(h) = self.hooks.parse_constant {
            let s = self.text(c.text().as_bytes())?;
            return call(self.a, h, vec![s]).map(Val::owned);
        }
        // SAFETY: GIL held.
        PyRef::owned(unsafe { (self.a.float_from_double)(c.value()) }).map(Val::owned)
    }

    #[inline(always)]
    fn string(&mut self, s: Str<'_>, _pos: usize) -> PyResult<Val> {
        match s {
            Str::Utf8 { bytes, wtf8 } => self.string_utf8(bytes, wtf8),
            Str::Latin1(u) => str_from_kind(self.a, 1, u).map(Val::owned),
            Str::Ucs2(u) => str_from_kind(self.a, 2, u).map(Val::owned),
            Str::Ucs4(u) => str_from_kind(self.a, 4, u).map(Val::owned),
        }
    }

    #[inline(always)]
    fn key(&mut self, s: Str<'_>, _pos: usize) -> PyResult<Val> {
        match s {
            Str::Utf8 { bytes, wtf8 } => self.key_utf8(bytes, wtf8),
            Str::Latin1(u) => self.key_units(u, 1),
            Str::Ucs2(u) => self.key_units(u, 2),
            Str::Ucs4(u) => self.key_units(u, 4),
        }
    }

    /// A short key with its [`key_words`] from the parser: the caches look it
    /// up without reading the bytes again.
    #[inline(always)]
    fn short_key(&mut self, s: Str<'_>, words: [u64; 2], pos: usize) -> PyResult<Val> {
        // The key's UTF-8 bytes are in the words (from code-unit input, the
        // parser only hands over ASCII keys this way).
        let len = match s {
            Str::Utf8 { bytes, wtf8: false } => bytes.len(),
            Str::Latin1(u) => u.len(),
            Str::Ucs2(u) => u.len(),
            Str::Ucs4(u) => u.len(),
            Str::Utf8 { wtf8: true, .. } => return self.key(s, pos),
        };
        let mut buf = [0u8; 16];
        buf[..8].copy_from_slice(&words[0].to_le_bytes());
        buf[8..].copy_from_slice(&words[1].to_le_bytes());
        let bytes = &buf[..len.min(16)];
        debug_assert_eq!(words, key_words(bytes));
        if let Some(g) = self.global_keys.as_mut() {
            return g.lookup(self.a, bytes, words, &mut self.dead);
        }
        self.keys.lookup(self.a, bytes, words, &mut self.dead)
    }

    #[inline]
    fn begin_array(&mut self) -> PyResult<usize> {
        Ok(self.values.len())
    }

    #[inline]
    fn array_push(&mut self, _start: &mut usize, v: Val) -> PyResult<()> {
        // Items of all open arrays: grows with the input, so fallibly.
        if self.values.len() == self.values.capacity() && self.values.try_reserve(1).is_err() {
            return Err(no_memory(self.a));
        }
        // Owned: a borrowed value would have to stay valid until the list is
        // made (the value cache can then release what it evicts at once).
        self.values.push(v.into_owned(self.a));
        Ok(())
    }

    #[inline]
    fn end_array(&mut self, start: usize) -> PyResult<Val> {
        let n = self.values.len() - start;
        // SAFETY: GIL held; PyList_SetItem steals the references, and the
        // drained elements are dropped (released) if anything fails.
        unsafe {
            let list = PyRef::owned((self.a.list_new)(n as Ssize))?;
            let l = &self.a.layout;
            if l.has(super::fast::LAYOUT_LIST) {
                // The list is new and unshared: fill its slots directly
                // (PyList_SET_ITEM), stealing the references.
                for (i, v) in self.values.drain(start..).enumerate() {
                    super::fast::list_store(l, list.as_ptr(), i as Ssize, v.into_raw());
                }
            } else {
                for (i, v) in self.values.drain(start..).enumerate() {
                    if (self.a.list_set_item)(list.as_ptr(), i as Ssize, v.into_raw()) != 0 {
                        return Err(PyErrSet);
                    }
                }
            }
            if let Some(h) = self.hooks.array_hook {
                return call(self.a, h, vec![list]).map(Val::owned);
            }
            Ok(Val::owned(list))
        }
    }

    #[inline]
    fn begin_object(&mut self) -> PyResult<PyRef> {
        // SAFETY: GIL held.
        unsafe {
            if self.hooks.pairs_hook.is_some() {
                PyRef::owned((self.a.list_new)(0))
            } else {
                PyRef::owned((self.a.dict_new)())
            }
        }
    }

    #[inline(always)]
    fn object_insert(&mut self, obj: &mut PyRef, k: Val, v: Val) -> PyResult<()> {
        // SAFETY: GIL held; `obj` is the dict/list created by begin_object.
        // PyDict_SetItem takes its own references to `k` and `v` (which
        // stay valid until they are dropped after it).
        unsafe {
            if self.hooks.pairs_hook.is_some() {
                let pair = tuple(self.a, vec![k.into_owned(self.a), v.into_owned(self.a)])?;
                if (self.a.list_append)(obj.as_ptr(), pair.as_ptr()) != 0 {
                    return Err(PyErrSet);
                }
            } else if (self.a.dict_set_item)(obj.as_ptr(), k.as_ptr(), v.as_ptr()) != 0 {
                return Err(PyErrSet);
            }
        }
        Ok(())
    }

    #[inline]
    fn end_object(&mut self, obj: PyRef) -> PyResult<Val> {
        if let Some(h) = self.hooks.pairs_hook {
            return call(self.a, h, vec![obj]).map(Val::owned);
        }
        if let Some(h) = self.hooks.object_hook {
            return call(self.a, h, vec![obj]).map(Val::owned);
        }
        Ok(Val::owned(obj))
    }
}

/// The document of a `str`/`bytes` argument.
enum Input<'s> {
    /// UTF-8 (or, with `wtf8`, WTF-8) bytes; `skip` bytes at the start (a
    /// UTF-8 BOM of a bytes input) are not part of the document. Unless
    /// `checked`, the bytes have not been validated yet (see [`loads_impl`]).
    Utf8 {
        data: super::StrData,
        skip: usize,
        wtf8: bool,
        checked: bool,
    },
    /// The code units of a compact non-ASCII `str` (`LAYOUT_STR_KINDS`),
    /// parsed without converting them to UTF-8.
    Latin1(&'s [u8]),
    Ucs2(&'s [u16]),
    Ucs4(&'s [u32]),
}

impl Input<'_> {
    /// Size of the document in code units (bytes for UTF-8).
    fn len(&self) -> usize {
        match self {
            Input::Utf8 { data, skip, .. } => data.bytes().len() - skip,
            Input::Latin1(u) => u.len(),
            Input::Ucs2(u) => u.len(),
            Input::Ucs4(u) => u.len(),
        }
    }
}

/// Classifies and borrows the input, mirroring `json.loads` preprocessing.
/// Anything unusual (non-UTF-8 encodings, invalid UTF-8, other types) is
/// signalled as a fallback so the Python layer can reproduce the stdlib
/// behaviour (including its exact exceptions). With `lazy`, bytes input is
/// not validated as UTF-8 here (`checked: false`).
///
/// # Safety
/// `s` is a live object that outlives `'s`.
unsafe fn input_of<'s>(a: &Api, s: Obj, lazy: bool) -> PyResult<Input<'s>> {
    // SAFETY: caller passes a live object.
    let t = unsafe { type_of(a, s) };
    if t == a.str_type {
        if a.layout.has(fast::LAYOUT_STR_KINDS) {
            // SAFETY: exact str (immutable), alive for 's.
            let view = unsafe { fast::str_view(&a.layout, s) };
            // json.loads rejects a str starting with U+FEFF; it cannot occur
            // in ASCII or Latin-1 strings.
            match view {
                Some(StrView::Ascii(b)) => {
                    let data = super::StrData { ptr: b.as_ptr(), len: b.len(), _keep: None, surrogates: false };
                    return Ok(Input::Utf8 { data, skip: 0, wtf8: false, checked: true });
                }
                Some(StrView::Ucs1(u)) => return Ok(Input::Latin1(u)),
                Some(StrView::Ucs2(u)) if u.first() != Some(&0xFEFF) => return Ok(Input::Ucs2(u)),
                Some(StrView::Ucs4(u)) if u.first() != Some(&0xFEFF) => return Ok(Input::Ucs4(u)),
                Some(_) => return Err(signal(a, SIG_BOM, 0, 0)),
                None => {}
            }
        }
        // SAFETY: exact str.
        let data = unsafe { str_data(a, s) }?;
        if data.bytes().starts_with(b"\xEF\xBB\xBF") {
            return Err(signal(a, SIG_BOM, 0, 0));
        }
        let wtf8 = data.surrogates;
        return Ok(Input::Utf8 { data, skip: 0, wtf8, checked: true });
    }
    if t == a.bytes_type {
        // SAFETY: exact bytes object: immutable for its lifetime.
        let (p, n) = unsafe { ((a.bytes_as_string)(s), (a.bytes_size)(s)) };
        if p.is_null() || n < 0 {
            return Err(PyErrSet);
        }
        let data = super::StrData { ptr: p as *const u8, len: n as usize, _keep: None, surrogates: false };
        let b = data.bytes();
        // json.detect_encoding(): anything but UTF-8 goes to the fallback.
        let non_utf8 = b.starts_with(b"\xFF\xFE")
            || b.starts_with(b"\xFE\xFF")
            || b.starts_with(b"\x00\x00\xFE\xFF")
            || (b.len() >= 4 && (b[0] == 0 || b[1] == 0))
            || (b.len() == 2 && (b[0] == 0 || b[1] == 0));
        if non_utf8 {
            return Err(signal(a, SIG_FALLBACK, 0, 0));
        }
        let skip = if b.starts_with(b"\xEF\xBB\xBF") { 3 } else { 0 };
        if lazy {
            return Ok(Input::Utf8 { data, skip, wtf8: false, checked: false });
        }
        let wtf8 = match validate_wtf8(&b[skip..]) {
            Ok(w) => w,
            // Let the stdlib raise its exact UnicodeDecodeError.
            Err(_) => return Err(signal(a, SIG_FALLBACK, 0, 0)),
        };
        return Ok(Input::Utf8 { data, skip, wtf8, checked: true });
    }
    Err(signal(a, SIG_FALLBACK, 0, 0))
}

fn options(flags: u32, wtf8: bool) -> ParseOptions {
    ParseOptions {
        max_depth: MAX_DEPTH.load(Ordering::Relaxed),
        allow_nan: true,
        strict_strings: flags & LOAD_STRICT != 0,
        input_is_wtf8: wtf8,
    }
}

/// The exception for a parse error of UTF-8 input (positions converted to
/// character indices).
fn parse_error(a: &Api, bytes: &[u8], e: esjson_core::ParseError) -> PyErrSet {
    if e.code == ErrorCode::OutOfMemory {
        return no_memory(a);
    }
    let pos = count_chars(&bytes[..e.pos.min(bytes.len())]);
    let alt = count_chars(&bytes[..e.alt_pos.min(bytes.len())]);
    signal(a, e.code.as_u32(), pos, alt)
}

/// The exception for a parse error of code-unit input (positions are
/// character indices already).
fn units_error(a: &Api, e: esjson_core::ParseError) -> PyErrSet {
    if e.code == ErrorCode::OutOfMemory {
        return no_memory(a);
    }
    signal(a, e.code.as_u32(), e.pos, e.alt_pos)
}

/// `json.loads` decodes `bytes` input completely (UTF-8 with
/// `surrogatepass`) before parsing. Without hooks, esjson parses the bytes
/// unvalidated instead and lets the strings check themselves: structural
/// characters, numbers and literals are ASCII (any other byte there is a
/// syntax error), and every string is created by CPython's strict UTF-8
/// decoder, the ASCII fast path, or a key-cache hit (equal to the bytes of an
/// existing `str`). Validating the whole input first took up to a third of
/// the time for non-ASCII text. When parsing fails for any reason, the whole
/// input is validated after all, so the outcome stays the stdlib's:
///
/// * invalid UTF-8: fallback, the stdlib raises its `UnicodeDecodeError`;
/// * encoded surrogates (rejected by the strict decoder): parse again as
///   WTF-8 (nothing observable happened: no hooks, no other Python code);
/// * valid UTF-8: the error stands.
pub(super) fn loads_impl(a: &Api, s: Obj, flags: u32, hooks: Obj) -> PyResult<PyRef> {
    // SAFETY: `s` and `hooks` are live objects passed by ctypes.
    let hooks = unsafe { Hooks::from_tuple(a, hooks) }?;
    // SAFETY: as above; `s` outlives this call.
    let mut input = unsafe { input_of(a, s, hooks.is_none()) }?;
    let mut r = parse_input(a, &input, flags, hooks);
    if let (Err(_), Input::Utf8 { data, skip, wtf8, checked: checked @ false }) = (&r, &mut input) {
        match validate_wtf8(&data.bytes()[*skip..]) {
            Ok(false) => {}
            Ok(true) => {
                // SAFETY: GIL held; drops the UnicodeDecodeError of a
                // surrogate (if that was the error).
                unsafe { (a.err_clear)() };
                (*wtf8, *checked) = (true, true);
                r = parse_input(a, &input, flags, hooks);
            }
            Err(_) => {
                // SAFETY: GIL held; the stdlib raises its own exception.
                unsafe { (a.err_clear)() };
                return Err(signal(a, SIG_FALLBACK, 0, 0));
            }
        }
    }
    match r {
        Ok(v) => Ok(v),
        Err(Error::Sink(e)) => Err(e),
        // UTF-8 input reports byte offsets (converted to characters);
        // code-unit input reports character indices.
        Err(Error::Parse(e)) => Err(match &input {
            Input::Utf8 { data, skip, .. } => parse_error(a, &data.bytes()[*skip..], e),
            _ => units_error(a, e),
        }),
    }
}

/// Parses `input` with a new sink; errors are converted by the caller.
fn parse_input(a: &Api, input: &Input<'_>, flags: u32, hooks: Hooks) -> Result<PyRef, Error<PyErrSet>> {
    let len = input.len();
    let mut sink = PySink::new(a, hooks);
    // Building many containers triggers cyclic-GC passes that cannot find
    // anything (a fresh JSON tree has no cycles). Pause the collector while
    // parsing — only when no user code can run meanwhile (no hooks) and the
    // GIL guarantees no other thread can observe or change the GC state
    // between disable and restore (not on free-threaded builds).
    let no_user_code = hooks.is_none() && a.flags & FLAG_FREE_THREADED == 0;
    // Tiny documents allocate too little to trigger a collection.
    let pause_gc = no_user_code && len >= GC_PAUSE_MIN_INPUT;
    // Short string values are shared within larger documents with UTF-8
    // input; tiny documents rarely repeat a value and only pay for the
    // lookups, and code-unit input would first have to be converted.
    if len >= VALUE_CACHE_MIN_INPUT && a.layout.has(super::fast::LAYOUT_STR) && matches!(input, Input::Utf8 { .. }) {
        sink.strings = Some(SPARE_STRINGS.with(|c| c.take()).unwrap_or_default());
    }
    // The same condition makes the process-wide key cache safe to use (see
    // `GlobalKeys`).
    // Large documents repeat their keys anyway (the per-call cache catches
    // that); the shared cache pays off for many small documents.
    if no_user_code && len <= GLOBAL_KEYS_MAX_INPUT && GLOBAL_KEYS_ENABLED.load(Ordering::Relaxed) {
        sink.global_keys = GLOBAL_KEYS.try_lock().ok();
        if let Some(g) = sink.global_keys.as_mut() {
            g.generation = super::api::generation();
        }
    }
    // SAFETY: GIL held.
    let was_enabled = pause_gc && unsafe { (a.gc_disable)() } != 0;
    let opts = options(flags, false);
    let r = match input {
        Input::Utf8 { data, skip, wtf8, .. } => {
            parse::parse(&data.bytes()[*skip..], &ParseOptions { input_is_wtf8: *wtf8, ..opts }, &mut sink)
        }
        Input::Latin1(u) => parse::parse_units(u, &opts, &mut sink),
        Input::Ucs2(u) => parse::parse_units(u, &opts, &mut sink),
        Input::Ucs4(u) => parse::parse_units(u, &opts, &mut sink),
    };
    // An owned result before the caches go (it may be borrowed from one).
    let r = r.map(|v| v.into_owned(a));
    // Release the process-wide cache before anything else can run.
    drop(sink.global_keys.take());
    if was_enabled {
        // SAFETY: GIL held; restores the state found above.
        unsafe { (a.gc_enable)() };
    }
    r
}

/// `loads_default(s)` (METH_O): `json.loads(s)` with stdlib defaults.
pub(super) unsafe extern "C" fn loads_default(_slf: Obj, s: Obj) -> Obj {
    guard(|a| loads_impl(a, s, LOAD_STRICT, core::ptr::null_mut()))
}

/// `loads(s, flags, hooks)` (METH_FASTCALL): `flags` bit 0 = strict,
/// `hooks` = None or a 5-tuple `(object_hook, object_pairs_hook,
/// parse_float, parse_int, parse_constant)`.
pub(super) unsafe extern "C" fn loads(_slf: Obj, args: *const Obj, nargs: Ssize) -> Obj {
    guard(|a| {
        // SAFETY: vectorcall arguments.
        let &[s, flags, hooks] = (unsafe { fast_args(args, nargs) }) else {
            return Err(raise(a, RaiseCode::BadCall, None));
        };
        loads_impl(a, s, arg_i64(a, flags)? as u32, hooks)
    })
}

/// `raw_decode(s, idx, flags, hooks)` (METH_FASTCALL): parses one value of
/// the `str` `s` starting at character `idx`; returns `(value, end)`.
pub(super) unsafe extern "C" fn raw_decode(_slf: Obj, args: *const Obj, nargs: Ssize) -> Obj {
    guard(|a| {
        // SAFETY: vectorcall arguments.
        let &[s, idx, flags, hooks] = (unsafe { fast_args(args, nargs) }) else {
            return Err(raise(a, RaiseCode::BadCall, None));
        };
        let (idx, flags) = (arg_i64(a, idx)?, arg_i64(a, flags)? as u32);
        // SAFETY: live objects from CPython.
        let hooks = unsafe { Hooks::from_tuple(a, hooks) }?;
        // SAFETY: as above.
        if idx < 0 || unsafe { type_of(a, s) } != a.str_type {
            return Err(signal(a, SIG_FALLBACK, 0, 0));
        }
        let mut sink = PySink::new(a, hooks);
        let idx = idx as usize;
        // Code-unit input reports character indices.
        // (The sink is alive meanwhile: a borrowed value is still valid.)
        let units = |r: Result<(Val, usize), Error<PyErrSet>>| match r {
            Ok((v, end)) => tuple(a, vec![v.into_owned(a), int(a, end as i64)?]),
            Err(Error::Sink(e)) => Err(e),
            Err(Error::Parse(e)) => Err(units_error(a, e)),
        };
        if a.layout.has(fast::LAYOUT_STR_KINDS) {
            // SAFETY: exact str (immutable), alive for this call.
            match unsafe { fast::str_view(&a.layout, s) } {
                Some(StrView::Ascii(u) | StrView::Ucs1(u)) => {
                    return units(parse::parse_units_prefix(u, idx, &options(flags, false), &mut sink));
                }
                Some(StrView::Ucs2(u)) => {
                    return units(parse::parse_units_prefix(u, idx, &options(flags, false), &mut sink));
                }
                Some(StrView::Ucs4(u)) => {
                    return units(parse::parse_units_prefix(u, idx, &options(flags, false), &mut sink));
                }
                None => {}
            }
        }
        // SAFETY: exact str.
        let data = unsafe { super::str_data(a, s) }?;
        let bytes = data.bytes();
        // Character index -> byte offset.
        let mut start = bytes.len();
        let mut seen = 0usize;
        for (i, &b) in bytes.iter().enumerate() {
            if b & 0xC0 != 0x80 {
                if seen == idx {
                    start = i;
                    break;
                }
                seen += 1;
            }
        }
        match parse::parse_prefix(bytes, start, &options(flags, data.surrogates), &mut sink) {
            Ok((v, end)) => {
                let end_char = idx + count_chars(&bytes[start..end]);
                tuple(a, vec![v.into_owned(a), int(a, end_char as i64)?])
            }
            Err(Error::Sink(e)) => Err(e),
            Err(Error::Parse(e)) => Err(parse_error(a, bytes, e)),
        }
    })
}

#[allow(dead_code)]
const _: () = assert!(ErrorCode::ExpectingValue as u32 == 1);
