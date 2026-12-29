//! Mouse support: clicking, multi-clicking and dragging in the text, the
//! gutter, the scrollbar, tabs, the shortcut bar, the palette and help.

use std::time::{Duration, Instant};

use unicode_width::UnicodeWidthStr;

use super::buffer::Buffer;
use super::modes::{self, Continuation, PanelCmd};
use super::{Editor, Mode};
use crate::layout::{self, TabSpan};
use crate::text::{CharIdx, Selection, Selections, motion};
use crate::view::{self, VisualRow};

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Button {
    Left,
    Middle,
    Right,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum MouseKind {
    Down(Button),
    Drag(Button),
    Up(Button),
    ScrollUp,
    ScrollDown,
    ScrollLeft,
    ScrollRight,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct MouseInput {
    pub kind: MouseKind,
    pub col: u16,
    pub row: u16,
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
}

/// What a press-and-drag is selecting by.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Unit {
    Char,
    Word,
    Line,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
enum Drag {
    #[default]
    None,
    /// Extending the primary selection from `origin` (the clicked char,
    /// word or line) to wherever the pointer is.
    Text { unit: Unit, origin: Selection },
    Scrollbar,
}

#[derive(Debug, Default)]
pub struct MouseState {
    drag: Drag,
    last_click: Option<(Instant, u16, u16, u8)>,
    /// Latest pointer position during a drag, for auto-scrolling on ticks.
    pointer: (u16, u16),
    /// Whether the pointer is beyond the top or bottom of the text area.
    outside: bool,
}

impl MouseState {
    pub fn autoscrolling(&self) -> bool {
        matches!(self.drag, Drag::Text { .. }) && self.outside
    }
}

const DOUBLE_CLICK: Duration = Duration::from_millis(450);
const WHEEL_ROWS: isize = 3;

pub fn tab_label(b: &Buffer) -> String {
    format!(" {}{} ", b.name(), if b.modified() { " ●" } else { "" })
}

impl Editor {
    pub fn tab_spans(&self) -> Vec<TabSpan> {
        let widths: Vec<u16> = self.buffers.iter().map(|b| tab_label(b).width() as u16).collect();
        layout::tab_spans(self.screen().tabs, &widths, self.active)
    }

    /// The document position under a screen cell of the text area. Cells
    /// above or below it clamp to the first or last visible row.
    fn doc_pos_at(&self, col: u16, row: u16) -> CharIdx {
        let screen = self.screen();
        let text_area = screen.text;
        let params = self.params();
        let b = self.buf();
        // A tiny terminal may leave no text rows at all; then use the top row.
        let last_row = text_area.bottom().saturating_sub(1).max(text_area.y);
        let rel_row = row.clamp(text_area.y, last_row) - text_area.y;
        let (vr, taken) = view::step_rows(b.text(), b.top, rel_row as isize, params);
        if taken < rel_row as usize {
            return CharIdx(b.text().len_chars());
        }
        let col = col.saturating_sub(text_area.x) as usize + if params.wrap.is_some() { 0 } else { b.left };
        let layout = view::layout_line(b.text(), vr.line, params);
        CharIdx(b.text().line_to_char(vr.line) + layout.hit(vr.row, col, true))
    }

    fn line_at(&self, row: u16) -> usize {
        let pos = self.doc_pos_at(0, row);
        self.buf().text().char_to_line(pos.0)
    }

    /// Counts consecutive clicks on the same cell: 1, 2 (word), 3 (line).
    fn click_count(&mut self, col: u16, row: u16, now: Instant) -> u8 {
        let count = match self.mouse.last_click {
            Some((t, c, r, n)) if c == col && r == row && now.duration_since(t) < DOUBLE_CLICK => n % 3 + 1,
            _ => 1,
        };
        self.mouse.last_click = Some((now, col, row, count));
        count
    }

    pub(super) fn mouse_input(&mut self, ev: MouseInput, now: Instant) {
        match &self.mode {
            Mode::Palette(_) => return self.palette_mouse(ev),
            Mode::Help { .. } => return self.help_mouse(ev),
            _ => {}
        }
        let screen = self.screen();
        let at = |r| layout::contains(r, ev.col, ev.row);
        match ev.kind {
            MouseKind::ScrollUp | MouseKind::ScrollDown if ev.shift => self.scroll_columns(if ev.kind == MouseKind::ScrollUp { -6 } else { 6 }),
            MouseKind::ScrollUp => self.scroll_rows(-WHEEL_ROWS),
            MouseKind::ScrollDown => self.scroll_rows(WHEEL_ROWS),
            MouseKind::ScrollLeft => self.scroll_columns(-6),
            MouseKind::ScrollRight => self.scroll_columns(6),
            MouseKind::Up(_) => self.mouse.drag = Drag::None,
            MouseKind::Drag(Button::Left) => {
                self.mouse.pointer = (ev.col, ev.row);
                self.drag_to(ev.col, ev.row);
            }
            MouseKind::Drag(_) => {}
            MouseKind::Down(button) => {
                self.message = None;
                if at(screen.bar) {
                    self.click_bar(ev.col, ev.row);
                } else if at(screen.tabs) {
                    self.click_tabs(ev.col, button);
                } else if button != Button::Left {
                } else if at(screen.scrollbar) {
                    self.mouse.drag = Drag::Scrollbar;
                    self.drag_to(ev.col, ev.row);
                } else if at(screen.gutter) {
                    let line = self.line_at(ev.row);
                    let text = self.buf().text();
                    let start = CharIdx(text.line_to_char(line));
                    let origin = Selection::new(start, line_end_with_break(text, line));
                    self.mouse.drag = Drag::Text { unit: Unit::Line, origin };
                    self.select_from(origin, origin.end(), ev.shift);
                } else if at(screen.text) {
                    self.click_text(ev, now);
                }
            }
        }
    }

    fn click_text(&mut self, ev: MouseInput, now: Instant) {
        let pos = self.doc_pos_at(ev.col, ev.row);
        let count = self.click_count(ev.col, ev.row, now);
        let text = self.buf().text();
        let (unit, origin) = match count {
            2 => {
                let (s, e) = motion::word_at(text, pos);
                (Unit::Word, Selection::new(s, e))
            }
            3 => {
                let line = text.char_to_line(pos.0);
                (Unit::Line, Selection::new(CharIdx(text.line_to_char(line)), line_end_with_break(text, line)))
            }
            _ => (Unit::Char, Selection::point(pos)),
        };
        // Alt+click (VS Code's multi-cursor modifier) or Ctrl+click adds a cursor.
        if (ev.alt || ev.ctrl) && count == 1 {
            let sels = self.buf().sels.with(Selection::point(pos));
            self.mouse.drag = Drag::Text { unit, origin };
            self.set_sels(sels);
            return;
        }
        if ev.shift && count == 1 {
            let anchor = self.buf().sels.primary().anchor;
            self.mouse.drag = Drag::Text { unit, origin: Selection::point(anchor) };
            self.set_sels(Selections::single(Selection::new(anchor, pos)));
            return;
        }
        self.mouse.drag = Drag::Text { unit, origin };
        self.set_sels(Selections::single(origin));
    }

    /// Extends the selection from `origin` to `pos` in whole units.
    fn select_from(&mut self, origin: Selection, pos: CharIdx, keep_others: bool) {
        let text = self.buf().text();
        let unit = match self.mouse.drag {
            Drag::Text { unit, .. } => unit,
            _ => Unit::Char,
        };
        let sel = match unit {
            Unit::Char => Selection::new(origin.anchor, pos),
            Unit::Word if pos < origin.start() => Selection::new(origin.end(), motion::word_at(text, pos).0),
            Unit::Word => Selection::new(origin.start(), motion::word_at(text, pos).1.max(origin.end())),
            Unit::Line => {
                let line = text.char_to_line(pos.0);
                if pos < origin.start() {
                    Selection::new(origin.end(), CharIdx(text.line_to_char(line)))
                } else {
                    Selection::new(origin.start(), line_end_with_break(text, line))
                }
            }
        };
        let sels = if keep_others { self.buf().sels.with_primary(sel) } else { Selections::single(sel) };
        self.set_sels(sels);
    }

    fn drag_to(&mut self, col: u16, row: u16) {
        let text_area = self.screen().text;
        match self.mouse.drag {
            Drag::None => {}
            Drag::Scrollbar => {
                let lines = self.buf().text().len_lines();
                let frac = row.saturating_sub(text_area.y) as f64 / text_area.height.max(1) as f64;
                let line = ((frac * lines as f64) as usize).min(lines - 1);
                self.buf_mut().top = VisualRow { line, row: 0 };
            }
            Drag::Text { origin, .. } => {
                self.mouse.outside = row < text_area.y || row >= text_area.bottom();
                if row < text_area.y {
                    self.scroll_rows(-1);
                } else if row >= text_area.bottom() {
                    self.scroll_rows(1);
                }
                let pos = self.doc_pos_at(col, row);
                self.select_from(origin, pos, true);
            }
        }
    }

    /// Called periodically while dragging outside the text area, so the
    /// selection keeps growing without the mouse moving.
    pub(super) fn tick(&mut self) {
        let (col, row) = self.mouse.pointer;
        self.drag_to(col, row);
    }

    /// Scrolls the view without moving cursors. Like VS Code, the last line
    /// may scroll up to the top of the view.
    fn scroll_rows(&mut self, n: isize) {
        let params = self.params();
        let b = self.buf_mut();
        b.top = view::step_rows(b.text(), b.top, n, params).0;
    }

    fn scroll_columns(&mut self, n: isize) {
        if self.settings.soft_wrap {
            return;
        }
        let b = self.buf_mut();
        b.left = b.left.saturating_add_signed(n);
    }

    fn click_bar(&mut self, col: u16, row: u16) {
        let items = self.bar_items();
        let cells = super::bar::cells(&items, self.screen().bar);
        if let Some(i) = cells.iter().position(|c| layout::contains(*c, col, row)) {
            self.activate(items[i].target);
        }
    }

    fn click_tabs(&mut self, col: u16, button: Button) {
        let Some(span) = self.tab_spans().into_iter().find(|s| col >= s.x && col < s.close_x + layout::TAB_CLOSE_WIDTH) else {
            return;
        };
        let id = self.buffers[span.index].id;
        let on_close = col >= span.close_x;
        match button {
            Button::Middle => self.proceed(Continuation::Close(id)),
            Button::Left if on_close => self.proceed(Continuation::Close(id)),
            Button::Left => {
                self.active = span.index;
                self.reveal = true;
            }
            Button::Right => {}
        }
    }

    fn palette_mouse(&mut self, ev: MouseInput) {
        let Mode::Palette(p) = &self.mode else { return };
        let items = modes::palette_items(&self.keymap, self.env.keys, p.input.text());
        let rect = layout::palette(self.screen().text, items.len());
        let visible = rect.height.saturating_sub(3) as usize;
        let offset = modes::list_offset(p.selected, visible);
        match ev.kind {
            MouseKind::ScrollUp => self.panel_cmd(PanelCmd::Up),
            MouseKind::ScrollDown => self.panel_cmd(PanelCmd::Down),
            MouseKind::Down(Button::Left) if layout::contains(rect, ev.col, ev.row) => {
                let first_item_row = rect.y + 2;
                if ev.row >= first_item_row && ev.row < rect.bottom() - 1 {
                    let i = offset + (ev.row - first_item_row) as usize;
                    if i < items.len()
                        && let Mode::Palette(p) = &mut self.mode
                    {
                        p.selected = i;
                        self.panel_cmd(PanelCmd::Accept);
                    }
                }
            }
            MouseKind::Down(_) => self.mode = Mode::Edit,
            _ => {}
        }
    }

    fn help_mouse(&mut self, ev: MouseInput) {
        let screen = self.screen();
        match ev.kind {
            MouseKind::ScrollUp => (0..WHEEL_ROWS).for_each(|_| self.panel_cmd(PanelCmd::Up)),
            MouseKind::ScrollDown => (0..WHEEL_ROWS).for_each(|_| self.panel_cmd(PanelCmd::Down)),
            MouseKind::Down(_) if layout::contains(screen.bar, ev.col, ev.row) => self.click_bar(ev.col, ev.row),
            MouseKind::Down(_) if !layout::contains(layout::help(screen.body()), ev.col, ev.row) => self.mode = Mode::Edit,
            _ => {}
        }
    }
}

fn line_end_with_break(text: &ropey::Rope, line: usize) -> CharIdx {
    if line + 1 < text.len_lines() { CharIdx(text.line_to_char(line + 1)) } else { CharIdx(text.len_chars()) }
}
