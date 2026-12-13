//! A streaming JSON writer that can only produce well-formed JSON.
//!
//! Every call is checked against a state machine; calls in the wrong order
//! (a value where a key is required, a mismatched `end_*`, a second root
//! value, ...) are rejected with [`WriteError::InvalidState`] and leave the
//! writer unchanged.
//!
//! The output grows fallibly: before changing anything, each call reserves
//! an upper bound of what it writes, so running out of memory is reported
//! as [`WriteError::OutOfMemory`] (the writer stays unchanged and usable)
//! instead of aborting the process.

use crate::dom::{WriteError, WriteOptions};
use crate::escape;
use crate::format::Layout;
use crate::number;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ctx {
    Array {
        first: bool,
    },
    /// Inside an object; `want_key` is true when the next call must be `key`.
    Object {
        first: bool,
        want_key: bool,
    },
}

/// Streaming writer. See the module documentation.
#[derive(Debug)]
pub struct Writer {
    out: Vec<u8>,
    stack: Vec<Ctx>,
    done: bool,
    opts: WriteOptions,
    indent: Option<Vec<u8>>,
    item_sep: Vec<u8>,
    key_sep: Vec<u8>,
}

/// Room for `n` more bytes in `out`, made fallibly.
fn grow(out: &mut Vec<u8>, n: usize) -> Result<(), WriteError> {
    out.try_reserve(n).map_err(|_| WriteError::OutOfMemory)
}

/// A copy of `s`, allocated fallibly.
fn try_copy(s: &[u8]) -> Result<Vec<u8>, WriteError> {
    let mut v = Vec::new();
    v.try_reserve_exact(s.len()).map_err(|_| WriteError::OutOfMemory)?;
    v.extend_from_slice(s);
    Ok(v)
}

impl Writer {
    /// Creates a writer. `indent`/separators follow `json.dumps` semantics.
    pub fn new(opts: WriteOptions, indent: Option<&[u8]>, item_sep: &[u8], key_sep: &[u8]) -> Writer {
        Writer {
            out: Vec::new(),
            stack: Vec::new(),
            done: false,
            opts,
            indent: indent.map(<[u8]>::to_vec),
            item_sep: item_sep.to_vec(),
            key_sep: key_sep.to_vec(),
        }
    }

    /// [`Self::new`], but copying the indentation and separators fallibly.
    pub fn try_new(
        opts: WriteOptions,
        indent: Option<&[u8]>,
        item_sep: &[u8],
        key_sep: &[u8],
    ) -> Result<Writer, WriteError> {
        Ok(Writer {
            out: Vec::new(),
            stack: Vec::new(),
            done: false,
            opts,
            indent: indent.map(try_copy).transpose()?,
            item_sep: try_copy(item_sep)?,
            key_sep: try_copy(key_sep)?,
        })
    }

    fn layout(&self) -> Layout<'_> {
        Layout { indent: self.indent.as_deref(), item_sep: &self.item_sep, key_sep: &self.key_sep }
    }

    /// Makes room for `n` more bytes of output (fallibly).
    fn room(&mut self, n: usize) -> Result<(), WriteError> {
        grow(&mut self.out, n)
    }

    /// Runs `f`; if it fails, restores the output and the state of the
    /// innermost context (for writes that cannot reserve everything first:
    /// long strings are written piece by piece).
    fn transaction(&mut self, f: impl FnOnce(&mut Self) -> Result<(), WriteError>) -> Result<(), WriteError> {
        let (len, top, done) = (self.out.len(), self.stack.last().copied(), self.done);
        let r = f(self);
        if r.is_err() {
            self.out.truncate(len);
            if let (Some(t), Some(slot)) = (top, self.stack.last_mut()) {
                *slot = t;
            }
            self.done = done;
        }
        r
    }

    /// Makes room for one more context on the stack (fallibly).
    fn stack_room(&mut self) -> Result<(), WriteError> {
        self.stack.try_reserve(1).map_err(|_| WriteError::OutOfMemory)
    }

    /// The most bytes [`Self::before_value`] writes now.
    fn before_value_len(&self) -> usize {
        match self.stack.last() {
            Some(Ctx::Array { .. }) => self.layout().item_separator_len(self.stack.len()),
            _ => 0,
        }
    }

    /// Checks that a value may be written now and writes the separator that
    /// precedes it.
    fn before_value(&mut self) -> Result<(), WriteError> {
        let depth = self.stack.len();
        match self.stack.last().copied() {
            None if self.done => Err(WriteError::InvalidState),
            None => Ok(()),
            Some(Ctx::Object { want_key: true, .. }) => Err(WriteError::InvalidState),
            Some(Ctx::Object { first, want_key: false }) => {
                if let Some(top) = self.stack.last_mut() {
                    *top = Ctx::Object { first, want_key: true };
                }
                Ok(())
            }
            Some(Ctx::Array { first }) => {
                let mut out = core::mem::take(&mut self.out);
                if first {
                    self.layout().newline(&mut out, depth);
                } else {
                    self.layout().item_separator(&mut out, depth);
                }
                self.out = out;
                if let Some(top) = self.stack.last_mut() {
                    *top = Ctx::Array { first: false };
                }
                Ok(())
            }
        }
    }

    fn after_value(&mut self) {
        if self.stack.is_empty() {
            self.done = true;
        }
    }

    /// Writes a value of at most `len` bytes.
    fn scalar(&mut self, len: usize, f: impl FnOnce(&mut Vec<u8>)) -> Result<(), WriteError> {
        self.room(self.before_value_len().saturating_add(len))?;
        self.before_value()?;
        f(&mut self.out);
        self.after_value();
        Ok(())
    }

    /// `null`
    pub fn null(&mut self) -> Result<(), WriteError> {
        self.scalar(4, |o| o.extend_from_slice(b"null"))
    }
    /// `true`/`false`
    pub fn boolean(&mut self, v: bool) -> Result<(), WriteError> {
        self.scalar(5, |o| o.extend_from_slice(if v { b"true" } else { b"false" }))
    }
    /// A signed integer.
    pub fn int(&mut self, v: i64) -> Result<(), WriteError> {
        self.scalar(number::MAX_NUMBER_LEN, |o| number::write_i64(o, v))
    }
    /// An unsigned integer.
    pub fn uint(&mut self, v: u64) -> Result<(), WriteError> {
        self.scalar(number::MAX_NUMBER_LEN, |o| number::write_u64(o, v))
    }
    /// A float (shortest round-trip representation).
    pub fn float(&mut self, v: f64) -> Result<(), WriteError> {
        if !v.is_finite() && !self.opts.allow_nan {
            return Err(WriteError::NonFinite);
        }
        self.scalar(number::MAX_NUMBER_LEN, |o| number::write_f64_repr(o, v))
    }
    /// A string; `s` must be valid UTF-8.
    pub fn string(&mut self, s: &[u8]) -> Result<(), WriteError> {
        core::str::from_utf8(s).map_err(|_| WriteError::InvalidUtf8)?;
        let ascii = self.opts.ascii_only;
        self.transaction(|w| {
            w.room(w.before_value_len())?;
            w.before_value()?;
            escape::try_write_str(&mut w.out, s, ascii, grow)?;
            w.after_value();
            Ok(())
        })
    }
    /// An object key; `s` must be valid UTF-8.
    pub fn key(&mut self, s: &[u8]) -> Result<(), WriteError> {
        core::str::from_utf8(s).map_err(|_| WriteError::InvalidUtf8)?;
        let depth = self.stack.len();
        let Some(Ctx::Object { first, want_key: true }) = self.stack.last().copied() else {
            return Err(WriteError::InvalidState);
        };
        self.transaction(|w| {
            w.room(w.layout().item_separator_len(depth))?;
            let mut out = core::mem::take(&mut w.out);
            if first {
                w.layout().newline(&mut out, depth);
            } else {
                w.layout().item_separator(&mut out, depth);
            }
            let r = escape::try_write_str(&mut out, s, w.opts.ascii_only, grow)
                .and_then(|()| grow(&mut out, w.key_sep.len()));
            if r.is_ok() {
                out.extend_from_slice(&w.key_sep);
            }
            w.out = out;
            r?;
            if let Some(top) = w.stack.last_mut() {
                *top = Ctx::Object { first: false, want_key: false };
            }
            Ok(())
        })
    }
    /// `[`
    pub fn begin_array(&mut self) -> Result<(), WriteError> {
        if self.stack.len() >= self.opts.max_depth {
            return Err(WriteError::DepthLimit);
        }
        self.room(self.before_value_len().saturating_add(1))?;
        self.stack_room()?;
        self.before_value()?;
        self.out.push(b'[');
        self.stack.push(Ctx::Array { first: true });
        Ok(())
    }
    /// `{`
    pub fn begin_object(&mut self) -> Result<(), WriteError> {
        if self.stack.len() >= self.opts.max_depth {
            return Err(WriteError::DepthLimit);
        }
        self.room(self.before_value_len().saturating_add(1))?;
        self.stack_room()?;
        self.before_value()?;
        self.out.push(b'{');
        self.stack.push(Ctx::Object { first: true, want_key: true });
        Ok(())
    }
    /// `]`
    pub fn end_array(&mut self) -> Result<(), WriteError> {
        let Some(Ctx::Array { first }) = self.stack.last().copied() else {
            return Err(WriteError::InvalidState);
        };
        self.room(self.layout().newline_len(self.stack.len() - 1).saturating_add(1))?;
        self.stack.pop();
        if !first {
            let mut out = core::mem::take(&mut self.out);
            self.layout().newline(&mut out, self.stack.len());
            self.out = out;
        }
        self.out.push(b']');
        self.after_value();
        Ok(())
    }
    /// `}`
    pub fn end_object(&mut self) -> Result<(), WriteError> {
        let Some(Ctx::Object { first, want_key: true }) = self.stack.last().copied() else {
            return Err(WriteError::InvalidState);
        };
        self.room(self.layout().newline_len(self.stack.len() - 1).saturating_add(1))?;
        self.stack.pop();
        if !first {
            let mut out = core::mem::take(&mut self.out);
            self.layout().newline(&mut out, self.stack.len());
            self.out = out;
        }
        self.out.push(b'}');
        self.after_value();
        Ok(())
    }
    /// Returns the document if it is complete.
    pub fn finish(self) -> Result<Vec<u8>, WriteError> {
        if self.done && self.stack.is_empty() { Ok(self.out) } else { Err(WriteError::InvalidState) }
    }
    /// True once exactly one complete root value has been written.
    pub fn is_complete(&self) -> bool {
        self.done && self.stack.is_empty()
    }
    /// The finished document, if it is complete.
    pub fn output(&self) -> Option<&[u8]> {
        self.is_complete().then_some(&self.out[..])
    }
    /// Takes the finished document (None if incomplete).
    pub fn take_output(&mut self) -> Option<Vec<u8>> {
        if self.is_complete() { Some(core::mem::take(&mut self.out)) } else { None }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn well_formed_only() {
        let mut w = Writer::new(WriteOptions::default(), None, b",", b":");
        assert_eq!(w.string(b"x").and(w.int(1)), Err(WriteError::InvalidState));
        let mut w = Writer::new(WriteOptions::default(), None, b",", b":");
        w.begin_object().unwrap();
        assert_eq!(w.int(1), Err(WriteError::InvalidState));
        w.key(b"a").unwrap();
        assert_eq!(w.key(b"b"), Err(WriteError::InvalidState));
        assert_eq!(w.end_object(), Err(WriteError::InvalidState));
        w.begin_array().unwrap();
        w.int(1).unwrap();
        w.float(0.5).unwrap();
        assert_eq!(w.float(f64::NAN), Err(WriteError::NonFinite));
        assert_eq!(w.end_object(), Err(WriteError::InvalidState));
        w.end_array().unwrap();
        w.key(b"k\"").unwrap();
        w.null().unwrap();
        w.end_object().unwrap();
        assert_eq!(w.null(), Err(WriteError::InvalidState));
        assert_eq!(w.finish().unwrap(), br#"{"a":[1,0.5],"k\"":null}"#);
    }

    #[test]
    fn failed_writes_change_nothing() {
        // A write that fails halfway (e.g. a long string running out of
        // memory) restores the output and the context.
        let mut w = Writer::new(WriteOptions::default(), None, b",", b":");
        w.begin_array().unwrap();
        w.int(1).unwrap();
        let before = (w.out.clone(), w.stack.clone(), w.done);
        let r = w.transaction(|w| {
            w.before_value()?;
            w.out.extend_from_slice(b"\"partial");
            Err(WriteError::OutOfMemory)
        });
        assert_eq!(r, Err(WriteError::OutOfMemory));
        assert_eq!((w.out.clone(), w.stack.clone(), w.done), before);
        w.string(b"x").unwrap();
        w.end_array().unwrap();
        assert_eq!(w.finish().unwrap(), br#"[1,"x"]"#);
    }

    #[test]
    fn long_strings_and_keys_match_short_writes() {
        let long = "\u{e9}x\"".repeat(escape::PIECE);
        for ascii in [true, false] {
            let opts = WriteOptions { ascii_only: ascii, ..WriteOptions::default() };
            let mut w = Writer::try_new(opts, Some(b" "), b",", b": ").unwrap();
            w.begin_object().unwrap();
            w.key(long.as_bytes()).unwrap();
            w.string(long.as_bytes()).unwrap();
            w.end_object().unwrap();
            let mut want = b"{\n \"".to_vec();
            let mut s = Vec::new();
            escape::write_str(&mut s, long.as_bytes(), ascii);
            want.truncate(3);
            want.extend_from_slice(&s);
            want.extend_from_slice(b": ");
            want.extend_from_slice(&s);
            want.extend_from_slice(b"\n}");
            assert_eq!(w.finish().unwrap(), want);
        }
    }

    #[test]
    fn indented() {
        let mut w = Writer::new(WriteOptions::default(), Some(b"  "), b",", b": ");
        w.begin_array().unwrap();
        w.begin_object().unwrap();
        w.end_object().unwrap();
        w.uint(u64::MAX).unwrap();
        w.end_array().unwrap();
        assert_eq!(w.finish().unwrap(), b"[\n  {},\n  18446744073709551615\n]");
    }
}
