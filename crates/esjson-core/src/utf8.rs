//! Encoding fixed-width code units (Latin-1 `u8`, UCS-2 `u16`, UCS-4
//! `u32`, the representations CPython uses inside `str` objects) as UTF-8.

use crate::Buf;

/// Appends the UTF-8 encoding of code units; lone surrogates are encoded
/// as WTF-8. Returns true if a surrogate was encoded.
pub fn encode<T: Copy + Into<u32>, B: Buf + ?Sized>(out: &mut B, units: &[T]) -> bool {
    let base = out.len();
    out.resize(base + units.len() * 4 + 4, 0);
    let buf = &mut out.as_mut_slice()[base..];
    let mut j = 0;
    let mut surrogates = false;
    for &u in units {
        let c: u32 = u.into();
        j += put_utf8(buf, j, c);
        surrogates |= (0xD800..0xE000).contains(&c);
    }
    out.truncate(base + j);
    surrogates
}

/// Writes the (WTF-)8 encoding of `c` at `buf[j..]`; returns its length.
#[inline(always)]
pub(crate) fn put_utf8(buf: &mut [u8], j: usize, c: u32) -> usize {
    // Branch-free: compute the length, write four bytes (the caller
    // reserves at least four), advance by the length.
    let len = 1 + usize::from(c >= 0x80) + usize::from(c >= 0x800) + usize::from(c >= 0x10000);
    const LEAD: [u32; 5] = [0, 0, 0xC0, 0xE0, 0xF0];
    let shift = 6 * (len as u32 - 1);
    let b0 = LEAD[len] | (c >> shift);
    let b1 = 0x80 | ((c >> shift.saturating_sub(6)) & 0x3F);
    let b2 = 0x80 | ((c >> shift.saturating_sub(12)) & 0x3F);
    let b3 = 0x80 | (c & 0x3F);
    let bytes = [b0 as u8, b1 as u8, b2 as u8, b3 as u8];
    buf[j..j + 4].copy_from_slice(&bytes);
    len
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_all_widths() {
        for s in ["", "abc", "\u{e9}t\u{e9}", "\u{20ac}100 \u{4e2d}\u{6587}", "a\u{1F600}b\u{10FFFF}"] {
            let cps: Vec<u32> = s.chars().map(|c| c as u32).collect();
            let mut out = Vec::new();
            assert!(!encode(&mut out, &cps));
            assert_eq!(out, s.as_bytes());
        }
    }

    #[test]
    fn surrogates_encode_as_wtf8() {
        let mut out = Vec::new();
        assert!(encode(&mut out, &[0xD800u16, 0x41]));
        assert_eq!(out, [0xED, 0xA0, 0x80, 0x41]);
    }
}
