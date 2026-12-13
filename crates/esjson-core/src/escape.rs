//! JSON string escaping, byte-for-byte identical to CPython's
//! `json.encoder.encode_basestring` / `encode_basestring_ascii`.

use crate::scan;

const HEX: &[u8; 16] = b"0123456789abcdef";

#[inline]
fn push_u_escape(out: &mut Vec<u8>, cu: u32) {
    out.extend_from_slice(&[
        b'\\',
        b'u',
        HEX[((cu >> 12) & 0xF) as usize],
        HEX[((cu >> 8) & 0xF) as usize],
        HEX[((cu >> 4) & 0xF) as usize],
        HEX[(cu & 0xF) as usize],
    ]);
}

#[inline]
fn push_ascii_escape(out: &mut Vec<u8>, b: u8) {
    match b {
        b'"' => out.extend_from_slice(b"\\\""),
        b'\\' => out.extend_from_slice(b"\\\\"),
        b'\n' => out.extend_from_slice(b"\\n"),
        b'\r' => out.extend_from_slice(b"\\r"),
        b'\t' => out.extend_from_slice(b"\\t"),
        0x08 => out.extend_from_slice(b"\\b"),
        0x0C => out.extend_from_slice(b"\\f"),
        _ => push_u_escape(out, b as u32),
    }
}

/// Decodes one (WTF-)8 sequence starting at `s[i]` (a non-ASCII byte).
/// Returns the code point and the sequence length. Malformed input (which
/// the callers never pass) decodes to U+FFFD, one byte at a time.
#[inline]
fn decode_one(s: &[u8], i: usize) -> (u32, usize) {
    let b = s[i];
    let (len, init) = match b {
        0xC0..=0xDF => (2, (b & 0x1F) as u32),
        0xE0..=0xEF => (3, (b & 0x0F) as u32),
        0xF0..=0xF7 => (4, (b & 0x07) as u32),
        _ => return (0xFFFD, 1),
    };
    let Some(tail) = s.get(i + 1..i + len) else {
        return (0xFFFD, 1);
    };
    let mut cp = init;
    for &c in tail {
        if c & 0xC0 != 0x80 {
            return (0xFFFD, 1);
        }
        cp = (cp << 6) | (c & 0x3F) as u32;
    }
    (cp, len)
}

/// Bytes that need an escape in JSON output (`"`, `\\`, controls) — the
/// set used with `ensure_ascii=False`.
static NEEDS_ESCAPE: [bool; 256] = {
    let mut t = [false; 256];
    let mut i = 0;
    while i < 0x20 {
        t[i] = true;
        i += 1;
    }
    t[b'"' as usize] = true;
    t[b'\\' as usize] = true;
    t
};

/// The most bytes [`write_str`] appends for `len` input bytes, including
/// fixed-size windows it writes before truncating: six per byte (control
/// characters become `\u00XX`), quotes and the short-string window.
/// Callers that must not abort on allocation failure reserve this much
/// fallibly first; saturates instead of overflowing.
pub const fn max_str_len(len: usize) -> usize {
    len.saturating_mul(6).saturating_add(34)
}

/// The most bytes [`write_units`] appends for `len` code units, including
/// its working space: twelve per unit (a surrogate pair as two `\uXXXX`
/// escapes), quotes and slack.
pub const fn max_units_len(len: usize) -> usize {
    len.saturating_mul(12).saturating_add(6)
}

/// The most bytes [`write_short_key`] appends (its window).
pub const MAX_SHORT_KEY_LEN: usize = 40;

/// Appends `s` (UTF-8, or WTF-8 with surrogates) as a quoted JSON string.
///
/// With `ascii_only` every non-ASCII character is written as `\uXXXX`
/// (UTF-16 surrogate pairs above U+FFFF) and DEL as `\u007f`, so the output
/// is pure ASCII. Without it only `"`, `\` and control characters are
/// escaped and the bytes are copied through unchanged.
pub fn write_str(out: &mut Vec<u8>, s: &[u8], ascii_only: bool) {
    let n = s.len();
    if n <= 32 && scan::short_needs_no_escape(s, ascii_only) {
        // Most keys and many values: a window pre-filled with quotes and
        // fixed-size copies (no memcpy call); the byte after the string is
        // already the closing quote.
        let base = out.len();
        out.extend_from_slice(&[b'"'; 34]);
        copy_short(&mut out[base + 1..base + 1 + n], s);
        out.truncate(base + n + 2);
        return;
    }
    out.reserve(s.len() + 2);
    out.push(b'"');
    let n = s.len();
    let mut i = scan::escape_special(s, 0, ascii_only);
    if i == n {
        out.extend_from_slice(s);
        out.push(b'"');
        return;
    }
    out.extend_from_slice(&s[..i]);
    loop {
        // Handle a run of characters that need escaping without going back
        // to the word scanner for each one (CJK text, for instance).
        while i < n {
            let b = s[i];
            if b >= 0x80 {
                if !ascii_only {
                    break;
                }
                let (cp, len) = decode_one(s, i);
                if cp >= 0x10000 {
                    let v = cp - 0x10000;
                    push_u_escape(out, 0xD800 | (v >> 10));
                    push_u_escape(out, 0xDC00 | (v & 0x3FF));
                } else {
                    push_u_escape(out, cp);
                }
                i += len;
            } else if NEEDS_ESCAPE[b as usize] || (ascii_only && b == 0x7F) {
                push_ascii_escape(out, b);
                i += 1;
            } else {
                break;
            }
        }
        if i >= n {
            break;
        }
        let j = scan::escape_special(s, i, ascii_only);
        out.extend_from_slice(&s[i..j]);
        i = j;
        if i >= n {
            break;
        }
    }
    out.push(b'"');
}

/// Item and key separators of one or two bytes each (the stdlib defaults
/// `", "`/`": "` and the compact `","`/`":"`), for [`write_short_key`].
#[derive(Clone, Copy, Debug)]
pub struct ShortSeps {
    item: [u8; 2],
    item_two: bool,
    key: [u8; 2],
    key_two: bool,
}

impl ShortSeps {
    /// None if a separator is empty or longer than two bytes.
    pub fn new(item: &[u8], key: &[u8]) -> Option<Self> {
        let pad = |s: &[u8]| match *s {
            [a] => Some(([a, 0], false)),
            [a, b] => Some(([a, b], true)),
            _ => None,
        };
        let (item, item_two) = pad(item)?;
        let (key, key_two) = pad(key)?;
        Some(ShortSeps { item, item_two, key, key_two })
    }
}

/// Appends a dict key as `[item separator] "s" key separator` (the item
/// separator unless `first`) if `s` has at most 32 bytes and needs no
/// escaping: one fixed-size window instead of three appends. Returns false
/// and appends nothing otherwise.
#[inline(always)]
pub fn write_short_key(out: &mut Vec<u8>, seps: &ShortSeps, first: bool, s: &[u8], ascii_only: bool) -> bool {
    let n = s.len();
    if n > 32 || !scan::short_needs_no_escape(s, ascii_only) {
        return false;
    }
    let base = out.len();
    out.extend_from_slice(&[b'"'; MAX_SHORT_KEY_LEN]);
    let w = &mut out[base..base + MAX_SHORT_KEY_LEN];
    // Item separator (two bytes written, `p` of them kept), opening quote,
    // key; the closing quote is the pre-filled byte after the key.
    let p = if first {
        0
    } else {
        w[..2].copy_from_slice(&seps.item);
        1 + usize::from(seps.item_two)
    };
    w[p] = b'"';
    copy_short(&mut w[p + 1..p + 1 + n], s);
    w[p + 2 + n..p + 4 + n].copy_from_slice(&seps.key);
    out.truncate(base + p + 3 + n + usize::from(seps.key_two));
    true
}

/// `dst.copy_from_slice(src)` for at most 32 bytes, as two overlapping
/// fixed-size copies.
#[inline(always)]
fn copy_short(dst: &mut [u8], src: &[u8]) {
    let n = src.len();
    if n >= 16 {
        dst[..16].copy_from_slice(&src[..16]);
        dst[n - 16..n].copy_from_slice(&src[n - 16..n]);
    } else if n >= 8 {
        dst[..8].copy_from_slice(&src[..8]);
        dst[n - 8..n].copy_from_slice(&src[n - 8..n]);
    } else if n >= 4 {
        dst[..4].copy_from_slice(&src[..4]);
        dst[n - 4..n].copy_from_slice(&src[n - 4..n]);
    } else if n > 0 {
        dst[0] = src[0];
        dst[n / 2] = src[n / 2];
        dst[n - 1] = src[n - 1];
    }
}

/// Appends a string given as code units — Latin-1 (`u8`), UCS-2 (`u16`) or
/// UCS-4 (`u32`), i.e. CPython's internal representations — as a quoted
/// JSON string, exactly like [`write_str`] on its (WTF-)8 encoding. Returns
/// true if a lone surrogate was written raw (only without `ascii_only`).
pub fn write_units<T: Copy + Into<u32>>(out: &mut Vec<u8>, units: &[T], ascii_only: bool) -> bool {
    if ascii_only {
        // Output is mostly escapes for non-ASCII text. Escape 16 units at a
        // time into a local buffer (12 bytes per unit at most: a surrogate
        // pair) and append each chunk at once.
        out.reserve(units.len() + 2);
        out.push(b'"');
        let mut chunk = [0u8; 16 * 12];
        for part in units.chunks(16) {
            let mut j = 0;
            for &u in part {
                let c: u32 = u.into();
                if c < 0x80 {
                    let b = c as u8;
                    if NEEDS_ESCAPE[c as usize] || b == 0x7F {
                        j += put_ascii_escape(&mut chunk, j, b);
                    } else {
                        chunk[j] = b;
                        j += 1;
                    }
                } else if c >= 0x10000 {
                    let v = c - 0x10000;
                    j += put_u_escape(&mut chunk, j, 0xD800 | (v >> 10));
                    j += put_u_escape(&mut chunk, j, 0xDC00 | (v & 0x3FF));
                } else {
                    j += put_u_escape(&mut chunk, j, c);
                }
            }
            out.extend_from_slice(&chunk[..j]);
        }
        out.push(b'"');
        return false;
    }
    // UTF-8 output: reserve the worst case (6 bytes per unit for a
    // control-character escape; +6 slack for the four-byte writes of
    // put_utf8), write by index, then truncate.
    let base = out.len();
    out.resize(base + units.len() * 6 + 6, 0);
    let buf = &mut out[base..];
    buf[0] = b'"';
    let mut j = 1;
    let mut surrogates = false;
    for &u in units {
        let c: u32 = u.into();
        // One rarely taken branch for characters that need an escape;
        // everything else goes through the branch-free encoder.
        if c < 0x80 && NEEDS_ESCAPE[c as usize] {
            j += put_ascii_escape(buf, j, c as u8);
        } else {
            surrogates |= (0xD800..0xE000).contains(&c);
            j += crate::utf8::put_utf8(buf, j, c);
        }
    }
    buf[j] = b'"';
    out.truncate(base + j + 1);
    surrogates
}

/// Appends the (WTF-)8 encoding of code units (see [`write_units`]); returns
/// true if a lone surrogate was encoded.
pub fn encode_units<T: Copy + Into<u32>>(out: &mut Vec<u8>, units: &[T]) -> bool {
    crate::utf8::encode(out, units)
}

#[inline(always)]
fn put_u_escape(buf: &mut [u8], j: usize, cu: u32) -> usize {
    buf[j..j + 6].copy_from_slice(&[
        b'\\',
        b'u',
        HEX[((cu >> 12) & 0xF) as usize],
        HEX[((cu >> 8) & 0xF) as usize],
        HEX[((cu >> 4) & 0xF) as usize],
        HEX[(cu & 0xF) as usize],
    ]);
    6
}

#[inline(always)]
fn put_ascii_escape(buf: &mut [u8], j: usize, b: u8) -> usize {
    let short = match b {
        b'"' => b'"',
        b'\\' => b'\\',
        b'\n' => b'n',
        b'\r' => b'r',
        b'\t' => b't',
        0x08 => b'b',
        0x0C => b'f',
        _ => return put_u_escape(buf, j, u32::from(b)),
    };
    buf[j] = b'\\';
    buf[j + 1] = short;
    2
}

/// Like [`write_str`], but the output is always valid UTF-8: unpaired
/// surrogates (possible in WTF-8 input, e.g. DOM strings parsed with lone
/// surrogates allowed) are written as `\uXXXX` escapes even without
/// `ascii_only`. Used by the C API serializers.
pub fn write_str_utf8(out: &mut Vec<u8>, s: &[u8], ascii_only: bool) {
    if ascii_only || core::str::from_utf8(s).is_ok() {
        write_str(out, s, ascii_only);
        return;
    }
    out.reserve(s.len() + 2);
    out.push(b'"');
    let mut i = 0;
    while i < s.len() {
        let b = s[i];
        if b < 0x80 {
            if NEEDS_ESCAPE[b as usize] {
                push_ascii_escape(out, b);
            } else {
                out.push(b);
            }
            i += 1;
            continue;
        }
        let (cp, len) = decode_one(s, i);
        if (0xD800..0xE000).contains(&cp) || (cp == 0xFFFD && len == 1) {
            push_u_escape(out, cp);
        } else {
            out.extend_from_slice(&s[i..i + len]);
        }
        i += len;
    }
    out.push(b'"');
}

#[cfg(test)]
mod tests {
    use super::*;

    fn esc(s: &str, a: bool) -> String {
        let mut o = Vec::new();
        write_str(&mut o, s.as_bytes(), a);
        String::from_utf8(o).unwrap()
    }

    #[test]
    fn stdlib_compatible() {
        assert_eq!(esc("abc", true), "\"abc\"");
        assert_eq!(esc("a\"b\\c\n\r\t\u{8}\u{c}\u{1}\u{1f}", true), r#""a\"b\\c\n\r\t\b\f\u0001\u001f""#);
        assert_eq!(esc("\u{7f}\u{e9}\u{20ac}\u{1f600}", true), r#""\u007f\u00e9\u20ac\ud83d\ude00""#);
        assert_eq!(esc("\u{7f}é€😀/", false), "\"\u{7f}é€😀/\"");
        assert_eq!(esc("\u{2028}", false), "\"\u{2028}\"");
    }

    #[test]
    fn short_keys_match_separate_writes() {
        let keys: [&[u8]; 9] = [b"", b"a", b"id", b"abc", b"name", b"12345678", b"nine char", &[b'k'; 32], &[b'k'; 33]];
        let seps: [(&[u8], &[u8]); 4] = [(b", ", b": "), (b",", b":"), (b",", b": "), (b", ", b":")];
        for (item, key) in seps {
            let ss = ShortSeps::new(item, key).unwrap();
            for k in keys.into_iter().chain([&b"q\"x"[..], b"tab\t", b"\x7f", "\u{e9}".as_bytes()]) {
                for first in [true, false] {
                    for ascii in [true, false] {
                        let mut want = b"[".to_vec();
                        if !first {
                            want.extend_from_slice(item);
                        }
                        write_str(&mut want, k, ascii);
                        want.extend_from_slice(key);
                        let mut got = b"[".to_vec();
                        if write_short_key(&mut got, &ss, first, k, ascii) {
                            assert_eq!(got, want, "{k:?}");
                        } else {
                            assert_eq!(got, b"[", "{k:?}");
                            // Rejected only if too long or in need of escapes.
                            let special = |b: u8| b == b'"' || b == b'\\' || b < 0x20 || (ascii && b >= 0x7F);
                            assert!(k.len() > 32 || k.iter().any(|&b| special(b)), "{k:?} rejected");
                        }
                    }
                }
            }
        }
        assert!(ShortSeps::new(b"", b":").is_none());
        assert!(ShortSeps::new(b",", b" : ").is_none());
    }

    /// Runs `write` on a buffer that already holds `max` spare bytes and
    /// checks that it never had to grow (the bound covers every window).
    fn within(max: usize, write: impl FnOnce(&mut Vec<u8>)) {
        let mut out = Vec::with_capacity(3 + max);
        out.extend_from_slice(b"[1,");
        let cap = out.capacity();
        write(&mut out);
        assert_eq!(out.capacity(), cap, "grew beyond the bound {max}");
    }

    #[test]
    fn writes_stay_within_their_bounds() {
        let samples = [
            "",
            "a",
            "abc",
            "\u{0}\u{1f}\"\\",
            &"\u{1}".repeat(40),
            &"x".repeat(32),
            &"y".repeat(33),
            "\u{7f}\u{e9}",
            &"\u{1F600}".repeat(20),
            &"\u{20ac}".repeat(50),
            &"\u{1}\u{1F600}".repeat(30),
        ];
        for s in samples {
            let units: Vec<u32> = s.chars().map(|c| c as u32).collect();
            let wide: Vec<u16> = s.encode_utf16().collect();
            for ascii in [true, false] {
                within(max_str_len(s.len()), |o| write_str(o, s.as_bytes(), ascii));
                within(max_units_len(units.len()), |o| {
                    write_units(o, &units, ascii);
                });
                within(max_units_len(wide.len()), |o| {
                    write_units(o, &wide, ascii);
                });
                if let Some(seps) = ShortSeps::new(b", ", b": ") {
                    within(MAX_SHORT_KEY_LEN, |o| {
                        write_short_key(o, &seps, false, s.as_bytes(), ascii);
                    });
                }
            }
            let latin1: Vec<u8> = s.chars().filter(|&c| (c as u32) < 0x100).map(|c| c as u8).collect();
            for ascii in [true, false] {
                within(max_units_len(latin1.len()), |o| {
                    write_units(o, &latin1, ascii);
                });
            }
        }
    }

    #[test]
    fn utf8_output_escapes_lone_surrogates() {
        let mut o = Vec::new();
        write_str_utf8(&mut o, &[b'a', 0xED, 0xA6, 0x9A, 0xC3, 0xA9, 0x01], false);
        assert_eq!(o, "\"a\\ud99a\u{e9}\\u0001\"".as_bytes());
        assert!(core::str::from_utf8(&o).is_ok());
    }

    #[test]
    fn units_match_utf8_path() {
        let samples = ["", "abc", "a\"b\\c\n\u{1}\u{7f}", "\u{e9}\u{ff}x", "\u{20ac}\u{100}", "\u{1F600}\u{10FFFF}z"];
        for s in samples {
            for ascii in [false, true] {
                let mut want = Vec::new();
                write_str(&mut want, s.as_bytes(), ascii);
                let u32s: Vec<u32> = s.chars().map(|c| c as u32).collect();
                let mut got = Vec::new();
                write_units(&mut got, &u32s, ascii);
                assert_eq!(got, want, "{s:?} {ascii}");
                if u32s.iter().all(|&c| c < 0x10000) {
                    let u16s: Vec<u16> = u32s.iter().map(|&c| c as u16).collect();
                    let mut got = Vec::new();
                    write_units(&mut got, &u16s, ascii);
                    assert_eq!(got, want, "{s:?} {ascii} u16");
                }
                if u32s.iter().all(|&c| c < 0x100) {
                    let u8s: Vec<u8> = u32s.iter().map(|&c| c as u8).collect();
                    let mut got = Vec::new();
                    write_units(&mut got, &u8s, ascii);
                    assert_eq!(got, want, "{s:?} {ascii} u8");
                }
            }
            let mut enc = Vec::new();
            assert!(!encode_units(&mut enc, &s.chars().map(|c| c as u32).collect::<Vec<_>>()));
            assert_eq!(enc, s.as_bytes());
        }
        // Lone surrogates: escaped with ascii_only, raw WTF-8 otherwise.
        let mut o = Vec::new();
        assert!(write_units(&mut o, &[0xD800u16, 0x41], false));
        assert_eq!(o, b"\"\xED\xA0\x80A\"");
        let mut o = Vec::new();
        assert!(!write_units(&mut o, &[0xD800u16, 0x41], true));
        assert_eq!(o, br#""\ud800A""#);
    }

    #[test]
    fn wtf8_surrogates() {
        let mut o = Vec::new();
        write_str(&mut o, &[0xED, 0xA0, 0x80, b'x'], true);
        assert_eq!(o, br#""\ud800x""#);
    }
}
