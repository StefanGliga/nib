//! Editor state and behaviour: buffers, modes, and what every action does.
//!
//! The editor never touches the terminal. It reacts to keys, pastes, mouse
//! events and focus changes, and queues [`Effect`]s (clipboard writes,
//! launching VS Code) for the shell in `main` to carry out.

pub mod bar;
pub mod buffer;
pub mod input;
pub mod modes;
pub mod mouse;

use std::path::{Path, PathBuf};

use ropey::Rope;
use syntect::highlighting::Highlighter as ThemeHighlighter;

use self::buffer::{Buffer, BufferId};
use self::input::{InputEdit, LineInput};
use self::modes::{Confirm, Continuation, Field, FindPanel, Palette, PanelCmd, Prompt, PromptKind};
use crate::config::{Config, IndentChoice, ThemeChoice};
use crate::fs::{Format, LoadIssue};
use crate::keymap::{Action, Chord, KeyEnv, Keymap, Motion};
use crate::layout::{self, Screen};
use crate::search::{self, Query, SearchOptions};
use crate::text::document::{Document, EditKind};
use crate::text::ops::{self, Clip, Direction};
use crate::text::{CharIdx, Selection, Selections, motion, selection};
use crate::theme::{ColorDepth, Mode as ThemeMode, TerminalColors, Theme};
use crate::view::{self, LayoutParams, VisualRow};

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum MessageKind {
    Info,
    Warning,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub text: String,
    pub kind: MessageKind,
}

/// Work for the terminal shell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    /// Put text on the system clipboard (OSC 52).
    Clipboard(String),
    /// Show a file in the VS Code editor at a 1-based line and column.
    OpenInVsCode { path: PathBuf, line: usize, col: usize },
}

/// Everything the editor reacts to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Input {
    Key(Chord),
    /// Bracketed paste: text from the system clipboard (VS Code's Ctrl+V).
    Paste(String),
    Mouse(mouse::MouseInput),
    /// The terminal regained focus: pick up changes other programs made.
    FocusGained,
    Resize(u16, u16),
    /// Time passing; drives auto-scrolling while dragging past an edge.
    Tick,
}

pub enum Mode {
    Edit,
    Find(FindPanel),
    Prompt(Prompt),
    Confirm(Confirm),
    Palette(Palette),
    Help { scroll: usize },
}

#[derive(Clone, Debug)]
pub struct Settings {
    pub line_numbers: bool,
    pub soft_wrap: bool,
    pub show_whitespace: bool,
    pub tab_width: u8,
    pub indent: IndentChoice,
    pub ruler: Option<u16>,
    pub system_clipboard: bool,
}

/// What the editor knows about the terminal it runs in.
#[derive(Copy, Clone, Debug)]
pub struct Env {
    pub keys: KeyEnv,
    /// Whether VS Code's `code` command can show files in its editor.
    pub vscode_cli: bool,
    pub colors: Option<TerminalColors>,
    pub depth: ColorDepth,
}

/// A file named on the command line, with an optional 1-based position.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenRequest {
    pub path: PathBuf,
    pub line: Option<usize>,
    pub col: Option<usize>,
}

pub struct Editor {
    pub buffers: Vec<Buffer>,
    pub active: usize,
    pub mode: Mode,
    pub settings: Settings,
    pub keymap: Keymap,
    pub env: Env,
    pub theme: Theme,
    pub search: SearchOptions,
    pub search_pattern: String,
    pub message: Option<Message>,
    pub mouse: mouse::MouseState,
    pub size: (u16, u16),
    pub quit: bool,
    clip: Option<Clip>,
    effects: Vec<Effect>,
    next_id: u64,
    /// Whether the view should scroll to the primary cursor before drawing.
    reveal: bool,
}

/// Actions that keep working while the find panel has the keyboard.
fn works_in_panels(a: Action) -> bool {
    matches!(
        a,
        Action::Save | Action::SaveAs | Action::Quit | Action::Help | Action::Find | Action::Replace | Action::FindNext | Action::FindPrev
    )
}

/// How a global editing action edits a single-line field instead.
fn as_input_edit(a: Action) -> Option<InputEdit> {
    Some(match a {
        Action::Move(Motion::Left) => InputEdit::Left,
        Action::Move(Motion::Right) => InputEdit::Right,
        Action::Move(Motion::WordLeft) => InputEdit::WordLeft,
        Action::Move(Motion::WordRight) => InputEdit::WordRight,
        Action::Move(Motion::Home) => InputEdit::Home,
        Action::Move(Motion::End) => InputEdit::End,
        Action::Backspace => InputEdit::Backspace,
        Action::Delete => InputEdit::Delete,
        Action::DeleteWordLeft => InputEdit::DeleteWordLeft,
        Action::DeleteWordRight => InputEdit::DeleteWordRight,
        Action::SelectAll => InputEdit::SelectAll,
        _ => return None,
    })
}

impl Editor {
    pub fn new(config: &Config, env: Env, size: (u16, u16)) -> Self {
        let mode = match (config.theme, env.colors) {
            (ThemeChoice::Dark, _) => ThemeMode::Dark,
            (ThemeChoice::Light, _) => ThemeMode::Light,
            (ThemeChoice::Auto, Some(c)) => c.mode(),
            (ThemeChoice::Auto, None) => ThemeMode::Dark,
        };
        let mut editor = Self {
            buffers: Vec::new(),
            active: 0,
            mode: Mode::Edit,
            settings: Settings {
                line_numbers: config.line_numbers,
                soft_wrap: config.soft_wrap,
                show_whitespace: config.show_whitespace,
                tab_width: config.tab_width,
                indent: config.indent,
                ruler: config.ruler,
                system_clipboard: config.system_clipboard,
            },
            keymap: Keymap::new(),
            env,
            theme: Theme::build(mode, env.colors, env.depth),
            search: SearchOptions::default(),
            search_pattern: String::new(),
            message: None,
            mouse: mouse::MouseState::default(),
            size,
            quit: false,
            clip: None,
            effects: Vec::new(),
            next_id: 0,
            reveal: true,
        };
        editor.new_buffer();
        editor
    }

    // ----- small helpers -------------------------------------------------

    pub fn buf(&self) -> &Buffer {
        &self.buffers[self.active]
    }

    pub fn buf_mut(&mut self) -> &mut Buffer {
        &mut self.buffers[self.active]
    }

    fn fresh_id(&mut self) -> BufferId {
        self.next_id += 1;
        BufferId(self.next_id)
    }

    pub fn info(&mut self, text: impl Into<String>) {
        self.message = Some(Message { text: text.into(), kind: MessageKind::Info });
    }

    pub fn warn(&mut self, text: impl Into<String>) {
        self.message = Some(Message { text: text.into(), kind: MessageKind::Warning });
    }

    pub fn error(&mut self, text: impl Into<String>) {
        self.message = Some(Message { text: text.into(), kind: MessageKind::Error });
    }

    pub fn take_effects(&mut self) -> Vec<Effect> {
        std::mem::take(&mut self.effects)
    }

    fn indent_prefs(&self) -> (IndentChoice, u8) {
        (self.settings.indent, self.settings.tab_width)
    }

    fn panel_rows(&self) -> u16 {
        match &self.mode {
            Mode::Find(p) if p.replacement.is_some() => 2,
            Mode::Find(_) | Mode::Prompt(_) | Mode::Confirm(_) => 1,
            Mode::Edit | Mode::Palette(_) | Mode::Help { .. } => 0,
        }
    }

    pub fn screen(&self) -> Screen {
        let area = ratatui::layout::Rect { x: 0, y: 0, width: self.size.0, height: self.size.1 };
        let gutter = layout::gutter_width(self.settings.line_numbers, self.buf().text().len_lines());
        layout::screen(area, self.panel_rows(), gutter)
    }

    pub fn params(&self) -> LayoutParams {
        let width = self.screen().text.width as usize;
        LayoutParams {
            tab_width: self.settings.tab_width as usize,
            // One column stays free so the cursor fits after a full row.
            wrap: self.settings.soft_wrap.then(|| width.saturating_sub(1).max(1)),
        }
    }

    fn page_rows(&self) -> usize {
        (self.screen().text.height as usize).saturating_sub(1).max(1)
    }

    /// Re-establishes state derived from the text (caches, a view position
    /// that still exists) after anything that may have changed it.
    fn sync(&mut self) {
        let params = self.params();
        for b in &mut self.buffers {
            b.sync_caches();
            b.top = view::clamp_row(b.text(), b.top, params);
        }
    }

    /// Scrolls the active buffer so its primary cursor is visible, if an
    /// action asked for that since the last frame.
    pub fn prepare_frame(&mut self) {
        self.sync();
        let params = self.params();
        let screen = self.screen();
        if !std::mem::take(&mut self.reveal) {
            return;
        }
        let (height, width) = (screen.text.height as usize, screen.text.width as usize);
        let b = &mut self.buffers[self.active];
        let (vr, col) = view::locate(b.text(), b.sels.primary().head, params);
        b.top = view::scroll_to_show(b.text(), b.top, vr, height, params);
        if params.wrap.is_some() {
            b.left = 0;
        } else if col < b.left {
            b.left = col.saturating_sub(width / 4);
        } else if col >= b.left + width {
            b.left = col + 1 - width + width / 4;
        }
    }

    pub fn title(&self) -> String {
        let b = self.buf();
        format!("{}{} — nib", if b.modified() { "● " } else { "" }, b.name())
    }

    // ----- buffers -------------------------------------------------------

    fn new_buffer(&mut self) {
        let id = self.fresh_id();
        let th = ThemeHighlighter::new(&self.theme.syntax);
        let buffer = Buffer::new(id, None, Rope::new(), Format::default(), &th, self.indent_prefs());
        self.buffers.push(buffer);
        self.active = self.buffers.len() - 1;
        self.reveal = true;
    }

    /// Opens files from the command line, replacing the initial empty buffer.
    pub fn open_initial(&mut self, requests: &[OpenRequest]) {
        let mut opened = false;
        for r in requests {
            if self.open_path(&r.path) {
                opened = true;
                if let Some(line) = r.line {
                    self.go_to(line, r.col.unwrap_or(1));
                }
            }
        }
        let initial_is_spare = self.buffers.first().is_some_and(|b| b.path.is_none() && !b.modified());
        if opened && initial_is_spare {
            self.buffers.remove(0);
            self.active = 0;
        }
    }

    /// Shows piped-in data (`cmd | nib -`) in a new, unnamed buffer.
    pub fn open_bytes(&mut self, bytes: Vec<u8>) {
        let id = self.fresh_id();
        let th = ThemeHighlighter::new(&self.theme.syntax);
        let decoded = crate::fs::decode(bytes);
        let mut buffer = Buffer::new(id, None, Rope::from_str(&decoded.text), decoded.format, &th, self.indent_prefs());
        if decoded.issue == Some(LoadIssue::InvalidUtf8) {
            buffer.read_only = true;
            self.warn("Standard input is not valid UTF-8; opened read-only to protect it");
        }
        let spare = self.buffers.len() == 1 && self.buffers[0].path.is_none() && !self.buffers[0].modified();
        if spare {
            self.buffers.clear();
        }
        self.buffers.push(buffer);
        self.active = self.buffers.len() - 1;
        self.reveal = true;
    }

    fn find_open(&self, path: &Path) -> Option<usize> {
        let canonical = std::fs::canonicalize(path).ok();
        self.buffers.iter().position(|b| match (&b.path, &canonical) {
            (Some(p), Some(c)) => std::fs::canonicalize(p).ok().as_ref() == Some(c),
            (Some(p), None) => p == path,
            (None, _) => false,
        })
    }

    /// Opens (or switches to) a file. Returns whether a buffer now shows it.
    fn open_path(&mut self, path: &Path) -> bool {
        if let Some(i) = self.find_open(path) {
            self.active = i;
            self.reveal = true;
            return true;
        }
        let id = self.fresh_id();
        let th = ThemeHighlighter::new(&self.theme.syntax);
        match Buffer::open(id, path, &th, self.indent_prefs()) {
            Ok(opened) => {
                let name = opened.buffer.name();
                let lines = opened.buffer.text().len_lines();
                self.buffers.push(opened.buffer);
                self.active = self.buffers.len() - 1;
                self.reveal = true;
                match (opened.is_new, opened.issue) {
                    (true, _) => self.info(format!("New file: {name}")),
                    (_, Some(LoadIssue::InvalidUtf8)) => {
                        self.warn(format!("{name} is not valid UTF-8; opened read-only to protect it"))
                    }
                    (_, Some(LoadIssue::MixedLineEndings)) => {
                        self.warn(format!("{name} mixes line endings; saving will use CRLF throughout"))
                    }
                    (_, None) => self.info(format!("Opened {name} ({lines} lines)")),
                }
                true
            }
            Err(e) => {
                self.error(format!("Cannot open {}: {e}", path.display()));
                false
            }
        }
    }

    fn close_buffer(&mut self, id: BufferId) {
        let Some(i) = self.buffers.iter().position(|b| b.id == id) else { return };
        self.buffers.remove(i);
        if self.buffers.is_empty() {
            self.quit = true;
            // Keep the invariant that there is always a buffer to show.
            self.new_buffer();
            return;
        }
        if self.active >= i && self.active > 0 {
            self.active -= 1;
        }
        self.reveal = true;
    }

    /// Carries on with closing or quitting, asking about unsaved work first.
    fn proceed(&mut self, then: Continuation) {
        self.mode = Mode::Edit;
        match then {
            Continuation::QuitAll => match self.buffers.iter().position(Buffer::modified) {
                Some(i) => {
                    self.active = i;
                    self.reveal = true;
                    self.mode = Mode::Confirm(Confirm::SaveChanges { buffer: self.buffers[i].id, then });
                }
                None => self.quit = true,
            },
            Continuation::Close(id) => match self.buffers.iter().position(|b| b.id == id) {
                Some(i) if self.buffers[i].modified() => {
                    self.active = i;
                    self.mode = Mode::Confirm(Confirm::SaveChanges { buffer: id, then });
                }
                Some(_) => self.close_buffer(id),
                None => {}
            },
        }
    }

    fn index_of(&self, id: BufferId) -> Option<usize> {
        self.buffers.iter().position(|b| b.id == id)
    }

    // ----- saving --------------------------------------------------------

    /// Saves the active buffer, asking for a name or confirmation as needed,
    /// then continues with `then`.
    fn save(&mut self, then: Option<Continuation>) {
        let b = self.buf();
        if b.read_only {
            self.error("This file is read-only in nib (not valid UTF-8); use Save As for a converted copy");
            return;
        }
        if b.path.is_none() {
            let buffer = b.id;
            self.mode = Mode::Prompt(Prompt { kind: PromptKind::SaveAs { buffer, then }, input: LineInput::new(), error: None });
            return;
        }
        if b.changed_on_disk() {
            self.mode = Mode::Confirm(Confirm::OverwriteChanged { buffer: b.id, then });
            return;
        }
        self.write_active(then);
    }

    fn write_active(&mut self, then: Option<Continuation>) {
        let result = self.buf_mut().save();
        self.after_write(result, then);
    }

    /// Writes the active buffer to a new file; it is renamed only if that
    /// succeeds.
    fn save_as(&mut self, path: PathBuf, then: Option<Continuation>) {
        let th = ThemeHighlighter::new(&self.theme.syntax);
        let result = self.buffers[self.active].save_as(path, &th);
        self.after_write(result, then);
    }

    fn after_write(&mut self, result: std::io::Result<()>, then: Option<Continuation>) {
        match result {
            Ok(()) => {
                let b = self.buf();
                let msg = format!("Saved {} ({} lines, {})", b.name(), b.text().len_lines(), b.format.line_ending.name());
                self.info(msg);
                self.mode = Mode::Edit;
                if let Some(then) = then {
                    self.proceed(then);
                }
            }
            Err(e) => {
                let msg = format!("Cannot save {}: {e}", self.buf().name());
                self.mode = Mode::Edit;
                self.error(msg);
            }
        }
    }

    // ----- input --------------------------------------------------------------

    /// The single entry point for input. Several inputs may arrive between
    /// two frames, so derived state is brought up to date after each one.
    pub fn handle(&mut self, input: Input, now: std::time::Instant) {
        match input {
            Input::Key(chord) => self.key(chord),
            Input::Paste(text) => self.paste_text(&text),
            Input::Mouse(m) => self.mouse_input(m, now),
            Input::FocusGained => self.focus_gained(),
            Input::Resize(w, h) => {
                self.size = (w, h);
                self.reveal = true;
            }
            Input::Tick => self.tick(),
        }
        self.sync();
    }

    fn key(&mut self, chord: Chord) {
        self.message = None;
        match &self.mode {
            Mode::Edit => self.edit_key(chord),
            Mode::Find(p) => {
                let table = p.keys();
                self.panel_key(chord, table);
            }
            Mode::Prompt(p) => {
                let table = p.keys();
                self.panel_key(chord, table);
            }
            Mode::Confirm(_) => self.panel_key(chord, modes::CONFIRM_KEYS),
            Mode::Palette(_) => self.panel_key(chord, modes::PALETTE_KEYS),
            Mode::Help { .. } => self.panel_key(chord, modes::HELP_KEYS),
        }
    }

    fn paste_text(&mut self, text: &str) {
        self.message = None;
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        // Our own copy coming back keeps its per-cursor pieces and line-ness.
        let clip = match &self.clip {
            Some(c) if c.text() == text => c.clone(),
            _ => Clip::chars(text),
        };
        match &mut self.mode {
            Mode::Edit => self.paste_clip(&clip),
            Mode::Find(p) => {
                p.focused_input().insert(&clip.text());
                self.after_find_input();
            }
            Mode::Prompt(p) => p.input.insert(&clip.text()),
            Mode::Palette(p) => {
                p.input.insert(&clip.text());
                p.selected = 0;
            }
            Mode::Confirm(_) | Mode::Help { .. } => {}
        }
    }

    fn focus_gained(&mut self) {
        let th = ThemeHighlighter::new(&self.theme.syntax);
        let mut notes = Vec::new();
        for b in &mut self.buffers {
            if !b.changed_on_disk() {
                continue;
            }
            if b.modified() {
                notes.push((MessageKind::Warning, format!("{} changed on disk; saving will ask before overwriting", b.name())));
            } else {
                match b.reload(&th) {
                    Ok(()) => notes.push((MessageKind::Info, format!("Reloaded {} (changed on disk)", b.name()))),
                    Err(e) => notes.push((MessageKind::Warning, format!("{} changed on disk: {e}", b.name()))),
                }
            }
        }
        if let Some((kind, text)) = notes.pop() {
            self.message = Some(Message { text, kind });
        }
    }

    fn edit_key(&mut self, chord: Chord) {
        if let Some(action) = self.keymap.lookup(chord) {
            self.run(action);
        } else if let Some(c) = chord.typed_char() {
            self.edit(|doc, sels| ops::insert(doc, sels, c.encode_utf8(&mut [0; 4])));
        }
    }

    fn panel_key(&mut self, chord: Chord, table: &[modes::PanelKey]) {
        if let Some(cmd) = modes::lookup(table, chord) {
            return self.panel_cmd(cmd);
        }
        let action = self.keymap.lookup(chord);
        // Prompts and questions are modal (a pending quit must not be lost);
        // the find panel lets saving and the like through.
        let finding = matches!(self.mode, Mode::Find(_));
        if let Some(a) = action.filter(|&a| finding && works_in_panels(a)) {
            return self.run(a);
        }
        let paste = action == Some(Action::Paste);
        let edit = action.and_then(as_input_edit);
        let typed = chord.typed_char();
        let clip_text = self.clip.as_ref().map(Clip::text).unwrap_or_default();
        let input = match &mut self.mode {
            Mode::Find(p) => p.focused_input(),
            Mode::Prompt(p) => &mut p.input,
            Mode::Palette(p) => &mut p.input,
            Mode::Edit | Mode::Confirm(_) | Mode::Help { .. } => return,
        };
        match (edit, typed) {
            (Some(e), _) => input.edit(e),
            (None, Some(c)) => input.insert(c.encode_utf8(&mut [0; 4])),
            (None, None) if paste => input.insert(&clip_text),
            (None, None) => return,
        }
        match &mut self.mode {
            Mode::Find(_) => self.after_find_input(),
            Mode::Prompt(p) => p.error = None,
            Mode::Palette(p) => p.selected = 0,
            _ => {}
        }
    }

    pub fn panel_cmd(&mut self, cmd: PanelCmd) {
        match std::mem::replace(&mut self.mode, Mode::Edit) {
            Mode::Edit => {}
            Mode::Find(panel) => self.find_cmd(panel, cmd),
            Mode::Prompt(prompt) => self.prompt_cmd(prompt, cmd),
            Mode::Confirm(confirm) => self.confirm_cmd(confirm, cmd),
            Mode::Palette(palette) => self.palette_cmd(palette, cmd),
            Mode::Help { scroll } => {
                let page = self.page_rows();
                self.mode = match cmd {
                    PanelCmd::Up => Mode::Help { scroll: scroll.saturating_sub(1) },
                    PanelCmd::Down => Mode::Help { scroll: scroll + 1 },
                    PanelCmd::PageUp => Mode::Help { scroll: scroll.saturating_sub(page) },
                    PanelCmd::PageDown => Mode::Help { scroll: scroll + page },
                    _ => Mode::Edit,
                };
            }
        }
    }

    // ----- editing -------------------------------------------------------

    /// Runs an edit on the active buffer unless it is read-only.
    fn edit(&mut self, f: impl FnOnce(&mut Document, &Selections) -> Selections) {
        let b = &mut self.buffers[self.active];
        if b.read_only {
            self.error("Read-only: this file is not valid UTF-8 (Save As writes a converted copy)");
            return;
        }
        b.sels = f(&mut b.doc, &b.sels);
        self.reveal = true;
    }

    fn set_sels(&mut self, sels: Selections) {
        let b = self.buf_mut();
        b.sels = sels;
        b.doc.seal();
        self.reveal = true;
    }

    fn copy_to_clipboard(&mut self, clip: Clip) {
        if self.settings.system_clipboard {
            self.effects.push(Effect::Clipboard(clip.text()));
        }
        self.clip = Some(clip);
    }

    fn paste_clip(&mut self, clip: &Clip) {
        self.edit(|doc, sels| ops::paste(doc, sels, clip));
    }

    fn motion_target(&self, sel: Selection, m: Motion, extend: bool) -> Selection {
        let text = self.buf().text();
        let params = self.params();
        let head = sel.head;
        let collapse = !extend && !sel.is_empty();
        let target = match m {
            Motion::Left if collapse => sel.start(),
            Motion::Right if collapse => sel.end(),
            Motion::Left => motion::left(text, head),
            Motion::Right => motion::right(text, head),
            Motion::WordLeft => motion::word_left(text, head),
            Motion::WordRight => motion::word_right(text, head),
            Motion::Home => motion::smart_home(text, head),
            Motion::End => motion::line_end(text, head),
            Motion::DocStart => CharIdx(0),
            Motion::DocEnd => CharIdx(text.len_chars()),
            Motion::Up | Motion::Down | Motion::PageUp | Motion::PageDown => {
                let rows = match m {
                    Motion::Up => -1,
                    Motion::Down => 1,
                    Motion::PageUp => -(self.page_rows() as isize),
                    _ => self.page_rows() as isize,
                };
                let goal = sel.goal.unwrap_or_else(|| view::locate(text, head, params).1);
                let from = if collapse { if rows < 0 { sel.start() } else { sel.end() } } else { head };
                return sel.moved_to(view::vertical(text, from, goal, rows, params), extend).with_goal(goal);
            }
        };
        sel.moved_to(target, extend)
    }

    fn move_cursors(&mut self, m: Motion, extend: bool) {
        let sels = self.buf().sels.clone();
        let moved = sels.map(|s| self.motion_target(s, m, extend));
        if matches!(m, Motion::PageUp | Motion::PageDown) {
            let params = self.params();
            let rows = self.page_rows() as isize * if m == Motion::PageUp { -1 } else { 1 };
            let b = self.buf_mut();
            b.top = view::step_rows(b.text(), b.top, rows, params).0;
        }
        self.set_sels(moved);
    }

    pub fn go_to(&mut self, line: usize, col: usize) {
        let text = self.buf().text();
        let line = line.clamp(1, text.len_lines()) - 1;
        let start = text.line_to_char(line);
        let end = motion::line_content_end(text, line).0;
        let at = CharIdx((start + col.saturating_sub(1)).min(end));
        self.set_sels(Selections::point(at));
    }

    fn comment_style(&self) -> Option<ops::CommentStyle> {
        self.buf().language().comment()
    }

    fn add_cursor_vertically(&mut self, dir: Direction) {
        let params = self.params();
        let b = self.buf();
        let edge = match dir {
            Direction::Up => b.sels.iter().next(),
            Direction::Down => b.sels.iter().next_back(),
        };
        let Some(edge) = edge else { return };
        let goal = edge.goal.unwrap_or_else(|| view::locate(b.text(), edge.head, params).1);
        let rows = if dir == Direction::Up { -1 } else { 1 };
        let (vr, _) = view::locate(b.text(), edge.head, params);
        if view::step_rows(b.text(), vr, rows, params).1 == 0 {
            return;
        }
        let at = view::vertical(b.text(), edge.head, goal, rows, params);
        let sels = b.sels.with(Selection::point(at).with_goal(goal));
        self.set_sels(sels);
    }

    pub fn run(&mut self, action: Action) {
        let indent = self.buf().indent;
        match action {
            Action::Move(m) => self.move_cursors(m, false),
            Action::Select(m) => self.move_cursors(m, true),
            Action::Newline => self.edit(|d, s| ops::newline(d, s, indent)),
            Action::Tab => self.edit(|d, s| ops::tab(d, s, indent)),
            Action::Outdent => self.edit(|d, s| ops::outdent_lines(d, s, indent)),
            Action::Backspace => self.edit(|d, s| ops::backspace(d, s, indent)),
            Action::Delete => self.edit(ops::delete_forward),
            Action::DeleteWordLeft => self.edit(ops::delete_word_left),
            Action::DeleteWordRight => self.edit(ops::delete_word_right),
            Action::Escape => {
                let sels = &self.buf().sels;
                let next = if sels.len() > 1 { sels.primary_only() } else { Selections::point(sels.primary().head) };
                self.set_sels(next);
            }

            Action::Save => self.save(None),
            Action::SaveAs => {
                let current = self.buf().path.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
                self.mode = Mode::Prompt(Prompt {
                    kind: PromptKind::SaveAs { buffer: self.buf().id, then: None },
                    input: LineInput::prefilled(&current),
                    error: None,
                });
            }
            Action::Open => {
                let dir = self
                    .buf()
                    .path
                    .as_deref()
                    .and_then(Path::parent)
                    .filter(|d| !d.as_os_str().is_empty())
                    .map(|d| format!("{}/", d.display()))
                    .unwrap_or_default();
                let mut input = LineInput::new();
                input.insert(&dir);
                self.mode = Mode::Prompt(Prompt { kind: PromptKind::Open, input, error: None });
            }
            Action::NewBuffer => self.new_buffer(),
            Action::CloseBuffer => {
                let id = self.buf().id;
                self.proceed(Continuation::Close(id));
            }
            Action::Quit => self.proceed(Continuation::QuitAll),
            Action::NextBuffer | Action::PrevBuffer => {
                let n = self.buffers.len();
                self.active = if action == Action::NextBuffer { (self.active + 1) % n } else { (self.active + n - 1) % n };
                self.reveal = true;
            }
            Action::OpenInVsCode => self.open_in_vscode(),

            Action::Undo | Action::Redo => {
                let b = self.buf_mut();
                let restored = if action == Action::Undo { b.doc.undo() } else { b.doc.redo() };
                match restored {
                    Some(sels) => {
                        b.sels = sels.clamped(b.doc.text().len_chars());
                        self.reveal = true;
                    }
                    None => self.info(if action == Action::Undo { "Nothing to undo" } else { "Nothing to redo" }),
                }
            }
            Action::Cut => {
                let mut clip = None;
                self.edit(|d, s| {
                    let (sels, c) = ops::cut(d, s);
                    clip = Some(c);
                    sels
                });
                if let Some(c) = clip {
                    self.copy_to_clipboard(c);
                }
            }
            Action::Copy => {
                let clip = ops::copy(self.buf().text(), &self.buf().sels);
                let n = clip.pieces.len();
                self.copy_to_clipboard(clip);
                if n > 1 {
                    self.info(format!("Copied {n} selections"));
                }
            }
            Action::Paste => match self.clip.clone() {
                Some(clip) => self.paste_clip(&clip),
                None => self.info("Clipboard is empty (in VS Code, Ctrl+V pastes the system clipboard)"),
            },
            Action::SelectAll => {
                let len = self.buf().text().len_chars();
                self.set_sels(Selections::single(Selection::new(CharIdx(0), CharIdx(len))));
            }
            Action::SelectLine => {
                let text = self.buf().text();
                let line_end = |l: usize| CharIdx(if l + 1 < text.len_lines() { text.line_to_char(l + 1) } else { text.len_chars() });
                let sels = self.buf().sels.map(|s| {
                    let (first, last) = ops::line_span(text, s);
                    let whole = Selection::new(CharIdx(text.line_to_char(first)), line_end(last));
                    // Repeating extends the selection by the next line.
                    if whole.range() == s.range() { Selection::new(whole.anchor, line_end(last + 1)) } else { whole }
                });
                self.set_sels(sels);
            }
            Action::AddNextOccurrence => {
                let next = selection::add_next_occurrence(self.buf().text(), &self.buf().sels);
                if next == self.buf().sels && next.len() > 1 {
                    self.info("All occurrences are selected");
                }
                self.set_sels(next);
            }
            Action::SelectAllOccurrences => {
                let next = selection::select_all_occurrences(self.buf().text(), &self.buf().sels);
                let n = next.len();
                self.set_sels(next);
                self.info(format!("{n} cursors"));
            }
            Action::AddCursorAbove => self.add_cursor_vertically(Direction::Up),
            Action::AddCursorBelow => self.add_cursor_vertically(Direction::Down),
            Action::Duplicate => self.edit(ops::duplicate),
            Action::DeleteLine => self.edit(ops::delete_lines),
            Action::MoveLinesUp => self.edit(|d, s| ops::move_lines(d, s, Direction::Up)),
            Action::MoveLinesDown => self.edit(|d, s| ops::move_lines(d, s, Direction::Down)),
            Action::ToggleComment => match self.comment_style() {
                Some(style) => self.edit(|d, s| ops::toggle_comment(d, s, style)),
                None => {
                    let lang = self.buf().language().name();
                    self.info(format!("{lang} has no comment syntax"));
                }
            },

            Action::Find | Action::Replace => self.open_find(action == Action::Replace),
            Action::FindNext | Action::FindPrev => {
                if self.search_pattern.is_empty() {
                    self.open_find(false);
                } else {
                    self.jump_to_match(action == Action::FindNext);
                }
            }
            Action::GoToLine => {
                self.mode = Mode::Prompt(Prompt { kind: PromptKind::GoToLine, input: LineInput::new(), error: None });
            }
            Action::GoToBracket => {
                let head = self.buf().sels.primary().head;
                match motion::matching_bracket(self.buf().text(), head) {
                    Some((_, other)) => self.set_sels(Selections::point(other)),
                    None => self.info("No bracket at the cursor"),
                }
            }
            Action::Palette => self.mode = Mode::Palette(Palette { input: LineInput::new(), selected: 0 }),
            Action::Help => self.mode = Mode::Help { scroll: 0 },

            Action::ToggleLineNumbers => {
                self.settings.line_numbers = !self.settings.line_numbers;
                let on = self.settings.line_numbers;
                self.info(format!("Line numbers {}", if on { "on" } else { "off" }));
            }
            Action::ToggleSoftWrap => {
                self.settings.soft_wrap = !self.settings.soft_wrap;
                for b in &mut self.buffers {
                    b.top = VisualRow { line: b.top.line, row: 0 };
                }
                self.reveal = true;
                let on = self.settings.soft_wrap;
                self.info(format!("Soft wrap {}", if on { "on" } else { "off" }));
            }
            Action::ToggleWhitespace => {
                self.settings.show_whitespace = !self.settings.show_whitespace;
                let on = self.settings.show_whitespace;
                self.info(format!("Visible whitespace {}", if on { "on" } else { "off" }));
            }
            Action::CycleTheme => {
                let mode = self.theme.mode.toggled();
                self.theme = Theme::build(mode, self.env.colors, self.env.depth);
                let th = ThemeHighlighter::new(&self.theme.syntax);
                for b in &mut self.buffers {
                    b.highlighter = crate::syntax::Highlighter::new(b.language(), &th);
                }
                self.info(format!("Theme: {}", mode.name()));
            }
        }
    }

    fn open_in_vscode(&mut self) {
        if !self.env.vscode_cli {
            self.info("Not running inside VS Code's terminal (no `code` command available)");
            return;
        }
        let b = self.buf();
        let Some(path) = b.path.clone() else {
            self.info("Save the file first, then it can open in VS Code");
            return;
        };
        let head = b.sels.primary().head;
        let line = b.text().char_to_line(head.0);
        let col = head.0 - b.text().line_to_char(line);
        let modified = b.modified();
        self.effects.push(Effect::OpenInVsCode { path, line: line + 1, col: col + 1 });
        if modified {
            self.warn("Opened in VS Code — it shows the saved version; your unsaved changes are only here");
        } else {
            self.info("Opened in VS Code");
        }
    }

    // ----- find & replace ----------------------------------------------

    fn open_find(&mut self, replace: bool) {
        let b = self.buf();
        let primary = b.sels.primary();
        let selected: String = b.text().slice(primary.range()).into();
        let seed = if !selected.is_empty() && !selected.contains('\n') { selected } else { self.search_pattern.clone() };
        let origin = primary.start();
        match &mut self.mode {
            // Pressing Replace in find mode adds the replacement field.
            Mode::Find(p) => {
                if replace && p.replacement.is_none() {
                    p.replacement = Some(LineInput::new());
                }
                p.focus = if replace && !p.query.text().is_empty() { Field::Replacement } else { Field::Query };
            }
            _ => {
                self.search_pattern = seed.clone();
                self.mode = Mode::Find(FindPanel {
                    query: LineInput::prefilled(&seed),
                    replacement: replace.then(LineInput::new),
                    focus: Field::Query,
                    origin,
                    error: None,
                });
                self.after_find_input();
            }
        }
    }

    /// Re-runs the incremental search after the query or options changed.
    fn after_find_input(&mut self) {
        let Mode::Find(p) = &mut self.mode else { return };
        if p.focus == Field::Replacement {
            return;
        }
        self.search_pattern = p.query.text().to_owned();
        let origin = p.origin;
        let (pattern, options) = (self.search_pattern.clone(), self.search);
        let result = self.buf_mut().matches(&pattern, options).map(|m| search::next_match(m, origin).map(|i| m[i].clone()));
        let error = match result {
            Ok(Some(m)) => {
                self.set_sels(Selections::single(Selection::new(m.start, m.end)));
                None
            }
            Ok(None) => None,
            Err(e) => Some(e),
        };
        if let Mode::Find(p) = &mut self.mode {
            p.error = error;
        }
    }

    /// Selects the next (or previous) match relative to the primary selection.
    fn jump_to_match(&mut self, forward: bool) {
        let (pattern, options) = (self.search_pattern.clone(), self.search);
        let primary = self.buf().sels.primary();
        let found = match self.buf_mut().matches(&pattern, options) {
            Ok(ms) => {
                let i = if forward { search::next_match(ms, primary.end()) } else { search::prev_match(ms, primary.start()) };
                i.map(|i| ms[i].clone())
            }
            Err(e) => {
                self.error(e);
                return;
            }
        };
        match found {
            Some(m) => self.set_sels(Selections::single(Selection::new(m.start, m.end))),
            None => self.info(format!("No matches for “{pattern}”")),
        }
    }

    /// Current match number and total, for the find panel.
    pub fn match_status(&mut self) -> Option<(Option<usize>, usize)> {
        let (pattern, options) = (self.search_pattern.clone(), self.search);
        let primary = self.buf().sels.primary();
        let ms = self.buf_mut().matches(&pattern, options).ok()?;
        let current = ms.iter().position(|m| m.start == primary.start() && m.end == primary.end());
        Some((current, ms.len()))
    }

    fn compiled_query(&self) -> Option<Query> {
        Query::compile(&self.search_pattern, self.search).ok().flatten()
    }

    fn replace_one(&mut self, replacement: &str) {
        let Some(query) = self.compiled_query() else { return };
        let (pattern, options) = (self.search_pattern.clone(), self.search);
        let primary = self.buf().sels.primary();
        let current = self
            .buf_mut()
            .matches(&pattern, options)
            .ok()
            .and_then(|ms| ms.iter().find(|m| m.start == primary.start() && m.end == primary.end()).cloned());
        if let Some(m) = current {
            let text = self.buf().text().clone();
            let with = query.expand(&text, &text.to_string(), &m, replacement);
            self.edit(|doc, sels| {
                doc.edit(EditKind::Other, sels, |tx| {
                    tx.replace(m.start.0..m.end.0, &with);
                    Selections::point(CharIdx(m.start.0 + with.chars().count()))
                })
            });
        }
        self.jump_to_match(true);
    }

    fn replace_all(&mut self, replacement: &str) {
        let Some(query) = self.compiled_query() else { return };
        let (pattern, options) = (self.search_pattern.clone(), self.search);
        let Ok(ms) = self.buf_mut().matches(&pattern, options).map(<[_]>::to_vec) else { return };
        if ms.is_empty() {
            self.info("Nothing to replace");
            return;
        }
        let text = self.buf().text().clone();
        let haystack = text.to_string();
        let withs: Vec<String> = ms.iter().map(|m| query.expand(&text, &haystack, m, replacement)).collect();
        let n = ms.len();
        self.edit(|doc, sels| {
            let head = sels.primary().head;
            doc.edit(EditKind::Other, sels, |tx| {
                for (m, with) in ms.iter().zip(&withs).rev() {
                    tx.replace(m.start.0..m.end.0, with);
                }
                Selections::point(CharIdx(head.0.min(tx.text().len_chars())))
            })
        });
        let more = if n >= search::MATCH_LIMIT { " (the match limit; run again for more)" } else { "" };
        self.info(format!("Replaced {n} occurrence{}{more}", if n == 1 { "" } else { "s" }));
    }

    fn find_cmd(&mut self, panel: FindPanel, cmd: PanelCmd) {
        let replacement = panel.replacement.as_ref().map(|r| r.text().to_owned());
        self.mode = Mode::Find(panel);
        match cmd {
            PanelCmd::Next => self.jump_to_match(true),
            PanelCmd::Prev => self.jump_to_match(false),
            PanelCmd::ToggleCase | PanelCmd::ToggleWord | PanelCmd::ToggleRegex => {
                let o = &mut self.search;
                match cmd {
                    PanelCmd::ToggleCase => o.case_sensitive = !o.case_sensitive,
                    PanelCmd::ToggleWord => o.whole_word = !o.whole_word,
                    _ => o.regex = !o.regex,
                }
                if let Mode::Find(p) = &mut self.mode {
                    p.focus = Field::Query;
                }
                self.after_find_input();
            }
            PanelCmd::SwitchField => {
                if let Mode::Find(p) = &mut self.mode {
                    p.focus = match p.focus {
                        Field::Query if p.replacement.is_some() => Field::Replacement,
                        _ => Field::Query,
                    };
                }
            }
            PanelCmd::Accept => self.replace_one(&replacement.unwrap_or_default()),
            PanelCmd::ReplaceAll => self.replace_all(&replacement.unwrap_or_default()),
            PanelCmd::SelectAllMatches => {
                let (pattern, options) = (self.search_pattern.clone(), self.search);
                let ms = self.buf_mut().matches(&pattern, options).map(<[_]>::to_vec).unwrap_or_default();
                if ms.is_empty() {
                    self.info("No matches to select");
                    return;
                }
                let primary = self.buf().sels.primary();
                let ranges: Vec<Selection> = ms.iter().map(|m| Selection::new(m.start, m.end)).collect();
                let at = ranges.iter().position(|s| s.start() == primary.start()).unwrap_or(0);
                let n = ranges.len();
                self.mode = Mode::Edit;
                self.set_sels(Selections::new(ranges, at));
                self.info(format!("{n} cursors — type to edit every match, Esc for one cursor"));
            }
            PanelCmd::Cancel => {
                self.mode = Mode::Edit;
                self.buf_mut().doc.seal();
            }
            _ => {}
        }
    }

    // ----- prompts --------------------------------------------------------

    fn prompt_cmd(&mut self, mut prompt: Prompt, cmd: PanelCmd) {
        match cmd {
            PanelCmd::Cancel => {}
            PanelCmd::Complete => {
                let (completed, note) = complete_path(prompt.input.text());
                prompt.input.set(&completed);
                prompt.error = note;
                self.mode = Mode::Prompt(prompt);
            }
            PanelCmd::Accept => {
                let text = prompt.input.text().trim().to_owned();
                if let Err(e) = self.accept_prompt(&prompt.kind, &text) {
                    prompt.error = Some(e);
                    self.mode = Mode::Prompt(prompt);
                }
            }
            _ => self.mode = Mode::Prompt(prompt),
        }
    }

    /// Acts on a submitted prompt; `Err` keeps the prompt open with a note.
    fn accept_prompt(&mut self, kind: &PromptKind, text: &str) -> Result<(), String> {
        match kind {
            PromptKind::GoToLine => {
                let (line, col) = parse_line_col(text).ok_or("type a line number, optionally :column")?;
                self.go_to(line, col.unwrap_or(1));
                Ok(())
            }
            PromptKind::Open => {
                if text.is_empty() {
                    return Err("type a file name".into());
                }
                let path = expand_home(text);
                if path.is_dir() {
                    return Err(format!("{} is a directory", path.display()));
                }
                self.open_path(&path);
                Ok(())
            }
            PromptKind::SaveAs { buffer, then } => {
                if text.is_empty() {
                    return Err("type a file name".into());
                }
                // Save the buffer that asked, even if another tab was clicked since.
                let i = self.index_of(*buffer).ok_or("that file was closed")?;
                self.active = i;
                let path = expand_home(text);
                if path.is_dir() {
                    return Err(format!("{} is a directory", path.display()));
                }
                let same = self.buf().path.as_deref().is_some_and(|p| p == path);
                if path.exists() && !same {
                    self.mode = Mode::Confirm(Confirm::OverwriteExisting { buffer: *buffer, path, then: *then });
                } else {
                    self.save_as(path, *then);
                }
                Ok(())
            }
        }
    }

    fn confirm_cmd(&mut self, confirm: Confirm, cmd: PanelCmd) {
        let buffer = match &confirm {
            Confirm::SaveChanges { buffer, .. } | Confirm::OverwriteChanged { buffer, .. } | Confirm::OverwriteExisting { buffer, .. } => *buffer,
        };
        let Some(i) = self.index_of(buffer) else { return };
        self.active = i;
        match (confirm, cmd) {
            (Confirm::SaveChanges { then, .. }, PanelCmd::Yes) => self.save(Some(then)),
            (Confirm::SaveChanges { then, .. }, PanelCmd::No) => {
                self.close_buffer(buffer);
                if !self.quit && then == Continuation::QuitAll {
                    self.proceed(then);
                }
            }
            (Confirm::OverwriteChanged { then, .. }, PanelCmd::Yes) => self.write_active(then),
            (Confirm::OverwriteExisting { path, then, .. }, PanelCmd::Yes) => self.save_as(path, then),
            (Confirm::OverwriteChanged { .. } | Confirm::OverwriteExisting { .. }, PanelCmd::No) => self.info("Not saved"),
            (_, PanelCmd::Cancel) => self.info("Cancelled"),
            (c, _) => self.mode = Mode::Confirm(c),
        }
    }

    pub fn confirm_question(&self, c: &Confirm) -> String {
        let name = |id: BufferId| self.index_of(id).map_or_else(String::new, |i| self.buffers[i].name());
        match c {
            Confirm::SaveChanges { buffer, .. } => format!("Save changes to {}?", name(*buffer)),
            Confirm::OverwriteChanged { buffer, .. } => {
                format!("{} changed on disk since it was opened. Overwrite it?", name(*buffer))
            }
            Confirm::OverwriteExisting { path, .. } => format!("{} exists. Replace it?", path.display()),
        }
    }

    // ----- palette --------------------------------------------------------

    fn palette_cmd(&mut self, mut palette: Palette, cmd: PanelCmd) {
        let items = modes::palette_items(&self.keymap, self.env.keys, palette.input.text());
        let last = items.len().saturating_sub(1);
        let page = 10;
        match cmd {
            PanelCmd::Accept => {
                if let Some(item) = items.get(palette.selected) {
                    self.run(item.action);
                }
                return;
            }
            PanelCmd::Cancel => return,
            PanelCmd::Up => palette.selected = palette.selected.checked_sub(1).unwrap_or(last),
            PanelCmd::Down => palette.selected = if palette.selected >= last { 0 } else { palette.selected + 1 },
            PanelCmd::PageUp => palette.selected = palette.selected.saturating_sub(page),
            PanelCmd::PageDown => palette.selected = (palette.selected + page).min(last),
            _ => {}
        }
        self.mode = Mode::Palette(palette);
    }

    // ----- mouse-facing helpers --------------------------------------------

    /// Last line that can be on screen.
    fn view_bottom_line(&self) -> usize {
        self.buf().top.line + self.screen().text.height as usize
    }

    /// Whether highlighting of the visible lines is still a guess.
    pub fn highlight_pending(&self) -> bool {
        let b = self.buf();
        b.highlighter.pending(b.text(), self.view_bottom_line())
    }

    /// Spends up to `budget` making the visible highlighting exact. Returns
    /// true when the screen should be redrawn with the result.
    pub fn advance_highlighting(&mut self, budget: std::time::Duration) -> bool {
        let until = self.view_bottom_line();
        let th = ThemeHighlighter::new(&self.theme.syntax);
        let b = &mut self.buffers[self.active];
        b.highlighter.advance(b.doc.text(), until, &th, budget)
    }

    pub fn wants_ticks(&self) -> bool {
        self.mouse.autoscrolling()
    }
}

/// Parses `12`, `12:5` or `12,5` (1-based).
fn parse_line_col(s: &str) -> Option<(usize, Option<usize>)> {
    let mut parts = s.split([':', ',']);
    let line = parts.next()?.trim().parse().ok()?;
    let col = match parts.next() {
        Some(c) => Some(c.trim().parse().ok()?),
        None => None,
    };
    parts.next().is_none().then_some((line, col))
}

fn expand_home(s: &str) -> PathBuf {
    match (s.strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(home)) => PathBuf::from(home).join(rest),
        _ => PathBuf::from(s),
    }
}

/// Tab completion for a path: extends to the longest common prefix of the
/// matching directory entries. Returns the new text and, when ambiguous, a
/// note listing the candidates.
fn complete_path(typed: &str) -> (String, Option<String>) {
    let (dir_part, prefix) = match typed.rfind('/') {
        Some(i) => (&typed[..=i], &typed[i + 1..]),
        None => ("", typed),
    };
    let dir = if dir_part.is_empty() { PathBuf::from(".") } else { expand_home(dir_part) };
    let Ok(entries) = std::fs::read_dir(&dir) else { return (typed.to_owned(), Some("no such directory".into())) };
    let mut names: Vec<(String, bool)> = entries
        .filter_map(Result::ok)
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let is_dir = e.file_type().ok()?.is_dir();
            (name.starts_with(prefix) && (prefix.starts_with('.') || !name.starts_with('.'))).then_some((name, is_dir))
        })
        .collect();
    names.sort();
    match names.as_slice() {
        [] => (typed.to_owned(), Some("no matches".into())),
        [(name, is_dir)] => (format!("{dir_part}{name}{}", if *is_dir { "/" } else { "" }), None),
        many => {
            let common = many.iter().skip(1).fold(many[0].0.clone(), |acc, (n, _)| {
                acc.chars().zip(n.chars()).take_while(|(a, b)| a == b).map(|(a, _)| a).collect()
            });
            let shown: Vec<String> = many.iter().take(8).map(|(n, d)| format!("{n}{}", if *d { "/" } else { "" })).collect();
            let more = if many.len() > 8 { format!(" … {} more", many.len() - 8) } else { String::new() };
            (format!("{dir_part}{common}"), Some(format!("{}{more}", shown.join("  "))))
        }
    }
}

#[cfg(test)]
mod tests;
