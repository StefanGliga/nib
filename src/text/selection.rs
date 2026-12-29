//! Selections and multi-cursor selection sets.

use std::ops::Range;

use ropey::Rope;

use super::{CharIdx, motion};

/// One selection: the `anchor` stays put while the `head` (the visible
/// cursor) moves. An empty selection is a plain cursor.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    pub anchor: CharIdx,
    pub head: CharIdx,
    /// Display column that vertical motion tries to return to, remembered so
    /// that moving through a short line does not lose the column. Cleared by
    /// every other motion and edit.
    pub goal: Option<usize>,
}

impl Selection {
    pub fn point(at: CharIdx) -> Self {
        Self { anchor: at, head: at, goal: None }
    }

    pub fn new(anchor: CharIdx, head: CharIdx) -> Self {
        Self { anchor, head, goal: None }
    }

    pub fn is_empty(self) -> bool {
        self.anchor == self.head
    }

    pub fn start(self) -> CharIdx {
        self.anchor.min(self.head)
    }

    pub fn end(self) -> CharIdx {
        self.anchor.max(self.head)
    }

    pub fn range(self) -> Range<usize> {
        self.start().0..self.end().0
    }

    /// Moves the head; the anchor follows unless the selection is extended.
    pub fn moved_to(self, head: CharIdx, extend: bool) -> Self {
        if extend { Self::new(self.anchor, head) } else { Self::point(head) }
    }

    pub fn with_goal(self, goal: usize) -> Self {
        Self { goal: Some(goal), ..self }
    }

    fn clamped(self, len_chars: usize) -> Self {
        let clamp = |c: CharIdx| CharIdx(c.0.min(len_chars));
        Self { anchor: clamp(self.anchor), head: clamp(self.head), goal: self.goal }
    }
}

/// A set of selections, one of them primary (the one the view follows).
///
/// Invariant, upheld by every constructor: non-empty, sorted by position,
/// and no two selections overlap, so edits at each of them are independent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selections {
    ranges: Vec<Selection>,
    primary: usize,
}

impl Selections {
    pub fn single(sel: Selection) -> Self {
        Self { ranges: vec![sel], primary: 0 }
    }

    pub fn point(at: CharIdx) -> Self {
        Self::single(Selection::point(at))
    }

    /// Builds a set from arbitrary selections: sorts them and merges any that
    /// overlap (or cursors that coincide). `primary` indexes into `ranges`;
    /// the merged selection containing it becomes primary.
    ///
    /// # Panics
    /// If `ranges` is empty; callers always derive sets from existing ones.
    pub fn new(ranges: Vec<Selection>, primary: usize) -> Self {
        assert!(!ranges.is_empty(), "a selection set always has a selection");
        let primary_sel = ranges[primary.min(ranges.len() - 1)];
        let mut order: Vec<Selection> = ranges;
        order.sort_by_key(|s| (s.start(), s.end()));
        let mut merged: Vec<Selection> = Vec::with_capacity(order.len());
        let mut primary_at = 0;
        for sel in order {
            let is_primary = sel == primary_sel;
            match merged.last_mut() {
                Some(last) if overlaps(*last, sel) => {
                    let (start, end) = (last.start(), last.end().max(sel.end()));
                    // Keep the direction of the selection that started first.
                    *last = if last.head < last.anchor { Selection::new(end, start) } else { Selection::new(start, end) };
                }
                _ => merged.push(sel),
            }
            if is_primary {
                primary_at = merged.len() - 1;
            }
        }
        Self { ranges: merged, primary: primary_at }
    }

    pub fn primary(&self) -> Selection {
        self.ranges[self.primary]
    }

    pub fn primary_index(&self) -> usize {
        self.primary
    }

    pub fn len(&self) -> usize {
        self.ranges.len()
    }

    pub fn iter(&self) -> impl DoubleEndedIterator<Item = Selection> + '_ {
        self.ranges.iter().copied()
    }

    #[cfg(test)]
    pub fn as_slice(&self) -> &[Selection] {
        &self.ranges
    }

    /// Applies `f` to every selection, keeping the primary one primary.
    pub fn map(&self, f: impl FnMut(Selection) -> Selection) -> Self {
        Self::new(self.ranges.iter().copied().map(f).collect(), self.primary)
    }

    /// Adds a selection and makes it primary.
    pub fn with(&self, sel: Selection) -> Self {
        let mut ranges = self.ranges.clone();
        ranges.push(sel);
        let primary = ranges.len() - 1;
        Self::new(ranges, primary)
    }

    /// Replaces the primary selection (e.g. while dragging it out with the mouse).
    pub fn with_primary(&self, sel: Selection) -> Self {
        let mut ranges = self.ranges.clone();
        ranges[self.primary] = sel;
        Self::new(ranges, self.primary)
    }

    /// Drops every selection but the primary one.
    pub fn primary_only(&self) -> Self {
        Self::single(self.primary())
    }

    pub fn clamped(&self, len_chars: usize) -> Self {
        self.map(|s| s.clamped(len_chars))
    }
}

fn overlaps(a: Selection, b: Selection) -> bool {
    // `b` starts at or after `a`. Touching non-empty selections stay apart;
    // a cursor touching a selection is absorbed into it.
    b.start() < a.end() || (b.start() == a.end() && (a.is_empty() || b.is_empty()))
}

/// Ctrl+D: with an empty primary cursor, selects the word under it; otherwise
/// adds a selection at the next occurrence of the primary selection's text
/// (case-sensitive, wrapping around), if one is not selected already.
pub fn add_next_occurrence(text: &Rope, sels: &Selections) -> Selections {
    let primary = sels.primary();
    if primary.is_empty() {
        let (start, end) = motion::word_at(text, primary.head);
        return sels.map(|s| if s == primary { Selection::new(start, end) } else { s });
    }
    let needle: String = text.slice(primary.range()).into();
    let haystack = text.to_string();
    let n = primary.range().len();
    let taken = |s: CharIdx| sels.iter().any(|t| t.start() == s && t.end().0 == s.0 + n);
    let starts: Vec<CharIdx> = haystack.match_indices(&needle).map(|(b, _)| CharIdx(text.byte_to_char(b))).collect();
    // Continue after the most recently added selection (the primary one),
    // wrapping around, and skip occurrences that are already selected.
    let after = starts.partition_point(|&s| s < primary.end());
    let next = starts[after..].iter().chain(&starts[..after]).copied().find(|&s| !taken(s));
    match next {
        Some(start) => sels.with(Selection::new(start, CharIdx(start.0 + n))),
        None => sels.clone(),
    }
}

/// Selects every occurrence of the primary selection's text (or of the word
/// under an empty primary cursor).
pub fn select_all_occurrences(text: &Rope, sels: &Selections) -> Selections {
    let primary = sels.primary();
    let (start, end) = if primary.is_empty() { motion::word_at(text, primary.head) } else { (primary.start(), primary.end()) };
    if start == end {
        return sels.clone();
    }
    let needle: String = text.slice(start.0..end.0).into();
    let haystack = text.to_string();
    let n = end.0 - start.0;
    let ranges: Vec<Selection> = haystack
        .match_indices(&needle)
        .map(|(b, _)| {
            let s = CharIdx(text.byte_to_char(b));
            Selection::new(s, CharIdx(s.0 + n))
        })
        .collect();
    let primary = ranges.iter().position(|s| s.start() == start).unwrap_or(0);
    Selections::new(ranges, primary)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sel(a: usize, h: usize) -> Selection {
        Selection::new(CharIdx(a), CharIdx(h))
    }

    #[test]
    fn sets_are_sorted_and_merge_overlaps_but_keep_the_primary() {
        let set = Selections::new(vec![sel(10, 12), sel(0, 3), sel(2, 5), sel(10, 10)], 3);
        assert_eq!(set.as_slice(), &[sel(0, 5), sel(10, 12)]);
        assert_eq!(set.primary(), sel(10, 12), "the cursor merged into the selection it touched");
    }

    #[test]
    fn touching_selections_stay_separate_but_coinciding_cursors_merge() {
        let set = Selections::new(vec![sel(0, 2), sel(2, 4)], 0);
        assert_eq!(set.len(), 2);
        let set = Selections::new(vec![sel(3, 3), sel(3, 3), sel(1, 1)], 0);
        assert_eq!(set.as_slice(), &[sel(1, 1), sel(3, 3)]);
    }

    #[test]
    fn merging_keeps_the_direction_of_the_first_selection() {
        let set = Selections::new(vec![sel(4, 0), sel(2, 6)], 0);
        assert_eq!(set.as_slice(), &[sel(6, 0)]);
    }

    #[test]
    fn next_occurrence_selects_the_word_then_adds_matches_wrapping_around() {
        let text = Rope::from_str("foo bar foo baz foo");
        let s = add_next_occurrence(&text, &Selections::point(CharIdx(9)));
        assert_eq!(s.as_slice(), &[sel(8, 11)]);
        let s = add_next_occurrence(&text, &s);
        assert_eq!(s.as_slice(), &[sel(8, 11), sel(16, 19)]);
        let s = add_next_occurrence(&text, &s);
        assert_eq!(s.as_slice(), &[sel(0, 3), sel(8, 11), sel(16, 19)]);
        assert_eq!(s.primary(), sel(0, 3));
        assert_eq!(add_next_occurrence(&text, &s), s, "all occurrences already selected");
    }

    #[test]
    fn next_occurrence_keeps_going_after_wrapping_around() {
        let text = Rope::from_str("foo X foo Y foo Z foo");
        let mut s = Selections::single(sel(12, 15));
        for _ in 0..3 {
            s = add_next_occurrence(&text, &s);
        }
        assert_eq!(s.as_slice(), &[sel(0, 3), sel(6, 9), sel(12, 15), sel(18, 21)]);
    }

    #[test]
    fn select_all_occurrences_finds_every_match() {
        let text = Rope::from_str("ab x ab y ab");
        let s = select_all_occurrences(&text, &Selections::single(sel(5, 7)));
        assert_eq!(s.as_slice(), &[sel(0, 2), sel(5, 7), sel(10, 12)]);
        assert_eq!(s.primary(), sel(5, 7));
    }
}
