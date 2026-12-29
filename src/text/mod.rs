//! The pure text core: positions, graphemes, the undoable document, cursor
//! motions and editing operations. Nothing here knows about terminals.

pub mod document;
pub mod grapheme;
pub mod motion;
pub mod ops;
pub mod selection;

pub use selection::{Selection, Selections};

/// Index of a `char` (Unicode scalar value) within a document's rope.
///
/// Every document position is a `CharIdx`; byte offsets only exist briefly at
/// boundaries (regex matches, grapheme segmentation) and are converted at once.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CharIdx(pub usize);

/// How indentation is inserted. Display width of a tab is a separate setting.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum IndentStyle {
    Tabs,
    Spaces(u8),
}

impl IndentStyle {
    pub fn unit(self) -> String {
        match self {
            Self::Tabs => "\t".to_owned(),
            Self::Spaces(n) => " ".repeat(n as usize),
        }
    }

    /// Infers the style from the leading whitespace of the first lines of a
    /// file, or `None` when the file has no indented lines to learn from.
    pub fn detect(text: &ropey::Rope) -> Option<Self> {
        const SAMPLE_LINES: usize = 1000;
        let mut tab_lines = 0usize;
        let mut space_lines = 0usize;
        // Histogram of indentation increases between consecutive space-indented lines.
        let mut deltas = [0usize; 9];
        let mut prev_spaces = 0usize;
        for line in text.lines().take(SAMPLE_LINES) {
            let mut chars = line.chars();
            match chars.next() {
                Some('\t') => tab_lines += 1,
                Some(' ') => {
                    let spaces = 1 + chars.take_while(|&c| c == ' ').count();
                    space_lines += 1;
                    if spaces > prev_spaces && spaces - prev_spaces <= 8 {
                        deltas[spaces - prev_spaces] += 1;
                    }
                    prev_spaces = spaces;
                }
                Some('\n') | None => {}
                Some(_) => prev_spaces = 0,
            }
        }
        if tab_lines == 0 && space_lines == 0 {
            return None;
        }
        if tab_lines > space_lines {
            return Some(Self::Tabs);
        }
        let width = (2..=8).max_by_key(|&w| (deltas[w], std::cmp::Reverse(w))).filter(|&w| deltas[w] > 0);
        Some(Self::Spaces(width.unwrap_or(4) as u8))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ropey::Rope;

    #[test]
    fn detects_tab_indented_files() {
        let text = Rope::from_str("fn main() {\n\tlet x = 1;\n\tif x {\n\t\ty();\n\t}\n}\n");
        assert_eq!(IndentStyle::detect(&text), Some(IndentStyle::Tabs));
    }

    #[test]
    fn detects_space_width_from_nesting_steps() {
        let two = Rope::from_str("a:\n  b:\n    c: 1\n  d: 2\n");
        assert_eq!(IndentStyle::detect(&two), Some(IndentStyle::Spaces(2)));
        let four = Rope::from_str("def f():\n    if x:\n        y()\n    return 1\n");
        assert_eq!(IndentStyle::detect(&four), Some(IndentStyle::Spaces(4)));
    }

    #[test]
    fn unindented_files_have_no_opinion() {
        assert_eq!(IndentStyle::detect(&Rope::from_str("a\nb\nc\n")), None);
    }
}
