use esjson_core::dom::{Document, DomOptions};
use esjson_core::{ErrorCode as E, ParseOptions};

fn err(s: &str) -> (E, usize) {
    let o = DomOptions { parse: ParseOptions::default(), allow_lone_surrogates: true, ..DomOptions::default() };
    let e = Document::parse(s.as_bytes(), &o).unwrap_err();
    (e.code, e.pos)
}

#[test]
fn stdlib_error_positions() {
    // Expected values taken from CPython 3.14's json module.
    assert_eq!(err(""), (E::ExpectingValue, 0));
    assert_eq!(err("   "), (E::ExpectingValue, 3));
    assert_eq!(err("[1,]"), (E::TrailingCommaArray, 2));
    assert_eq!(err("{\"a\":1 ,  }"), (E::TrailingCommaObject, 7));
    assert_eq!(err("[1 2]"), (E::ExpectingComma, 3));
    assert_eq!(err("[1"), (E::ExpectingComma, 2));
    assert_eq!(err("["), (E::ExpectingValue, 1));
    assert_eq!(err("{"), (E::ExpectingPropertyName, 1));
    assert_eq!(err("{\"a\" 1}"), (E::ExpectingColon, 5));
    assert_eq!(err("{1:2}"), (E::ExpectingPropertyName, 1));
    assert_eq!(err("\"abc"), (E::UnterminatedString, 0));
    assert_eq!(err("\"a\\"), (E::UnterminatedString, 0));
    assert_eq!(err("\"a\u{1}\""), (E::InvalidControlChar, 2));
    assert_eq!(err("\"\\x\""), (E::InvalidEscape, 1));
    assert_eq!(err("\"\\u12\""), (E::InvalidUnicodeEscape, 2));
    assert_eq!(err("\"\\u12g4\""), (E::InvalidUnicodeEscape, 2));
    assert_eq!(err("\"\\ud800\\u12g4\""), (E::InvalidUnicodeEscape, 8));
    assert_eq!(err("1 2"), (E::ExtraData, 2));
    assert_eq!(err("01"), (E::ExtraData, 1));
    assert_eq!(err("1."), (E::ExtraData, 1));
    assert_eq!(err("1e"), (E::ExtraData, 1));
    assert_eq!(err("-"), (E::ExpectingValue, 0));
    assert_eq!(err("-a"), (E::ExpectingValue, 0));
    assert_eq!(err("nul"), (E::ExpectingValue, 0));
    assert_eq!(err("[tru]"), (E::ExpectingValue, 1));
}

#[test]
fn accepts() {
    let o = DomOptions { parse: ParseOptions::default(), allow_lone_surrogates: true, ..DomOptions::default() };
    for s in [
        "0",
        "-0",
        "-0.0e-0",
        "1E+2",
        "[]",
        "{}",
        " [ 1 , { \"a\" : [ ] } ] ",
        "\"\\ud83d\\ude00\"",
        "\"\\ud800\"",
        "NaN",
        "-Infinity",
        "\"\u{7f}\"",
        "1e400",
    ] {
        Document::parse(s.as_bytes(), &o).unwrap_or_else(|e| panic!("{s}: {e}"));
    }
    let d = Document::parse(br#""\ud83d\ude00\u00e9""#, &o).unwrap();
    assert_eq!(d.str_bytes(d.root()).unwrap(), "😀é".as_bytes());
}

#[test]
fn deep_nesting_is_an_error_not_a_crash() {
    let deep = "[".repeat(if cfg!(miri) { 2_000 } else { 1_000_000 });
    assert_eq!(err(&deep).0, E::DepthLimit);
    let ok = "[".repeat(1024) + &"]".repeat(1024);
    Document::parse(ok.as_bytes(), &DomOptions::default()).unwrap();
}

#[test]
fn lone_surrogates_serialize_to_valid_utf8() {
    use esjson_core::dom::WriteOptions;
    use esjson_core::Layout;
    // Found by fuzzing: an allowed lone surrogate must not produce invalid
    // UTF-8 when serialized without ensure_ascii.
    let o = DomOptions { allow_lone_surrogates: true, ..DomOptions::default() };
    let d = Document::parse(br#"["\ud99A x", "\udc00", "\ud83d\ude00"]"#, &o).unwrap();
    let out = d.serialize(d.root(), &Layout::COMPACT, &WriteOptions::default()).unwrap();
    assert_eq!(std::str::from_utf8(&out).unwrap(), "[\"\\ud99a x\",\"\\udc00\",\"\u{1F600}\"]");
    let again = Document::parse(&out, &o).unwrap();
    assert_eq!(again.serialize(again.root(), &Layout::COMPACT, &WriteOptions::default()).unwrap(), out);
}
