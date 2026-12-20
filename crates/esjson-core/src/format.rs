//! Output layout: indentation and separators, with the exact semantics of
//! `json.dumps(indent=..., separators=...)`.

use crate::Buf;

/// Layout options for serializers.
#[derive(Clone, Copy, Debug)]
pub struct Layout<'a> {
    /// `None`: single line. `Some(s)`: newline + `s` repeated per level.
    pub indent: Option<&'a [u8]>,
    /// Between items (`", "` by default, `","` when indenting).
    pub item_sep: &'a [u8],
    /// Between key and value (`": "` by default).
    pub key_sep: &'a [u8],
}

impl Default for Layout<'_> {
    fn default() -> Self {
        Layout { indent: None, item_sep: b", ", key_sep: b": " }
    }
}

impl<'a> Layout<'a> {
    /// Compact output: `,` and `:` without spaces.
    pub const COMPACT: Layout<'static> = Layout { indent: None, item_sep: b",", key_sep: b":" };

    /// Writes a newline and the indentation for `level` (no-op without indent).
    #[inline]
    pub fn newline<B: Buf + ?Sized>(&self, out: &mut B, level: usize) {
        if let Some(ind) = self.indent {
            out.push(b'\n');
            for _ in 0..level {
                out.extend_from_slice(ind);
            }
        }
    }

    /// The number of bytes [`Self::newline`] writes for `level`
    /// (saturating).
    pub fn newline_len(&self, level: usize) -> usize {
        self.indent.map_or(0, |ind| ind.len().saturating_mul(level).saturating_add(1))
    }

    /// The number of bytes [`Self::item_separator`] writes for `level`
    /// (saturating).
    pub fn item_separator_len(&self, level: usize) -> usize {
        self.item_sep.len().saturating_add(self.newline_len(level))
    }

    /// Writes the separator between two items of a container at `level`.
    #[inline]
    pub fn item_separator<B: Buf + ?Sized>(&self, out: &mut B, level: usize) {
        out.extend_from_slice(self.item_sep);
        self.newline(out, level);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths_match_writes() {
        for layout in
            [Layout::default(), Layout::COMPACT, Layout { indent: Some(b"\t\t"), item_sep: b" , ", key_sep: b": " }]
        {
            for level in 0..5 {
                let mut out = Vec::new();
                layout.newline(&mut out, level);
                assert_eq!(out.len(), layout.newline_len(level));
                out.clear();
                layout.item_separator(&mut out, level);
                assert_eq!(out.len(), layout.item_separator_len(level));
            }
        }
    }
}
