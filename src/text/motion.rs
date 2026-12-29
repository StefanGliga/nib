//! Cursor motions that depend only on the text. Vertical motions depend on
//! soft-wrapping and live in the view layer.

use ropey::Rope;

use super::{CharIdx, grapheme};

/// Index one past the last char of `line`, excluding its line break.
pub fn line_content_end(text: &Rope, line: usize) -> CharIdx {
    let start = text.line_to_char(line);
    let slice = text.line(line);
    let len = slice.len_chars();
    let has_break = len > 0 && slice.char(len - 1) == '\n';
    CharIdx(start + len - usize::from(has_break))
}

pub fn line_start(text: &Rope, at: CharIdx) -> CharIdx {
    CharIdx(text.line_to_char(text.char_to_line(at.0)))
}

pub fn line_end(text: &Rope, at: CharIdx) -> CharIdx {
    line_content_end(text, text.char_to_line(at.0))
}

/// First non-blank char of the line; if already there, the line start. This
/// makes Home toggle between indentation and column 0.
pub fn smart_home(text: &Rope, at: CharIdx) -> CharIdx {
    let start = line_start(text, at);
    let end = line_end(text, at);
    let indent_end = (start.0..end.0).find(|&i| !matches!(text.char(i), ' ' | '\t')).map_or(end, CharIdx);
    if at == indent_end { start } else { indent_end }
}

pub fn left(text: &Rope, at: CharIdx) -> CharIdx {
    grapheme::prev_boundary(text, at)
}

pub fn right(text: &Rope, at: CharIdx) -> CharIdx {
    grapheme::next_boundary(text, at)
}

#[derive(Copy, Clone, PartialEq, Eq)]
enum CharClass {
    Newline,
    Space,
    Punct,
    Word,
}

fn class(c: char) -> CharClass {
    match c {
        '\n' => CharClass::Newline,
        c if c.is_whitespace() => CharClass::Space,
        '_' => CharClass::Word,
        c if c.is_ascii_punctuation() => CharClass::Punct,
        // Letters, digits, CJK, combining marks, emoji...
        _ => CharClass::Word,
    }
}

/// Ctrl+Right: skip blanks, then the run of word or punctuation chars after
/// them. A line break is its own stop.
pub fn word_right(text: &Rope, at: CharIdx) -> CharIdx {
    let len = text.len_chars();
    let mut i = at.0;
    if i < len && class(text.char(i)) == CharClass::Newline {
        return CharIdx(i + 1);
    }
    while i < len && class(text.char(i)) == CharClass::Space {
        i += 1;
    }
    if let Some(run) = (i < len).then(|| class(text.char(i))).filter(|&c| c != CharClass::Newline) {
        while i < len && class(text.char(i)) == run {
            i += 1;
        }
    }
    grapheme::snap(text, CharIdx(i))
}

/// Ctrl+Left: the mirror image of [`word_right`].
pub fn word_left(text: &Rope, at: CharIdx) -> CharIdx {
    let mut i = at.0;
    if i > 0 && class(text.char(i - 1)) == CharClass::Newline {
        return CharIdx(i - 1);
    }
    while i > 0 && class(text.char(i - 1)) == CharClass::Space {
        i -= 1;
    }
    if let Some(run) = (i > 0).then(|| class(text.char(i - 1))).filter(|&c| c != CharClass::Newline) {
        while i > 0 && class(text.char(i - 1)) == run {
            i -= 1;
        }
    }
    grapheme::snap(text, CharIdx(i))
}

/// The word (or punctuation run, or blank run) under the cursor, as used by
/// double-click selection.
pub fn word_at(text: &Rope, at: CharIdx) -> (CharIdx, CharIdx) {
    let len = text.len_chars();
    let probe = if at.0 < len && class(text.char(at.0)) != CharClass::Newline {
        at.0
    } else if at.0 > 0 && class(text.char(at.0 - 1)) != CharClass::Newline {
        at.0 - 1
    } else {
        return (at, at);
    };
    let run = class(text.char(probe));
    let mut start = probe;
    while start > 0 && class(text.char(start - 1)) == run {
        start -= 1;
    }
    let mut end = probe + 1;
    while end < len && class(text.char(end)) == run {
        end += 1;
    }
    (CharIdx(start), grapheme::snap(text, CharIdx(end)))
}

/// Finds the bracket matching the one at or just before the cursor.
pub fn matching_bracket(text: &Rope, at: CharIdx) -> Option<(CharIdx, CharIdx)> {
    // Bounded so that a stray bracket in a huge file cannot stall a keystroke.
    const SCAN_LIMIT: usize = 100_000;
    let pair = |c: char| match c {
        '(' => Some((')', true)),
        '[' => Some((']', true)),
        '{' => Some(('}', true)),
        ')' => Some(('(', false)),
        ']' => Some(('[', false)),
        '}' => Some(('{', false)),
        _ => None,
    };
    let len = text.len_chars();
    let candidates = [Some(at.0).filter(|&i| i < len), at.0.checked_sub(1)];
    let (pos, open, (close, forward)) =
        candidates.into_iter().flatten().find_map(|i| pair(text.char(i)).map(|p| (i, text.char(i), p)))?;
    let mut depth = 0usize;
    let step = |i: usize| if forward { i.checked_add(1).filter(|&j| j < len) } else { i.checked_sub(1) };
    let mut i = pos;
    for _ in 0..SCAN_LIMIT {
        i = step(i)?;
        let c = text.char(i);
        if c == open {
            depth += 1;
        } else if c == close {
            if depth == 0 {
                return Some((CharIdx(pos), CharIdx(i)));
            }
            depth -= 1;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stops(s: &str, step: fn(&Rope, CharIdx) -> CharIdx, from: usize) -> Vec<usize> {
        let text = Rope::from_str(s);
        let mut at = CharIdx(from);
        let mut out = Vec::new();
        loop {
            let next = step(&text, at);
            if next == at {
                return out;
            }
            out.push(next.0);
            at = next;
        }
    }

    #[test]
    fn word_right_stops_after_words_and_punctuation_runs() {
        //         0123456789012345
        let s = "foo.bar(baz)  qux\nz";
        assert_eq!(stops(s, word_right, 0), vec![3, 4, 7, 8, 11, 12, 17, 18, 19]);
    }

    #[test]
    fn word_left_is_the_mirror_of_word_right() {
        let s = "foo.bar(baz)  qux\nz";
        assert_eq!(stops(s, word_left, s.chars().count()), vec![18, 17, 14, 11, 8, 7, 4, 3, 0]);
    }

    #[test]
    fn a_stray_crlf_in_an_lf_file_never_traps_word_motion() {
        let text = Rope::from_str("ab\r\ncd\n");
        assert_eq!(right(&text, CharIdx(2)), CharIdx(3), "CR and LF are separate characters here");
        assert!(word_right(&text, CharIdx(2)) > CharIdx(2));
        assert_eq!(word_left(&text, CharIdx(4)), CharIdx(3));
        assert_eq!(line_end(&text, CharIdx(0)), CharIdx(3), "the CR is shown, so End lands after it");
    }

    #[test]
    fn smart_home_toggles_between_indent_and_column_zero() {
        let text = Rope::from_str("x\n    let y;\n");
        let mid = CharIdx(2 + 7);
        let indent = smart_home(&text, mid);
        assert_eq!(indent, CharIdx(2 + 4));
        assert_eq!(smart_home(&text, indent), CharIdx(2));
        assert_eq!(smart_home(&text, CharIdx(2)), indent);
    }

    #[test]
    fn line_end_excludes_the_line_break() {
        let text = Rope::from_str("ab\ncd");
        assert_eq!(line_end(&text, CharIdx(0)), CharIdx(2));
        assert_eq!(line_end(&text, CharIdx(4)), CharIdx(5));
    }

    #[test]
    fn word_at_selects_the_run_under_the_cursor() {
        let text = Rope::from_str("let foo_bar = 1;");
        assert_eq!(word_at(&text, CharIdx(6)), (CharIdx(4), CharIdx(11)));
        assert_eq!(word_at(&text, CharIdx(11)), (CharIdx(11), CharIdx(12)), "blank runs are runs too");
        // Past the end of a line, the word to the left is chosen.
        let text = Rope::from_str("abc\n");
        assert_eq!(word_at(&text, CharIdx(3)), (CharIdx(0), CharIdx(3)));
    }

    #[test]
    fn brackets_match_across_nesting_in_both_directions() {
        let text = Rope::from_str("f(a[0], {b})");
        assert_eq!(matching_bracket(&text, CharIdx(1)), Some((CharIdx(1), CharIdx(11))));
        assert_eq!(matching_bracket(&text, CharIdx(12)), Some((CharIdx(11), CharIdx(1))));
        assert_eq!(matching_bracket(&text, CharIdx(8)), Some((CharIdx(8), CharIdx(10))));
        assert_eq!(matching_bracket(&text, CharIdx(5)), Some((CharIdx(5), CharIdx(3))));
        assert_eq!(matching_bracket(&text, CharIdx(7)), None, "no bracket at or before the cursor");
    }
}
