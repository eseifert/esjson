//! The JSON parser.
//!
//! * Iterative (an explicit stack instead of recursion), so hostile nesting
//!   can never overflow the native stack; depth is capped by
//!   [`ParseOptions::max_depth`].
//! * Generic over a [`Sink`] that builds the values, so the same audited
//!   grammar code drives both the C DOM and the Python object builder.
//! * Accepts exactly what CPython's `json` module accepts (including its
//!   `NaN`/`Infinity` extensions and lone surrogates, both configurable) and
//!   reports errors at the same positions with the same messages.

use crate::error::{Error, ErrorCode, ParseError};
pub use crate::number::FloatLit;
use crate::scan;

/// Parser configuration.
#[derive(Clone, Copy, Debug)]
pub struct ParseOptions {
    /// Maximum nesting depth of arrays/objects. Exceeding it is an error
    /// (`ErrorCode::DepthLimit`), never a crash.
    pub max_depth: usize,
    /// Accept the non-standard literals `NaN`, `Infinity`, `-Infinity`
    /// (stdlib `json` does by default).
    pub allow_nan: bool,
    /// Reject raw control characters inside strings (stdlib `strict=True`).
    pub strict_strings: bool,
    /// The input may contain UTF-8 encoded surrogates (WTF-8). Every string is
    /// then reported to the sink as possibly containing surrogates.
    pub input_is_wtf8: bool,
}

impl Default for ParseOptions {
    fn default() -> Self {
        ParseOptions { max_depth: DEFAULT_MAX_DEPTH, allow_nan: true, strict_strings: true, input_is_wtf8: false }
    }
}

/// Default maximum nesting depth (same as simdjson and orjson).
pub const DEFAULT_MAX_DEPTH: usize = 1024;

/// One of the non-standard constants accepted when `allow_nan` is set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Constant {
    /// `NaN`
    NaN,
    /// `Infinity`
    Infinity,
    /// `-Infinity`
    NegInfinity,
}

impl Constant {
    /// The literal text.
    pub const fn text(self) -> &'static str {
        match self {
            Constant::NaN => "NaN",
            Constant::Infinity => "Infinity",
            Constant::NegInfinity => "-Infinity",
        }
    }
    /// The float value.
    pub const fn value(self) -> f64 {
        match self {
            Constant::NaN => f64::NAN,
            Constant::Infinity => f64::INFINITY,
            Constant::NegInfinity => f64::NEG_INFINITY,
        }
    }
}

/// A string handed to the [`Sink`], in the representation of the input.
#[derive(Clone, Copy, Debug)]
pub enum Str<'a> {
    /// UTF-8 bytes (from UTF-8 input). With `wtf8`, they may contain UTF-8
    /// encoded surrogate code points (from `\uD800` style escapes, or from
    /// WTF-8 input).
    Utf8 {
        /// The bytes.
        bytes: &'a [u8],
        /// Possibly contains encoded surrogates.
        wtf8: bool,
    },
    /// Latin-1 code units (each one character U+0000..U+00FF).
    Latin1(&'a [u8]),
    /// UCS-2 code units (may contain lone surrogates).
    Ucs2(&'a [u16]),
    /// UCS-4 code points (may contain lone surrogates).
    Ucs4(&'a [u32]),
}

/// A code unit of the parser's input: a byte (UTF-8 or Latin-1), a UCS-2
/// unit or a UCS-4 code point. The grammar only consists of ASCII, so the
/// parser works the same way on all of them; positions are counted in
/// units (bytes for UTF-8, characters otherwise).
pub trait Unit: Copy + Eq + Into<u32> + 'static {
    /// The unit as an ASCII byte; for wider units, every non-ASCII unit
    /// becomes 0x80, which matches no token of the grammar (bytes need no
    /// mapping: those above 0x7F match nothing either).
    fn ab(self) -> u8;
    /// `units` equals the ASCII text `lit`.
    #[inline(always)]
    fn eq_ascii(units: &[Self], lit: &[u8]) -> bool {
        units.len() == lit.len() && units.iter().zip(lit).all(|(&u, &b)| u.into() == u32::from(b))
    }
    /// Appends `units` (bytes of UTF-8 input) to `out`.
    #[inline(always)]
    fn extend_bytes(out: &mut Vec<u8>, units: &[Self]) {
        out.extend(units.iter().map(|&u| u.into() as u8));
    }
    /// Index of the first unit at or after `i` that is not a space.
    #[inline(always)]
    fn skip_spaces(units: &[Self], mut i: usize) -> usize {
        while i < units.len() && units[i].ab() == b' ' {
            i += 1;
        }
        i
    }
    /// Index of the first `"`, `\` (or, with `stop_on_control`, unit below
    /// 0x20) at or after `i`, else `units.len()`.
    fn string_special(units: &[Self], i: usize, stop_on_control: bool) -> usize;
    /// A raw (unescaped) slice of the input as a [`Str`].
    fn as_str(units: &[Self], utf8: bool, wtf8: bool) -> Str<'_>;
    /// The ASCII text of `units` (all ASCII, e.g. a number literal).
    fn ascii<'s>(units: &'s [Self], buf: &'s mut Vec<u8>) -> &'s [u8];
    /// The value and number (0 to 8) of the ASCII digits at the start of
    /// `units[i..i + 8]`, if those eight units exist.
    #[inline(always)]
    fn digit_run(_units: &[Self], _i: usize) -> Option<(u64, usize)> {
        None
    }
    /// [`scan::short_string`] for byte input; `None` for wider units.
    #[inline(always)]
    fn short_string(_units: &[Self], _i: usize, _stop_on_control: bool) -> Option<(usize, [u64; 2])> {
        None
    }
    /// [`scan::short_ascii_string`]: a short ASCII string of code-unit input
    /// (Latin-1, UCS-2, UCS-4).
    #[inline(always)]
    fn short_ascii_string(_units: &[Self], _i: usize, _stop_on_control: bool) -> Option<(usize, [u64; 2])> {
        None
    }
}

impl Unit for u8 {
    #[inline(always)]
    fn ab(self) -> u8 {
        self
    }
    #[inline(always)]
    fn eq_ascii(units: &[u8], lit: &[u8]) -> bool {
        units == lit
    }
    #[inline(always)]
    fn extend_bytes(out: &mut Vec<u8>, units: &[u8]) {
        out.extend_from_slice(units);
    }
    /// Eight bytes at a time (indentation of pretty-printed documents).
    #[inline(always)]
    fn skip_spaces(units: &[u8], mut i: usize) -> usize {
        while let Some(chunk) = units.get(i..i + 8) {
            let mut w = [0u8; 8];
            w.copy_from_slice(chunk);
            let x = u64::from_le_bytes(w) ^ 0x2020_2020_2020_2020;
            if x != 0 {
                return i + (x.trailing_zeros() / 8) as usize;
            }
            i += 8;
        }
        while i < units.len() && units[i] == b' ' {
            i += 1;
        }
        i
    }
    #[inline(always)]
    fn string_special(units: &[u8], i: usize, stop_on_control: bool) -> usize {
        scan::string_special(units, i, stop_on_control)
    }
    #[inline(always)]
    fn as_str(units: &[u8], utf8: bool, wtf8: bool) -> Str<'_> {
        if utf8 { Str::Utf8 { bytes: units, wtf8 } } else { Str::Latin1(units) }
    }
    #[inline(always)]
    fn ascii<'s>(units: &'s [u8], _buf: &'s mut Vec<u8>) -> &'s [u8] {
        units
    }
    #[inline(always)]
    fn digit_run(units: &[u8], i: usize) -> Option<(u64, usize)> {
        digit_run(units, i)
    }
    #[inline(always)]
    fn short_string(units: &[u8], i: usize, stop_on_control: bool) -> Option<(usize, [u64; 2])> {
        scan::short_string(units, i, stop_on_control)
    }
    #[inline(always)]
    fn short_ascii_string(units: &[u8], i: usize, stop_on_control: bool) -> Option<(usize, [u64; 2])> {
        let (len, words) = scan::short_string(units, i, stop_on_control)?;
        ((words[0] | words[1]) & 0x8080_8080_8080_8080 == 0).then_some((len, words))
    }
}

impl Unit for u16 {
    #[inline(always)]
    fn ab(self) -> u8 {
        if self < 0x80 { self as u8 } else { 0x80 }
    }
    #[inline(always)]
    fn short_ascii_string(units: &[u16], i: usize, stop_on_control: bool) -> Option<(usize, [u64; 2])> {
        scan::short_ascii_string(units, i, stop_on_control)
    }
    #[inline(always)]
    fn string_special(units: &[u16], i: usize, stop_on_control: bool) -> usize {
        scan::string_special_u16(units, i, stop_on_control)
    }
    #[inline(always)]
    fn as_str(units: &[u16], _utf8: bool, _wtf8: bool) -> Str<'_> {
        Str::Ucs2(units)
    }
    #[inline(always)]
    fn ascii<'s>(units: &'s [u16], buf: &'s mut Vec<u8>) -> &'s [u8] {
        buf.clear();
        buf.extend(units.iter().map(|&u| u as u8));
        buf
    }
}

impl Unit for u32 {
    #[inline(always)]
    fn ab(self) -> u8 {
        if self < 0x80 { self as u8 } else { 0x80 }
    }
    #[inline(always)]
    fn short_ascii_string(units: &[u32], i: usize, stop_on_control: bool) -> Option<(usize, [u64; 2])> {
        scan::short_ascii_string(units, i, stop_on_control)
    }
    #[inline(always)]
    fn string_special(units: &[u32], i: usize, stop_on_control: bool) -> usize {
        scan::string_special_u32(units, i, stop_on_control)
    }
    #[inline(always)]
    fn as_str(units: &[u32], _utf8: bool, _wtf8: bool) -> Str<'_> {
        Str::Ucs4(units)
    }
    #[inline(always)]
    fn ascii<'s>(units: &'s [u32], buf: &'s mut Vec<u8>) -> &'s [u8] {
        buf.clear();
        buf.extend(units.iter().map(|&u| u as u8));
        buf
    }
}

#[inline(always)]
fn ab<U: Unit>(u: U) -> u8 {
    u.ab()
}

/// Receives the values found by the parser and builds the host
/// representation. Containers are built incrementally: `begin_*`, then one
/// `*_push`/`object_insert` per member, then `end_*`.
///
/// Strings arrive as [`Str`] in the representation of the input: UTF-8
/// bytes (valid UTF-8 if the input was, except when `wtf8` is set) or
/// Latin-1/UCS-2/UCS-4 code units; escaped strings from code-unit input
/// arrive as UCS-4.
pub trait Sink {
    /// A finished value.
    type Value;
    /// An array under construction.
    type Array;
    /// An object under construction.
    type Object;
    /// An object key.
    type Key;
    /// Host error.
    type Error;

    /// `null`
    fn null(&mut self) -> Result<Self::Value, Self::Error>;
    /// `true` / `false`
    fn boolean(&mut self, v: bool) -> Result<Self::Value, Self::Error>;
    /// An integer literal. `value` is set when it fits in an `i64` (at most
    /// 18 digits); `raw` is always the literal text.
    fn integer(&mut self, raw: &[u8], value: Option<i64>) -> Result<Self::Value, Self::Error>;
    /// A literal with a fraction and/or exponent (`lit.value()` converts it,
    /// `lit.raw` is the text).
    fn float(&mut self, lit: &FloatLit<'_>) -> Result<Self::Value, Self::Error>;
    /// `NaN`, `Infinity`, `-Infinity`.
    fn constant(&mut self, c: Constant) -> Result<Self::Value, Self::Error>;
    /// A string value. `pos` is the offset of its opening quote.
    fn string(&mut self, s: Str<'_>, pos: usize) -> Result<Self::Value, Self::Error>;
    /// An object key. `pos` is the offset of its opening quote.
    fn key(&mut self, s: Str<'_>, pos: usize) -> Result<Self::Key, Self::Error>;
    /// An object key without escapes of at most 15 bytes of UTF-8 input or
    /// 15 ASCII characters of code-unit input, also given as `words`: its
    /// UTF-8 bytes as two little-endian words (`words[0]` holds bytes 0–7),
    /// with zeros after the key. A key cache can hash and compare these
    /// words instead of the key (equal length and equal words mean equal
    /// keys). The default calls [`Sink::key`].
    #[inline(always)]
    fn short_key(&mut self, s: Str<'_>, words: [u64; 2], pos: usize) -> Result<Self::Key, Self::Error> {
        let _ = words;
        self.key(s, pos)
    }
    /// `[`
    fn begin_array(&mut self) -> Result<Self::Array, Self::Error>;
    /// An array element.
    fn array_push(&mut self, array: &mut Self::Array, v: Self::Value) -> Result<(), Self::Error>;
    /// `]`
    fn end_array(&mut self, array: Self::Array) -> Result<Self::Value, Self::Error>;
    /// `{`
    fn begin_object(&mut self) -> Result<Self::Object, Self::Error>;
    /// An object member.
    fn object_insert(&mut self, object: &mut Self::Object, k: Self::Key, v: Self::Value) -> Result<(), Self::Error>;
    /// `}`
    fn end_object(&mut self, object: Self::Object) -> Result<Self::Value, Self::Error>;
}

enum Frame<S: Sink> {
    Array(S::Array),
    Object(S::Object, Option<S::Key>),
}

/// Parses a complete UTF-8 document: optional whitespace, one value,
/// optional whitespace, end of input. Offsets are byte offsets.
pub fn parse<S: Sink>(input: &[u8], opts: &ParseOptions, sink: &mut S) -> Result<S::Value, Error<S::Error>> {
    parse_document(Parser::<u8, true>::new(input, opts), sink)
}

/// Parses a complete document given as code units — Latin-1 (`u8`), UCS-2
/// (`u16`) or UCS-4 (`u32`), i.e. a Python `str` in its own representation —
/// without converting it to UTF-8. Offsets are character indices.
pub fn parse_units<U: Unit, S: Sink>(
    input: &[U],
    opts: &ParseOptions,
    sink: &mut S,
) -> Result<S::Value, Error<S::Error>> {
    parse_document(Parser::<U, false>::new(input, opts), sink)
}

fn parse_document<U: Unit, S: Sink, const UTF8: bool>(
    mut p: Parser<'_, U, UTF8>,
    sink: &mut S,
) -> Result<S::Value, Error<S::Error>> {
    p.skip_ws();
    let v = p.value(sink)?;
    p.skip_ws();
    if p.pos != p.input.len() {
        return Err(Error::Parse(ParseError::new(ErrorCode::ExtraData, p.pos)));
    }
    Ok(v)
}

/// Parses one value starting exactly at `start` (no leading whitespace is
/// skipped, like `json.JSONDecoder.raw_decode`) and returns it with the
/// offset just past it.
pub fn parse_prefix<S: Sink>(
    input: &[u8],
    start: usize,
    opts: &ParseOptions,
    sink: &mut S,
) -> Result<(S::Value, usize), Error<S::Error>> {
    let mut p = Parser::<u8, true>::new(input, opts);
    p.pos = start.min(input.len());
    let v = p.value(sink)?;
    Ok((v, p.pos))
}

/// [`parse_prefix`] for code-unit input (see [`parse_units`]); offsets are
/// character indices.
pub fn parse_units_prefix<U: Unit, S: Sink>(
    input: &[U],
    start: usize,
    opts: &ParseOptions,
    sink: &mut S,
) -> Result<(S::Value, usize), Error<S::Error>> {
    let mut p = Parser::<U, false>::new(input, opts);
    p.pos = start.min(input.len());
    let v = p.value(sink)?;
    Ok((v, p.pos))
}

struct NumTok {
    start: usize,
    end: usize,
    is_float: bool,
    small: Option<i64>,
    mant: u64,
    exp10: i64,
    exact: bool,
    neg: bool,
}

enum StrLoc {
    Input(usize, usize),
    Scratch,
}

/// `UTF8`: the input is UTF-8 bytes; otherwise code units (Latin-1, UCS-2
/// or UCS-4), whose unescaped strings are collected as UCS-4.
struct Parser<'a, U: Unit, const UTF8: bool> {
    input: &'a [U],
    pos: usize,
    opts: ParseOptions,
    /// Unescaped strings of UTF-8 input.
    scratch: Vec<u8>,
    /// Unescaped strings of code-unit input.
    scratch_cp: Vec<u32>,
    /// ASCII copy of a number literal of non-byte input.
    num: Vec<u8>,
}

#[inline(always)]
fn is_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r')
}

/// The value and number (0 to 8) of the ASCII digits at the start of
/// `b[i..i + 8]`, if those eight bytes exist: one load and a few
/// multiplications (SWAR, as in fast_float) for up to eight digits.
#[inline(always)]
fn digit_run(b: &[u8], i: usize) -> Option<(u64, usize)> {
    let chunk = b.get(i..i + 8)?;
    let mut w = [0u8; 8];
    w.copy_from_slice(chunk);
    let v = u64::from_le_bytes(w);
    // Zero in the lanes holding a digit (0x30..=0x39). Lanes up to and
    // including the first non-digit are exact; later ones may be wrong
    // (`+ 6` carries out of a lane holding 0xFA..=0xFF), which does not
    // matter, as only the first non-digit is used.
    let non_digits = ((v & 0xF0F0_F0F0_F0F0_F0F0)
        | (((v.wrapping_add(0x0606_0606_0606_0606)) & 0xF0F0_F0F0_F0F0_F0F0) >> 4))
        ^ 0x3333_3333_3333_3333;
    let k = (non_digits.trailing_zeros() / 8) as usize; // 8 if all are digits
    if k == 0 {
        return Some((0, 0));
    }
    // The digits are the low `k` bytes; move them to the top and fill the
    // bytes below with '0's: leading zeros of eight digits.
    let shift = 8 * (8 - k) as u32; // 0..=56
    let zeros = 0x3030_3030_3030_3030u64.checked_shr(64 - shift).unwrap_or(0);
    Some((digits_value((v << shift) | zeros), k))
}

/// The value of eight ASCII digits in a little-endian word (first digit in
/// the low byte).
#[inline(always)]
fn digits_value(v: u64) -> u64 {
    // Wrapping operations, as in fast_float: the products below wrap by
    // design, and the others cannot overflow for digits (every lane is 0 to
    // 9 after the subtraction, so `v * 10` stays below 2^63). Overflow-
    // checked arithmetic (on in release builds) would add a branch to each
    // step of the hottest code of number parsing.
    let mut v = v.wrapping_sub(0x3030_3030_3030_3030);
    v = v.wrapping_mul(10).wrapping_add(v >> 8);
    v = ((v & 0x0000_00FF_0000_00FF).wrapping_mul(100 + (1_000_000 << 32)))
        .wrapping_add(((v >> 16) & 0x0000_00FF_0000_00FF).wrapping_mul(1 + (10_000 << 32)))
        >> 32;
    v
}

/// `10^k` for `k <= 8`.
const POW10_8: [u64; 9] = [1, 10, 100, 1_000, 10_000, 100_000, 1_000_000, 10_000_000, 100_000_000];

/// `mant * 10^k + v` for `k` more digits `v` of a significand: the caller
/// keeps the significand at 19 digits or fewer, so this is below
/// `10^19 < 2^64` and cannot overflow (no overflow check needed).
#[inline(always)]
fn append_digits(mant: u64, k: usize, v: u64) -> u64 {
    debug_assert!(mant.checked_mul(POW10_8[k]).and_then(|m| m.checked_add(v)).is_some());
    mant.wrapping_mul(POW10_8[k]).wrapping_add(v)
}

#[inline(always)]
fn hex4<U: Unit>(b: &[U]) -> Option<u32> {
    let mut v = 0u32;
    for &u in b.get(..4)? {
        let c = ab(u);
        let d = match c {
            b'0'..=b'9' => c - b'0',
            b'a'..=b'f' => c - b'a' + 10,
            b'A'..=b'F' => c - b'A' + 10,
            _ => return None,
        };
        v = (v << 4) | d as u32;
    }
    Some(v)
}

/// Appends code point `cp` (which may be a surrogate) in (WTF-)8 encoding.
#[inline]
fn push_code_point(out: &mut Vec<u8>, cp: u32) {
    if cp < 0x80 {
        out.push(cp as u8);
    } else if cp < 0x800 {
        out.extend_from_slice(&[0xC0 | (cp >> 6) as u8, 0x80 | (cp & 0x3F) as u8]);
    } else if cp < 0x10000 {
        out.extend_from_slice(&[0xE0 | (cp >> 12) as u8, 0x80 | ((cp >> 6) & 0x3F) as u8, 0x80 | (cp & 0x3F) as u8]);
    } else {
        out.extend_from_slice(&[
            0xF0 | (cp >> 18) as u8,
            0x80 | ((cp >> 12) & 0x3F) as u8,
            0x80 | ((cp >> 6) & 0x3F) as u8,
            0x80 | (cp & 0x3F) as u8,
        ]);
    }
}

impl<'a, U: Unit, const UTF8: bool> Parser<'a, U, UTF8> {
    fn new(input: &'a [U], opts: &ParseOptions) -> Self {
        Parser { input, pos: 0, opts: *opts, scratch: Vec::new(), scratch_cp: Vec::new(), num: Vec::new() }
    }

    #[inline(always)]
    fn peek(&self) -> Option<u8> {
        self.input.get(self.pos).map(|&u| ab(u))
    }

    #[inline(always)]
    fn at(&self, i: usize) -> u8 {
        ab(self.input[i])
    }

    #[inline(always)]
    fn skip_ws(&mut self) {
        let input = self.input;
        let mut i = self.pos;
        while let Some(&u) = input.get(i) {
            let b = ab(u);
            if b == b' ' {
                i += 1;
                continue;
            }
            if b > b' ' || !is_ws(b) {
                break;
            }
            i += 1;
            if b == b'\n' {
                // Indentation follows.
                i = U::skip_spaces(input, i);
            }
        }
        self.pos = i;
    }

    #[inline(always)]
    fn err(code: ErrorCode, pos: usize) -> ParseError {
        ParseError::new(code, pos)
    }

    #[inline(always)]
    fn literal(&self, lit: &[u8]) -> bool {
        match self.input.get(self.pos..self.pos + lit.len()) {
            Some(units) => U::eq_ascii(units, lit),
            None => false,
        }
    }

    /// The string at `loc` as handed to the sink.
    #[inline(always)]
    fn str_at(&self, loc: StrLoc, wtf8: bool) -> Str<'_> {
        match loc {
            StrLoc::Input(a, b) => U::as_str(&self.input[a..b], UTF8, wtf8),
            StrLoc::Scratch if UTF8 => Str::Utf8 { bytes: &self.scratch, wtf8 },
            StrLoc::Scratch => Str::Ucs4(&self.scratch_cp),
        }
    }

    /// Appends units `a..b` of the input to the scratch buffer, plus room
    /// for one escaped character after them (four bytes or one code point).
    /// The buffers grow with the input, so they grow fallibly.
    #[inline]
    fn push_chunk(&mut self, a: usize, b: usize) -> Result<(), ParseError> {
        let grown = if UTF8 {
            self.scratch.try_reserve(b - a + 4).map(|()| U::extend_bytes(&mut self.scratch, &self.input[a..b]))
        } else {
            let units = &self.input[a..b];
            self.scratch_cp.try_reserve(b - a + 1).map(|()| self.scratch_cp.extend(units.iter().map(|&u| u.into())))
        };
        grown.map_err(|_| Self::err(ErrorCode::OutOfMemory, a))
    }

    /// Parses a string whose opening quote is at `self.pos`.
    #[inline]
    fn string(&mut self) -> Result<(StrLoc, bool), ParseError> {
        let input = self.input;
        let n = input.len();
        let begin = self.pos;
        let strict = self.opts.strict_strings;
        let start = begin + 1;
        // Short strings of byte input: two word loads, no loop.
        if let Some((len, _)) = U::short_string(input, start, strict) {
            self.pos = start + len + 1;
            return Ok((StrLoc::Input(start, start + len), self.opts.input_is_wtf8));
        }
        let mut j = U::string_special(input, start, strict);
        if j < n && ab(input[j]) == b'"' {
            self.pos = j + 1;
            return Ok((StrLoc::Input(start, j), self.opts.input_is_wtf8));
        }
        // Slow path: escapes (or an error).
        self.scratch.clear();
        self.scratch_cp.clear();
        let mut wtf8 = self.opts.input_is_wtf8;
        let mut chunk = start;
        loop {
            if j >= n {
                return Err(Self::err(ErrorCode::UnterminatedString, begin));
            }
            let c = ab(input[j]);
            if c == b'"' {
                self.push_chunk(chunk, j)?;
                self.pos = j + 1;
                return Ok((StrLoc::Scratch, wtf8));
            }
            if c != b'\\' {
                // Only reachable for control characters in strict mode.
                return Err(Self::err(ErrorCode::InvalidControlChar, j));
            }
            // Also makes room for the escaped character pushed below.
            self.push_chunk(chunk, j)?;
            j += 1;
            if j >= n {
                return Err(Self::err(ErrorCode::UnterminatedString, begin));
            }
            let e = ab(input[j]);
            j += 1;
            let simple = match e {
                b'"' => b'"',
                b'\\' => b'\\',
                b'/' => b'/',
                b'b' => 0x08,
                b'f' => 0x0C,
                b'n' => b'\n',
                b'r' => b'\r',
                b't' => b'\t',
                b'u' => 0,
                _ => return Err(Self::err(ErrorCode::InvalidEscape, j - 2)),
            };
            let cp = if e != b'u' {
                u32::from(simple)
            } else {
                let u_pos = j - 1;
                if j + 4 > n {
                    return Err(Self::err(ErrorCode::InvalidUnicodeEscape, u_pos));
                }
                let mut cp = hex4(&input[j..]).ok_or(Self::err(ErrorCode::InvalidUnicodeEscape, u_pos))?;
                j += 4;
                if (0xD800..0xDC00).contains(&cp) && j + 6 < n && ab(input[j]) == b'\\' && ab(input[j + 1]) == b'u' {
                    let lo = hex4(&input[j + 2..]).ok_or(Self::err(ErrorCode::InvalidUnicodeEscape, j + 1))?;
                    if (0xDC00..0xE000).contains(&lo) {
                        cp = 0x10000 + ((cp - 0xD800) << 10) + (lo - 0xDC00);
                        j += 6;
                    }
                }
                if (0xD800..0xE000).contains(&cp) {
                    wtf8 = true;
                }
                cp
            };
            if UTF8 {
                push_code_point(&mut self.scratch, cp);
            } else {
                self.scratch_cp.push(cp);
            }
            chunk = j;
            j = U::string_special(input, j, strict);
        }
    }

    fn number(&mut self) -> Result<NumTok, ParseError> {
        let b = self.input;
        let n = b.len();
        let start = self.pos;
        let mut i = start;
        let neg = self.at(i) == b'-';
        if neg {
            i += 1;
            if i >= n {
                return Err(Self::err(ErrorCode::ExpectingValue, start));
            }
        }
        // Significand accumulated over at most 19 significant digits.
        let mut mant: u64 = 0;
        let mut sig: u32 = 0;
        let mut exact = true;
        let int_start = i;
        match self.at(i) {
            b'1'..=b'9' => {
                // Up to eight digits per step; the digit loop below takes
                // the rest (the end of the input, digits beyond 19).
                while let Some((v, k)) = U::digit_run(b, i) {
                    if sig as usize + k > 19 {
                        break;
                    }
                    mant = append_digits(mant, k, v);
                    sig += k as u32;
                    i += k;
                    if k < 8 {
                        break;
                    }
                }
                while i < n && self.at(i).is_ascii_digit() {
                    if sig < 19 {
                        mant = mant * 10 + (self.at(i) - b'0') as u64;
                        sig += 1;
                    } else {
                        exact = false;
                    }
                    i += 1;
                }
            }
            b'0' => i += 1,
            _ => return Err(Self::err(ErrorCode::ExpectingValue, start)),
        }
        let int_digits = i - int_start;
        let mut exp10: i64 = 0;
        let mut is_float = false;
        if i + 1 < n && self.at(i) == b'.' && self.at(i + 1).is_ascii_digit() {
            is_float = true;
            i += 1;
            // Up to eight digits per step once the significand has started
            // (leading zeros are handled by the digit loop below).
            while mant != 0 {
                let Some((v, k)) = U::digit_run(b, i) else { break };
                if sig as usize + k > 19 {
                    break;
                }
                mant = append_digits(mant, k, v);
                sig += k as u32;
                exp10 -= k as i64;
                i += k;
                if k < 8 {
                    break;
                }
            }
            while i < n && self.at(i).is_ascii_digit() {
                let d = self.at(i) - b'0';
                if mant == 0 && d == 0 {
                    exp10 -= 1; // leading zero: not significant
                } else if sig < 19 {
                    mant = mant * 10 + d as u64;
                    sig += 1;
                    exp10 -= 1;
                } else {
                    exact = false;
                }
                i += 1;
            }
        }
        if i + 1 < n && (self.at(i) == b'e' || self.at(i) == b'E') {
            let e_start = i;
            i += 1;
            let mut eneg = false;
            if i + 1 < n && (self.at(i) == b'-' || self.at(i) == b'+') {
                eneg = self.at(i) == b'-';
                i += 1;
            }
            let mut e: i64 = 0;
            while i < n && self.at(i).is_ascii_digit() {
                // Saturate: anything this large is 0 or infinity anyway.
                e = (e * 10 + (self.at(i) - b'0') as i64).min(1 << 40);
                i += 1;
            }
            if self.at(i - 1).is_ascii_digit() {
                is_float = true;
                exp10 += if eneg { -e } else { e };
            } else {
                i = e_start;
            }
        }
        if !exact {
            // More than 19 significant digits: the exact algorithm is needed.
            exp10 = 0;
        }
        self.pos = i;
        let small = if !is_float && int_digits <= 18 {
            let v = mant as i64; // < 10^18, cannot overflow
            Some(if neg { -v } else { v })
        } else {
            None
        };
        Ok(NumTok { start, end: i, is_float, small, mant, exp10, exact, neg })
    }

    /// Parses the key whose opening quote is expected at `self.pos`, and the
    /// following `:` (with surrounding whitespace).
    #[inline]
    fn key<S: Sink>(&mut self, sink: &mut S) -> Result<S::Key, Error<S::Error>> {
        if self.peek() != Some(b'"') {
            return Err(Self::err(ErrorCode::ExpectingPropertyName, self.pos).into());
        }
        let at = self.pos;
        let start = at + 1;
        // Short keys (nearly all keys): found with a few word loads and
        // handed to the sink with their bytes as words, which are their
        // UTF-8 bytes (code-unit input: ASCII keys only).
        let strict = self.opts.strict_strings;
        let short = if !UTF8 {
            U::short_ascii_string(self.input, start, strict)
        } else if !self.opts.input_is_wtf8 {
            U::short_string(self.input, start, strict)
        } else {
            None
        };
        let k = if let Some((len, words)) = short {
            self.pos = start + len + 1;
            let s = U::as_str(&self.input[start..start + len], UTF8, false);
            sink.short_key(s, words, at).map_err(Error::Sink)?
        } else {
            let (loc, wtf8) = self.string()?;
            sink.key(self.str_at(loc, wtf8), at).map_err(Error::Sink)?
        };
        self.skip_ws();
        if self.peek() != Some(b':') {
            return Err(Self::err(ErrorCode::ExpectingColon, self.pos).into());
        }
        self.pos += 1;
        self.skip_ws();
        Ok(k)
    }

    fn value<S: Sink>(&mut self, sink: &mut S) -> Result<S::Value, Error<S::Error>> {
        let mut stack: Vec<Frame<S>> = Vec::new();
        let max_depth = self.opts.max_depth;
        'value: loop {
            // ---- parse one value at self.pos ----
            let at = self.pos;
            let mut value = match self.peek() {
                Some(b'"') => {
                    let (loc, wtf8) = self.string()?;
                    sink.string(self.str_at(loc, wtf8), at).map_err(Error::Sink)?
                }
                Some(b'{') => {
                    if stack.len() >= max_depth {
                        return Err(Self::err(ErrorCode::DepthLimit, at).into());
                    }
                    self.pos += 1;
                    self.skip_ws();
                    let obj = sink.begin_object().map_err(Error::Sink)?;
                    if self.peek() == Some(b'}') {
                        self.pos += 1;
                        sink.end_object(obj).map_err(Error::Sink)?
                    } else {
                        // Push the frame first so `obj` is dropped (and the
                        // host value released) if the key is bad.
                        if stack.try_reserve(1).is_err() {
                            drop(obj);
                            return Err(Self::err(ErrorCode::OutOfMemory, at).into());
                        }
                        stack.push(Frame::Object(obj, None));
                        let k = self.key(sink)?;
                        if let Some(Frame::Object(_, slot)) = stack.last_mut() {
                            *slot = Some(k);
                        }
                        continue 'value;
                    }
                }
                Some(b'[') => {
                    if stack.len() >= max_depth {
                        return Err(Self::err(ErrorCode::DepthLimit, at).into());
                    }
                    self.pos += 1;
                    self.skip_ws();
                    let arr = sink.begin_array().map_err(Error::Sink)?;
                    if self.peek() == Some(b']') {
                        self.pos += 1;
                        sink.end_array(arr).map_err(Error::Sink)?
                    } else {
                        if stack.try_reserve(1).is_err() {
                            drop(arr);
                            return Err(Self::err(ErrorCode::OutOfMemory, at).into());
                        }
                        stack.push(Frame::Array(arr));
                        continue 'value;
                    }
                }
                Some(b'n') if self.literal(b"null") => {
                    self.pos += 4;
                    sink.null().map_err(Error::Sink)?
                }
                Some(b't') if self.literal(b"true") => {
                    self.pos += 4;
                    sink.boolean(true).map_err(Error::Sink)?
                }
                Some(b'f') if self.literal(b"false") => {
                    self.pos += 5;
                    sink.boolean(false).map_err(Error::Sink)?
                }
                Some(b'N') if self.opts.allow_nan && self.literal(b"NaN") => {
                    self.pos += 3;
                    sink.constant(Constant::NaN).map_err(Error::Sink)?
                }
                Some(b'I') if self.opts.allow_nan && self.literal(b"Infinity") => {
                    self.pos += 8;
                    sink.constant(Constant::Infinity).map_err(Error::Sink)?
                }
                Some(b'-') if self.opts.allow_nan && self.literal(b"-Infinity") => {
                    self.pos += 9;
                    sink.constant(Constant::NegInfinity).map_err(Error::Sink)?
                }
                Some(b'-' | b'0'..=b'9') => {
                    let t = self.number()?;
                    let input = self.input;
                    // Wide input copies the literal to `num` (grows with the
                    // input, so fallibly); bytes are used in place.
                    if core::mem::size_of::<U>() > 1 && self.num.try_reserve(t.end - t.start).is_err() {
                        return Err(Self::err(ErrorCode::OutOfMemory, t.start).into());
                    }
                    let raw = U::ascii(&input[t.start..t.end], &mut self.num);
                    if t.is_float {
                        let lit = FloatLit { raw, mantissa: t.mant, exp10: t.exp10, negative: t.neg, exact: t.exact };
                        sink.float(&lit).map_err(Error::Sink)?
                    } else {
                        sink.integer(raw, t.small).map_err(Error::Sink)?
                    }
                }
                _ => return Err(Self::err(ErrorCode::ExpectingValue, at).into()),
            };

            // ---- attach the finished value to its parent(s) ----
            loop {
                match stack.last_mut() {
                    None => return Ok(value),
                    Some(Frame::Array(arr)) => {
                        sink.array_push(arr, value).map_err(Error::Sink)?;
                        self.skip_ws();
                        match self.peek() {
                            Some(b',') => {
                                let comma = self.pos;
                                self.pos += 1;
                                self.skip_ws();
                                if self.peek() == Some(b']') {
                                    let mut e = Self::err(ErrorCode::TrailingCommaArray, comma);
                                    e.alt_pos = self.pos;
                                    return Err(e.into());
                                }
                                continue 'value;
                            }
                            Some(b']') => {
                                self.pos += 1;
                                let Some(Frame::Array(arr)) = stack.pop() else { unreachable!() };
                                value = sink.end_array(arr).map_err(Error::Sink)?;
                            }
                            _ => return Err(Self::err(ErrorCode::ExpectingComma, self.pos).into()),
                        }
                    }
                    Some(Frame::Object(obj, slot)) => {
                        // The slot is always filled before its value is parsed.
                        let Some(k) = slot.take() else { unreachable!() };
                        sink.object_insert(obj, k, value).map_err(Error::Sink)?;
                        self.skip_ws();
                        match self.peek() {
                            Some(b',') => {
                                let comma = self.pos;
                                self.pos += 1;
                                self.skip_ws();
                                if self.peek() == Some(b'}') {
                                    let mut e = Self::err(ErrorCode::TrailingCommaObject, comma);
                                    e.alt_pos = self.pos;
                                    return Err(e.into());
                                }
                                let k = self.key(sink)?;
                                if let Some(Frame::Object(_, slot)) = stack.last_mut() {
                                    *slot = Some(k);
                                }
                                continue 'value;
                            }
                            Some(b'}') => {
                                self.pos += 1;
                                let Some(Frame::Object(obj, _)) = stack.pop() else { unreachable!() };
                                value = sink.end_object(obj).map_err(Error::Sink)?;
                            }
                            _ => return Err(Self::err(ErrorCode::ExpectingComma, self.pos).into()),
                        }
                    }
                }
            }
        }
    }
}

/// Validates `input` as UTF-8, also accepting UTF-8 encoded surrogates
/// (WTF-8 / Python's `surrogatepass`). Returns `Ok(false)` for plain UTF-8,
/// `Ok(true)` if surrogates were found, or the offset of the first invalid
/// byte.
pub fn validate_wtf8(input: &[u8]) -> Result<bool, usize> {
    match core::str::from_utf8(input) {
        Ok(_) => Ok(false),
        Err(e) => {
            let mut i = e.valid_up_to();
            let n = input.len();
            let mut saw_surrogate = false;
            while i < n {
                let b = input[i];
                if b < 0x80 {
                    i += 1;
                    continue;
                }
                let (len, min) = match b {
                    0xC2..=0xDF => (2, 0x80),
                    0xE0..=0xEF => (3, 0x800),
                    0xF0..=0xF4 => (4, 0x10000),
                    _ => return Err(i),
                };
                if i + len > n {
                    return Err(i);
                }
                let mut cp = (b as u32) & (0x7F >> len);
                for k in 1..len {
                    let c = input[i + k];
                    if c & 0xC0 != 0x80 {
                        return Err(i);
                    }
                    cp = (cp << 6) | (c & 0x3F) as u32;
                }
                if cp < min || cp > 0x10FFFF {
                    return Err(i);
                }
                if (0xD800..0xE000).contains(&cp) {
                    saw_surrogate = true;
                }
                i += len;
            }
            if saw_surrogate { Ok(true) } else { Err(e.valid_up_to()) }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::digit_run;

    #[test]
    fn digit_run_swar() {
        for s in ["00000000", "12345678", "99999999", "10000000", "00000001", "65613616"] {
            assert_eq!(digit_run(s.as_bytes(), 0), Some((s.parse().unwrap(), 8)), "{s}");
        }
        assert_eq!(digit_run(b"1234567", 0), None); // fewer than 8 bytes
        for s in ["x1234567", "/2345678", ":2345678", "~1234567"] {
            assert_eq!(digit_run(s.as_bytes(), 0), Some((0, 0)), "{s}");
        }
        assert_eq!(digit_run(b"0012345,", 0), Some((12345, 7)));
        assert_eq!(digit_run(b"12345.78", 0), Some((12345, 5)));
        assert_eq!(digit_run(b"9]\xff\xff\xff\xff\xff\xff", 0), Some((9, 1)));
        // Every count, every byte value right after the digits, any bytes
        // after that.
        let mut state = 0x0123_4567_89AB_CDEFu64;
        for _ in 0..if cfg!(miri) { 200 } else { 200_000 } {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let k = (state % 9) as usize;
            let mut w = state.to_le_bytes();
            for (j, b) in w.iter_mut().enumerate().take(k) {
                *b = b'0' + ((state >> (8 + 4 * j)) % 10) as u8;
            }
            if k < 8 && w[k].is_ascii_digit() {
                w[k] = b'.';
            }
            let expect = w[..k].iter().fold(0u64, |v, d| v * 10 + u64::from(d - b'0'));
            assert_eq!(digit_run(&w, 0), Some((expect, k)), "{w:?}");
        }
    }

    #[test]
    fn skip_spaces_matches_naive() {
        for len in 0..40 {
            for first_other in 0..=len {
                let mut v = vec![b' '; len];
                if first_other < len {
                    v[first_other] = b'x';
                }
                for start in 0..=len {
                    let naive = v[start..].iter().position(|&b| b != b' ').map_or(len, |p| p + start);
                    assert_eq!(<u8 as super::Unit>::skip_spaces(&v, start), naive);
                    let wide: Vec<u16> = v.iter().map(|&b| b as u16).collect();
                    assert_eq!(<u16 as super::Unit>::skip_spaces(&wide, start), naive);
                }
            }
        }
    }
}
