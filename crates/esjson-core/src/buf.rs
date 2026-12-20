//! The output buffer that the writers of [`crate::escape`] and
//! [`crate::number`] append to.
//!
//! `Vec<u8>` implements [`Buf`]; a host can implement it for memory it
//! manages itself, e.g. the result object a serializer returns, so that the
//! output does not have to be copied out of a `Vec` at the end (which needs
//! twice the output's size at the peak).

/// A growable byte buffer with the `Vec<u8>` operations the writers use.
///
/// The writers make room for what they write first (see the `try_` writers
/// of [`crate::escape`], whose callers make room through a function of
/// their own), then append with these operations, which may also grow the
/// buffer if there is not enough room: like `Vec`'s, they may abort if
/// memory runs out then.
pub trait Buf {
    /// Number of bytes written.
    fn len(&self) -> usize;
    /// True if nothing is written.
    #[inline(always)]
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// Appends one byte.
    fn push(&mut self, b: u8);
    /// Appends `s`.
    fn extend_from_slice(&mut self, s: &[u8]);
    /// Shortens the buffer to `len` bytes (no effect if it is shorter).
    fn truncate(&mut self, len: usize);
    /// Sets the length to `len`, appending copies of `value` if it grows.
    fn resize(&mut self, len: usize, value: u8);
    /// Makes room for at least `additional` more bytes.
    fn reserve(&mut self, additional: usize);
    /// The bytes written.
    fn as_mut_slice(&mut self) -> &mut [u8];
}

impl Buf for Vec<u8> {
    #[inline(always)]
    fn len(&self) -> usize {
        Vec::len(self)
    }
    #[inline(always)]
    fn push(&mut self, b: u8) {
        Vec::push(self, b);
    }
    #[inline(always)]
    fn extend_from_slice(&mut self, s: &[u8]) {
        Vec::extend_from_slice(self, s);
    }
    #[inline(always)]
    fn truncate(&mut self, len: usize) {
        Vec::truncate(self, len);
    }
    #[inline(always)]
    fn resize(&mut self, len: usize, value: u8) {
        Vec::resize(self, len, value);
    }
    #[inline(always)]
    fn reserve(&mut self, additional: usize) {
        Vec::reserve(self, additional);
    }
    #[inline(always)]
    fn as_mut_slice(&mut self) -> &mut [u8] {
        Vec::as_mut_slice(self)
    }
}
