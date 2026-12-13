//! The streaming writer must never panic and never produce invalid JSON,
//! whatever order the calls come in.
#![no_main]
use esjson_core::dom::{Document, DomOptions, WriteOptions};
use esjson_core::Writer;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|ops: &[u8]| {
    let wo = WriteOptions { max_depth: 32, ..WriteOptions::default() };
    let mut w = Writer::new(wo, Some(b"  "), b",", b": ");
    for &op in ops {
        let _ = match op % 8 {
            0 => w.null(),
            1 => w.int(op as i64 - 128),
            2 => w.string(b"s\"\\\n"),
            3 => w.key(b"k"),
            4 => w.begin_array(),
            5 => w.end_array(),
            6 => w.begin_object(),
            _ => w.end_object(),
        };
    }
    if let Ok(out) = w.finish() {
        Document::parse(&out, &DomOptions::default()).expect("writer output must parse");
    }
});
