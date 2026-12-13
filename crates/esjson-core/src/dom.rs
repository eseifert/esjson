//! A compact, immutable document tree for the C API.
//!
//! All nodes live in one `Vec` and are addressed by index (`NodeId`), so a
//! handle can never dangle: an out-of-range id is detected and reported as
//! "invalid", never dereferenced. The members of an array or object are
//! stored contiguously, so indexed access is O(1).

use std::collections::HashSet;

use crate::error::{Error, ErrorCode, ParseError};
use crate::escape;
use crate::format::Layout;
use crate::number;
use crate::parse::{self, Constant, ParseOptions, Sink, Str};

/// Index of a node inside a [`Document`].
pub type NodeId = usize;

/// The largest input the DOM parser accepts (offsets are stored as `u32`).
pub const MAX_INPUT: usize = (u32::MAX / 2) as usize;

/// Node payload.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Node {
    /// `null`
    Null,
    /// `true` / `false`
    Bool(bool),
    /// An integer that fits in `i64`.
    Int(i64),
    /// An integer that does not fit in `i64`; the decimal text is stored.
    #[allow(missing_docs)]
    BigInt { off: u32, len: u32 },
    /// A number with fraction/exponent, or a `NaN`/`Infinity` constant.
    Float(f64),
    /// A string (UTF-8, NUL terminated in the arena; `len` excludes the NUL).
    #[allow(missing_docs)]
    Str { off: u32, len: u32 },
    /// `len` element nodes starting at `first`.
    #[allow(missing_docs)]
    Array { first: u32, len: u32 },
    /// `len` (key, value) node pairs starting at `first`; keys are `Str`.
    #[allow(missing_docs)]
    Object { first: u32, len: u32 },
}

/// Value type, as exposed through the C API.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Kind {
    /// Not a valid node.
    Invalid = 0,
    /// `null`
    Null = 1,
    /// `true`/`false`
    Bool = 2,
    /// Integer (see `Node::Int` / `Node::BigInt`)
    Int = 3,
    /// Floating point
    Float = 4,
    /// String
    String = 5,
    /// Array
    Array = 6,
    /// Object
    Object = 7,
}

/// DOM parse options (a superset of [`ParseOptions`]).
#[derive(Clone, Copy, Debug)]
pub struct DomOptions {
    /// Grammar options.
    pub parse: ParseOptions,
    /// Reject objects with duplicate keys (stdlib keeps the last one).
    pub reject_duplicate_keys: bool,
    /// Accept lone surrogates from `\uD800` style escapes (stored as WTF-8,
    /// which is *not* valid UTF-8). Off by default: such strings are
    /// rejected with `ErrorCode::LoneSurrogate`.
    pub allow_lone_surrogates: bool,
    /// Maximum number of digits accepted in an integer literal (0 = no
    /// limit). Defaults to 4300, CPython's `int_max_str_digits` default.
    pub max_int_digits: usize,
}

impl Default for DomOptions {
    fn default() -> Self {
        DomOptions {
            parse: ParseOptions { allow_nan: false, ..ParseOptions::default() },
            reject_duplicate_keys: false,
            allow_lone_surrogates: false,
            max_int_digits: 4300,
        }
    }
}

/// A parsed JSON document.
#[derive(Debug, Clone)]
pub struct Document {
    nodes: Vec<Node>,
    arena: Vec<u8>,
    root: NodeId,
}

struct DomSink<'o> {
    nodes: Vec<Node>,
    arena: Vec<u8>,
    pending: Vec<Node>,
    opts: &'o DomOptions,
}

/// The error for a buffer that cannot grow: the document's buffers grow
/// with the input, so they grow fallibly instead of aborting the process.
fn out_of_memory() -> ParseError {
    ParseError::new(ErrorCode::OutOfMemory, 0)
}

impl DomSink<'_> {
    fn store(&mut self, s: &[u8]) -> Result<(u32, u32), ParseError> {
        let off = u32::try_from(self.arena.len()).map_err(|_| ParseError::new(ErrorCode::InputTooLarge, 0))?;
        let len = u32::try_from(s.len()).map_err(|_| ParseError::new(ErrorCode::InputTooLarge, 0))?;
        self.arena.try_reserve(s.len() + 1).map_err(|_| out_of_memory())?;
        self.arena.extend_from_slice(s);
        self.arena.push(0);
        Ok((off, len))
    }

    fn check_str(&self, s: &[u8], wtf8: bool, pos: usize) -> Result<(), ParseError> {
        if wtf8 && !self.opts.allow_lone_surrogates && core::str::from_utf8(s).is_err() {
            return Err(ParseError::new(ErrorCode::LoneSurrogate, pos));
        }
        Ok(())
    }

    fn flush(&mut self, start: usize) -> Result<(u32, u32), ParseError> {
        let first = u32::try_from(self.nodes.len()).map_err(|_| ParseError::new(ErrorCode::InputTooLarge, 0))?;
        let count = self.pending.len() - start;
        self.nodes.try_reserve(count).map_err(|_| out_of_memory())?;
        self.nodes.extend(self.pending.drain(start..));
        Ok((first, count as u32))
    }
}

fn units_to_utf8<T: Copy + Into<u32>>(units: &[T]) -> (std::borrow::Cow<'static, [u8]>, bool) {
    let mut out = Vec::new();
    let surrogates = crate::utf8::encode(&mut out, units);
    (std::borrow::Cow::Owned(out), surrogates)
}

impl Sink for DomSink<'_> {
    type Value = Node;
    type Array = usize;
    type Object = (usize, Option<HashSet<Vec<u8>>>);
    type Key = (Node, usize);
    type Error = ParseError;

    fn null(&mut self) -> Result<Node, ParseError> {
        Ok(Node::Null)
    }
    fn boolean(&mut self, v: bool) -> Result<Node, ParseError> {
        Ok(Node::Bool(v))
    }
    fn integer(&mut self, raw: &[u8], value: Option<i64>) -> Result<Node, ParseError> {
        if let Some(v) = value {
            return Ok(Node::Int(v));
        }
        // 19+ digits: may still fit in i64.
        if let Ok(v) = core::str::from_utf8(raw).unwrap_or("x").parse::<i64>() {
            return Ok(Node::Int(v));
        }
        let digits = raw.len() - usize::from(raw.first() == Some(&b'-'));
        if self.opts.max_int_digits != 0 && digits > self.opts.max_int_digits {
            return Err(ParseError::new(ErrorCode::NumberTooLong, 0));
        }
        let (off, len) = self.store(raw)?;
        Ok(Node::BigInt { off, len })
    }
    fn float(&mut self, lit: &parse::FloatLit<'_>) -> Result<Node, ParseError> {
        Ok(Node::Float(lit.value()))
    }
    fn constant(&mut self, c: Constant) -> Result<Node, ParseError> {
        Ok(Node::Float(c.value()))
    }
    fn string(&mut self, s: Str<'_>, pos: usize) -> Result<Node, ParseError> {
        let (bytes, wtf8) = match s {
            Str::Utf8 { bytes, wtf8 } => (std::borrow::Cow::Borrowed(bytes), wtf8),
            // Code-unit input (not produced by Document::parse, which reads
            // UTF-8): store it as UTF-8 like everything else.
            Str::Latin1(u) => units_to_utf8(u),
            Str::Ucs2(u) => units_to_utf8(u),
            Str::Ucs4(u) => units_to_utf8(u),
        };
        self.check_str(&bytes, wtf8, pos)?;
        let (off, len) = self.store(&bytes)?;
        Ok(Node::Str { off, len })
    }
    fn key(&mut self, s: Str<'_>, pos: usize) -> Result<(Node, usize), ParseError> {
        Ok((self.string(s, pos)?, pos))
    }
    fn begin_array(&mut self) -> Result<usize, ParseError> {
        Ok(self.pending.len())
    }
    fn array_push(&mut self, _a: &mut usize, v: Node) -> Result<(), ParseError> {
        self.pending.try_reserve(1).map_err(|_| out_of_memory())?;
        self.pending.push(v);
        Ok(())
    }
    fn end_array(&mut self, start: usize) -> Result<Node, ParseError> {
        let (first, len) = self.flush(start)?;
        Ok(Node::Array { first, len })
    }
    fn begin_object(&mut self) -> Result<Self::Object, ParseError> {
        let seen = if self.opts.reject_duplicate_keys { Some(HashSet::new()) } else { None };
        Ok((self.pending.len(), seen))
    }
    fn object_insert(&mut self, o: &mut Self::Object, k: (Node, usize), v: Node) -> Result<(), ParseError> {
        if let (Some(seen), Node::Str { off, len }) = (&mut o.1, k.0) {
            // std's HashSet uses randomly keyed SipHash: no hash flooding.
            let key = &self.arena[off as usize..(off + len) as usize];
            let mut bytes = Vec::new();
            bytes.try_reserve_exact(key.len()).map_err(|_| out_of_memory())?;
            bytes.extend_from_slice(key);
            seen.try_reserve(1).map_err(|_| out_of_memory())?;
            if !seen.insert(bytes) {
                return Err(ParseError::new(ErrorCode::DuplicateKey, k.1));
            }
        }
        self.pending.try_reserve(2).map_err(|_| out_of_memory())?;
        self.pending.push(k.0);
        self.pending.push(v);
        Ok(())
    }
    fn end_object(&mut self, o: Self::Object) -> Result<Node, ParseError> {
        let (first, n) = self.flush(o.0)?;
        Ok(Node::Object { first, len: n / 2 })
    }
}

impl Document {
    /// Parses `input` (which must be valid UTF-8 — it is validated) into a
    /// document.
    pub fn parse(input: &[u8], opts: &DomOptions) -> Result<Document, ParseError> {
        if input.len() > MAX_INPUT {
            return Err(ParseError::new(ErrorCode::InputTooLarge, 0));
        }
        if let Err(e) = core::str::from_utf8(input) {
            return Err(ParseError::new(ErrorCode::InvalidUtf8, e.valid_up_to()));
        }
        let mut popts = opts.parse;
        popts.input_is_wtf8 = false;
        let mut sink = DomSink { nodes: Vec::new(), arena: Vec::new(), pending: Vec::new(), opts };
        let root = match parse::parse(input, &popts, &mut sink) {
            Ok(v) => v,
            Err(Error::Parse(e)) | Err(Error::Sink(e)) => return Err(e),
        };
        sink.nodes.try_reserve(1).map_err(|_| out_of_memory())?;
        sink.nodes.push(root);
        let root = sink.nodes.len() - 1;
        sink.nodes.shrink_to_fit();
        sink.arena.shrink_to_fit();
        Ok(Document { nodes: sink.nodes, arena: sink.arena, root })
    }

    /// The root node.
    pub fn root(&self) -> NodeId {
        self.root
    }

    /// The node with id `id`, if valid.
    pub fn node(&self, id: NodeId) -> Option<&Node> {
        self.nodes.get(id)
    }

    /// The kind of node `id` (`Kind::Invalid` for a bad id).
    pub fn kind(&self, id: NodeId) -> Kind {
        match self.nodes.get(id) {
            None => Kind::Invalid,
            Some(Node::Null) => Kind::Null,
            Some(Node::Bool(_)) => Kind::Bool,
            Some(Node::Int(_) | Node::BigInt { .. }) => Kind::Int,
            Some(Node::Float(_)) => Kind::Float,
            Some(Node::Str { .. }) => Kind::String,
            Some(Node::Array { .. }) => Kind::Array,
            Some(Node::Object { .. }) => Kind::Object,
        }
    }

    fn bytes(&self, off: u32, len: u32) -> &[u8] {
        // Offsets were produced by `store`, so this is in bounds; `get`
        // keeps it panic-free regardless.
        self.arena.get(off as usize..off as usize + len as usize).unwrap_or(&[])
    }

    /// String contents (without the NUL terminator), or the decimal text of
    /// a big integer.
    pub fn str_bytes(&self, id: NodeId) -> Option<&[u8]> {
        match self.nodes.get(id)? {
            Node::Str { off, len } | Node::BigInt { off, len } => Some(self.bytes(*off, *len)),
            _ => None,
        }
    }

    /// Like `str_bytes` but including the trailing NUL (for C callers).
    pub fn str_bytes_with_nul(&self, id: NodeId) -> Option<&[u8]> {
        match self.nodes.get(id)? {
            Node::Str { off, len } | Node::BigInt { off, len } => {
                self.arena.get(*off as usize..*off as usize + *len as usize + 1)
            }
            _ => None,
        }
    }

    /// Number of elements (array) or members (object).
    pub fn len(&self, id: NodeId) -> Option<usize> {
        match self.nodes.get(id)? {
            Node::Array { len, .. } | Node::Object { len, .. } => Some(*len as usize),
            _ => None,
        }
    }

    /// True if the node is an empty array/object (or not a container).
    pub fn is_empty(&self, id: NodeId) -> bool {
        self.len(id).unwrap_or(0) == 0
    }

    /// Element `i` of an array.
    pub fn array_get(&self, id: NodeId, i: usize) -> Option<NodeId> {
        match self.nodes.get(id)? {
            Node::Array { first, len } if i < *len as usize => Some(*first as usize + i),
            _ => None,
        }
    }

    /// Key node and value node of member `i` of an object.
    pub fn object_entry(&self, id: NodeId, i: usize) -> Option<(NodeId, NodeId)> {
        match self.nodes.get(id)? {
            Node::Object { first, len } if i < *len as usize => {
                let k = *first as usize + 2 * i;
                Some((k, k + 1))
            }
            _ => None,
        }
    }

    /// Value of the *last* member with key `key` (stdlib semantics for
    /// duplicates).
    pub fn object_find(&self, id: NodeId, key: &[u8]) -> Option<NodeId> {
        let n = self.len(id)?;
        (0..n).rev().find_map(|i| {
            let (k, v) = self.object_entry(id, i)?;
            (self.str_bytes(k)? == key).then_some(v)
        })
    }

    /// Serializes node `id`.
    pub fn serialize(&self, id: NodeId, layout: &Layout<'_>, opts: &WriteOptions) -> Result<Vec<u8>, WriteError> {
        let mut out = Vec::new();
        self.write(&mut out, id, layout, opts)?;
        Ok(out)
    }

    /// Serializes node `id`, appending to `out`. Iterative: works for any
    /// depth the parser accepted. Every buffer grows fallibly: running out of
    /// memory is reported as [`WriteError::OutOfMemory`].
    pub fn write(
        &self,
        out: &mut Vec<u8>,
        id: NodeId,
        layout: &Layout<'_>,
        opts: &WriteOptions,
    ) -> Result<(), WriteError> {
        // (container id, next member index, member order for sorted objects)
        struct Frame {
            id: NodeId,
            next: usize,
            order: Option<Vec<usize>>,
        }
        // Room for `n` more bytes of output before each write.
        let room = |out: &mut Vec<u8>, n: usize| out.try_reserve(n).map_err(|_| WriteError::OutOfMemory);
        let mut stack: Vec<Frame> = Vec::new();
        let mut pending = Some(id);
        loop {
            if let Some(cur) = pending.take() {
                let node = *self.nodes.get(cur).ok_or(WriteError::InvalidNode)?;
                room(
                    out,
                    match node {
                        Node::BigInt { len, .. } => len as usize,
                        Node::Str { .. } => 0,       // makes its own room
                        _ => number::MAX_NUMBER_LEN, // literals, numbers, brackets
                    },
                )?;
                match node {
                    Node::Null => out.extend_from_slice(b"null"),
                    Node::Bool(true) => out.extend_from_slice(b"true"),
                    Node::Bool(false) => out.extend_from_slice(b"false"),
                    Node::Int(v) => number::write_i64(out, v),
                    Node::BigInt { off, len } => out.extend_from_slice(self.bytes(off, len)),
                    Node::Float(v) => {
                        if !v.is_finite() && !opts.allow_nan {
                            return Err(WriteError::NonFinite);
                        }
                        number::write_f64_repr(out, v)
                    }
                    Node::Str { off, len } => {
                        escape::try_write_str_utf8(out, self.bytes(off, len), opts.ascii_only, room)?
                    }
                    Node::Array { len: 0, .. } => out.extend_from_slice(b"[]"),
                    Node::Object { len: 0, .. } => out.extend_from_slice(b"{}"),
                    Node::Array { .. } | Node::Object { .. } => {
                        if stack.len() >= opts.max_depth {
                            return Err(WriteError::DepthLimit);
                        }
                        let is_obj = matches!(node, Node::Object { .. });
                        out.push(if is_obj { b'{' } else { b'[' });
                        let order = if is_obj && opts.sort_keys {
                            let n = self.len(cur).unwrap_or(0);
                            let mut idx: Vec<usize> = Vec::new();
                            idx.try_reserve_exact(n).map_err(|_| WriteError::OutOfMemory)?;
                            idx.extend(0..n);
                            // Byte order of UTF-8 == code point order == Python's str order.
                            idx.sort_by(|&a, &b| {
                                let ka = self.object_entry(cur, a).and_then(|(k, _)| self.str_bytes(k));
                                let kb = self.object_entry(cur, b).and_then(|(k, _)| self.str_bytes(k));
                                ka.cmp(&kb)
                            });
                            Some(idx)
                        } else {
                            None
                        };
                        stack.try_reserve(1).map_err(|_| WriteError::OutOfMemory)?;
                        stack.push(Frame { id: cur, next: 0, order });
                    }
                }
            }
            let depth = stack.len();
            let Some(top) = stack.last_mut() else {
                return Ok(());
            };
            let n = self.len(top.id).unwrap_or(0);
            if top.next < n {
                let i = top.order.as_ref().map_or(top.next, |o| o[top.next]);
                let key = match self.object_entry(top.id, i) {
                    Some((k, _)) => Some(self.str_bytes(k).ok_or(WriteError::InvalidNode)?),
                    None => None,
                };
                room(out, layout.item_separator_len(depth))?;
                if top.next == 0 {
                    layout.newline(out, depth);
                } else {
                    layout.item_separator(out, depth);
                }
                top.next += 1;
                match (self.object_entry(top.id, i), key) {
                    (Some((_, v)), Some(kb)) => {
                        escape::try_write_str_utf8(out, kb, opts.ascii_only, room)?;
                        room(out, layout.key_sep.len())?;
                        out.extend_from_slice(layout.key_sep);
                        pending = Some(v);
                    }
                    (Some(_), None) => return Err(WriteError::InvalidNode),
                    (None, _) => pending = Some(self.array_get(top.id, i).ok_or(WriteError::InvalidNode)?),
                }
            } else {
                let is_obj = matches!(self.nodes.get(top.id), Some(Node::Object { .. }));
                room(out, layout.newline_len(depth - 1).saturating_add(1))?;
                stack.pop();
                layout.newline(out, depth - 1);
                out.push(if is_obj { b'}' } else { b']' });
            }
        }
    }
}

/// Serializer options shared by the DOM writer and the streaming writer.
#[derive(Clone, Copy, Debug)]
pub struct WriteOptions {
    /// Escape all non-ASCII characters (stdlib `ensure_ascii`).
    pub ascii_only: bool,
    /// Write `NaN`/`Infinity` instead of failing (stdlib `allow_nan`).
    pub allow_nan: bool,
    /// Sort object members by key.
    pub sort_keys: bool,
    /// Maximum nesting depth.
    pub max_depth: usize,
}

impl Default for WriteOptions {
    fn default() -> Self {
        WriteOptions { ascii_only: false, allow_nan: false, sort_keys: false, max_depth: parse::DEFAULT_MAX_DEPTH }
    }
}

/// Serialization failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum WriteError {
    /// A node id is invalid.
    InvalidNode,
    /// A NaN/Infinity value and `allow_nan` is off.
    NonFinite,
    /// Nesting deeper than `max_depth`.
    DepthLimit,
    /// The streaming writer was used out of order (e.g. a value where a key
    /// is required, or `end_array` inside an object).
    InvalidState,
    /// A string or key is not valid UTF-8.
    InvalidUtf8,
    /// The output (or a work buffer) could not grow.
    OutOfMemory,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roundtrip(s: &str, layout: &Layout<'_>, wo: &WriteOptions) -> String {
        let d = Document::parse(s.as_bytes(), &DomOptions::default()).unwrap();
        String::from_utf8(d.serialize(d.root(), layout, wo).unwrap()).unwrap()
    }

    #[test]
    fn basic() {
        let wo = WriteOptions::default();
        assert_eq!(
            roundtrip(r#" {"a": [1, 2.5, "x\n", null, true, {}], "b": []} "#, &Layout::default(), &wo),
            r#"{"a": [1, 2.5, "x\n", null, true, {}], "b": []}"#
        );
        let ind = Layout { indent: Some(b"  "), item_sep: b",", key_sep: b": " };
        assert_eq!(
            roundtrip(r#"{"a":[1,{"b":2}],"c":{}}"#, &ind, &wo),
            "{\n  \"a\": [\n    1,\n    {\n      \"b\": 2\n    }\n  ],\n  \"c\": {}\n}"
        );
        let sorted = WriteOptions { sort_keys: true, ..wo };
        assert_eq!(
            roundtrip(r#"{"b":1,"a":2,"é":3,"Z":4}"#, &Layout::COMPACT, &sorted),
            r#"{"Z":4,"a":2,"b":1,"é":3}"#
        );
        assert_eq!(
            roundtrip("123456789012345678901234567890", &Layout::COMPACT, &wo),
            "123456789012345678901234567890"
        );
    }

    #[test]
    fn access() {
        let d = Document::parse(br#"{"a": 1, "b": [true, "s"], "a": 2}"#, &DomOptions::default()).unwrap();
        let r = d.root();
        assert_eq!(d.kind(r), Kind::Object);
        assert_eq!(d.len(r), Some(3));
        let a = d.object_find(r, b"a").unwrap();
        assert_eq!(d.node(a), Some(&Node::Int(2)));
        let b = d.object_find(r, b"b").unwrap();
        assert_eq!(d.kind(d.array_get(b, 1).unwrap()), Kind::String);
        assert_eq!(d.array_get(b, 2), None);
        assert_eq!(d.kind(999_999), Kind::Invalid);
    }

    #[test]
    fn strictness() {
        let mut o = DomOptions::default();
        assert_eq!(Document::parse(b"NaN", &o).unwrap_err().code, ErrorCode::ExpectingValue);
        assert_eq!(Document::parse(br#""\ud800""#, &o).unwrap_err().code, ErrorCode::LoneSurrogate);
        assert_eq!(Document::parse(b"\"\xff\"", &o).unwrap_err().code, ErrorCode::InvalidUtf8);
        o.reject_duplicate_keys = true;
        let e = Document::parse(br#"{"a":1, "a":2}"#, &o).unwrap_err();
        assert_eq!((e.code, e.pos), (ErrorCode::DuplicateKey, 8));
        let deep = "[".repeat(2000) + &"]".repeat(2000);
        assert_eq!(Document::parse(deep.as_bytes(), &o).unwrap_err().code, ErrorCode::DepthLimit);
    }
}
