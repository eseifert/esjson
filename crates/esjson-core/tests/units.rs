//! `parse_units` (Latin-1 / UCS-2 / UCS-4 input) must accept, decode and
//! reject exactly like `parse` on the same text as UTF-8; error positions
//! are character indices instead of byte offsets.
use esjson_core::parse::{Constant, FloatLit, ParseOptions, Sink, Str, parse, parse_units};
use esjson_core::{Error, ParseError};

/// Builds a canonical text form of the value (for comparison).
struct Collect;

fn decode(s: Str<'_>) -> String {
    let cps: Vec<u32> = match s {
        Str::Utf8 { bytes, .. } => {
            // WTF-8 aware decoding (surrogates allowed).
            let mut out = Vec::new();
            let mut i = 0;
            while i < bytes.len() {
                let b = bytes[i];
                let (cp, len) = match b {
                    0..=0x7F => (b as u32, 1),
                    0xC0..=0xDF => (((b & 0x1F) as u32) << 6 | (bytes[i + 1] & 0x3F) as u32, 2),
                    0xE0..=0xEF => (
                        ((b & 0x0F) as u32) << 12 | ((bytes[i + 1] & 0x3F) as u32) << 6 | (bytes[i + 2] & 0x3F) as u32,
                        3,
                    ),
                    _ => (
                        ((b & 0x07) as u32) << 18
                            | ((bytes[i + 1] & 0x3F) as u32) << 12
                            | ((bytes[i + 2] & 0x3F) as u32) << 6
                            | (bytes[i + 3] & 0x3F) as u32,
                        4,
                    ),
                };
                out.push(cp);
                i += len;
            }
            out
        }
        Str::Latin1(u) => u.iter().map(|&c| c as u32).collect(),
        Str::Ucs2(u) => u.iter().map(|&c| c as u32).collect(),
        Str::Ucs4(u) => u.to_vec(),
    };
    format!("{cps:x?}")
}

impl Sink for Collect {
    type Value = String;
    type Array = Vec<String>;
    type Object = Vec<String>;
    type Key = String;
    type Error = ParseError;
    fn null(&mut self) -> Result<String, ParseError> {
        Ok("null".into())
    }
    fn boolean(&mut self, v: bool) -> Result<String, ParseError> {
        Ok(v.to_string())
    }
    fn integer(&mut self, raw: &[u8], v: Option<i64>) -> Result<String, ParseError> {
        Ok(format!("int({},{v:?})", String::from_utf8_lossy(raw)))
    }
    fn float(&mut self, lit: &FloatLit<'_>) -> Result<String, ParseError> {
        Ok(format!("float({},{})", String::from_utf8_lossy(lit.raw), lit.value().to_bits()))
    }
    fn constant(&mut self, c: Constant) -> Result<String, ParseError> {
        Ok(c.text().into())
    }
    fn string(&mut self, s: Str<'_>, pos: usize) -> Result<String, ParseError> {
        let _ = pos;
        Ok(format!("s{}", decode(s)))
    }
    fn key(&mut self, s: Str<'_>, _pos: usize) -> Result<String, ParseError> {
        Ok(decode(s))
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

fn outcome(r: Result<String, Error<ParseError>>, text: &str, chars: bool) -> String {
    match r {
        Ok(v) => v,
        Err(Error::Parse(e)) | Err(Error::Sink(e)) => {
            let to_char = |p: usize| if chars { p } else { text[..p.min(text.len())].chars().count() };
            format!("err({:?},{},{})", e.code, to_char(e.pos), to_char(e.alt_pos))
        }
    }
}

#[test]
fn units_agree_with_utf8() {
    let docs = [
        r#"{"a": [1, -2.5e3, true, null, "x\u00e9\ud83d\ude00\ud800", {}], "é": "ü€😀", "k": "\"\\\/\b\f\n\r\t"}"#,
        "[1, 2,]",
        "{\"a\" 1}",
        "\"abc",
        "\"é\\x\"",
        "[\"€\" \"x\"]",
        "NaN",
        "-Infinity",
        "[1e400, 12345678901234567890123]",
        "\"\u{1}\"",
        " \t\n[ ] ",
        "{\"é€\":{\"😀\":[]}}",
        "",
        "[\"\\u12\"]",
        "[\"\\ud800\\u12x4\"]",
        "01",
        "1.",
        "[\"😀😀😀😀😀\", \"ascii only\", \"Ünïcödé\"]",
    ];
    let opts = ParseOptions::default();
    for doc in docs {
        let want = outcome(parse(doc.as_bytes(), &opts, &mut Collect), doc, false);
        let ucs4: Vec<u32> = doc.chars().map(|c| c as u32).collect();
        assert_eq!(outcome(parse_units(&ucs4, &opts, &mut Collect), doc, true), want, "ucs4 {doc:?}");
        if ucs4.iter().all(|&c| c < 0x10000) {
            let ucs2: Vec<u16> = ucs4.iter().map(|&c| c as u16).collect();
            assert_eq!(outcome(parse_units(&ucs2, &opts, &mut Collect), doc, true), want, "ucs2 {doc:?}");
        }
        if ucs4.iter().all(|&c| c < 0x100) {
            let latin1: Vec<u8> = ucs4.iter().map(|&c| c as u8).collect();
            assert_eq!(outcome(parse_units(&latin1, &opts, &mut Collect), doc, true), want, "latin1 {doc:?}");
        }
    }
}

#[test]
fn units_strings_carry_lone_surrogates() {
    // A Python str may contain lone surrogates; they pass through unchanged.
    let doc: Vec<u16> = "[\"a".encode_utf16().chain([0xD800]).chain("\"]".encode_utf16()).collect();
    let v = parse_units(&doc, &ParseOptions::default(), &mut Collect).unwrap();
    assert_eq!(v, "[s[61, d800]]");
}
