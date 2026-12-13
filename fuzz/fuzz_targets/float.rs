//! Float formatting/parsing: repr(x) must parse back to exactly x, its
//! digits must be Ryu's (shortest, closest), and the fast parser must agree
//! with Rust's std for any decimal literal.
#![no_main]
use esjson_core::dom::{Document, DomOptions, Node};
use esjson_core::number::{shortest_decimal, write_f64_repr};
use libfuzzer_sys::fuzz_target;

/// Ryu's shortest digits of a positive finite non-zero `v`, as (digits
/// without trailing zeros, exponent of the last digit).
fn ryu_decimal(v: f64) -> (u64, i32) {
    let mut buf = ryu::Buffer::new();
    let s = buf.format_finite(v);
    let (mant, exp) = match s.split_once('e') {
        Some((m, e)) => (m, e.parse::<i32>().unwrap()),
        None => (s, 0),
    };
    let (int, frac) = mant.split_once('.').unwrap_or((mant, ""));
    let mut digits: String = format!("{int}{frac}");
    let mut e = exp - frac.len() as i32;
    while digits.len() > 1 && digits.ends_with('0') {
        digits.pop();
        e += 1;
    }
    (digits.trim_start_matches('0').parse().unwrap_or(0), e)
}

fuzz_target!(|data: &[u8]| {
    if data.len() >= 8 {
        let v = f64::from_bits(u64::from_le_bytes(data[..8].try_into().unwrap()));
        if v.is_finite() {
            let mut out = Vec::new();
            write_f64_repr(&mut out, v);
            let back: f64 = std::str::from_utf8(&out).unwrap().parse().unwrap();
            assert_eq!(back.to_bits(), v.to_bits(), "{}", String::from_utf8_lossy(&out));
            let a = v.abs();
            if a != 0.0 {
                let (mut d, mut e) = shortest_decimal(a.to_bits());
                while d % 10 == 0 {
                    d /= 10;
                    e += 1;
                }
                assert_eq!((d, e), ryu_decimal(a), "{:#x}", v.to_bits());
            }
        }
    }
    // Any JSON number literal: our parser vs std.
    if let Ok(s) = std::str::from_utf8(data) {
        if let Ok(doc) = Document::parse(s.as_bytes(), &DomOptions::default()) {
            if let Some(Node::Float(v)) = doc.node(doc.root()) {
                let want: f64 = s.trim().parse().unwrap();
                assert_eq!(v.to_bits(), want.to_bits(), "{s}");
            }
        }
    }
});
