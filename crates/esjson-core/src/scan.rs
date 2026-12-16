//! Word-at-a-time ("SWAR") byte scanning in safe Rust.
//!
//! Each function processes 8 bytes per step with plain integer arithmetic.
//! Every load is a bounds-checked slice access, so the scanners cannot read
//! out of bounds, whatever the input.

const LO: u64 = 0x0101_0101_0101_0101;
const HI: u64 = 0x8080_8080_8080_8080;

#[inline(always)]
fn load(bytes: &[u8], i: usize) -> u64 {
    let mut w = [0u8; 8];
    w.copy_from_slice(&bytes[i..i + 8]);
    u64::from_le_bytes(w)
}

/// High bit set in every byte lane of `w` that equals `b` (lowest flagged
/// lane is exact; higher lanes may be false positives after a true match).
#[inline(always)]
fn eq_mask(w: u64, b: u8) -> u64 {
    let x = w ^ (LO * b as u64);
    x.wrapping_sub(LO) & !x
}

/// High bit set in byte lanes below `n` (`n <= 0x80`), same exactness rules.
#[inline(always)]
fn lt_mask(w: u64, n: u8) -> u64 {
    w.wrapping_sub(LO * n as u64) & !w
}

#[inline(always)]
fn first_lane(mask: u64) -> usize {
    (mask.trailing_zeros() / 8) as usize
}

/// Index of the first `"` or `\` at or after `i`, or of the first byte below
/// 0x20 when `stop_on_control` is set. Returns `bytes.len()` if none.
#[inline]
pub fn string_special(bytes: &[u8], mut i: usize, stop_on_control: bool) -> usize {
    let n = bytes.len();
    if stop_on_control {
        while i + 8 <= n {
            let w = load(bytes, i);
            let m = (eq_mask(w, b'"') | eq_mask(w, b'\\') | lt_mask(w, 0x20)) & HI;
            if m != 0 {
                return i + first_lane(m);
            }
            i += 8;
        }
        while i < n {
            let b = bytes[i];
            if b == b'"' || b == b'\\' || b < 0x20 {
                return i;
            }
            i += 1;
        }
    } else {
        while i + 8 <= n {
            let w = load(bytes, i);
            let m = (eq_mask(w, b'"') | eq_mask(w, b'\\')) & HI;
            if m != 0 {
                return i + first_lane(m);
            }
            i += 8;
        }
        while i < n {
            let b = bytes[i];
            if b == b'"' || b == b'\\' {
                return i;
            }
            i += 1;
        }
    }
    n
}

/// A short string at `i` (the byte after its opening quote): if the 16
/// bytes from `i` exist and contain its closing quote, with no `\` (and,
/// with `stop_on_control`, no byte below 0x20) before it, returns its
/// length (0 to 15) and the 16 bytes as two little-endian words in which
/// every byte from the quote on is zero. Otherwise `None` (longer strings,
/// escapes, errors and the last bytes of the input take [`string_special`]).
///
/// Two loads and no loop: object keys are mostly this short, and the words
/// let a key cache hash and compare a key without reading it again.
#[inline(always)]
pub fn short_string(bytes: &[u8], i: usize, stop_on_control: bool) -> Option<(usize, [u64; 2])> {
    let chunk = bytes.get(i..i + 16)?;
    let (w0, w1) = (load(chunk, 0), load(chunk, 8));
    let special = |w: u64| {
        let m = eq_mask(w, b'"') | eq_mask(w, b'\\');
        (if stop_on_control { m | lt_mask(w, 0x20) } else { m }) & HI
    };
    // Bytes below lane `k` (k < 8; `8 * k` cannot overflow the shift).
    let below = |k: usize| (1u64 << (8 * k)) - 1;
    let m0 = special(w0);
    if m0 != 0 {
        let k = first_lane(m0);
        return (chunk[k] == b'"').then(|| (k, [w0 & below(k), 0]));
    }
    // The first word holds no special byte, so the lowest flag of the
    // second word's own mask is exact.
    let m1 = special(w1);
    if m1 == 0 {
        return None;
    }
    let k = first_lane(m1);
    (chunk[8 + k] == b'"').then(|| (8 + k, [w0, w1 & below(k)]))
}

/// [`short_string`] for a string of an ASCII key of code-unit input
/// (Latin-1 bytes, UCS-2 or UCS-4 units): the same result, if the string is ASCII
/// (its words are then also its UTF-8 bytes), else `None`.
#[inline(always)]
pub fn short_ascii_string<T: Copy + Into<u32>>(
    units: &[T],
    i: usize,
    stop_on_control: bool,
) -> Option<(usize, [u64; 2])> {
    let c = units.get(i..i + 16)?;
    // Non-ASCII units become 0x80, which ends no string and is rejected
    // below if it belongs to the string.
    let mut b = [0u8; 16];
    for (b, &u) in b.iter_mut().zip(c) {
        *b = u.into().min(0x80) as u8;
    }
    let (len, words) = short_string(&b, 0, stop_on_control)?;
    ((words[0] | words[1]) & HI == 0).then_some((len, words))
}

/// [`string_special`] for UCS-2 code units (four per 64-bit word, sixteen
/// per step).
#[inline]
pub fn string_special_u16(units: &[u16], mut i: usize, stop_on_control: bool) -> usize {
    const LO: u64 = 0x0001_0001_0001_0001;
    const HI: u64 = 0x8000_8000_8000_8000;
    let n = units.len();
    let eq = |w: u64, c: u16| {
        let x = w ^ (LO * c as u64);
        x.wrapping_sub(LO) & !x
    };
    let mask = |c: &[u16]| {
        let w = u64::from(c[0]) | u64::from(c[1]) << 16 | u64::from(c[2]) << 32 | u64::from(c[3]) << 48;
        let m = eq(w, b'"' as u16) | eq(w, b'\\' as u16);
        (if stop_on_control { m | (w.wrapping_sub(LO * 0x20) & !w) } else { m }) & HI
    };
    // Sixteen units (four words) per step with one branch; each word's
    // lowest flag is exact, so the first word with a flag has the answer.
    while let Some(c) = units.get(i..i + 16) {
        let m = [mask(&c[..4]), mask(&c[4..8]), mask(&c[8..12]), mask(&c[12..])];
        if m[0] | m[1] | m[2] | m[3] != 0 {
            let k = m.iter().position(|&m| m != 0).unwrap_or(0);
            return i + 4 * k + (m[k].trailing_zeros() / 16) as usize;
        }
        i += 16;
    }
    while let Some(c) = units.get(i..i + 4) {
        let m = mask(c);
        if m != 0 {
            return i + (m.trailing_zeros() / 16) as usize;
        }
        i += 4;
    }
    while i < n {
        let u = units[i];
        if u == b'"' as u16 || u == b'\\' as u16 || (stop_on_control && u < 0x20) {
            return i;
        }
        i += 1;
    }
    n
}

/// [`string_special`] for UCS-4 code units (two per 64-bit word, eight per
/// step).
#[inline]
pub fn string_special_u32(units: &[u32], mut i: usize, stop_on_control: bool) -> usize {
    const LO: u64 = 0x0000_0001_0000_0001;
    const HI: u64 = 0x8000_0000_8000_0000;
    let n = units.len();
    let eq = |w: u64, c: u32| {
        let x = w ^ (LO * c as u64);
        x.wrapping_sub(LO) & !x
    };
    let mask = |c: &[u32]| {
        let w = u64::from(c[0]) | u64::from(c[1]) << 32;
        let m = eq(w, b'"' as u32) | eq(w, b'\\' as u32);
        (if stop_on_control { m | (w.wrapping_sub(LO * 0x20) & !w) } else { m }) & HI
    };
    // Eight units (four words) per step with one branch, as above.
    while let Some(c) = units.get(i..i + 8) {
        let m = [mask(&c[..2]), mask(&c[2..4]), mask(&c[4..6]), mask(&c[6..])];
        if m[0] | m[1] | m[2] | m[3] != 0 {
            let k = m.iter().position(|&m| m != 0).unwrap_or(0);
            return i + 2 * k + (m[k].trailing_zeros() / 32) as usize;
        }
        i += 8;
    }
    while let Some(c) = units.get(i..i + 2) {
        let m = mask(c);
        if m != 0 {
            return i + (m.trailing_zeros() / 32) as usize;
        }
        i += 2;
    }
    while i < n {
        let u = units[i];
        if u == b'"' as u32 || u == b'\\' as u32 || (stop_on_control && u < 0x20) {
            return i;
        }
        i += 1;
    }
    n
}

/// Index of the first byte that needs escaping in JSON output: `"`, `\`,
/// controls, and (when `ascii_only`) DEL and every non-ASCII byte.
#[inline(always)]
pub fn escape_special(bytes: &[u8], mut i: usize, ascii_only: bool) -> usize {
    let n = bytes.len();
    let start = i;
    // Long strings: four words per step with one branch; each word's lowest
    // flag is exact, so the first word with a flag has the answer.
    while let Some(c) = bytes.get(i..i + 32) {
        let m = [
            escape_mask(load(c, 0), ascii_only),
            escape_mask(load(c, 8), ascii_only),
            escape_mask(load(c, 16), ascii_only),
            escape_mask(load(c, 24), ascii_only),
        ];
        if m[0] | m[1] | m[2] | m[3] != 0 {
            let k = m.iter().position(|&m| m != 0).unwrap_or(0);
            return i + 8 * k + first_lane(m[k]);
        }
        i += 32;
    }
    while i + 8 <= n {
        let m = escape_mask(load(bytes, i), ascii_only);
        if m != 0 {
            return i + first_lane(m);
        }
        i += 8;
    }
    if i < n && n >= start + 8 {
        // The last word, overlapping bytes this call found clean: those flag
        // nothing (and cause no borrow), so its lowest flag is exact. Bytes
        // before `start` are unknown and must not be part of it.
        let m = escape_mask(load(bytes, n - 8), ascii_only);
        return if m != 0 { n - 8 + first_lane(m) } else { n };
    }
    while i < n {
        let b = bytes[i];
        if b == b'"' || b == b'\\' || b < 0x20 || (ascii_only && b >= 0x7F) {
            return i;
        }
        i += 1;
    }
    n
}

/// High bit set in the lanes of `w` that need escaping (lowest one exact):
/// `"`, `\`, controls and, with `ascii_only`, DEL and non-ASCII bytes.
///
/// Per lane `b` (high bit ignored for now): `(b ^ c) - 1` has its high bit
/// set if `b == c`, `b - 0x20` if `b < 0x20`, and `b + 1` if `b >= 0x7F`.
/// Lanes at or above 0x80 set high bits in all three; they are masked out
/// (`& !w`) or, with `ascii_only`, flagged anyway (`| w`). A borrow or carry
/// into the next lane only starts in a lane that is flagged itself, so the
/// lowest flagged lane is exact.
#[inline(always)]
fn escape_mask(w: u64, ascii_only: bool) -> u64 {
    let m = (w ^ (LO * b'"' as u64)).wrapping_sub(LO)
        | (w ^ (LO * b'\\' as u64)).wrapping_sub(LO)
        | w.wrapping_sub(LO * 0x20);
    if ascii_only { (m | w.wrapping_add(LO) | w) & HI } else { m & !w & HI }
}

/// True if no byte of `s` (at most 32 bytes) needs escaping, see
/// [`escape_special`]: up to four overlapping word loads instead of a loop.
#[inline(always)]
pub fn short_needs_no_escape(s: &[u8], ascii_only: bool) -> bool {
    let n = s.len();
    debug_assert!(n <= 32);
    if n > 16 {
        // Words at 0, 8, n-16 and n-8 cover every byte for n <= 32.
        let m = escape_mask(load(s, 0), ascii_only)
            | escape_mask(load(s, 8), ascii_only)
            | escape_mask(load(s, n - 16), ascii_only)
            | escape_mask(load(s, n - 8), ascii_only);
        m == 0
    } else if n >= 8 {
        (escape_mask(load(s, 0), ascii_only) | escape_mask(load(s, n - 8), ascii_only)) == 0
    } else if n >= 4 {
        let half = |i: usize| {
            let mut w = [0u8; 4];
            w.copy_from_slice(&s[i..i + 4]);
            u64::from(u32::from_le_bytes(w))
        };
        escape_mask(half(0) | half(n - 4) << 32, ascii_only) == 0
    } else {
        s.iter().all(|&b| !(b == b'"' || b == b'\\' || b < 0x20 || (ascii_only && b >= 0x7F)))
    }
}

/// True if every byte is ASCII.
#[inline]
pub fn is_ascii(bytes: &[u8]) -> bool {
    let n = bytes.len();
    if n >= 64 {
        return is_ascii_long(bytes);
    }
    let mut i = 0;
    let mut acc = 0u64;
    while i + 8 <= n {
        acc |= load(bytes, i);
        i += 8;
    }
    while i < n {
        acc |= bytes[i] as u64;
        i += 1;
    }
    acc & HI == 0 && acc & 0x80 == 0
}

/// [`is_ascii`] for at least 64 bytes (e.g. a whole output of `dumps`): 64
/// bytes per step, their eight words combined with OR and tested once, a
/// pattern LLVM turns into vector loads and ORs (one branch per 64 bytes
/// instead of one per word; see G. Endignoux, "UTF-8 vs. ASCII validation
/// in Rust", 2026).
#[inline(never)]
fn is_ascii_long(bytes: &[u8]) -> bool {
    let mut chunks = bytes.chunks_exact(64);
    for c in &mut chunks {
        let acc = c.chunks_exact(8).fold(0u64, |acc, w| acc | load(w, 0));
        if acc & HI != 0 {
            return false;
        }
    }
    let rest = chunks.remainder();
    // Overlapping the bytes checked already: the last 64 (n >= 64).
    let Some(tail) = bytes.get(bytes.len() - 64..) else { return true };
    rest.is_empty() || tail.chunks_exact(8).fold(0u64, |acc, w| acc | load(w, 0)) & HI == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn naive_special(b: &[u8], i: usize, ctl: bool) -> usize {
        b[i..].iter().position(|&c| c == b'"' || c == b'\\' || (ctl && c < 0x20)).map_or(b.len(), |p| p + i)
    }

    fn naive_escape(b: &[u8], i: usize, ascii: bool) -> usize {
        b[i..]
            .iter()
            .position(|&c| c == b'"' || c == b'\\' || c < 0x20 || (ascii && c >= 0x7F))
            .map_or(b.len(), |p| p + i)
    }

    #[test]
    fn wide_scans_match_naive() {
        let mut state = 0x0bad_c0de_1234_5678u64;
        let alphabet: [u32; 12] =
            [b'a' as u32, b'"' as u32, b'\\' as u32, 0, 0x1f, 0x20, 0x7f, 0x80, 0xff, 0x2022, 0xD800, 0x1F600];
        let rounds = if cfg!(miri) { 2 } else { 200 };
        for len in 0..40 {
            for _ in 0..rounds {
                let v: Vec<u32> = (0..len)
                    .map(|_| {
                        state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                        let r = (state >> 33) as usize;
                        if r % 3 == 0 { alphabet[r % alphabet.len()] } else { b'a' as u32 + (r % 26) as u32 }
                    })
                    .collect();
                let v16: Vec<u16> = v.iter().map(|&c| c as u16).collect();
                for start in 0..=len {
                    for ctl in [false, true] {
                        let naive32 = v[start..]
                            .iter()
                            .position(|&c| c == b'"' as u32 || c == b'\\' as u32 || (ctl && c < 0x20))
                            .map_or(len, |p| p + start);
                        assert_eq!(string_special_u32(&v, start, ctl), naive32, "{v:?} {start}");
                        let naive16 = v16[start..]
                            .iter()
                            .position(|&c| c == b'"' as u16 || c == b'\\' as u16 || (ctl && c < 0x20))
                            .map_or(len, |p| p + start);
                        assert_eq!(string_special_u16(&v16, start, ctl), naive16, "{v16:?} {start}");
                    }
                }
            }
        }
    }

    #[test]
    fn short_string_matches_naive() {
        // Every length around the 8- and 16-byte limits, with special bytes
        // (and bytes that cause borrows) before, at and after the quote.
        let alphabet = [b'a', b'"', b'\\', 0x00, 0x1F, 0x20, 0x7F, 0x80, 0xFF, b'Z'];
        let mut state = 0x5EED_1234_ABCD_0F51u64;
        let rounds = if cfg!(miri) { 2 } else { 500 };
        for len in 0..24 {
            for _ in 0..rounds {
                let v: Vec<u8> = (0..len)
                    .map(|_| {
                        state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                        let r = (state >> 33) as usize;
                        if r % 4 == 0 { alphabet[r % alphabet.len()] } else { b'a' + (r % 26) as u8 }
                    })
                    .collect();
                for start in 0..=len {
                    for ctl in [false, true] {
                        let j = naive_special(&v, start, ctl);
                        let want = (start + 16 <= len && j < start + 16 && v[j] == b'"').then(|| {
                            let mut w = [0u8; 16];
                            w[..j - start].copy_from_slice(&v[start..j]);
                            let word = |k: usize| u64::from_le_bytes(w[k..k + 8].try_into().unwrap());
                            (j - start, [word(0), word(8)])
                        });
                        assert_eq!(short_string(&v, start, ctl), want, "{v:?} {start} {ctl}");
                        // Code units: the same, for ASCII strings only;
                        // non-ASCII units after the quote do not matter.
                        let ascii = want.filter(|&(n, _)| v[start..start + n].is_ascii());
                        assert_eq!(short_ascii_string(&v, start, ctl), ascii, "{v:?} {start} {ctl}");
                        let wide: Vec<u16> = v.iter().map(|&b| if b < 0x80 { u16::from(b) } else { 0x2022 }).collect();
                        assert_eq!(short_ascii_string(&wide, start, ctl), ascii, "{wide:?} {start} {ctl}");
                    }
                }
            }
        }
    }

    #[test]
    fn escape_scans_match_naive() {
        let special = |b: u8, ascii: bool| b == b'"' || b == b'\\' || b < 0x20 || (ascii && b >= 0x7F);
        let alphabet = [b'a', b'"', b'\\', 0, 0x1F, 0x20, 0x7E, 0x7F, 0x80, 0xFF, b'Z'];
        let mut state = 0x1234_5678_9ABC_DEF1u64;
        let rounds = if cfg!(miri) { 2 } else { 300 };
        for len in 0..40 {
            for _ in 0..rounds {
                let v: Vec<u8> = (0..len)
                    .map(|_| {
                        state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                        let r = (state >> 33) as usize;
                        if r % 4 == 0 { alphabet[r % alphabet.len()] } else { b'a' + (r % 26) as u8 }
                    })
                    .collect();
                for ascii in [false, true] {
                    for start in 0..=len {
                        let naive = v[start..].iter().position(|&b| special(b, ascii)).map_or(len, |p| p + start);
                        assert_eq!(escape_special(&v, start, ascii), naive, "{v:?} {start} {ascii}");
                    }
                    if len <= 32 {
                        assert_eq!(short_needs_no_escape(&v, ascii), !v.iter().any(|&b| special(b, ascii)), "{v:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn escape_mask_lowest_lane_is_exact() {
        // Every byte value in a lane after every byte value in a lower lane,
        // all other lanes clean: the lowest flagged lane is the first byte
        // that needs escaping. Bytes above the first special one may borrow
        // or carry but never move the lowest flag.
        let special = |b: u8, ascii: bool| b == b'"' || b == b'\\' || b < 0x20 || (ascii && b >= 0x7F);
        let step = if cfg!(miri) { 37 } else { 1 };
        for (lo, hi) in [(0usize, 1usize), (3, 4), (6, 7), (0, 7)] {
            for a in (0..=255u8).step_by(step) {
                for b in (0..=255u8).step_by(step) {
                    let mut w = [b'a'; 8];
                    w[lo] = a;
                    w[hi] = b;
                    for ascii in [false, true] {
                        let want = w.iter().position(|&c| special(c, ascii));
                        let m = escape_mask(u64::from_le_bytes(w), ascii);
                        let got = (m != 0).then(|| first_lane(m));
                        assert_eq!(got, want, "{w:?} {ascii}");
                    }
                }
            }
        }
    }

    #[test]
    fn long_scans_find_every_position() {
        // Clean long strings with one special (or non-ASCII) byte at every
        // position: the steps of 32 and 64 bytes and their remainders.
        let lens: &[usize] = if cfg!(miri) { &[33, 65] } else { &[31, 32, 33, 63, 64, 65, 100, 200] };
        for &len in lens {
            for pos in 0..=len {
                for b in [b'"', b'\\', 0x01, 0x7F, 0x80, 0xFF] {
                    let mut v = vec![b'a'; len];
                    if pos < len {
                        v[pos] = b;
                    }
                    for start in [0, 1, 7, 8, 31].into_iter().filter(|&s| s <= len) {
                        for ctl in [false, true] {
                            assert_eq!(
                                string_special(&v, start, ctl),
                                naive_special(&v, start, ctl),
                                "{len} {pos} {b}"
                            );
                            assert_eq!(escape_special(&v, start, ctl), naive_escape(&v, start, ctl), "{len} {pos} {b}");
                        }
                    }
                    assert_eq!(is_ascii(&v), v.is_ascii(), "{len} {pos} {b}");
                }
            }
        }
    }

    #[test]
    fn matches_naive_scan() {
        // Deterministic pseudo random bytes from an LCG.
        let mut state = 0x1234_5678_9abc_def0u64;
        let alphabet = [b'a', b'"', b'\\', 0x00, 0x1f, 0x20, 0x7e, 0x7f, 0x80, 0xff, b'x', 0xc3];
        let rounds = if cfg!(miri) { 2 } else { 200 };
        for len in (0..40).chain([63, 64, 65, 72, 100, 129, 200]) {
            for _ in 0..rounds {
                let v: Vec<u8> = (0..len)
                    .map(|_| {
                        state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                        let r = (state >> 33) as usize;
                        if r % 3 == 0 { alphabet[r % alphabet.len()] } else { b'a' + (r % 26) as u8 }
                    })
                    .collect();
                for start in 0..=len {
                    for ctl in [false, true] {
                        assert_eq!(string_special(&v, start, ctl), naive_special(&v, start, ctl), "{v:?} {start}");
                        assert_eq!(escape_special(&v, start, ctl), naive_escape(&v, start, ctl), "{v:?} {start}");
                    }
                }
                assert_eq!(is_ascii(&v), v.is_ascii());
            }
        }
    }
}
