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

/// Index of the first byte that needs escaping in JSON output: `"`, `\`,
/// controls, and (when `ascii_only`) DEL and every non-ASCII byte.
#[inline(always)]
pub fn escape_special(bytes: &[u8], mut i: usize, ascii_only: bool) -> usize {
    let n = bytes.len();
    while i + 8 <= n {
        let w = load(bytes, i);
        let mut m = eq_mask(w, b'"') | eq_mask(w, b'\\') | lt_mask(w, 0x20);
        if ascii_only {
            m |= w | eq_mask(w, 0x7F);
        }
        m &= HI;
        if m != 0 {
            return i + first_lane(m);
        }
        i += 8;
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

/// True if every byte is ASCII.
#[inline]
pub fn is_ascii(bytes: &[u8]) -> bool {
    let n = bytes.len();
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
    fn matches_naive_scan() {
        // Deterministic pseudo random bytes from an LCG.
        let mut state = 0x1234_5678_9abc_def0u64;
        let alphabet = [b'a', b'"', b'\\', 0x00, 0x1f, 0x20, 0x7e, 0x7f, 0x80, 0xff, b'x', 0xc3];
        let rounds = if cfg!(miri) { 2 } else { 200 };
        for len in 0..40 {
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
