//! Output layout: indentation and separators, with the exact semantics of
//! `json.dumps(indent=..., separators=...)`.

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
    pub fn newline(&self, out: &mut Vec<u8>, level: usize) {
        if let Some(ind) = self.indent {
            out.push(b'\n');
            for _ in 0..level {
                out.extend_from_slice(ind);
            }
        }
    }

    /// Writes the separator between two items of a container at `level`.
    #[inline]
    pub fn item_separator(&self, out: &mut Vec<u8>, level: usize) {
        out.extend_from_slice(self.item_sep);
        self.newline(out, level);
    }
}
