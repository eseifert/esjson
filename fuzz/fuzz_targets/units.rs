//! Code-unit parsing (`parse_units`, used for Python `str` input in its own
//! Latin-1/UCS-2/UCS-4 representation) must agree with UTF-8 parsing of the
//! same text: same values, same errors at the same character positions.
//! Arbitrary UCS-2 input (lone surrogates included) must never panic.
#![no_main]
use esjson_core::error::count_chars;
use esjson_core::parse::{Constant, FloatLit, ParseOptions, Sink, Str, parse, parse_units};
use esjson_core::{Error, ParseError};
use libfuzzer_sys::fuzz_target;

/// Builds a canonical text form of the parsed value.
struct Canon;

fn code_points(s: Str<'_>) -> Vec<u32> {
    match s {
        // WTF-8: decode with surrogates allowed.
        Str::Utf8 { bytes, .. } => {
            let mut out = Vec::new();
            let mut i = 0;
            while i < bytes.len() {
                let b = bytes[i] as u32;
                let (len, init) = match b {
                    0..=0x7F => (1, b),
                    0xC0..=0xDF => (2, b & 0x1F),
                    0xE0..=0xEF => (3, b & 0x0F),
                    _ => (4, b & 0x07),
                };
                let cp = bytes[i + 1..i + len].iter().fold(init, |c, &x| (c << 6) | (x as u32 & 0x3F));
                out.push(cp);
                i += len;
            }
            out
        }
        Str::Latin1(u) => u.iter().map(|&c| c as u32).collect(),
        Str::Ucs2(u) => u.iter().map(|&c| c as u32).collect(),
        Str::Ucs4(u) => u.to_vec(),
    }
}

impl Sink for Canon {
    type Value = String;
    type Array = Vec<String>;
    type Object = Vec<String>;
    type Key = String;
    type Error = ParseError;
    fn null(&mut self) -> Result<String, ParseError> {
        Ok("n".into())
    }
    fn boolean(&mut self, v: bool) -> Result<String, ParseError> {
        Ok(v.to_string())
    }
    fn integer(&mut self, raw: &[u8], v: Option<i64>) -> Result<String, ParseError> {
        Ok(format!("i{}{v:?}", String::from_utf8_lossy(raw)))
    }
    fn float(&mut self, lit: &FloatLit<'_>) -> Result<String, ParseError> {
        Ok(format!("f{}:{}", String::from_utf8_lossy(lit.raw), lit.value().to_bits()))
    }
    fn constant(&mut self, c: Constant) -> Result<String, ParseError> {
        Ok(c.text().into())
    }
    fn string(&mut self, s: Str<'_>, _pos: usize) -> Result<String, ParseError> {
        Ok(format!("s{:x?}", code_points(s)))
    }
    fn key(&mut self, s: Str<'_>, _pos: usize) -> Result<String, ParseError> {
        Ok(format!("{:x?}", code_points(s)))
    }
    fn begin_array(&mut self) -> Result<Vec<String>, ParseError> {
        Ok(Vec::new())
    }
    fn array_push(&mut self, a: &mut Vec<String>, v: String) -> Result<(), ParseError> {
        a.push(v);
        Ok(())
    }
    fn end_array(&mut self, a: Vec<String>) -> Result<String, ParseError> {
        Ok(format!("[{}]", a.join(",")))
    }
    fn begin_object(&mut self) -> Result<Vec<String>, ParseError> {
        Ok(Vec::new())
    }
    fn object_insert(&mut self, o: &mut Vec<String>, k: String, v: String) -> Result<(), ParseError> {
        o.push(format!("{k}:{v}"));
        Ok(())
    }
    fn end_object(&mut self, o: Vec<String>) -> Result<String, ParseError> {
        Ok(format!("{{{}}}", o.join(",")))
    }
}

fn outcome(r: Result<String, Error<ParseError>>, to_chars: impl Fn(usize) -> usize) -> String {
    match r {
        Ok(v) => v,
        Err(Error::Parse(e) | Error::Sink(e)) => format!("E{:?}@{}/{}", e.code, to_chars(e.pos), to_chars(e.alt_pos)),
    }
}

fuzz_target!(|data: &[u8]| {
    let (flags, input) = match data.split_first() {
        Some((f, rest)) => (*f, rest),
        None => (0, data),
    };
    let opts = ParseOptions {
        max_depth: if flags & 1 != 0 { 8 } else { 1024 },
        allow_nan: flags & 2 != 0,
        strict_strings: flags & 4 == 0,
        input_is_wtf8: false,
    };
    if let Ok(text) = core::str::from_utf8(input) {
        let bytes = text.as_bytes();
        let want = outcome(parse(bytes, &opts, &mut Canon), |p| count_chars(&bytes[..p.min(bytes.len())]));
        let ucs4: Vec<u32> = text.chars().map(|c| c as u32).collect();
        let n = ucs4.len();
        let check = |got: String| assert_eq!(got, want, "{text:?}");
        let idx = |p: usize| {
            assert!(p <= n, "error position out of range");
            p
        };
        check(outcome(parse_units(&ucs4, &opts, &mut Canon), idx));
        if ucs4.iter().all(|&c| c < 0x10000) {
            let ucs2: Vec<u16> = ucs4.iter().map(|&c| c as u16).collect();
            check(outcome(parse_units(&ucs2, &opts, &mut Canon), idx));
        }
        if ucs4.iter().all(|&c| c < 0x100) {
            let latin1: Vec<u8> = ucs4.iter().map(|&c| c as u8).collect();
            check(outcome(parse_units(&latin1, &opts, &mut Canon), idx));
        }
    }
    // Any UCS-2 sequence (a str with lone surrogates): no panic, errors in range.
    let ucs2: Vec<u16> = input.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    if let Err(Error::Parse(e) | Error::Sink(e)) = parse_units(&ucs2, &opts, &mut Canon) {
        assert!(e.pos <= ucs2.len() && e.alt_pos <= ucs2.len(), "error position out of range");
    }
});
