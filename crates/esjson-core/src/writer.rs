//! A streaming JSON writer that can only produce well-formed JSON.
//!
//! Every call is checked against a state machine; calls in the wrong order
//! (a value where a key is required, a mismatched `end_*`, a second root
//! value, ...) are rejected with [`WriteError::InvalidState`] and leave the
//! writer unchanged.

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

    fn layout(&self) -> Layout<'_> {
        Layout { indent: self.indent.as_deref(), item_sep: &self.item_sep, key_sep: &self.key_sep }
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

    fn scalar(&mut self, f: impl FnOnce(&mut Vec<u8>)) -> Result<(), WriteError> {
        self.before_value()?;
        f(&mut self.out);
        self.after_value();
        Ok(())
    }

    /// `null`
    pub fn null(&mut self) -> Result<(), WriteError> {
        self.scalar(|o| o.extend_from_slice(b"null"))
    }
    /// `true`/`false`
    pub fn boolean(&mut self, v: bool) -> Result<(), WriteError> {
        self.scalar(|o| o.extend_from_slice(if v { b"true" } else { b"false" }))
    }
    /// A signed integer.
    pub fn int(&mut self, v: i64) -> Result<(), WriteError> {
        self.scalar(|o| number::write_i64(o, v))
    }
    /// An unsigned integer.
    pub fn uint(&mut self, v: u64) -> Result<(), WriteError> {
        self.scalar(|o| number::write_u64(o, v))
    }
    /// A float (shortest round-trip representation).
    pub fn float(&mut self, v: f64) -> Result<(), WriteError> {
        if !v.is_finite() && !self.opts.allow_nan {
            return Err(WriteError::NonFinite);
        }
        self.scalar(|o| number::write_f64_repr(o, v))
    }
    /// A string; `s` must be valid UTF-8.
    pub fn string(&mut self, s: &[u8]) -> Result<(), WriteError> {
        core::str::from_utf8(s).map_err(|_| WriteError::InvalidUtf8)?;
        let ascii = self.opts.ascii_only;
        self.scalar(|o| escape::write_str(o, s, ascii))
    }
    /// An object key; `s` must be valid UTF-8.
    pub fn key(&mut self, s: &[u8]) -> Result<(), WriteError> {
        core::str::from_utf8(s).map_err(|_| WriteError::InvalidUtf8)?;
        let depth = self.stack.len();
        let Some(Ctx::Object { first, want_key: true }) = self.stack.last().copied() else {
            return Err(WriteError::InvalidState);
        };
        let mut out = core::mem::take(&mut self.out);
        if first {
            self.layout().newline(&mut out, depth);
        } else {
            self.layout().item_separator(&mut out, depth);
        }
        escape::write_str(&mut out, s, self.opts.ascii_only);
        out.extend_from_slice(&self.key_sep);
        self.out = out;
        if let Some(top) = self.stack.last_mut() {
            *top = Ctx::Object { first: false, want_key: false };
        }
        Ok(())
    }
    /// `[`
    pub fn begin_array(&mut self) -> Result<(), WriteError> {
        if self.stack.len() >= self.opts.max_depth {
            return Err(WriteError::DepthLimit);
        }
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
    /// Takes the finished document (empty vector if incomplete).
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
