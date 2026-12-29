//! Drawing the editor. Rendering reads editor state and only touches caches
//! (syntax highlighting, search matches) through it.

use std::ops::Range;

use ratatui::Frame;
use ratatui::buffer::Buffer as Cells;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::symbols::border;
use ratatui::widgets::{Block, Borders, Widget};
use syntect::highlighting::Highlighter as ThemeHighlighter;
use unicode_width::UnicodeWidthStr;

use crate::editor::input::LineInput;
use crate::editor::modes::{self, Field};
use crate::editor::mouse::tab_label;
use crate::editor::{Editor, MessageKind, Mode};
use crate::keymap::{self, Category};
use crate::layout::{self, Screen};
use crate::text::grapheme::{Glyph, caret_notation};
use crate::text::{CharIdx, motion};
use crate::theme::Ui;
use crate::view::{self, VisualRow};

pub fn render(frame: &mut Frame, ed: &mut Editor) {
    ed.prepare_frame();
    let area = frame.area();
    let screen = ed.screen();
    let ui = ed.theme.ui.clone();
    let cells = frame.buffer_mut();
    cells.set_style(area, ui.text);

    draw_tabs(cells, ed, &screen, &ui);
    let text_cursor = draw_text(cells, ed, &screen, &ui);
    draw_status(cells, ed, &screen, &ui);
    let panel_cursor = draw_panel(cells, ed, &screen, &ui);
    draw_bar(cells, ed, &screen, &ui);
    let overlay_cursor = match &ed.mode {
        Mode::Palette(_) => draw_palette(cells, ed, &screen, &ui),
        Mode::Help { .. } => {
            draw_help(cells, ed, &screen, &ui);
            None
        }
        _ => None,
    };
    let cursor = match &ed.mode {
        Mode::Edit => text_cursor,
        Mode::Find(_) | Mode::Prompt(_) => panel_cursor,
        Mode::Palette(_) => overlay_cursor,
        Mode::Confirm(_) | Mode::Help { .. } => None,
    };
    if let Some((x, y)) = cursor {
        frame.set_cursor_position(Position { x, y });
    }
}

/// Writes `s` clipped to `max` columns; returns the column after it.
fn put(cells: &mut Cells, x: u16, y: u16, s: &str, max: u16, style: Style) -> u16 {
    if max == 0 {
        return x;
    }
    cells.set_stringn(x, y, s, max as usize, style).0
}

fn draw_tabs(cells: &mut Cells, ed: &Editor, screen: &Screen, ui: &Ui) {
    let area = screen.tabs;
    if area.height == 0 {
        return;
    }
    cells.set_style(area, ui.tabs);
    for span in ed.tab_spans() {
        let b = &ed.buffers[span.index];
        let active = span.index == ed.active;
        let style = if active { ui.tab_active } else { ui.tabs };
        let label = tab_label(b);
        let x = put(cells, span.x, area.y, &format!(" {}", b.name()), span.label_width, style);
        if b.modified() {
            put(cells, x, area.y, " ●", span.x + span.label_width - x, style.patch(ui.tab_modified));
        }
        // Pad the label to its full width (the trailing blank).
        let end = span.x + label.width() as u16;
        cells.set_style(Rect { x: span.x, y: area.y, width: end - span.x, height: 1 }, style);
        put(cells, span.close_x, area.y, "× ", layout::TAB_CLOSE_WIDTH, style.patch(ui.gutter).bg(style.bg.unwrap_or_default()));
    }
}

/// Char ranges within `window` from a sorted list, for painting.
fn visible<'a>(ranges: impl Iterator<Item = Range<CharIdx>> + 'a, window: Range<usize>) -> Vec<Range<usize>> {
    ranges.filter(|r| r.end.0 >= window.start && r.start.0 <= window.end).map(|r| r.start.0..r.end.0).collect()
}

fn in_any(ranges: &[Range<usize>], c: usize) -> bool {
    ranges.iter().any(|r| r.contains(&c))
}

fn draw_text(cells: &mut Cells, ed: &mut Editor, screen: &Screen, ui: &Ui) -> Option<(u16, u16)> {
    let area = screen.text;
    if area.height == 0 || area.width == 0 {
        return None;
    }
    let params = ed.params();
    let show_ws = ed.settings.show_whitespace;
    let ruler = ed.settings.ruler;
    let line_numbers = ed.settings.line_numbers;
    let finding = matches!(ed.mode, Mode::Find(_));
    let (pattern, options) = (ed.search_pattern.clone(), ed.search);
    let Editor { buffers, active, theme, .. } = ed;
    let b = &mut buffers[*active];
    let th = ThemeHighlighter::new(&theme.syntax);

    // Chars on screen: from the top line to the end of the last visible line.
    let (last_row, _) = view::step_rows(b.text(), b.top, area.height as isize, params);
    let window = b.text().line_to_char(b.top.line)..b.text().line_to_char(last_row.line) + b.text().line(last_row.line).len_chars();

    let sels: Vec<_> = b.sels.iter().collect();
    let primary = b.sels.primary();
    let selections = visible(sels.iter().filter(|s| !s.is_empty()).map(|s| s.start()..s.end()), window.clone());
    let cursor_lines: Vec<usize> = sels.iter().filter(|s| s.is_empty()).map(|s| b.text().char_to_line(s.head.0)).collect();
    let secondary_heads: Vec<usize> = sels.iter().filter(|&&s| s != primary).map(|s| s.head.0).collect();
    let brackets: Vec<usize> = motion::matching_bracket(b.text(), primary.head).map(|(a, z)| vec![a.0, z.0]).unwrap_or_default();
    let matches = if finding && !pattern.is_empty() {
        b.matches(&pattern, options).map(|m| visible(m.iter().cloned(), window.clone())).unwrap_or_default()
    } else {
        Vec::new()
    };
    let current_match = matches.iter().find(|m| m.start == primary.start().0 && m.end == primary.end().0).cloned();
    let primary_line = b.text().char_to_line(primary.head.0);

    let mut cursor = None;
    let mut vr = b.top;
    let mut layout = None::<(usize, view::LineLayout, String)>;
    for screen_row in 0..area.height {
        let y = area.y + screen_row;
        if screen_row > 0 {
            let (next, taken) = view::step_rows(b.text(), vr, 1, params);
            if taken == 0 {
                break;
            }
            vr = next;
        }
        if layout.as_ref().is_none_or(|(l, _, _)| *l != vr.line) {
            let text = view::line_text(b.text(), vr.line);
            layout = Some((vr.line, view::layout_str(&text, params), text));
        }
        let Some((line, lay, line_str)) = &layout else { break };
        let line = *line;
        let line_start = b.text().line_to_char(line);
        let is_cursor_line = cursor_lines.contains(&line);
        let row_style = if is_cursor_line { ui.text.patch(ui.current_line) } else { ui.text };
        cells.set_style(Rect { x: area.x, y, width: area.width, height: 1 }, row_style);

        // Gutter: the number on a line's first row only.
        if screen.gutter.width > 0 {
            let g = screen.gutter;
            let style = if line == primary_line { ui.gutter_current } else { ui.gutter };
            let style = if is_cursor_line { style.patch(ui.current_line) } else { style };
            cells.set_style(Rect { x: g.x, y, width: g.width, height: 1 }, style);
            if line_numbers && vr.row == 0 {
                let w = g.width.saturating_sub(2) as usize;
                put(cells, g.x + 1, y, &format!("{:>w$}", line + 1), g.width.saturating_sub(1), style);
            }
        }

        let spans = b.highlighter.line(b.doc.text(), line, &th).to_vec();
        let left = if params.wrap.is_some() { 0 } else { b.left };
        if let (Some(r), None) = (ruler, params.wrap) {
            let col = r as usize;
            if col >= left && col < left + area.width as usize {
                cells.set_style(Rect { x: area.x + (col - left) as u16, y, width: 1, height: 1 }, ui.ruler);
            }
        }
        let mut span_i = 0;
        let mut logical_col = 0;
        for g in lay.glyphs.iter().filter(|g| g.row == vr.row) {
            let text = &line_str[g.bytes.clone()];
            let glyph = Glyph::classify(text, logical_col, params.tab_width);
            logical_col += glyph.width();
            if g.col + g.width <= left || g.col >= left + area.width as usize {
                continue;
            }
            let c = line_start + g.char_off;
            while span_i < spans.len() && spans[span_i].end <= g.bytes.start {
                span_i += 1;
            }
            let mut style = row_style;
            if let Some(span) = spans.get(span_i) {
                style = style.patch(theme.syntax_style(span.style));
            }
            if in_any(&matches, c) {
                let current = current_match.as_ref().is_some_and(|m| m.contains(&c));
                style = style.patch(if current { ui.search_current } else { ui.search_match });
            }
            if in_any(&selections, c) {
                style = style.patch(ui.selection);
            }
            if brackets.contains(&c) {
                style = style.patch(ui.bracket);
            }
            if secondary_heads.contains(&c) {
                style = style.add_modifier(Modifier::REVERSED);
            }
            let x = area.x + (g.col.saturating_sub(left)) as u16;
            let room = area.right() - x;
            match glyph {
                Glyph::Tab(_) => {
                    let marker = if show_ws { "→" } else { " " };
                    let w = (g.width as u16).min(room);
                    cells.set_style(Rect { x, y, width: w, height: 1 }, style);
                    put(cells, x, y, marker, w, if show_ws { style.patch(ui.whitespace) } else { style });
                    for i in 1..w {
                        put(cells, x + i, y, " ", 1, style);
                    }
                }
                Glyph::Control(ch) => {
                    put(cells, x, y, &caret_notation(ch), room, style.patch(ui.control_char));
                }
                Glyph::Text(" ", _) if show_ws => {
                    put(cells, x, y, "·", room, style.patch(ui.whitespace));
                }
                Glyph::Text(s, _) => {
                    put(cells, x, y, s, room, style);
                }
            }
        }
        // Selections that include this line's break get one painted cell after it.
        let break_char = line_start + lay.len_chars;
        let is_last_row = vr.row + 1 == lay.rows();
        if is_last_row && break_char < b.text().len_chars() && in_any(&selections, break_char) {
            let (_, col) = lay.locate(lay.len_chars);
            if col >= left && col < left + area.width as usize {
                cells.set_style(Rect { x: area.x + (col - left) as u16, y, width: 1, height: 1 }, ui.selection);
            }
        }
        // Secondary cursors past the end of their line.
        for &h in &secondary_heads {
            if h == break_char && is_last_row {
                let (_, col) = lay.locate(lay.len_chars);
                if col >= left && col < left + area.width as usize {
                    let x = area.x + (col - left) as u16;
                    cells.set_style(Rect { x, y, width: 1, height: 1 }, Style::new().add_modifier(Modifier::REVERSED));
                }
            }
        }
        if line == primary_line {
            let (row, col) = lay.locate(primary.head.0 - line_start);
            if row == vr.row && col >= left && col <= left + area.width as usize {
                cursor = Some((area.x + (col - left) as u16, y).min((area.right().saturating_sub(1), y)));
            }
        }
    }
    draw_scrollbar(cells, b.top, b.text().len_lines(), screen, ui);
    cursor
}

fn draw_scrollbar(cells: &mut Cells, top: VisualRow, lines: usize, screen: &Screen, ui: &Ui) {
    let bar = screen.scrollbar;
    if bar.width == 0 || bar.height == 0 || lines <= 1 {
        return;
    }
    let h = bar.height as usize;
    if lines <= h && top.line == 0 {
        return;
    }
    let total = lines.max(h);
    let len = (h * h / total).clamp(1, h);
    let start = (top.line * h / total).min(h - len);
    for i in 0..h {
        let thumb = i >= start && i < start + len;
        let (sym, style) = if thumb { ("▐", ui.scrollbar_thumb) } else { (" ", ui.scrollbar_track) };
        put(cells, bar.x, bar.y + i as u16, sym, 1, style);
    }
}

fn draw_status(cells: &mut Cells, ed: &Editor, screen: &Screen, ui: &Ui) {
    let area = screen.status;
    if area.height == 0 {
        return;
    }
    cells.set_style(area, ui.status);
    let b = ed.buf();
    let primary = b.sels.primary();
    let text = b.text();
    let line = text.char_to_line(primary.head.0);
    let col = view::logical_col(text, primary.head, ed.settings.tab_width as usize) + 1;
    let mut right = format!("Ln {}, Col {}", line + 1, col);
    let selected: usize = b.sels.iter().map(|s| s.range().len()).sum();
    if b.sels.len() > 1 {
        right.push_str(&format!("  {} cursors", b.sels.len()));
    }
    if selected > 0 {
        right.push_str(&format!("  ({selected} selected)"));
    }
    let indent = match b.indent {
        crate::text::IndentStyle::Tabs => "Tabs".to_owned(),
        crate::text::IndentStyle::Spaces(n) => format!("Spaces: {n}"),
    };
    let encoding = if b.format.bom { "UTF-8 BOM" } else { "UTF-8" };
    // Details in order of importance; they drop out from the end when the
    // terminal is narrow so the file name keeps some room.
    const MIN_LEFT: usize = 24;
    let budget = (area.width as usize).saturating_sub(MIN_LEFT);
    for detail in [b.language().name(), &indent, b.format.line_ending.name(), encoding] {
        let candidate = format!("{right}  │  {detail}");
        if candidate.width() + 1 > budget {
            break;
        }
        right = candidate;
    }
    right.push(' ');
    let right_w = right.width() as u16;
    let right_x = area.right().saturating_sub(right_w);

    let left_end = right_x.saturating_sub(1);
    let mut x = area.x;
    match &ed.message {
        Some(m) => {
            let style = match m.kind {
                MessageKind::Info => ui.info,
                MessageKind::Warning => ui.warning,
                MessageKind::Error => ui.error,
            };
            put(cells, x, area.y, &format!(" {} ", m.text), left_end.saturating_sub(x), style);
        }
        None => {
            x = put(cells, x, area.y, &format!(" {}", b.name()), left_end.saturating_sub(x), ui.status_strong);
            if b.modified() {
                x = put(cells, x, area.y, " ●", left_end.saturating_sub(x), ui.status.patch(ui.tab_modified));
            }
            if b.read_only {
                x = put(cells, x, area.y, " [read-only]", left_end.saturating_sub(x), ui.warning);
            }
            if let Some(dir) = b.path.as_deref().and_then(std::path::Path::parent).filter(|d| !d.as_os_str().is_empty()) {
                put(cells, x, area.y, &format!("  {}", dir.display()), left_end.saturating_sub(x), ui.status.patch(ui.gutter).bg(ui.status.bg.unwrap_or_default()));
            }
        }
    }
    if right_x > area.x + 10 {
        put(cells, right_x, area.y, &right, right_w, ui.status);
    }
}

/// Draws a text field; returns where its cursor goes.
fn draw_input(cells: &mut Cells, input: &LineInput, rect: Rect, ui: &Ui, error: bool) -> (u16, u16) {
    let style = if error { ui.input_error } else { ui.input };
    cells.set_style(rect, style);
    let text = input.text();
    // Scroll long input so the cursor stays visible.
    let cursor_col = input.cursor_col() as u16;
    let skip = cursor_col.saturating_sub(rect.width.saturating_sub(2));
    let visible: String = {
        let mut col = 0u16;
        text.chars()
            .filter(|c| {
                let w = unicode_width::UnicodeWidthChar::width(*c).unwrap_or(0) as u16;
                col += w;
                col > skip
            })
            .collect()
    };
    let text_style = if input.is_all_selected() { style.patch(ui.selection) } else { style };
    put(cells, rect.x + 1, rect.y, &visible, rect.width.saturating_sub(1), text_style);
    (rect.x + 1 + cursor_col - skip, rect.y)
}

fn chip(cells: &mut Cells, x: u16, y: u16, label: &str, on: bool, ui: &Ui, max: u16) -> u16 {
    let x = put(cells, x, y, &format!(" {label} "), max, if on { ui.toggle_on } else { ui.toggle_off });
    put(cells, x, y, " ", 1, ui.panel)
}

fn draw_panel(cells: &mut Cells, ed: &mut Editor, screen: &Screen, ui: &Ui) -> Option<(u16, u16)> {
    let area = screen.panel;
    if area.height == 0 {
        return None;
    }
    cells.set_style(area, ui.panel);
    const LABEL_W: u16 = 10;
    let field = |row: u16, extra: u16| Rect { x: area.x + LABEL_W, y: area.y + row, width: area.width.saturating_sub(LABEL_W + extra), height: 1 };
    match &ed.mode {
        Mode::Find(_) => {
            let status = ed.match_status();
            let Mode::Find(p) = &ed.mode else { return None };
            let o = ed.search;
            let count = match (&p.error, status) {
                (Some(e), _) => e.clone(),
                (None, Some((_, 0))) if !p.query.text().is_empty() => "No results".to_owned(),
                (None, Some((Some(i), n))) => format!("{} of {n}", i + 1),
                (None, Some((None, n))) if n > 0 => format!("{n} found"),
                _ => String::new(),
            };
            let chips_w = 18;
            let count_w = (count.width() as u16 + 2).min(30);
            put(cells, area.x, area.y, " Find", LABEL_W, ui.panel_label);
            let query_rect = field(0, chips_w + count_w + 1);
            let qc = draw_input(cells, &p.query, query_rect, ui, p.error.is_some());
            let x = put(cells, query_rect.right() + 1, area.y, &count, count_w, if p.error.is_some() { ui.warning.bg(ui.panel.bg.unwrap_or_default()) } else { ui.panel });
            let x = x.max(query_rect.right() + 1 + count_w);
            let x = chip(cells, x, area.y, "Aa", o.case_sensitive, ui, area.right().saturating_sub(x));
            let x = chip(cells, x, area.y, "ab", o.whole_word, ui, area.right().saturating_sub(x));
            chip(cells, x, area.y, ".*", o.regex, ui, area.right().saturating_sub(x));
            let mut cursor = (p.focus == Field::Query).then_some(qc);
            if let Some(r) = &p.replacement
                && area.height > 1
            {
                put(cells, area.x, area.y + 1, " Replace", LABEL_W, ui.panel_label);
                let rc = draw_input(cells, r, field(1, chips_w + count_w + 1), ui, false);
                if p.focus == Field::Replacement {
                    cursor = Some(rc);
                }
            }
            cursor
        }
        Mode::Prompt(p) => {
            let label = format!(" {}", p.label());
            let label_w = label.width() as u16 + 2;
            put(cells, area.x, area.y, &label, label_w, ui.panel_label);
            let note_w = p.error.as_ref().map_or(0, |e| (e.width() as u16 + 2).min(area.width / 2));
            let rect = Rect { x: area.x + label_w, y: area.y, width: area.width.saturating_sub(label_w + note_w), height: 1 };
            let c = draw_input(cells, &p.input, rect, ui, false);
            if let Some(e) = &p.error {
                put(cells, rect.right() + 1, area.y, e, note_w, ui.warning.bg(ui.panel.bg.unwrap_or_default()));
            }
            Some(c)
        }
        Mode::Confirm(c) => {
            let q = ed.confirm_question(c);
            put(cells, area.x, area.y, &format!(" {q}"), area.width, ui.warning.bg(ui.panel.bg.unwrap_or_default()));
            None
        }
        _ => None,
    }
}

fn draw_bar(cells: &mut Cells, ed: &Editor, screen: &Screen, ui: &Ui) {
    let items = ed.bar_items();
    for (cell, item) in crate::editor::bar::cells(&items, screen.bar).into_iter().zip(&items) {
        let key = format!(" {} ", item.chord);
        let x = put(cells, cell.x, cell.y, &key, cell.width, ui.bar_key);
        // One blank column always separates a label from the next keycap.
        put(cells, x, cell.y, &format!(" {}", item.label), cell.right().saturating_sub(x + 1), ui.bar_label);
    }
}

fn overlay_block<'a>(title: &'a str, ui: &Ui) -> Block<'a> {
    Block::new()
        .borders(Borders::ALL)
        .border_set(border::ROUNDED)
        .border_style(ui.overlay_border)
        .style(ui.overlay)
        .title(title)
        .title_style(ui.overlay_heading)
}

fn draw_palette(cells: &mut Cells, ed: &Editor, screen: &Screen, ui: &Ui) -> Option<(u16, u16)> {
    let Mode::Palette(p) = &ed.mode else { return None };
    let items = modes::palette_items(&ed.keymap, ed.env.keys, p.input.text());
    let rect = layout::palette(screen.text, items.len());
    if rect.height < 3 || rect.width < 10 {
        return None;
    }
    for y in rect.y..rect.bottom() {
        for x in rect.x..rect.right() {
            cells[(x, y)].reset();
        }
    }
    overlay_block(" Commands ", ui).render(rect, cells);
    let inner = Rect { x: rect.x + 1, y: rect.y + 1, width: rect.width - 2, height: rect.height - 2 };
    let x = put(cells, inner.x, inner.y, " › ", 3, ui.overlay_heading);
    let field = Rect { x, y: inner.y, width: inner.right() - x, height: 1 };
    let cursor = draw_input(cells, &p.input, field, &Ui { input: ui.overlay, ..ui.clone() }, false);
    let visible = inner.height.saturating_sub(1) as usize;
    let offset = modes::list_offset(p.selected, visible);
    if items.is_empty() {
        put(cells, inner.x + 1, inner.y + 1, "No matching commands", inner.width, ui.overlay_dim);
    }
    for (row, (i, item)) in items.iter().enumerate().skip(offset).take(visible).enumerate() {
        let y = inner.y + 1 + row as u16;
        let selected = i == p.selected;
        let base = if selected { ui.overlay_selected } else { ui.overlay };
        cells.set_style(Rect { x: inner.x, y, width: inner.width, height: 1 }, base);
        let chord = item.chord.map(|c| c.to_string()).unwrap_or_default();
        let chord_w = chord.width() as u16;
        let mut x = inner.x + 1;
        for (ci, ch) in item.title.chars().enumerate() {
            let style = if item.hits.contains(&ci) { base.patch(ui.overlay_heading).bg(base.bg.unwrap_or_default()) } else { base };
            x = put(cells, x, y, ch.encode_utf8(&mut [0; 4]), inner.right().saturating_sub(x + chord_w + 2), style);
        }
        put(cells, inner.right().saturating_sub(chord_w + 1), y, &chord, chord_w, if selected { base } else { ui.overlay_dim });
    }
    Some(cursor)
}

/// The help text: every command with the chords that work here, grouped.
fn help_lines(ed: &Editor) -> Vec<(String, String, bool)> {
    let env = ed.env.keys;
    let mut lines = vec![
        ("nib".to_owned(), "a friendly terminal editor".to_owned(), true),
        (String::new(), String::new(), false),
    ];
    let mut actions: Vec<_> = keymap::all_actions().collect();
    actions.sort_by_key(|a| a.category());
    let mut category: Option<Category> = None;
    for a in actions {
        if category != Some(a.category()) {
            category = Some(a.category());
            lines.push((String::new(), String::new(), false));
            lines.push((a.category().title().to_owned(), String::new(), true));
        }
        let chords: Vec<String> = ed.keymap.working_chords(env, a).map(|c| c.to_string()).collect();
        let keys = if chords.is_empty() { "palette".to_owned() } else { chords.join("  ") };
        lines.push((keys, a.title(), false));
    }
    let extra: &[(&str, &str)] = &[
        ("", ""),
        ("Mouse", ""),
        ("Click / drag", "Place the cursor / select"),
        ("Double / triple click", "Select word / line"),
        ("Alt+Click", "Add a cursor"),
        ("Shift+Click", "Extend the selection"),
        ("Wheel", "Scroll (Shift+Wheel scrolls sideways)"),
        ("Gutter / scrollbar", "Select lines / jump through the file"),
        ("Tabs and bar", "Click to switch files or run a command"),
        ("Shift+Drag", "Terminal's own selection (bypasses nib)"),
        ("", ""),
        ("VS Code terminal", ""),
        ("Shortcuts", "Keys VS Code keeps for itself are shown as their Alt twins"),
        ("Ctrl+V", "Pastes the system clipboard; copies go to it too (OSC 52)"),
        ("Alt+O", "Shows the file in the VS Code editor at the cursor"),
        ("Config", "~/.config/nib/config.toml (see nib --print-config)"),
    ];
    lines.extend(extra.iter().map(|&(k, v)| (k.to_owned(), v.to_owned(), v.is_empty() && !k.is_empty())));
    lines
}

fn draw_help(cells: &mut Cells, ed: &mut Editor, screen: &Screen, ui: &Ui) {
    let rect = layout::help(screen.body());
    if rect.height < 3 || rect.width < 20 {
        return;
    }
    for y in rect.y..rect.bottom() {
        for x in rect.x..rect.right() {
            cells[(x, y)].reset();
        }
    }
    overlay_block(" Help — Esc to close ", ui).render(rect, cells);
    let inner = Rect { x: rect.x + 2, y: rect.y + 1, width: rect.width - 4, height: rect.height - 2 };
    let lines = help_lines(ed);
    let max_scroll = lines.len().saturating_sub(inner.height as usize);
    if let Mode::Help { scroll } = &mut ed.mode {
        *scroll = (*scroll).min(max_scroll);
    }
    let Mode::Help { scroll } = ed.mode else { return };
    let key_w = 30.min(inner.width / 2);
    for (row, (keys, what, heading)) in lines.iter().skip(scroll).take(inner.height as usize).enumerate() {
        let y = inner.y + row as u16;
        if *heading {
            let x = put(cells, inner.x, y, keys, inner.width, ui.overlay_heading);
            put(cells, x + 1, y, what, inner.right().saturating_sub(x + 1), ui.overlay_dim);
        } else {
            put(cells, inner.x, y, keys, key_w, ui.overlay_border);
            put(cells, inner.x + key_w + 1, y, what, inner.width.saturating_sub(key_w + 1), ui.overlay);
        }
    }
}
