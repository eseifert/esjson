//! Any input: the parser must not panic, must report errors inside the
//! input, and accepted documents must survive serialize -> parse unchanged.
#![no_main]
use esjson_core::dom::{Document, DomOptions, WriteOptions};
use esjson_core::{Layout, ParseOptions};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let (flags, input) = match data.split_first() {
        Some((f, rest)) => (*f, rest),
        None => (0, data),
    };
    let opts = DomOptions {
        parse: ParseOptions {
            max_depth: if flags & 1 != 0 { 8 } else { 1024 },
            allow_nan: flags & 2 != 0,
            strict_strings: flags & 4 == 0,
            input_is_wtf8: false,
        },
        reject_duplicate_keys: flags & 8 != 0,
        allow_lone_surrogates: flags & 16 != 0,
        max_int_digits: if flags & 32 != 0 { 20 } else { 4300 },
    };
    match Document::parse(input, &opts) {
        Err(e) => assert!(e.pos <= input.len(), "error position out of range"),
        Ok(doc) => {
            let wo = WriteOptions { ascii_only: flags & 64 != 0, allow_nan: true, sort_keys: false, max_depth: 1 << 20 };
            let layout = if flags & 128 != 0 {
                Layout { indent: Some(b"\t"), item_sep: b",", key_sep: b": " }
            } else {
                Layout::COMPACT
            };
            let out = doc.serialize(doc.root(), &layout, &wo).expect("serialize accepted doc");
            let mut o2 = opts;
            o2.parse.allow_nan = true;
            o2.parse.max_depth = 1 << 20;
            o2.max_int_digits = 0;
            o2.reject_duplicate_keys = false;
            let again = Document::parse(&out, &o2).expect("output must parse");
            let out2 = again.serialize(again.root(), &layout, &wo).expect("serialize again");
            assert_eq!(out, out2, "serialization is not a fixed point");
        }
    }
});
