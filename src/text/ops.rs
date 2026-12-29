//! Editing operations over every selection at once (multi-cursor).
//!
//! Each operation first computes, against the unchanged text, a [`Patch`]
//! per cursor (or per group of lines for line-wise operations): the changes
//! to make and where its selections end up. [`apply`] then merges the
//! patches in document order, applies them as one undo step and shifts each
//! selection by the net size of the changes before it. Computing everything
//! against one snapshot keeps every operation a pure function of
//! (text, selections) and makes the bookkeeping linear in the cursor count.

use std::ops::Range;

use ropey::Rope;
use unicode_segmentation::UnicodeSegmentation;

use super::document::{Document, EditKind};
use super::{CharIdx, IndentStyle, Selection, Selections, grapheme, motion};

/// Whether clipboard text is a run of characters or whole lines. Whole lines
/// (copied without a selection) paste above the cursor line, like VS Code.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ClipKind {
    Chars,
    Lines,
}

/// Clipboard contents: one piece per selection it was copied from, so that
/// copying with N cursors and pasting with N cursors gives each its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Clip {
    pub pieces: Vec<String>,
    pub kind: ClipKind,
}

impl Clip {
    pub fn chars(text: String) -> Self {
        Self { pieces: vec![text], kind: ClipKind::Chars }
    }

    /// The contents as one text, as other programs see it.
    pub fn text(&self) -> String {
        match self.kind {
            ClipKind::Chars => self.pieces.join("\n"),
            ClipKind::Lines => self.pieces.concat(),
        }
    }
}

/// How a language writes comments, for the toggle-comment command.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum CommentStyle {
    Line(&'static str),
    Block(&'static str, &'static str),
}

type Change = (Range<usize>, String);

/// The edit for one cursor or line group, in coordinates of the original
/// text. `sels` are where `origin`'s selections end up when only `changes`
/// are applied; `origin` is kept in case the patch must be dropped.
struct Patch {
    origin: Vec<Selection>,
    changes: Vec<Change>,
    sels: Vec<Selection>,
}

fn char_len(s: &str) -> usize {
    s.chars().count()
}

/// Maps a position through sorted, non-overlapping changes. A position at an
/// insertion point stays before the insertion; one inside a replaced range
/// collapses to its start.
fn map_pos(pos: CharIdx, changes: &[Change]) -> CharIdx {
    let mut delta = 0isize;
    for (range, inserted) in changes {
        if pos.0 <= range.start {
            break;
        }
        if pos.0 < range.end {
            return CharIdx(range.start.saturating_add_signed(delta));
        }
        delta += char_len(inserted) as isize - range.len() as isize;
    }
    CharIdx(pos.0.saturating_add_signed(delta))
}

fn map_sel(sel: Selection, changes: &[Change]) -> Selection {
    Selection::new(map_pos(sel.anchor, changes), map_pos(sel.head, changes))
}

fn shift_sel(sel: Selection, delta: isize) -> Selection {
    let shift = |c: CharIdx| CharIdx(c.0.saturating_add_signed(delta));
    Selection::new(shift(sel.anchor), shift(sel.head))
}

/// Applies patches (in document order) as one undo step.
///
/// Two cursors can reach into the same text (e.g. Ctrl+Backspace with two
/// cursors in one word). Overlapping deletions merge into one deletion of
/// their union; any other overlapping patch is dropped and its cursors just
/// follow the surrounding edits.
fn apply(doc: &mut Document, before: &Selections, kind: EditKind, patches: Vec<Patch>) -> Selections {
    let mut accepted: Vec<Change> = Vec::new();
    let mut sels = Vec::with_capacity(before.len());
    let mut delta = 0isize;
    for patch in patches {
        let last_end = accepted.last().map_or(0, |(r, _)| r.end);
        if patch.changes.first().is_none_or(|(r, _)| r.start >= last_end) {
            sels.extend(patch.sels.into_iter().map(|s| shift_sel(s, delta)));
            for (range, inserted) in patch.changes {
                delta += char_len(&inserted) as isize - range.len() as isize;
                accepted.push((range, inserted));
            }
            continue;
        }
        if let ([(range, inserted)], Some((last, last_inserted))) = (patch.changes.as_slice(), accepted.last_mut())
            && inserted.is_empty()
            && last_inserted.is_empty()
        {
            let grown = range.end.saturating_sub(last.end);
            last.end += grown;
            delta -= grown as isize;
        }
        sels.extend(patch.origin.into_iter().map(|s| map_sel(s, &accepted)));
    }
    doc.edit(kind, before, |tx| {
        for (range, inserted) in accepted.iter().rev() {
            tx.replace(range.clone(), inserted);
        }
        Selections::new(sels, before.primary_index())
    })
}

/// One patch per selection, from a function giving its changes and its new
/// selection (as if only its own changes were applied).
fn per_selection(text: &Rope, sels: &Selections, mut f: impl FnMut(&Rope, Selection) -> (Vec<Change>, Selection)) -> Vec<Patch> {
    sels.iter()
        .map(|sel| {
            let (changes, new) = f(text, sel);
            Patch { origin: vec![sel], changes, sels: vec![new] }
        })
        .collect()
}

fn replace_with(sel: Selection, s: &str) -> (Vec<Change>, Selection) {
    (vec![(sel.range(), s.to_owned())], Selection::point(CharIdx(sel.start().0 + char_len(s))))
}

/// The inclusive range of lines a selection touches. A selection ending at
/// the very start of a line does not include that line.
pub fn line_span(text: &Rope, sel: Selection) -> (usize, usize) {
    let first = text.char_to_line(sel.start().0);
    let mut last = text.char_to_line(sel.end().0);
    if last > first && text.line_to_char(last) == sel.end().0 {
        last -= 1;
    }
    (first, last)
}

/// Selections grouped by the lines they touch, so that line-wise operations
/// handle each line once however many cursors are on it.
struct LineGroup {
    first: usize,
    last: usize,
    sels: Vec<Selection>,
}

fn line_groups(text: &Rope, sels: &Selections, merge_adjacent: bool) -> Vec<LineGroup> {
    let mut groups: Vec<LineGroup> = Vec::new();
    for sel in sels.iter() {
        let (first, last) = line_span(text, sel);
        match groups.last_mut() {
            Some(g) if first <= g.last + usize::from(merge_adjacent) => {
                g.last = g.last.max(last);
                g.sels.push(sel);
            }
            _ => groups.push(LineGroup { first, last, sels: vec![sel] }),
        }
    }
    groups
}

/// Char range of lines `first..=last`, including the final line break if any.
fn lines_range(text: &Rope, first: usize, last: usize) -> Range<usize> {
    text.line_to_char(first)..text.line_to_char((last + 1).min(text.len_lines()))
}

fn leading_ws(text: &Rope, line: usize) -> String {
    text.line(line).chars().take_while(|&c| c == ' ' || c == '\t').collect()
}

fn is_blank_line(text: &Rope, line: usize) -> bool {
    text.line(line).chars().all(char::is_whitespace)
}

/// Replaces every selection with `s`. Typed characters merge into one undo step.
pub fn insert(doc: &mut Document, sels: &Selections, s: &str) -> Selections {
    let typing = sels.iter().all(Selection::is_empty) && !s.contains('\n') && s.graphemes(true).count() == 1;
    let kind = if typing { EditKind::Typing } else { EditKind::Other };
    let patches = per_selection(doc.text(), sels, |_, sel| replace_with(sel, s));
    apply(doc, sels, kind, patches)
}

fn delete_kind(sels: &Selections, kind: EditKind) -> EditKind {
    if sels.iter().all(Selection::is_empty) { kind } else { EditKind::Other }
}

/// Backspace. Inside space-only indentation it removes back to the previous
/// tab stop, so space-indented code feels like tab-indented code.
pub fn backspace(doc: &mut Document, sels: &Selections, indent: IndentStyle) -> Selections {
    let patches = per_selection(doc.text(), sels, |text, sel| {
        if !sel.is_empty() {
            return replace_with(sel, "");
        }
        let at = sel.head;
        if at.0 == 0 {
            return (vec![], sel);
        }
        let line_start = motion::line_start(text, at);
        let col = at.0 - line_start.0;
        let in_space_indent = col > 0 && (line_start.0..at.0).all(|i| text.char(i) == ' ');
        let from = match indent {
            IndentStyle::Spaces(n) if in_space_indent && n > 0 => {
                let n = n as usize;
                CharIdx(at.0 - if col.is_multiple_of(n) { n } else { col % n })
            }
            _ => grapheme::prev_boundary(text, at),
        };
        (vec![(from.0..at.0, String::new())], Selection::point(from))
    });
    apply(doc, sels, delete_kind(sels, EditKind::DeleteBackward), patches)
}

pub fn delete_forward(doc: &mut Document, sels: &Selections) -> Selections {
    let patches = per_selection(doc.text(), sels, |text, sel| {
        if !sel.is_empty() {
            return replace_with(sel, "");
        }
        let to = grapheme::next_boundary(text, sel.head);
        (vec![(sel.head.0..to.0, String::new())], Selection::point(sel.head))
    });
    apply(doc, sels, delete_kind(sels, EditKind::DeleteForward), patches)
}

pub fn delete_word_left(doc: &mut Document, sels: &Selections) -> Selections {
    let patches = per_selection(doc.text(), sels, |text, sel| {
        let range = if sel.is_empty() { Selection::new(motion::word_left(text, sel.head), sel.head) } else { sel };
        replace_with(range, "")
    });
    apply(doc, sels, EditKind::Other, patches)
}

pub fn delete_word_right(doc: &mut Document, sels: &Selections) -> Selections {
    let patches = per_selection(doc.text(), sels, |text, sel| {
        let range = if sel.is_empty() { Selection::new(sel.head, motion::word_right(text, sel.head)) } else { sel };
        replace_with(range, "")
    });
    apply(doc, sels, EditKind::Other, patches)
}

/// Enter: keeps the current indentation, adds a level after an opening
/// bracket and, between a bracket pair, puts the closer on its own line.
pub fn newline(doc: &mut Document, sels: &Selections, indent: IndentStyle) -> Selections {
    let patches = per_selection(doc.text(), sels, |text, sel| {
        let start = sel.start();
        let line = text.char_to_line(start.0);
        let line_start = text.line_to_char(line);
        let base: String = leading_ws(text, line).chars().take(start.0 - line_start).collect();
        let before = (line_start..start.0).rev().map(|i| text.char(i)).find(|c| !c.is_whitespace());
        let after = (sel.end().0 < text.len_chars()).then(|| text.char(sel.end().0));
        let opens = matches!(before, Some('{' | '[' | '('));
        let closes = matches!((before, after), (Some('{'), Some('}')) | (Some('['), Some(']')) | (Some('('), Some(')')));
        let inner = if opens { format!("{base}{}", indent.unit()) } else { base.clone() };
        let inserted = if closes { format!("\n{inner}\n{base}") } else { format!("\n{inner}") };
        let cursor = CharIdx(start.0 + 1 + char_len(&inner));
        (vec![(sel.range(), inserted)], Selection::point(cursor))
    });
    apply(doc, sels, EditKind::Other, patches)
}

/// Tab: indents the touched lines when any selection spans lines, otherwise
/// inserts indentation up to the next tab stop at every cursor.
pub fn tab(doc: &mut Document, sels: &Selections, indent: IndentStyle) -> Selections {
    if sels.iter().any(|s| {
        let (first, last) = line_span(doc.text(), s);
        first != last
    }) {
        return indent_lines(doc, sels, indent);
    }
    let patches = per_selection(doc.text(), sels, |text, sel| {
        let unit = match indent {
            IndentStyle::Tabs => "\t".to_owned(),
            IndentStyle::Spaces(n) => {
                let n = (n as usize).max(1);
                let col = sel.start().0 - motion::line_start(text, sel.start()).0;
                " ".repeat(n - col % n)
            }
        };
        replace_with(sel, &unit)
    });
    apply(doc, sels, EditKind::Other, patches)
}

/// One patch per line group, from a function giving the group's changes;
/// the group's selections are mapped through them.
fn per_line_group(
    text: &Rope,
    sels: &Selections,
    merge_adjacent: bool,
    mut f: impl FnMut(&Rope, &LineGroup) -> Vec<Change>,
) -> Vec<Patch> {
    line_groups(text, sels, merge_adjacent)
        .into_iter()
        .map(|g| {
            let changes = f(text, &g);
            let sels = g.sels.iter().map(|&s| map_sel(s, &changes)).collect();
            Patch { origin: g.sels, changes, sels }
        })
        .collect()
}

pub fn indent_lines(doc: &mut Document, sels: &Selections, indent: IndentStyle) -> Selections {
    let unit = indent.unit();
    let patches = per_line_group(doc.text(), sels, false, |text, g| {
        (g.first..=g.last)
            // Leave empty lines alone rather than adding trailing blanks.
            .filter(|&l| motion::line_content_end(text, l).0 > text.line_to_char(l))
            .map(|l| {
                let at = text.line_to_char(l);
                (at..at, unit.clone())
            })
            .collect()
    });
    apply(doc, sels, EditKind::Other, patches)
}

pub fn outdent_lines(doc: &mut Document, sels: &Selections, indent: IndentStyle) -> Selections {
    let width = match indent {
        IndentStyle::Tabs => 1,
        IndentStyle::Spaces(n) => n as usize,
    };
    let patches = per_line_group(doc.text(), sels, false, |text, g| {
        (g.first..=g.last)
            .filter_map(|l| {
                let ws = leading_ws(text, l);
                let remove = match ws.chars().next() {
                    Some('\t') => 1,
                    Some(' ') => ws.chars().take(width).take_while(|&c| c == ' ').count(),
                    _ => 0,
                };
                let at = text.line_to_char(l);
                (remove > 0).then(|| (at..at + remove, String::new()))
            })
            .collect()
    });
    apply(doc, sels, EditKind::Other, patches)
}

pub fn toggle_comment(doc: &mut Document, sels: &Selections, style: CommentStyle) -> Selections {
    match style {
        CommentStyle::Line(token) => toggle_line_comment(doc, sels, token),
        CommentStyle::Block(open, close) => toggle_block_comment(doc, sels, open, close),
    }
}

fn toggle_line_comment(doc: &mut Document, sels: &Selections, token: &str) -> Selections {
    let text = doc.text();
    let groups = line_groups(text, sels, false);
    let content_lines = || groups.iter().flat_map(|g| g.first..=g.last).filter(|&l| !is_blank_line(text, l));
    if content_lines().next().is_none() {
        return sels.clone();
    }
    let starts_with_token = |l: usize| {
        let ws = char_len(&leading_ws(text, l));
        let start = text.line_to_char(l) + ws;
        let end = (start + char_len(token)).min(text.len_chars());
        text.slice(start..end) == token
    };
    // One decision for all cursors, like VS Code: uncomment only if every
    // non-blank touched line is already commented.
    let uncomment = content_lines().all(starts_with_token);
    let patches = per_line_group(text, sels, false, |text, g| {
        let lines: Vec<usize> = (g.first..=g.last).filter(|&l| !is_blank_line(text, l)).collect();
        // Markers line up at the group's shallowest indentation.
        let column = lines.iter().map(|&l| char_len(&leading_ws(text, l))).min().unwrap_or(0);
        lines
            .into_iter()
            .map(|l| {
                let line_start = text.line_to_char(l);
                if uncomment {
                    let at = line_start + char_len(&leading_ws(text, l));
                    let after = at + char_len(token);
                    let space = usize::from(after < text.len_chars() && text.char(after) == ' ');
                    (at..after + space, String::new())
                } else {
                    (line_start + column..line_start + column, format!("{token} "))
                }
            })
            .collect()
    });
    apply(doc, sels, EditKind::Other, patches)
}

fn toggle_block_comment(doc: &mut Document, sels: &Selections, open: &str, close: &str) -> Selections {
    let patches = per_selection(doc.text(), sels, |text, sel| {
        // Without a selection, the current line's content (minus indentation) is the target.
        let target = if sel.is_empty() {
            let line = text.char_to_line(sel.head.0);
            let start = text.line_to_char(line) + char_len(&leading_ws(text, line));
            Selection::new(CharIdx(start), motion::line_content_end(text, line))
        } else {
            sel
        };
        let content: String = text.slice(target.range()).into();
        let trimmed = content.trim();
        if trimmed.is_empty() {
            return (vec![], sel);
        }
        let lead = char_len(&content[..content.len() - content.trim_start().len()]);
        let body_start = target.start().0 + lead;
        let body = body_start..body_start + char_len(trimmed);
        let replacement = match trimmed.strip_prefix(open).and_then(|t| t.strip_suffix(close)) {
            Some(inner) => {
                let inner = inner.strip_prefix(' ').unwrap_or(inner);
                inner.strip_suffix(' ').unwrap_or(inner).to_owned()
            }
            None => format!("{open} {trimmed} {close}"),
        };
        let new = Selection::new(CharIdx(body_start), CharIdx(body_start + char_len(&replacement)));
        (vec![(body, replacement)], new)
    });
    apply(doc, sels, EditKind::Other, patches)
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
}

/// Index of the last line that has content or a break; the empty "line"
/// after a trailing break cannot be moved.
fn last_real_line(text: &Rope) -> usize {
    let lines = text.len_lines();
    let trailing_break = text.len_chars() > 0 && text.char(text.len_chars() - 1) == '\n';
    lines - 1 - usize::from(trailing_break && lines > 1)
}

/// Alt+Up/Down: swaps each block of touched lines with the line above or
/// below. If any block is already at the edge, nothing moves, so blocks keep
/// their relative positions.
pub fn move_lines(doc: &mut Document, sels: &Selections, dir: Direction) -> Selections {
    let text = doc.text();
    let groups = line_groups(text, sels, true);
    let blocked = match dir {
        Direction::Up => groups.first().is_some_and(|g| g.first == 0),
        Direction::Down => groups.last().is_some_and(|g| g.last >= last_real_line(text)),
    };
    if blocked {
        return sels.clone();
    }
    let patches = groups
        .into_iter()
        .map(|g| {
            let block = lines_range(text, g.first, g.last);
            let block_text: String = text.slice(block.clone()).into();
            let (range, new, delta) = match dir {
                Direction::Up => {
                    let prev = lines_range(text, g.first - 1, g.first - 1);
                    let prev_text: String = text.slice(prev.clone()).into();
                    let new = if block_text.ends_with('\n') {
                        block_text + &prev_text
                    } else {
                        format!("{block_text}\n{}", prev_text.trim_end_matches('\n'))
                    };
                    (prev.start..block.end, new, -(char_len(&prev_text) as isize))
                }
                Direction::Down => {
                    let next = lines_range(text, g.last + 1, g.last + 1);
                    let next_text: String = text.slice(next.clone()).into();
                    let (new, delta) = if next_text.ends_with('\n') {
                        (next_text.clone() + &block_text, char_len(&next_text))
                    } else {
                        (format!("{next_text}\n{}", block_text.trim_end_matches('\n')), char_len(&next_text) + 1)
                    };
                    (block.start..next.end, new, delta as isize)
                }
            };
            let sels = g.sels.iter().map(|&s| shift_sel(s, delta)).collect();
            Patch { origin: g.sels, changes: vec![(range, new)], sels }
        })
        .collect();
    apply(doc, sels, EditKind::Other, patches)
}

/// Duplicates each selected text, or the touched lines where nothing within
/// a single line is selected. Selections move onto the copies.
pub fn duplicate(doc: &mut Document, sels: &Selections) -> Selections {
    let text = doc.text();
    let patches = line_groups(text, sels, true)
        .into_iter()
        .map(|g| {
            let inline = match g.sels.as_slice() {
                [only] => !only.is_empty() && g.first == g.last,
                _ => false,
            };
            if inline {
                let sel = g.sels[0];
                let copy: String = text.slice(sel.range()).into();
                let n = char_len(&copy) as isize;
                return Patch { changes: vec![(sel.end().0..sel.end().0, copy)], sels: vec![shift_sel(sel, n)], origin: g.sels };
            }
            let block = lines_range(text, g.first, g.last);
            let block_text: String = text.slice(block.clone()).into();
            // The last line of a file may lack a break; the copy then needs one in front.
            let inserted = if block_text.ends_with('\n') { block_text } else { format!("\n{block_text}") };
            let n = char_len(&inserted) as isize;
            let sels = g.sels.iter().map(|&s| shift_sel(s, n)).collect();
            Patch { changes: vec![(block.end..block.end, inserted)], sels, origin: g.sels }
        })
        .collect();
    apply(doc, sels, EditKind::Other, patches)
}

/// Deletes the touched lines entirely, leaving each cursor at the start of
/// the line that ends up where its lines were.
pub fn delete_lines(doc: &mut Document, sels: &Selections) -> Selections {
    let patches = per_line_group(doc.text(), sels, true, |text, g| {
        let mut range = lines_range(text, g.first, g.last);
        if range.start > 0 && (range.is_empty() || text.char(range.end - 1) != '\n') {
            // Last line of a file without a trailing break: eat the break before it.
            range.start -= 1;
        }
        vec![(range, String::new())]
    });
    let text = doc.text();
    // Snap each cursor to the start of its new line (measured in the old
    // text, where everything before the deleted range is unchanged).
    let patches = patches
        .into_iter()
        .map(|p| {
            let at = p.changes[0].0.start;
            let start = motion::line_start(text, CharIdx(at));
            Patch { sels: p.sels.iter().map(|_| Selection::point(start)).collect(), ..p }
        })
        .collect();
    apply(doc, sels, EditKind::Other, patches)
}

/// What Copy puts on the clipboard: the selections, or the cursor lines when
/// nothing is selected.
pub fn copy(text: &Rope, sels: &Selections) -> Clip {
    if sels.iter().any(|s| !s.is_empty()) {
        let pieces = sels.iter().filter(|s| !s.is_empty()).map(|s| text.slice(s.range()).into()).collect();
        return Clip { pieces, kind: ClipKind::Chars };
    }
    let mut lines: Vec<usize> = sels.iter().map(|s| text.char_to_line(s.head.0)).collect();
    lines.dedup();
    let pieces = lines
        .into_iter()
        .map(|l| {
            let mut s: String = text.slice(lines_range(text, l, l)).into();
            if !s.ends_with('\n') {
                s.push('\n');
            }
            s
        })
        .collect();
    Clip { pieces, kind: ClipKind::Lines }
}

/// Removes what [`copy`] would copy and returns it.
pub fn cut(doc: &mut Document, sels: &Selections) -> (Selections, Clip) {
    let clip = copy(doc.text(), sels);
    let sels = match clip.kind {
        ClipKind::Chars => {
            let patches = per_selection(doc.text(), sels, |_, sel| replace_with(sel, ""));
            apply(doc, sels, EditKind::Other, patches)
        }
        ClipKind::Lines => delete_lines(doc, sels),
    };
    (sels, clip)
}

/// Pastes at every selection. With as many clipboard pieces as cursors, each
/// cursor gets its own piece; otherwise every cursor gets the whole text.
pub fn paste(doc: &mut Document, sels: &Selections, clip: &Clip) -> Selections {
    let whole = clip.text();
    let spread = clip.pieces.len() == sels.len() && sels.len() > 1;
    let mut index = 0;
    let patches = per_selection(doc.text(), sels, |text, sel| {
        let piece = if spread { clip.pieces[index].as_str() } else { whole.as_str() };
        index += 1;
        match clip.kind {
            ClipKind::Lines if sel.is_empty() => {
                let at = motion::line_start(text, sel.head).0;
                (vec![(at..at, piece.to_owned())], shift_sel(sel, char_len(piece) as isize))
            }
            _ => replace_with(sel, piece),
        }
    });
    apply(doc, sels, EditKind::Other, patches)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Parses text with selection markers: `|` is a cursor; `[` marks an
    /// anchor and `]` a head, in either order. The first selection is primary.
    fn parse(marked: &str) -> (Document, Selections) {
        let mut text = String::new();
        let mut ranges = Vec::new();
        let (mut anchor, mut head) = (None, None);
        for c in marked.chars() {
            let at = CharIdx(text.chars().count());
            match c {
                '|' => ranges.push(Selection::point(at)),
                '[' => anchor = Some(at),
                ']' => head = Some(at),
                c => text.push(c),
            }
            if let (Some(a), Some(h)) = (anchor, head) {
                ranges.push(Selection::new(a, h));
                (anchor, head) = (None, None);
            }
        }
        (Document::new(Rope::from_str(&text)), Selections::new(ranges, 0))
    }

    fn render(doc: &Document, sels: &Selections) -> String {
        let mut markers: Vec<(usize, usize, char)> = Vec::new();
        for (i, s) in sels.iter().enumerate() {
            if s.is_empty() {
                markers.push((s.head.0, 2 * i, '|'));
            } else {
                let (first, second) = if s.anchor < s.head { ('[', ']') } else { (']', '[') };
                markers.push((s.start().0, 2 * i, first));
                markers.push((s.end().0, 2 * i + 1, second));
            }
        }
        markers.sort();
        let chars: Vec<char> = doc.text().chars().collect();
        let mut out = String::new();
        let mut m = markers.into_iter().peekable();
        for i in 0..=chars.len() {
            while let Some(&(_, _, c)) = m.peek().filter(|(pos, _, _)| *pos == i) {
                out.push(c);
                m.next();
            }
            if let Some(&c) = chars.get(i) {
                out.push(c);
            }
        }
        out
    }

    fn check(before: &str, op: impl FnOnce(&mut Document, &Selections) -> Selections, after: &str) {
        let (mut doc, sels) = parse(before);
        let original = doc.text().to_string();
        let sels = op(&mut doc, &sels);
        assert_eq!(render(&doc, &sels), after, "from {before:?}");
        // Every operation must be exactly undoable, cursors included.
        while doc.undo().is_some() {}
        assert_eq!(doc.text().to_string(), original, "undo of {before:?}");
    }

    const SPACES4: IndentStyle = IndentStyle::Spaces(4);

    #[test]
    fn markers_round_trip() {
        for s in ["a|b", "[ab]c", "]ab[c", "|a|b|", "[a][b]"] {
            let (doc, sels) = parse(s);
            assert_eq!(render(&doc, &sels), s);
        }
    }

    #[test]
    fn typing_replaces_the_selection() {
        check("a[bc]d", |d, s| insert(d, s, "X"), "aX|d");
        check("ab|", |d, s| insert(d, s, "é"), "abé|");
    }

    #[test]
    fn typing_happens_at_every_cursor() {
        check("|a\n|b\n[c]", |d, s| insert(d, s, "-"), "-|a\n-|b\n-|");
    }

    #[test]
    fn backspace_removes_whole_indent_levels_inside_space_indentation() {
        check("        |x", |d, s| backspace(d, s, SPACES4), "    |x");
        check("      |x", |d, s| backspace(d, s, SPACES4), "    |x");
        check("  a |x", |d, s| backspace(d, s, SPACES4), "  a|x");
        check("\t|x", |d, s| backspace(d, s, SPACES4), "|x");
        check("ab\n|c", |d, s| backspace(d, s, SPACES4), "ab|c");
        check("|abc", |d, s| backspace(d, s, SPACES4), "|abc");
    }

    #[test]
    fn adjacent_cursors_delete_independently() {
        check("ab|c|d", |d, s| backspace(d, s, SPACES4), "a|d");
        check("a|b|cd", delete_forward, "a|d");
    }

    #[test]
    fn overlapping_deletions_merge_into_their_union() {
        check("foo b|ar|", delete_word_left, "foo |");
    }

    #[test]
    fn delete_forward_removes_one_grapheme() {
        check("|e\u{301}x", delete_forward, "|x");
        check("ab|", delete_forward, "ab|");
    }

    #[test]
    fn word_deletion_uses_word_boundaries() {
        check("foo bar|", delete_word_left, "foo |");
        check("|foo bar", delete_word_right, "| bar");
    }

    #[test]
    fn newline_keeps_indentation_and_expands_bracket_pairs() {
        check("    x|", |d, s| newline(d, s, SPACES4), "    x\n    |");
        check("if x {|", |d, s| newline(d, s, SPACES4), "if x {\n    |");
        check("  f(|)", |d, s| newline(d, s, SPACES4), "  f(\n      |\n  )");
        check("\tif {|}", |d, s| newline(d, s, IndentStyle::Tabs), "\tif {\n\t\t|\n\t}");
        check("a|b|c", |d, s| newline(d, s, SPACES4), "a\n|b\n|c");
    }

    #[test]
    fn tab_inserts_to_the_next_stop_or_indents_spanned_lines() {
        check("ab|", |d, s| tab(d, s, SPACES4), "ab  |");
        check("|x", |d, s| tab(d, s, IndentStyle::Tabs), "\t|x");
        check("[a\n\nb]", |d, s| tab(d, s, SPACES4), "[    a\n\n    b]");
    }

    #[test]
    fn line_operations_touch_each_line_once_however_many_cursors() {
        check("a|b|c\nd", |d, s| indent_lines(d, s, IndentStyle::Tabs), "\ta|b|c\nd");
        check("x|\ny\nz|", |d, s| indent_lines(d, s, IndentStyle::Tabs), "\tx|\ny\n\tz|");
    }

    #[test]
    fn outdent_removes_one_level_per_line() {
        check("      [a\n\tb\nc]", |d, s| outdent_lines(d, s, SPACES4), "  [a\nb\nc]");
    }

    #[test]
    fn line_comments_toggle_at_the_shallowest_indent() {
        let slashes = CommentStyle::Line("//");
        check("[  a\n    b\n]", |d, s| toggle_comment(d, s, slashes), "[  // a\n  //   b\n]");
        check("  // a|\n", |d, s| toggle_comment(d, s, slashes), "  a|\n");
        check("[// a\nb]", |d, s| toggle_comment(d, s, slashes), "[// // a\n// b]");
    }

    #[test]
    fn comment_toggling_decides_once_for_all_cursors() {
        let hash = CommentStyle::Line("#");
        check("# a|\nb|", |d, s| toggle_comment(d, s, hash), "# # a|\n# b|");
        check("# a|\n# b|", |d, s| toggle_comment(d, s, hash), "a|\nb|");
    }

    #[test]
    fn block_comments_wrap_and_unwrap() {
        let html = CommentStyle::Block("<!--", "-->");
        check("  <p>|</p>", |d, s| toggle_comment(d, s, html), "  [<!-- <p></p> -->]");
        check("  <!-- <p></p> -->|", |d, s| toggle_comment(d, s, html), "  [<p></p>]");
    }

    #[test]
    fn moving_lines_swaps_with_neighbours_even_at_file_end() {
        check("a\nb|\nc", |d, s| move_lines(d, s, Direction::Up), "b|\na\nc");
        check("a\nb\nc|", |d, s| move_lines(d, s, Direction::Up), "a\nc|\nb");
        check("a|\nb\nc", |d, s| move_lines(d, s, Direction::Down), "b\na|\nc");
        check("a\nb|\nc", |d, s| move_lines(d, s, Direction::Down), "a\nc\nb|");
        check("a\nb|\n", |d, s| move_lines(d, s, Direction::Down), "a\nb|\n");
        check("a|\nb", |d, s| move_lines(d, s, Direction::Up), "a|\nb");
    }

    #[test]
    fn several_blocks_move_together_or_not_at_all() {
        check("a\nb|\nc\nd|\ne", |d, s| move_lines(d, s, Direction::Up), "b|\na\nd|\nc\ne");
        check("a|\nb\nc|", |d, s| move_lines(d, s, Direction::Up), "a|\nb\nc|");
        check("a|\nb|\nc", |d, s| move_lines(d, s, Direction::Down), "c\na|\nb|");
    }

    #[test]
    fn duplicate_copies_lines_or_the_inline_selection() {
        check("a|b\nc", duplicate, "ab\na|b\nc");
        check("x\na|b", duplicate, "x\nab\na|b");
        check("a[b]c", duplicate, "ab[b]c");
        check("a|\nb|", duplicate, "a\nb\na|\nb|");
    }

    #[test]
    fn delete_lines_removes_whole_lines() {
        check("a\nb|b\nc", delete_lines, "a\n|c");
        check("a\nb|", delete_lines, "|a");
        check("on|ly", delete_lines, "|");
        check("a|\nb\nc|\nd", delete_lines, "|b\n|d");
    }

    #[test]
    fn only_newlines_break_lines() {
        // Form feeds and lone CRs are ordinary (if invisible) characters.
        check("x\na|\u{0C}b\n", delete_lines, "x\n|");
        check("x\na|\rb\nc", delete_lines, "x\n|c");
        let text = Rope::from_str("a\u{2028}b\u{85}c\rd\n");
        assert_eq!(text.len_lines(), 2);
    }

    #[test]
    fn copying_without_a_selection_takes_each_cursor_line_once() {
        let (doc, sels) = parse("a|\nb|c|");
        let clip = copy(doc.text(), &sels);
        assert_eq!(clip, Clip { pieces: vec!["a\n".into(), "bc\n".into()], kind: ClipKind::Lines });
    }

    #[test]
    fn line_clips_paste_above_the_cursor_line() {
        let clip = Clip { pieces: vec!["x\n".into()], kind: ClipKind::Lines };
        check("a\nb|c", |d, s| paste(d, s, &clip), "a\nx\nb|c");
        check("a[b]c", |d, s| paste(d, s, &clip), "ax\n|c");
    }

    #[test]
    fn pieces_spread_over_as_many_cursors() {
        let three = Clip { pieces: vec!["1".into(), "2".into(), "3".into()], kind: ClipKind::Chars };
        check("a|\nb|\nc|", |d, s| paste(d, s, &three), "a1|\nb2|\nc3|");
        check("a|\nb|", |d, s| paste(d, s, &three), "a1\n2\n3|\nb1\n2\n3|");
    }

    #[test]
    fn cut_then_paste_round_trips() {
        let (mut doc, sels) = parse("one\ntw|o\nthree");
        let (sels, clip) = cut(&mut doc, &sels);
        assert_eq!(doc.text().to_string(), "one\nthree");
        paste(&mut doc, &sels, &clip);
        assert_eq!(doc.text().to_string(), "one\ntwo\nthree");
    }

    #[test]
    fn undo_restores_every_cursor() {
        let (mut doc, sels) = parse("|a\n|b");
        insert(&mut doc, &sels, "x");
        assert_eq!(doc.undo(), Some(sels));
    }
}
