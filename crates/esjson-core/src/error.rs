//! Error codes shared by the parser, the C ABI and the Python binding.
//!
//! The numeric values are part of the C ABI (`esjson_status` in
//! `esjson.h`) and of the private protocol with the Python binding, so they
//! must never be renumbered.

use core::fmt;

/// Why a document was rejected.
///
/// The messages of the syntax errors are identical to the ones produced by
/// CPython's `json` module, so that the Python binding can raise
/// `json.JSONDecodeError` instances that are indistinguishable from stdlib's.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u32)]
#[non_exhaustive]
pub enum ErrorCode {
    /// A value (object, array, string, number, literal) was expected.
    ExpectingValue = 1,
    /// An object key (a string) was expected.
    ExpectingPropertyName = 2,
    /// The `:` between a key and its value is missing.
    ExpectingColon = 3,
    /// A `,` (or the closing bracket) is missing.
    ExpectingComma = 4,
    /// `{"a": 1,}`
    TrailingCommaObject = 5,
    /// `[1,]`
    TrailingCommaArray = 6,
    /// The input ended inside a string.
    UnterminatedString = 7,
    /// An unescaped control character (U+0000..U+001F) inside a string.
    InvalidControlChar = 8,
    /// A backslash followed by an unknown escape character.
    InvalidEscape = 9,
    /// A malformed `\uXXXX` escape.
    InvalidUnicodeEscape = 10,
    /// Non-whitespace data after the document.
    ExtraData = 11,
    /// The nesting depth limit was exceeded.
    DepthLimit = 12,
    /// The input is not valid UTF-8.
    InvalidUtf8 = 13,
    /// A `\uXXXX` escape produced an unpaired UTF-16 surrogate and the
    /// caller asked for strict Unicode.
    LoneSurrogate = 14,
    /// An object contains the same key twice and the caller asked for
    /// duplicates to be rejected.
    DuplicateKey = 15,
    /// The input exceeds the configured (or the implementation) size limit.
    InputTooLarge = 16,
    /// An integer literal has more digits than the configured limit.
    NumberTooLong = 17,
    /// A buffer that grows with the input could not be allocated.
    OutOfMemory = 18,
}

impl ErrorCode {
    /// Human readable message (stdlib `json` wording where one exists).
    pub const fn message(self) -> &'static str {
        match self {
            ErrorCode::ExpectingValue => "Expecting value",
            ErrorCode::ExpectingPropertyName => "Expecting property name enclosed in double quotes",
            ErrorCode::ExpectingColon => "Expecting ':' delimiter",
            ErrorCode::ExpectingComma => "Expecting ',' delimiter",
            ErrorCode::TrailingCommaObject => "Illegal trailing comma before end of object",
            ErrorCode::TrailingCommaArray => "Illegal trailing comma before end of array",
            ErrorCode::UnterminatedString => "Unterminated string starting at",
            ErrorCode::InvalidControlChar => "Invalid control character at",
            ErrorCode::InvalidEscape => "Invalid \\escape",
            ErrorCode::InvalidUnicodeEscape => "Invalid \\uXXXX escape",
            ErrorCode::ExtraData => "Extra data",
            ErrorCode::DepthLimit => "Maximum nesting depth exceeded",
            ErrorCode::InvalidUtf8 => "Invalid UTF-8",
            ErrorCode::LoneSurrogate => "Unpaired UTF-16 surrogate in \\u escape",
            ErrorCode::DuplicateKey => "Duplicate object key",
            ErrorCode::InputTooLarge => "Input too large",
            ErrorCode::NumberTooLong => "Integer literal too long",
            ErrorCode::OutOfMemory => "Out of memory",
        }
    }

    /// The raw ABI value.
    pub const fn as_u32(self) -> u32 {
        self as u32
    }
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message())
    }
}

/// A rejected document: what went wrong and where.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParseError {
    /// What went wrong.
    pub code: ErrorCode,
    /// Byte offset into the input at which the error is reported (the same
    /// place stdlib `json` reports, but counted in bytes, not characters).
    pub pos: usize,
    /// Secondary position. For trailing-comma errors this is the position of
    /// the closing bracket, which is where Python < 3.13 reported the error.
    pub alt_pos: usize,
}

impl ParseError {
    /// Creates an error at `pos`.
    pub const fn new(code: ErrorCode, pos: usize) -> Self {
        ParseError { code, pos, alt_pos: pos }
    }
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} (byte {})", self.code.message(), self.pos)
    }
}

impl std::error::Error for ParseError {}

/// Error returned by [`crate::parse::parse`]: either the document was
/// rejected, or the sink (the code building values) failed.
#[derive(Debug)]
pub enum Error<E> {
    /// The document is not acceptable JSON.
    Parse(ParseError),
    /// The sink reported an error (for the Python binding: an exception is
    /// set).
    Sink(E),
}

impl<E> From<ParseError> for Error<E> {
    fn from(e: ParseError) -> Self {
        Error::Parse(e)
    }
}

/// Counts the characters (Unicode scalar values, or WTF-8 code points) in
/// `bytes`. Used to convert byte offsets into the character offsets that
/// Python reports.
pub fn count_chars(bytes: &[u8]) -> usize {
    bytes.iter().filter(|&&b| (b & 0xC0) != 0x80).count()
}
