//! Float formatting/parsing: repr(x) must parse back to exactly x, and the
//! fast parser must agree with Rust's std for any decimal literal.
#![no_main]
use esjson_core::dom::{Document, DomOptions, Node};
use esjson_core::number::write_f64_repr;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if data.len() >= 8 {
        let v = f64::from_bits(u64::from_le_bytes(data[..8].try_into().unwrap()));
        if v.is_finite() {
            let mut out = Vec::new();
            write_f64_repr(&mut out, v);
            let back: f64 = std::str::from_utf8(&out).unwrap().parse().unwrap();
            assert_eq!(back.to_bits(), v.to_bits(), "{}", String::from_utf8_lossy(&out));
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
