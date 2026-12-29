//! Grapheme-cluster navigation over a rope and terminal display widths.
//!
//! The cursor always rests on grapheme boundaries so that e.g. an emoji with a
//! skin-tone modifier or a letter with a combining accent moves as one unit.

use ropey::Rope;
use unicode_segmentation::{GraphemeCursor, GraphemeIncomplete};
use unicode_width::UnicodeWidthStr;

use super::CharIdx;

/// Whether `at` sits between a CR and an LF. Unicode makes CRLF one
/// grapheme, but in the editor only `\n` breaks lines; a CR before it is a
/// visible character of the line (shown as ^M) and the cursor may rest after it.
fn splits_crlf(text: &Rope, at: usize) -> bool {
    at > 0 && at < text.len_chars() && text.char(at - 1) == '\r' && text.char(at) == '\n'
}

pub fn next_boundary(text: &Rope, at: CharIdx) -> CharIdx {
    if at.0 >= text.len_chars() {
        return CharIdx(text.len_chars());
    }
    if splits_crlf(text, at.0 + 1) {
        return CharIdx(at.0 + 1);
    }
    let byte_idx = text.char_to_byte(at.0);
    let (mut chunk, mut chunk_start, _, _) = text.chunk_at_byte(byte_idx);
    let mut cursor = GraphemeCursor::new(byte_idx, text.len_bytes(), true);
    loop {
        match cursor.next_boundary(chunk, chunk_start) {
            Ok(None) => return CharIdx(text.len_chars()),
            Ok(Some(b)) => return CharIdx(text.byte_to_char(b)),
            Err(GraphemeIncomplete::NextChunk) => {
                chunk_start += chunk.len();
                (chunk, chunk_start, _, _) = text.chunk_at_byte(chunk_start);
            }
            Err(GraphemeIncomplete::PreContext(n)) => {
                let ctx = text.chunk_at_byte(n - 1).0;
                cursor.provide_context(ctx, n - ctx.len());
            }
            // We always hand the cursor the chunk containing its offset, which
            // rules out `PrevChunk` and `InvalidOffset` for forward movement.
            Err(e) => unreachable!("grapheme cursor protocol violated: {e:?}"),
        }
    }
}

pub fn prev_boundary(text: &Rope, at: CharIdx) -> CharIdx {
    if at.0 == 0 {
        return CharIdx(0);
    }
    if splits_crlf(text, at.0 - 1) {
        return CharIdx(at.0 - 1);
    }
    let byte_idx = text.char_to_byte(at.0.min(text.len_chars()));
    let (mut chunk, mut chunk_start, _, _) = text.chunk_at_byte(byte_idx - 1);
    let mut cursor = GraphemeCursor::new(byte_idx, text.len_bytes(), true);
    loop {
        match cursor.prev_boundary(chunk, chunk_start) {
            Ok(None) => return CharIdx(0),
            Ok(Some(b)) => return CharIdx(text.byte_to_char(b)),
            Err(GraphemeIncomplete::PrevChunk) => {
                (chunk, chunk_start, _, _) = text.chunk_at_byte(chunk_start - 1);
            }
            Err(GraphemeIncomplete::PreContext(n)) => {
                let ctx = text.chunk_at_byte(n - 1).0;
                cursor.provide_context(ctx, n - ctx.len());
            }
            // See `next_boundary`: the chunk handed over always contains the offset.
            Err(e) => unreachable!("grapheme cursor protocol violated: {e:?}"),
        }
    }
}

/// Snaps a position that may sit inside a grapheme cluster to the cluster start.
pub fn snap(text: &Rope, at: CharIdx) -> CharIdx {
    let at = CharIdx(at.0.min(text.len_chars()));
    if splits_crlf(text, at.0) {
        return at;
    }
    let back = prev_boundary(text, at);
    if next_boundary(text, back) == at { at } else { back }
}

/// What a single grapheme looks like on screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Glyph<'a> {
    /// Printable text occupying `width` cells.
    Text(&'a str, usize),
    /// A tab expanded to the next tab stop.
    Tab(usize),
    /// A control character, drawn caret-escaped (`^A`) in two cells.
    Control(char),
}

impl Glyph<'_> {
    pub fn classify(grapheme: &str, col: usize, tab_width: usize) -> Glyph<'_> {
        let first = grapheme.chars().next().unwrap_or(' ');
        if first == '\t' {
            Glyph::Tab(tab_width - col % tab_width)
        } else if first.is_control() {
            Glyph::Control(first)
        } else {
            // Zero-width clusters (e.g. a stray combining mark) still need a
            // cell of their own or the cursor could never land on them.
            Glyph::Text(grapheme, grapheme.width().max(1))
        }
    }

    pub fn width(&self) -> usize {
        match self {
            Glyph::Text(_, w) | Glyph::Tab(w) => *w,
            Glyph::Control(_) => 2,
        }
    }
}

/// The caret notation for a control character, e.g. `^A` for U+0001.
pub fn caret_notation(c: char) -> String {
    match c {
        '\u{7f}' => "^?".to_owned(),
        c if (c as u32) < 0x20 => format!("^{}", char::from_u32(c as u32 + 0x40).unwrap_or('?')),
        _ => "^?".to_owned(),
    }
}

/// Display width of a line fragment that starts at column 0, honouring tabs.
pub fn display_width(line: &str, tab_width: usize) -> usize {
    use unicode_segmentation::UnicodeSegmentation;
    line.graphemes(true).fold(0, |col, g| col + Glyph::classify(g, col, tab_width).width())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn walk_forward(s: &str) -> Vec<usize> {
        let text = Rope::from_str(s);
        let mut at = CharIdx(0);
        let mut stops = vec![0];
        while at.0 < text.len_chars() {
            at = next_boundary(&text, at);
            stops.push(at.0);
        }
        stops
    }

    #[test]
    fn combining_marks_and_emoji_move_as_one_unit() {
        // "e" + COMBINING ACUTE, then a thumbs-up with skin tone, then "x".
        let s = "e\u{301}\u{1F44D}\u{1F3FD}x";
        assert_eq!(walk_forward(s), vec![0, 2, 4, 5]);
    }

    #[test]
    fn backward_walk_mirrors_forward_walk() {
        let s = "a\u{301}b🇩🇪c\nd";
        let text = Rope::from_str(s);
        let forward = walk_forward(s);
        let mut at = CharIdx(text.len_chars());
        let mut backward = vec![at.0];
        while at.0 > 0 {
            at = prev_boundary(&text, at);
            backward.push(at.0);
        }
        backward.reverse();
        assert_eq!(forward, backward);
    }

    #[test]
    fn snapping_moves_into_cluster_starts() {
        let text = Rope::from_str("e\u{301}x");
        assert_eq!(snap(&text, CharIdx(1)), CharIdx(0));
        assert_eq!(snap(&text, CharIdx(2)), CharIdx(2));
    }

    #[test]
    fn tabs_expand_to_the_next_stop_and_wide_chars_take_two_cells() {
        assert_eq!(display_width("\t", 4), 4);
        assert_eq!(display_width("ab\t", 4), 4);
        assert_eq!(display_width("abcd\t", 4), 8);
        assert_eq!(display_width("日本", 4), 4);
        assert_eq!(display_width("\u{1}", 4), 2);
    }

    #[test]
    fn caret_notation_names_control_characters() {
        assert_eq!(caret_notation('\u{1}'), "^A");
        assert_eq!(caret_notation('\u{1b}'), "^[");
        assert_eq!(caret_notation('\u{7f}'), "^?");
    }
}
