//! # esjson-core
//!
//! The memory-safe core of esjson: a JSON parser, serializer primitives, a
//! compact DOM and a streaming writer.
//!
//! * `#![forbid(unsafe_code)]`: every memory access is bounds checked by the
//!   compiler; there is no `unsafe` anywhere in this crate.
//! * No dependencies (only `core`/`alloc`/`std`).
//! * Iterative parsing and serialization with explicit depth limits, so
//!   adversarial nesting cannot exhaust the native stack.
//! * Grammar and error reporting compatible with CPython's `json` module.
//!
//! The C ABI and the Python bridge live in the `esjson-capi` crate.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod buf;
pub mod dom;
pub mod error;
pub mod escape;
pub mod format;
pub mod number;
pub mod parse;
mod pow10;
mod pow5;
pub mod scan;
pub mod utf8;
pub mod writer;

pub use buf::Buf;
pub use dom::{Document, DomOptions, Kind, Node, NodeId, WriteError, WriteOptions};
pub use error::{Error, ErrorCode, ParseError};
pub use format::Layout;
pub use parse::{Constant, ParseOptions, Sink, parse, parse_prefix};
pub use writer::Writer;

// The README's example is compiled and run as a doctest.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;

/// Library version.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
