//! Structured round trip: build a document with the writer from fuzz data,
//! parse it back and compare the re-serialization.
#![no_main]
use esjson_core::dom::{Document, DomOptions, WriteOptions};
use esjson_core::{Layout, Writer};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let wo = WriteOptions { ascii_only: data.first().is_some_and(|b| b & 1 != 0), ..WriteOptions::default() };
    let mut w = Writer::new(wo, None, b",", b":");
    let mut i = 0;
    let mut depth = 0usize;
    while i < data.len() {
        let op = data[i];
        i += 1;
        let take = |i: &mut usize, n: usize| {
            let s = &data[(*i).min(data.len())..(*i + n).min(data.len())];
            *i += n;
            s
        };
        let _ = match op % 9 {
            0 => w.null(),
            1 => w.boolean(op & 16 != 0),
            2 => w.int(i64::from_le_bytes(take(&mut i, 8).iter().copied().chain([0; 8]).take(8).collect::<Vec<_>>().try_into().unwrap())),
            3 => w.float(f64::from_bits(u64::from_le_bytes(take(&mut i, 8).iter().copied().chain([0; 8]).take(8).collect::<Vec<_>>().try_into().unwrap()))),
            4 => {
                let s = String::from_utf8_lossy(take(&mut i, (op >> 4) as usize)).into_owned();
                w.string(s.as_bytes())
            }
            5 => {
                let s = String::from_utf8_lossy(take(&mut i, (op >> 4) as usize)).into_owned();
                w.key(s.as_bytes())
            }
            6 if depth < 64 => w.begin_array().inspect(|_| depth += 1),
            7 if depth < 64 => w.begin_object().inspect(|_| depth += 1),
            _ => {
                if w.end_array().is_ok() || w.end_object().is_ok() {
                    depth = depth.saturating_sub(1);
                }
                Ok(())
            }
        };
    }
    if let Ok(out) = w.finish() {
        let doc = Document::parse(&out, &DomOptions::default()).expect("writer output must parse");
        let again = doc.serialize(doc.root(), &Layout::COMPACT, &wo).expect("serialize");
        assert_eq!(out, again);
    }
});
