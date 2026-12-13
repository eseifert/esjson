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

/// Appends `s` (UTF-8, or WTF-8 with surrogates) as a quoted JSON string.
///
/// With `ascii_only` every non-ASCII character is written as `\uXXXX`
/// (UTF-16 surrogate pairs above U+FFFF) and DEL as `\u007f`, so the output
/// is pure ASCII. Without it only `"`, `\` and control characters are
/// escaped and the bytes are copied through unchanged.
pub fn write_str(out: &mut Vec<u8>, s: &[u8], ascii_only: bool) {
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
    fn utf8_output_escapes_lone_surrogates() {
        let mut o = Vec::new();
        write_str_utf8(&mut o, &[b'a', 0xED, 0xA6, 0x9A, 0xC3, 0xA9, 0x01], false);
        assert_eq!(o, "\"a\\ud99a\u{e9}\\u0001\"".as_bytes());
        assert!(core::str::from_utf8(&o).is_ok());
    }

    #[test]
    fn wtf8_surrogates() {
        let mut o = Vec::new();
        write_str(&mut o, &[0xED, 0xA0, 0x80, b'x'], true);
        assert_eq!(o, br#""\ud800x""#);
    }
}
