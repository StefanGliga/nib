//! Placement of text on screen: how a line breaks into visual rows (soft
//! wrap), where each grapheme lands, and the inverse mapping used by mouse
//! clicks and vertical cursor motion. Pure functions of text and parameters.

use ropey::Rope;
use unicode_segmentation::UnicodeSegmentation;

use crate::text::grapheme::{self, Glyph};
use crate::text::{CharIdx, motion};

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct LayoutParams {
    pub tab_width: usize,
    /// Columns available per row when soft-wrapping; `None` disables wrapping.
    pub wrap: Option<usize>,
}

/// One grapheme of a line, positioned on screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Placed {
    /// Offset of the grapheme's first char from the start of its line.
    pub char_off: usize,
    /// Byte range of the grapheme within the line's text.
    pub bytes: std::ops::Range<usize>,
    pub row: usize,
    pub col: usize,
    pub width: usize,
}

/// A laid-out line. Rows are numbered from 0 within the line.
#[derive(Clone, Debug, Default)]
pub struct LineLayout {
    pub glyphs: Vec<Placed>,
    /// Number of chars in the line, excluding its line break.
    pub len_chars: usize,
}

impl LineLayout {
    pub fn rows(&self) -> usize {
        self.glyphs.last().map_or(1, |g| g.row + 1)
    }

    /// Where the cursor at `char_off` appears: (row, column).
    pub fn locate(&self, char_off: usize) -> (usize, usize) {
        match self.glyphs.iter().find(|g| g.char_off >= char_off) {
            Some(g) => (g.row, g.col),
            None => self.glyphs.last().map_or((0, 0), |g| (g.row, g.col + g.width)),
        }
    }

    /// The char offset at a screen cell. With `nearest`, the right half of a
    /// cell resolves to the boundary after it (mouse clicks); without, cells
    /// round down (vertical motion, whose goal column must not drift).
    pub fn hit(&self, row: usize, col: usize, nearest: bool) -> usize {
        let mut last_in_row = None;
        for g in self.glyphs.iter().filter(|g| g.row == row) {
            let threshold = if nearest { g.col + g.width.div_ceil(2) } else { g.col + g.width };
            if col < threshold {
                return g.char_off;
            }
            last_in_row = Some(g);
        }
        match last_in_row {
            // Past the end of a wrapped row: stop before its last grapheme
            // (usually the blank it broke at) so the cursor stays on the row.
            Some(g) if row + 1 < self.rows() => g.char_off,
            _ => self.len_chars,
        }
    }
}

pub fn line_text(text: &Rope, line: usize) -> String {
    let start = text.line_to_char(line);
    let end = motion::line_content_end(text, line).0;
    text.slice(start..end).to_string()
}

pub fn layout_str(line: &str, params: LayoutParams) -> LineLayout {
    let mut glyphs: Vec<Placed> = Vec::new();
    let mut char_off = 0;
    // Logical column (as if unwrapped) decides tab stops.
    let mut logical_col = 0;
    let mut row = 0;
    let mut col = 0;
    // Index into `glyphs` of the first glyph after the latest blank in this
    // row: the preferred place to wrap, so words are not split.
    let mut break_at: Option<usize> = None;
    for (byte, g) in line.grapheme_indices(true) {
        let width = match (Glyph::classify(g, logical_col, params.tab_width), params.wrap) {
            // Tabs are elastic blanks: on very narrow rows they shrink to fit.
            (Glyph::Tab(w), Some(limit)) => w.min(limit),
            (glyph, _) => glyph.width(),
        };
        if let Some(limit) = params.wrap
            && col + width > limit
            && col > 0
        {
            row += 1;
            col = 0;
            if let Some(i) = break_at.take() {
                for placed in &mut glyphs[i..] {
                    placed.row = row;
                    placed.col = col;
                    col += placed.width;
                }
                // The carried-over word plus this glyph may still not fit.
                if col + width > limit && col > 0 {
                    row += 1;
                    col = 0;
                }
            }
        }
        glyphs.push(Placed { char_off, bytes: byte..byte + g.len(), row, col, width });
        if g == " " || g == "\t" {
            break_at = Some(glyphs.len());
        }
        col += width;
        logical_col += width;
        char_off += g.chars().count();
    }
    LineLayout { glyphs, len_chars: char_off }
}

pub fn layout_line(text: &Rope, line: usize, params: LayoutParams) -> LineLayout {
    layout_str(&line_text(text, line), params)
}

/// A visual row: a row within a document line.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct VisualRow {
    pub line: usize,
    pub row: usize,
}

/// Visual row and column of a document position.
pub fn locate(text: &Rope, at: CharIdx, params: LayoutParams) -> (VisualRow, usize) {
    let line = text.char_to_line(at.0);
    let layout = layout_line(text, line, params);
    let (row, col) = layout.locate(at.0 - text.line_to_char(line));
    (VisualRow { line, row }, col)
}

pub fn position_at(text: &Rope, vr: VisualRow, col: usize, params: LayoutParams) -> CharIdx {
    let layout = layout_line(text, vr.line, params);
    let row = vr.row.min(layout.rows() - 1);
    CharIdx(text.line_to_char(vr.line) + layout.hit(row, col, false))
}

/// Steps `n` visual rows forward (positive) or backward, stopping at the
/// document's ends. Returns the row reached and how many steps were taken.
pub fn step_rows(text: &Rope, from: VisualRow, n: isize, params: LayoutParams) -> (VisualRow, usize) {
    let last_line = text.len_lines() - 1;
    let rows_of = |line: usize| match params.wrap {
        Some(_) => layout_line(text, line, params).rows(),
        None => 1,
    };
    let mut at = from;
    let mut taken = 0;
    for _ in 0..n.unsigned_abs() {
        let next = if n > 0 {
            if at.row + 1 < rows_of(at.line) {
                VisualRow { line: at.line, row: at.row + 1 }
            } else if at.line < last_line {
                VisualRow { line: at.line + 1, row: 0 }
            } else {
                break;
            }
        } else if at.row > 0 {
            VisualRow { line: at.line, row: at.row - 1 }
        } else if at.line > 0 {
            VisualRow { line: at.line - 1, row: rows_of(at.line - 1) - 1 }
        } else {
            break;
        };
        at = next;
        taken += 1;
    }
    (at, taken)
}

/// Up/Down/PageUp/PageDown: moves `n` visual rows keeping the goal column.
/// Moving past the first or last row goes to the document start or end.
pub fn vertical(text: &Rope, at: CharIdx, goal_col: usize, n: isize, params: LayoutParams) -> CharIdx {
    let (vr, _) = locate(text, at, params);
    let (target, taken) = step_rows(text, vr, n, params);
    if taken < n.unsigned_abs() {
        return if n < 0 { CharIdx(0) } else { CharIdx(text.len_chars()) };
    }
    position_at(text, target, goal_col, params)
}

/// The top row to show so that `cursor` is visible in a viewport of
/// `height` rows currently starting at `top`.
pub fn scroll_to_show(text: &Rope, top: VisualRow, cursor: VisualRow, height: usize, params: LayoutParams) -> VisualRow {
    if cursor < top {
        return cursor;
    }
    // Walk back from the cursor at most one screen; if we pass `top`, the
    // cursor is already on screen.
    let mut at = cursor;
    for _ in 1..height.max(1) {
        if at == top {
            return top;
        }
        let (prev, taken) = step_rows(text, at, -1, params);
        if taken == 0 {
            break;
        }
        at = prev;
    }
    if at <= top { top } else { at }
}

/// Clamps a top row so it refers to an existing row after edits.
pub fn clamp_row(text: &Rope, vr: VisualRow, params: LayoutParams) -> VisualRow {
    let line = vr.line.min(text.len_lines() - 1);
    let rows = match params.wrap {
        Some(_) => layout_line(text, line, params).rows(),
        None => 1,
    };
    VisualRow { line, row: vr.row.min(rows - 1) }
}

/// Display column of a position in its unwrapped line.
pub fn logical_col(text: &Rope, at: CharIdx, tab_width: usize) -> usize {
    let start = motion::line_start(text, at);
    grapheme::display_width(&text.slice(start.0..at.0).to_string(), tab_width)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOWRAP: LayoutParams = LayoutParams { tab_width: 4, wrap: None };

    fn wrap(n: usize) -> LayoutParams {
        LayoutParams { tab_width: 4, wrap: Some(n) }
    }

    fn rows_of(s: &str, params: LayoutParams) -> Vec<String> {
        let layout = layout_str(s, params);
        let mut rows = vec![String::new(); layout.rows()];
        for g in &layout.glyphs {
            rows[g.row].push_str(&s[g.bytes.clone()]);
        }
        rows
    }

    #[test]
    fn soft_wrap_breaks_after_blanks_and_never_overflows() {
        assert_eq!(rows_of("hello big world", wrap(10)), vec!["hello big ", "world"]);
        // A word longer than the row has to be split.
        assert_eq!(rows_of("abcdefghij", wrap(4)), vec!["abcd", "efgh", "ij"]);
        for s in ["a b c d e f g", "日本語のテキスト", "x\ty\tz", "word anotherword"] {
            for w in 2..12 {
                let layout = layout_str(s, wrap(w));
                assert!(layout.glyphs.iter().all(|g| g.col + g.width <= w), "{s:?} at {w}");
            }
        }
    }

    #[test]
    fn wide_characters_are_never_split_across_rows() {
        assert_eq!(rows_of("ab日本", wrap(3)), vec!["ab", "日", "本"]);
    }

    #[test]
    fn every_position_maps_back_to_itself() {
        let text = Rope::from_str("one two three four\n\tindented 日本 line\n\nend");
        for params in [NOWRAP, wrap(6), wrap(9)] {
            for i in 0..=text.len_chars() {
                let at = CharIdx(i);
                if grapheme::snap(&text, at) != at {
                    continue;
                }
                let (vr, col) = locate(&text, at, params);
                let back = position_at(&text, vr, col, params);
                // The end of a wrapped row and the start of the next one are
                // the same position, shown at the start of the next row.
                assert_eq!(back, at, "{i} with {params:?}");
            }
        }
    }

    #[test]
    fn clicking_maps_cells_to_the_nearest_boundary() {
        let layout = layout_str("a日b", NOWRAP);
        assert_eq!(layout.hit(0, 0, true), 0);
        assert_eq!(layout.hit(0, 1, true), 1, "left half of the wide char");
        assert_eq!(layout.hit(0, 2, true), 2, "right half of the wide char");
        assert_eq!(layout.hit(0, 40, true), 3, "past the end of the line");
    }

    #[test]
    fn vertical_motion_keeps_the_goal_column_and_stops_at_the_ends() {
        let text = Rope::from_str("long line here\nab\nanother long line");
        let at = CharIdx(10);
        let down = vertical(&text, at, 10, 1, NOWRAP);
        assert_eq!(down, CharIdx(15 + 2), "short line clamps to its end");
        let down2 = vertical(&text, down, 10, 1, NOWRAP);
        assert_eq!(down2, CharIdx(18 + 10), "goal column restored");
        assert_eq!(vertical(&text, at, 10, -1, NOWRAP), CharIdx(0));
        assert_eq!(vertical(&text, down2, 10, 5, NOWRAP), CharIdx(text.len_chars()));
    }

    #[test]
    fn vertical_motion_walks_wrapped_rows() {
        let text = Rope::from_str("aaaa bbbb cccc");
        let params = wrap(5);
        assert_eq!(vertical(&text, CharIdx(1), 1, 1, params), CharIdx(6));
        assert_eq!(vertical(&text, CharIdx(6), 1, 1, params), CharIdx(11));
    }

    #[test]
    fn scrolling_reveals_the_cursor_with_minimal_movement() {
        let text = Rope::from_str(&"x\n".repeat(100));
        let top = VisualRow { line: 10, row: 0 };
        let at = |line| VisualRow { line, row: 0 };
        assert_eq!(scroll_to_show(&text, top, at(15), 10, NOWRAP), top, "already visible");
        assert_eq!(scroll_to_show(&text, top, at(19), 10, NOWRAP), top, "last visible row");
        assert_eq!(scroll_to_show(&text, top, at(20), 10, NOWRAP), at(11));
        assert_eq!(scroll_to_show(&text, top, at(80), 10, NOWRAP), at(71));
        assert_eq!(scroll_to_show(&text, top, at(3), 10, NOWRAP), at(3));
    }
}
