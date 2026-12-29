//! A single-line text field for prompts and the find panel.

use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LineInput {
    text: String,
    /// Cursor as a byte offset, always on a grapheme boundary.
    cursor: usize,
    /// Prefilled text starts out selected so typing replaces it.
    all_selected: bool,
}

/// What an edit key does to a field.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum InputEdit {
    Left,
    Right,
    WordLeft,
    WordRight,
    Home,
    End,
    Backspace,
    Delete,
    DeleteWordLeft,
    DeleteWordRight,
    SelectAll,
}

impl LineInput {
    pub fn new() -> Self {
        Self::default()
    }

    /// A field holding `text`, all of it selected.
    pub fn prefilled(text: &str) -> Self {
        Self { text: text.to_owned(), cursor: text.len(), all_selected: !text.is_empty() }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn is_all_selected(&self) -> bool {
        self.all_selected
    }

    /// Cursor position in display columns from the start of the field.
    pub fn cursor_col(&self) -> usize {
        unicode_width::UnicodeWidthStr::width(&self.text[..self.cursor])
    }

    pub fn set(&mut self, text: &str) {
        self.text = text.to_owned();
        self.cursor = text.len();
        self.all_selected = false;
    }

    /// Inserts text, keeping only its first line: fields are single-line.
    pub fn insert(&mut self, s: &str) {
        let s = s.lines().next().unwrap_or("");
        if self.all_selected {
            self.text.clear();
            self.cursor = 0;
            self.all_selected = false;
        }
        self.text.insert_str(self.cursor, s);
        self.cursor += s.len();
    }

    pub fn edit(&mut self, e: InputEdit) {
        if self.all_selected {
            self.all_selected = false;
            match e {
                InputEdit::Backspace | InputEdit::Delete | InputEdit::DeleteWordLeft | InputEdit::DeleteWordRight => {
                    self.text.clear();
                    self.cursor = 0;
                    return;
                }
                InputEdit::Left | InputEdit::Home | InputEdit::WordLeft => self.cursor = 0,
                _ => {}
            }
        }
        let prev = self.prev_boundary(self.cursor);
        let next = self.next_boundary(self.cursor);
        match e {
            InputEdit::Left => self.cursor = prev,
            InputEdit::Right => self.cursor = next,
            InputEdit::WordLeft => self.cursor = self.word_left(),
            InputEdit::WordRight => self.cursor = self.word_right(),
            InputEdit::Home => self.cursor = 0,
            InputEdit::End => self.cursor = self.text.len(),
            InputEdit::Backspace => {
                self.text.replace_range(prev..self.cursor, "");
                self.cursor = prev;
            }
            InputEdit::Delete => self.text.replace_range(self.cursor..next, ""),
            InputEdit::DeleteWordLeft => {
                let from = self.word_left();
                self.text.replace_range(from..self.cursor, "");
                self.cursor = from;
            }
            InputEdit::DeleteWordRight => {
                let to = self.word_right();
                self.text.replace_range(self.cursor..to, "");
            }
            InputEdit::SelectAll => self.all_selected = !self.text.is_empty(),
        }
    }

    fn prev_boundary(&self, at: usize) -> usize {
        self.text[..at].grapheme_indices(true).next_back().map_or(0, |(i, _)| i)
    }

    fn next_boundary(&self, at: usize) -> usize {
        self.text[at..].graphemes(true).next().map_or(at, |g| at + g.len())
    }

    fn word_left(&self) -> usize {
        let before = &self.text[..self.cursor];
        let trimmed = before.trim_end();
        trimmed.unicode_word_indices().next_back().map_or(0, |(i, _)| i)
    }

    fn word_right(&self) -> usize {
        let after = &self.text[self.cursor..];
        after.unicode_word_indices().next().map_or(self.text.len(), |(i, w)| self.cursor + i + w.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefilled_text_is_replaced_by_typing() {
        let mut f = LineInput::prefilled("old");
        f.insert("n");
        assert_eq!(f.text(), "n");
    }

    #[test]
    fn moving_keeps_prefilled_text() {
        let mut f = LineInput::prefilled("old");
        f.edit(InputEdit::End);
        f.insert("er");
        assert_eq!(f.text(), "older");
    }

    #[test]
    fn editing_respects_graphemes_and_words() {
        let mut f = LineInput::new();
        f.insert("café e\u{301}");
        f.edit(InputEdit::Backspace);
        assert_eq!(f.text(), "café ");
        f.insert("bar baz");
        f.edit(InputEdit::DeleteWordLeft);
        assert_eq!(f.text(), "café bar ");
        f.edit(InputEdit::Home);
        f.edit(InputEdit::DeleteWordRight);
        assert_eq!(f.text(), " bar ");
    }

    #[test]
    fn pasted_newlines_are_cut_off() {
        let mut f = LineInput::new();
        f.insert("first\nsecond");
        assert_eq!(f.text(), "first");
    }
}
