//! A rope plus a linear undo history.
//!
//! All mutation goes through [`Document::edit`], which records every change so
//! it can be inverted. Each distinct content state gets a fresh [`RevisionId`];
//! comparing ids is how buffers know whether they differ from what was saved.

use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};

use ropey::Rope;

use super::Selections;

/// Identifies one content state. Unique across all documents in the process,
/// so state keyed by a revision can never be mistaken for another document's
/// (e.g. after a buffer reloads its file into a fresh document).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct RevisionId(u64);

impl RevisionId {
    fn fresh() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

/// Edits of the same kind that continue where the previous one left off are
/// merged into one undo step, so undo removes a whole typed run at once.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum EditKind {
    Typing,
    DeleteBackward,
    DeleteForward,
    /// Never merged with neighbours.
    Other,
}

/// One replacement, positioned relative to the text as it was right before it
/// was applied (changes within a revision apply in order).
#[derive(Clone, Debug)]
struct Change {
    at: usize,
    removed: String,
    inserted: String,
}

#[derive(Clone, Debug)]
struct Revision {
    id: RevisionId,
    kind: EditKind,
    changes: Vec<Change>,
    before: Selections,
    after: Selections,
}

#[derive(Debug)]
pub struct Document {
    text: Rope,
    /// The revision of the text this document started with.
    origin: RevisionId,
    undo: Vec<Revision>,
    redo: Vec<Revision>,
    /// Set by anything that should start a new undo step even if the next edit
    /// could otherwise be merged (cursor jumps, saves, undo itself).
    sealed: bool,
    /// Lowest char position changed since the last [`Document::take_dirty`],
    /// so caches derived from the text (highlighting) can refresh from there.
    dirty_from: Option<usize>,
}

/// Handle through which an edit mutates the text; see [`Document::edit`].
pub struct Transaction<'a> {
    text: &'a mut Rope,
    changes: Vec<Change>,
}

impl Transaction<'_> {
    pub fn text(&self) -> &Rope {
        self.text
    }

    pub fn replace(&mut self, range: Range<usize>, with: &str) {
        let removed = self.text.slice(range.clone()).to_string();
        if removed.is_empty() && with.is_empty() {
            return;
        }
        self.text.remove(range.clone());
        self.text.insert(range.start, with);
        self.changes.push(Change { at: range.start, removed, inserted: with.to_owned() });
    }
}

impl Document {
    pub fn new(text: Rope) -> Self {
        Self { text, origin: RevisionId::fresh(), undo: Vec::new(), redo: Vec::new(), sealed: true, dirty_from: None }
    }

    pub fn text(&self) -> &Rope {
        &self.text
    }

    pub fn revision(&self) -> RevisionId {
        self.undo.last().map_or(self.origin, |r| r.id)
    }

    pub fn seal(&mut self) {
        self.sealed = true;
    }

    pub fn take_dirty(&mut self) -> Option<usize> {
        self.dirty_from.take()
    }

    fn mark_dirty<'a>(&mut self, changes: impl IntoIterator<Item = &'a Change>) {
        let lowest = changes.into_iter().map(|c| c.at).min();
        self.dirty_from = match (self.dirty_from, lowest) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
    }

    /// Runs `f` against the text, records what it changed as one undo step and
    /// returns the selection `f` produced. Edits that change nothing leave the
    /// history untouched.
    pub fn edit(
        &mut self,
        kind: EditKind,
        before: &Selections,
        f: impl FnOnce(&mut Transaction<'_>) -> Selections,
    ) -> Selections {
        let mut tx = Transaction { text: &mut self.text, changes: Vec::new() };
        let after = f(&mut tx);
        let changes = tx.changes;
        let after = after.clamped(self.text.len_chars());
        if changes.is_empty() {
            return after;
        }
        self.redo.clear();
        self.mark_dirty(&changes);
        let id = RevisionId::fresh();
        match self.undo.last_mut() {
            Some(last) if !self.sealed && kind != EditKind::Other && last.kind == kind && last.after == *before => {
                last.changes.extend(changes);
                last.after = after.clone();
                last.id = id;
            }
            _ => self.undo.push(Revision { id, kind, changes, before: before.clone(), after: after.clone() }),
        }
        self.sealed = false;
        after
    }

    /// Reverts the latest undo step, returning the selection from before it.
    pub fn undo(&mut self) -> Option<Selections> {
        let rev = self.undo.pop()?;
        for c in rev.changes.iter().rev() {
            self.text.remove(c.at..c.at + c.inserted.chars().count());
            self.text.insert(c.at, &c.removed);
        }
        let before = rev.before.clone();
        self.mark_dirty(&rev.changes);
        self.redo.push(rev);
        self.sealed = true;
        Some(before)
    }

    /// Re-applies the latest undone step, returning the selection after it.
    pub fn redo(&mut self) -> Option<Selections> {
        let rev = self.redo.pop()?;
        for c in &rev.changes {
            self.text.remove(c.at..c.at + c.removed.chars().count());
            self.text.insert(c.at, &c.inserted);
        }
        let after = rev.after.clone();
        self.mark_dirty(&rev.changes);
        self.undo.push(rev);
        self.sealed = true;
        Some(after)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::{CharIdx, Selection};

    fn type_char(doc: &mut Document, sel: Selections, c: &str) -> Selections {
        let at = sel.primary().head.0;
        doc.edit(EditKind::Typing, &sel, |tx| {
            tx.replace(at..at, c);
            Selections::point(CharIdx(at + 1))
        })
    }

    fn cursor(at: usize) -> Selections {
        Selections::point(CharIdx(at))
    }

    #[test]
    fn undo_and_redo_restore_text_and_selection_exactly() {
        let mut doc = Document::new(Rope::from_str("hello world"));
        let before = Selections::single(Selection::new(CharIdx(0), CharIdx(5)));
        let after = doc.edit(EditKind::Other, &before, |tx| {
            tx.replace(0..5, "goodbye");
            tx.replace(tx.text().len_chars()..tx.text().len_chars(), "!");
            cursor(7)
        });
        assert_eq!(doc.text().to_string(), "goodbye world!");
        assert_eq!(doc.undo(), Some(before));
        assert_eq!(doc.text().to_string(), "hello world");
        assert_eq!(doc.redo(), Some(after));
        assert_eq!(doc.text().to_string(), "goodbye world!");
    }

    #[test]
    fn a_continuous_typing_run_is_one_undo_step() {
        let mut doc = Document::new(Rope::new());
        let mut sel = cursor(0);
        for c in ["a", "b", "c"] {
            sel = type_char(&mut doc, sel, c);
        }
        assert_eq!(doc.text().to_string(), "abc");
        doc.undo();
        assert_eq!(doc.text().to_string(), "");
    }

    #[test]
    fn sealing_or_jumping_splits_typing_runs() {
        let mut doc = Document::new(Rope::new());
        let sel = type_char(&mut doc, cursor(0), "a");
        doc.seal();
        type_char(&mut doc, sel, "b");
        // Typing at a different place than where the last run ended.
        type_char(&mut doc, cursor(0), "c");
        assert_eq!(doc.text().to_string(), "cab");
        doc.undo();
        assert_eq!(doc.text().to_string(), "ab");
        doc.undo();
        assert_eq!(doc.text().to_string(), "a");
    }

    #[test]
    fn revision_ids_identify_content_states() {
        let mut doc = Document::new(Rope::new());
        let saved = doc.revision();
        let sel = type_char(&mut doc, cursor(0), "a");
        let one = doc.revision();
        assert_ne!(one, saved);
        // Merged typing still yields a new state.
        type_char(&mut doc, sel, "b");
        assert_ne!(doc.revision(), one);
        doc.undo();
        assert_eq!(doc.revision(), saved);
        doc.redo();
        assert_ne!(doc.revision(), saved);
    }

    #[test]
    fn revision_ids_are_unique_across_documents() {
        // A reloaded buffer gets a new document; caches keyed by revision
        // must not mistake it for the old one.
        assert_ne!(Document::new(Rope::from_str("a")).revision(), Document::new(Rope::from_str("a")).revision());
    }

    #[test]
    fn new_edits_discard_the_redo_branch() {
        let mut doc = Document::new(Rope::new());
        type_char(&mut doc, cursor(0), "a");
        doc.undo();
        type_char(&mut doc, cursor(0), "b");
        assert_eq!(doc.redo(), None);
        assert_eq!(doc.text().to_string(), "b");
    }

    #[test]
    fn dirty_watermark_reports_the_lowest_change_once() {
        let mut doc = Document::new(Rope::from_str("abcdef"));
        doc.edit(EditKind::Other, &cursor(0), |tx| {
            tx.replace(4..4, "x");
            tx.replace(2..2, "y");
            cursor(0)
        });
        assert_eq!(doc.take_dirty(), Some(2));
        assert_eq!(doc.take_dirty(), None);
        doc.undo();
        assert_eq!(doc.take_dirty(), Some(2));
    }

    #[test]
    fn no_op_edits_leave_no_history() {
        let mut doc = Document::new(Rope::from_str("x"));
        let rev = doc.revision();
        doc.edit(EditKind::Other, &cursor(0), |tx| {
            tx.replace(0..0, "");
            cursor(0)
        });
        assert_eq!(doc.revision(), rev);
        assert_eq!(doc.undo(), None);
    }
}
