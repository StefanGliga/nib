//! Key chords, editor actions, the default bindings, and a model of which
//! chords a terminal actually delivers to us.
//!
//! The delivery model is what makes the shortcut bar honest: VS Code's
//! integrated terminal swallows or rewrites many chords before they reach the
//! program running in it, and legacy terminal encodings cannot express others
//! (Ctrl+Shift+S arrives as Ctrl+S). For every action we display the first of
//! its chords that survives the trip.

use std::collections::HashMap;
use std::fmt;

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    Char(char),
    F(u8),
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Enter,
    Tab,
    Backspace,
    Delete,
    Insert,
    Esc,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

impl Mods {
    pub const NONE: Self = Self { ctrl: false, alt: false, shift: false };
    pub const CTRL: Self = Self { ctrl: true, alt: false, shift: false };
    pub const ALT: Self = Self { ctrl: false, alt: true, shift: false };
    pub const SHIFT: Self = Self { ctrl: false, alt: false, shift: true };
    pub const CTRL_SHIFT: Self = Self { ctrl: true, alt: false, shift: true };
    pub const ALT_SHIFT: Self = Self { ctrl: false, alt: true, shift: true };
    pub const CTRL_ALT: Self = Self { ctrl: true, alt: true, shift: false };
}

/// A key plus modifiers, normalised so that equal gestures compare equal.
/// Without Ctrl or Alt a character key is text and carries exactly the
/// character typed (Shift is already in it). With Ctrl or Alt, letters are
/// lowercase with Shift as a modifier, and Shift is dropped from symbols
/// whose shifted form is the char itself (`?`, `<`, ...).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Chord {
    pub key: Key,
    pub mods: Mods,
}

pub const fn chord(key: Key, mods: Mods) -> Chord {
    Chord { key, mods }
}
pub const fn plain(key: Key) -> Chord {
    chord(key, Mods::NONE)
}
pub const fn ctrl(c: char) -> Chord {
    chord(Key::Char(c), Mods::CTRL)
}
pub const fn alt(c: char) -> Chord {
    chord(Key::Char(c), Mods::ALT)
}
pub const fn ctrl_shift(c: char) -> Chord {
    chord(Key::Char(c), Mods::CTRL_SHIFT)
}

impl Chord {
    /// Normalises a crossterm key press. `legacy` is true when the terminal
    /// uses the traditional encoding (no kitty keyboard protocol), in which
    /// some control bytes are ambiguous and crossterm guesses the wrong key.
    pub fn from_event(ev: KeyEvent, legacy: bool) -> Option<Chord> {
        if ev.kind == KeyEventKind::Release {
            return None;
        }
        let m = ev.modifiers;
        let mut mods = Mods {
            ctrl: m.contains(KeyModifiers::CONTROL),
            alt: m.contains(KeyModifiers::ALT),
            shift: m.contains(KeyModifiers::SHIFT),
        };
        let key = match ev.code {
            // Text input keeps the exact character typed: case mapping is not
            // reversible (Turkish İ lowercases to i̇, ẞ to ß).
            KeyCode::Char(c) if !mods.ctrl && !mods.alt => {
                mods.shift = false;
                Key::Char(c)
            }
            KeyCode::Char(c) => {
                if c.is_uppercase() {
                    mods.shift = true;
                    Key::Char(c.to_lowercase().next().unwrap_or(c))
                } else {
                    if !c.is_alphabetic() {
                        mods.shift = false;
                    }
                    // Bytes 0x1C..=0x1F are reported as Ctrl+4..7; in practice
                    // they come from Ctrl+\, Ctrl+], Ctrl+^ and Ctrl+/.
                    let c = match (legacy && mods.ctrl, c) {
                        (true, '4') => '\\',
                        (true, '5') => ']',
                        (true, '7') => '/',
                        _ => c,
                    };
                    Key::Char(c)
                }
            }
            KeyCode::F(n) => Key::F(n),
            KeyCode::Up => Key::Up,
            KeyCode::Down => Key::Down,
            KeyCode::Left => Key::Left,
            KeyCode::Right => Key::Right,
            KeyCode::Home => Key::Home,
            KeyCode::End => Key::End,
            KeyCode::PageUp => Key::PageUp,
            KeyCode::PageDown => Key::PageDown,
            KeyCode::Enter => Key::Enter,
            KeyCode::Tab => Key::Tab,
            KeyCode::BackTab => {
                mods.shift = true;
                Key::Tab
            }
            KeyCode::Backspace => Key::Backspace,
            KeyCode::Delete => Key::Delete,
            KeyCode::Insert => Key::Insert,
            KeyCode::Esc => Key::Esc,
            _ => return None,
        };
        Some(Chord { key, mods })
    }

    /// The text a key press types, if it is plain text input.
    pub fn typed_char(self) -> Option<char> {
        match (self.key, self.mods) {
            (Key::Char(c), Mods { ctrl: false, alt: false, .. }) => Some(c),
            // AltGr arrives as Ctrl+Alt on some platforms (e.g. `@` on German layouts).
            (Key::Char(c), Mods { ctrl: true, alt: true, shift: false }) if !c.is_ascii_alphanumeric() => Some(c),
            _ => None,
        }
    }
}

impl fmt::Display for Chord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Mods { ctrl, alt, shift } = self.mods;
        if ctrl {
            f.write_str("Ctrl+")?;
        }
        if alt {
            f.write_str("Alt+")?;
        }
        if shift {
            f.write_str("Shift+")?;
        }
        match self.key {
            Key::Char(' ') => f.write_str("Space"),
            Key::Char(c) => write!(f, "{}", c.to_uppercase()),
            Key::F(n) => write!(f, "F{n}"),
            Key::Up => f.write_str("↑"),
            Key::Down => f.write_str("↓"),
            Key::Left => f.write_str("←"),
            Key::Right => f.write_str("→"),
            Key::Home => f.write_str("Home"),
            Key::End => f.write_str("End"),
            Key::PageUp => f.write_str("PgUp"),
            Key::PageDown => f.write_str("PgDn"),
            Key::Enter => f.write_str("Enter"),
            Key::Tab => f.write_str("Tab"),
            Key::Backspace => f.write_str("Backspace"),
            Key::Delete => f.write_str("Del"),
            Key::Insert => f.write_str("Ins"),
            Key::Esc => f.write_str("Esc"),
        }
    }
}

/// Reads the notation [`Display`](fmt::Display) writes, case-insensitively,
/// also accepting ASCII names for the arrows (`Ctrl+Up`) and the longer key
/// names `PageUp`, `PageDown`, `Delete`, `Insert` and `Escape`.
impl std::str::FromStr for Chord {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        let (mod_names, key_name) = match s.strip_suffix('+') {
            // A trailing `+` is the plus key itself: `+`, `Ctrl++`.
            Some(rest) if rest.is_empty() || rest.ends_with('+') => (rest.strip_suffix('+').unwrap_or(rest), "+"),
            _ => s.rsplit_once('+').unwrap_or(("", s)),
        };
        let mut mods = Mods::NONE;
        if !mod_names.is_empty() {
            for name in mod_names.split('+') {
                let flag = match name.to_ascii_lowercase().as_str() {
                    "ctrl" => &mut mods.ctrl,
                    "alt" => &mut mods.alt,
                    "shift" => &mut mods.shift,
                    _ => return Err(format!("unknown modifier \"{name}\" in \"{s}\" (use Ctrl, Alt or Shift)")),
                };
                *flag = true;
            }
        }
        let mut chars = key_name.chars();
        let key = match key_name.to_ascii_lowercase().as_str() {
            "space" => Key::Char(' '),
            "up" | "↑" => Key::Up,
            "down" | "↓" => Key::Down,
            "left" | "←" => Key::Left,
            "right" | "→" => Key::Right,
            "home" => Key::Home,
            "end" => Key::End,
            "pgup" | "pageup" => Key::PageUp,
            "pgdn" | "pagedown" => Key::PageDown,
            "enter" => Key::Enter,
            "tab" => Key::Tab,
            "backspace" => Key::Backspace,
            "del" | "delete" => Key::Delete,
            "ins" | "insert" => Key::Insert,
            "esc" | "escape" => Key::Esc,
            lower => match (lower.strip_prefix('f').and_then(|n| n.parse().ok()), chars.next(), chars.next()) {
                (Some(n @ 1..=24), _, _) => Key::F(n),
                (_, Some(c), None) => Key::Char(c),
                _ => return Err(format!("unknown key \"{key_name}\" in \"{s}\"")),
            },
        };
        Ok(normalised(key, mods))
    }
}

/// Brings a parsed key and its written modifiers into the [`Chord`] normal form.
fn normalised(key: Key, mods: Mods) -> Chord {
    match key {
        // Plain characters are text, so Shift is part of the character.
        Key::Char(c) if !mods.ctrl && !mods.alt => {
            let typed = if mods.shift { c.to_uppercase().next().unwrap_or(c) } else { c };
            plain(Key::Char(typed))
        }
        // The notation writes letters in capitals; only an explicit Shift counts.
        Key::Char(c) if c.is_alphabetic() => chord(Key::Char(c.to_lowercase().next().unwrap_or(c)), mods),
        // A symbol already includes its Shift (`Ctrl+?`).
        Key::Char(_) => chord(key, Mods { shift: false, ..mods }),
        _ => chord(key, mods),
    }
}

impl<'de> serde::Deserialize<'de> for Chord {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        String::deserialize(d)?.parse().map_err(serde::de::Error::custom)
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Motion {
    Left,
    Right,
    Up,
    Down,
    WordLeft,
    WordRight,
    Home,
    End,
    PageUp,
    PageDown,
    DocStart,
    DocEnd,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Action {
    Move(Motion),
    Select(Motion),
    Newline,
    Tab,
    Outdent,
    Backspace,
    Delete,
    DeleteWordLeft,
    DeleteWordRight,
    Escape,

    Save,
    SaveAs,
    Open,
    NewBuffer,
    CloseBuffer,
    Quit,
    NextBuffer,
    PrevBuffer,
    OpenInVsCode,

    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    SelectAll,
    SelectLine,
    AddNextOccurrence,
    SelectAllOccurrences,
    AddCursorAbove,
    AddCursorBelow,
    Duplicate,
    DeleteLine,
    MoveLinesUp,
    MoveLinesDown,
    ToggleComment,

    Find,
    Replace,
    FindNext,
    FindPrev,
    GoToLine,
    GoToBracket,
    Palette,
    Help,

    ToggleLineNumbers,
    ToggleSoftWrap,
    ToggleWhitespace,
    CycleTheme,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Category {
    File,
    Edit,
    Search,
    View,
    Cursor,
}

impl Category {
    pub fn title(self) -> &'static str {
        match self {
            Self::File => "File",
            Self::Edit => "Edit",
            Self::Search => "Search & navigation",
            Self::View => "View",
            Self::Cursor => "Cursor & selection",
        }
    }
}

impl Motion {
    fn title(self) -> &'static str {
        match self {
            Self::Left => "character left",
            Self::Right => "character right",
            Self::Up => "line up",
            Self::Down => "line down",
            Self::WordLeft => "word left",
            Self::WordRight => "word right",
            Self::Home => "line start",
            Self::End => "line end",
            Self::PageUp => "page up",
            Self::PageDown => "page down",
            Self::DocStart => "file start",
            Self::DocEnd => "file end",
        }
    }
}

impl Action {
    pub fn title(self) -> String {
        let s = match self {
            Self::Move(m) => return format!("Move {}", m.title()),
            Self::Select(m) => return format!("Select {}", m.title()),
            Self::Newline => "New line",
            Self::Tab => "Indent / insert tab",
            Self::Outdent => "Outdent",
            Self::Backspace => "Delete left",
            Self::Delete => "Delete right",
            Self::DeleteWordLeft => "Delete word left",
            Self::DeleteWordRight => "Delete word right",
            Self::Escape => "Cancel / single cursor",
            Self::Save => "Save",
            Self::SaveAs => "Save as…",
            Self::Open => "Open file…",
            Self::NewBuffer => "New file",
            Self::CloseBuffer => "Close file",
            Self::Quit => "Quit",
            Self::NextBuffer => "Next file",
            Self::PrevBuffer => "Previous file",
            Self::OpenInVsCode => "Open in VS Code editor",
            Self::Undo => "Undo",
            Self::Redo => "Redo",
            Self::Cut => "Cut (line if no selection)",
            Self::Copy => "Copy (line if no selection)",
            Self::Paste => "Paste",
            Self::SelectAll => "Select all",
            Self::SelectLine => "Select line",
            Self::AddNextOccurrence => "Add selection at next occurrence",
            Self::SelectAllOccurrences => "Select all occurrences",
            Self::AddCursorAbove => "Add cursor above",
            Self::AddCursorBelow => "Add cursor below",
            Self::Duplicate => "Duplicate line / selection",
            Self::DeleteLine => "Delete line",
            Self::MoveLinesUp => "Move line up",
            Self::MoveLinesDown => "Move line down",
            Self::ToggleComment => "Toggle comment",
            Self::Find => "Find",
            Self::Replace => "Find and replace",
            Self::FindNext => "Find next",
            Self::FindPrev => "Find previous",
            Self::GoToLine => "Go to line…",
            Self::GoToBracket => "Go to matching bracket",
            Self::Palette => "Command palette",
            Self::Help => "Help",
            Self::ToggleLineNumbers => "Toggle line numbers",
            Self::ToggleSoftWrap => "Toggle soft wrap",
            Self::ToggleWhitespace => "Toggle visible whitespace",
            Self::CycleTheme => "Switch colour theme",
        };
        s.to_owned()
    }

    /// Short label for the shortcut bar.
    pub fn label(self) -> &'static str {
        match self {
            Self::Save => "Save",
            Self::SaveAs => "Save as",
            Self::Open => "Open",
            Self::NewBuffer => "New",
            Self::CloseBuffer => "Close",
            Self::Quit => "Quit",
            Self::Undo => "Undo",
            Self::Redo => "Redo",
            Self::Cut => "Cut",
            Self::Copy => "Copy",
            Self::Paste => "Paste",
            Self::Find => "Find",
            Self::Replace => "Replace",
            Self::GoToLine => "Go to line",
            Self::Palette => "Commands",
            Self::Help => "Help",
            Self::ToggleComment => "Comment",
            Self::Duplicate => "Duplicate",
            Self::AddNextOccurrence => "Multi-select",
            Self::SelectAll => "Select all",
            Self::FindNext => "Next",
            Self::FindPrev => "Previous",
            _ => "",
        }
    }

    pub fn category(self) -> Category {
        match self {
            Self::Move(_)
            | Self::Select(_)
            | Self::SelectAll
            | Self::SelectLine
            | Self::AddNextOccurrence
            | Self::SelectAllOccurrences
            | Self::AddCursorAbove
            | Self::AddCursorBelow
            | Self::Escape => Category::Cursor,
            Self::Save
            | Self::SaveAs
            | Self::Open
            | Self::NewBuffer
            | Self::CloseBuffer
            | Self::Quit
            | Self::NextBuffer
            | Self::PrevBuffer
            | Self::OpenInVsCode => Category::File,
            Self::Newline
            | Self::Tab
            | Self::Outdent
            | Self::Backspace
            | Self::Delete
            | Self::DeleteWordLeft
            | Self::DeleteWordRight
            | Self::Undo
            | Self::Redo
            | Self::Cut
            | Self::Copy
            | Self::Paste
            | Self::Duplicate
            | Self::DeleteLine
            | Self::MoveLinesUp
            | Self::MoveLinesDown
            | Self::ToggleComment => Category::Edit,
            Self::Find
            | Self::Replace
            | Self::FindNext
            | Self::FindPrev
            | Self::GoToLine
            | Self::GoToBracket
            | Self::Palette
            | Self::Help => Category::Search,
            Self::ToggleLineNumbers | Self::ToggleSoftWrap | Self::ToggleWhitespace | Self::CycleTheme => Category::View,
        }
    }

    /// Whether the command palette offers this action. Keystroke-level
    /// primitives would only clutter it.
    pub fn in_palette(self) -> bool {
        !matches!(
            self,
            Self::Move(_)
                | Self::Select(_)
                | Self::Newline
                | Self::Tab
                | Self::Backspace
                | Self::Delete
                | Self::DeleteWordLeft
                | Self::DeleteWordRight
                | Self::Escape
                | Self::Palette
        )
    }
}

use Action as A;
use Key as K;
use Motion as M;

/// Default bindings. The first chord of each action is its canonical one;
/// later chords are aliases (nano habits, or twins of chords VS Code takes).
#[rustfmt::skip]
pub const BINDINGS: &[(Action, &[Chord])] = &[
    (A::Move(M::Left), &[plain(K::Left)]),
    (A::Move(M::Right), &[plain(K::Right)]),
    (A::Move(M::Up), &[plain(K::Up)]),
    (A::Move(M::Down), &[plain(K::Down)]),
    // VS Code rewrites Alt+←/→ into Ctrl+←/→, so both spellings mean the same.
    (A::Move(M::WordLeft), &[chord(K::Left, Mods::CTRL), chord(K::Left, Mods::ALT)]),
    (A::Move(M::WordRight), &[chord(K::Right, Mods::CTRL), chord(K::Right, Mods::ALT)]),
    (A::Move(M::Home), &[plain(K::Home)]),
    (A::Move(M::End), &[plain(K::End)]),
    (A::Move(M::PageUp), &[plain(K::PageUp)]),
    (A::Move(M::PageDown), &[plain(K::PageDown)]),
    (A::Move(M::DocStart), &[chord(K::Home, Mods::CTRL)]),
    (A::Move(M::DocEnd), &[chord(K::End, Mods::CTRL)]),
    (A::Select(M::Left), &[chord(K::Left, Mods::SHIFT)]),
    (A::Select(M::Right), &[chord(K::Right, Mods::SHIFT)]),
    (A::Select(M::Up), &[chord(K::Up, Mods::SHIFT)]),
    (A::Select(M::Down), &[chord(K::Down, Mods::SHIFT)]),
    (A::Select(M::WordLeft), &[chord(K::Left, Mods::CTRL_SHIFT), chord(K::Left, Mods::ALT_SHIFT)]),
    (A::Select(M::WordRight), &[chord(K::Right, Mods::CTRL_SHIFT), chord(K::Right, Mods::ALT_SHIFT)]),
    (A::Select(M::Home), &[chord(K::Home, Mods::SHIFT)]),
    (A::Select(M::End), &[chord(K::End, Mods::SHIFT)]),
    (A::Select(M::PageUp), &[chord(K::PageUp, Mods::SHIFT)]),
    (A::Select(M::PageDown), &[chord(K::PageDown, Mods::SHIFT)]),
    (A::Select(M::DocStart), &[chord(K::Home, Mods::CTRL_SHIFT)]),
    (A::Select(M::DocEnd), &[chord(K::End, Mods::CTRL_SHIFT)]),

    (A::Newline, &[plain(K::Enter), chord(K::Enter, Mods::SHIFT)]),
    (A::Tab, &[plain(K::Tab)]),
    (A::Outdent, &[chord(K::Tab, Mods::SHIFT)]),
    (A::Backspace, &[plain(K::Backspace), chord(K::Backspace, Mods::SHIFT)]),
    (A::Delete, &[plain(K::Delete)]),
    // VS Code sends Ctrl+W for Ctrl+Backspace and Alt+D for Ctrl+Delete.
    (A::DeleteWordLeft, &[chord(K::Backspace, Mods::CTRL), ctrl('w'), chord(K::Backspace, Mods::ALT)]),
    (A::DeleteWordRight, &[chord(K::Delete, Mods::CTRL), alt('d')]),
    (A::Escape, &[plain(K::Esc)]),

    (A::Save, &[ctrl('s')]),
    (A::SaveAs, &[ctrl_shift('s'), alt('s')]),
    (A::Open, &[ctrl('o')]),
    (A::NewBuffer, &[ctrl('n'), ctrl('t')]),
    (A::CloseBuffer, &[alt('w')]),
    (A::Quit, &[ctrl('q'), alt('q')]),
    (A::NextBuffer, &[chord(K::PageDown, Mods::CTRL), alt('.')]),
    (A::PrevBuffer, &[chord(K::PageUp, Mods::CTRL), alt(',')]),
    (A::OpenInVsCode, &[alt('o')]),

    (A::Undo, &[ctrl('z')]),
    (A::Redo, &[ctrl('y'), ctrl_shift('z')]),
    (A::Cut, &[ctrl('x'), ctrl('k')]),
    (A::Copy, &[ctrl('c')]),
    (A::Paste, &[ctrl('v'), ctrl('u')]),
    (A::SelectAll, &[ctrl('a')]),
    (A::SelectLine, &[alt('l')]),
    (A::AddNextOccurrence, &[ctrl('d')]),
    (A::SelectAllOccurrences, &[ctrl_shift('l'), chord(K::Char('l'), Mods::ALT_SHIFT)]),
    (A::AddCursorAbove, &[chord(K::Up, Mods::CTRL_ALT)]),
    (A::AddCursorBelow, &[chord(K::Down, Mods::CTRL_ALT)]),
    (A::Duplicate, &[ctrl_shift('d'), chord(K::Down, Mods::ALT_SHIFT)]),
    (A::DeleteLine, &[ctrl_shift('k'), alt('k')]),
    // VS Code rewrites Alt+↑/↓ into Ctrl+↑/↓ (and takes real Ctrl+↑/↓ itself).
    (A::MoveLinesUp, &[chord(K::Up, Mods::ALT), chord(K::Up, Mods::CTRL)]),
    (A::MoveLinesDown, &[chord(K::Down, Mods::ALT), chord(K::Down, Mods::CTRL)]),
    (A::ToggleComment, &[ctrl('/')]),

    (A::Find, &[ctrl('f'), alt('f')]),
    (A::Replace, &[ctrl('r'), ctrl('h')]),
    (A::FindNext, &[plain(K::F(3))]),
    (A::FindPrev, &[chord(K::F(3), Mods::SHIFT)]),
    (A::GoToLine, &[ctrl('l'), ctrl('g')]),
    (A::GoToBracket, &[ctrl(']')]),
    (A::Palette, &[ctrl('p'), alt('p'), ctrl_shift('p')]),
    (A::Help, &[plain(K::F(1)), alt('h')]),

    (A::ToggleLineNumbers, &[alt('n')]),
    (A::ToggleSoftWrap, &[alt('z'), chord(K::Char('z'), Mods::ALT_SHIFT)]),
    (A::ToggleWhitespace, &[]),
    (A::CycleTheme, &[]),
];

/// Every action, in the order the palette and help list them.
pub fn all_actions() -> impl Iterator<Item = Action> {
    BINDINGS.iter().map(|&(a, _)| a)
}

/// Which terminal we run in, as far as key delivery is concerned.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Host {
    /// VS Code's integrated terminal on Windows or Linux.
    VsCode {
        /// Chords the user has stopped VS Code from intercepting in its
        /// settings; they reach us as pressed. Process-lifetime config,
        /// borrowed `'static` so key environments stay `Copy`.
        released: &'static [Chord],
    },
    Other,
}

impl Host {
    /// VS Code with its default keybindings.
    pub const VSCODE_DEFAULTS: Self = Self::VsCode { released: &[] };
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct KeyEnv {
    pub host: Host,
    /// Whether the kitty keyboard protocol is active, which lets modifier
    /// combinations like Ctrl+Shift+S or Shift+Enter arrive intact.
    pub kitty: bool,
}

/// What reaches the program when the user presses a chord.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Delivery {
    Key(Chord),
    /// The terminal pastes its clipboard instead (bracketed paste).
    Paste,
    /// The terminal keeps the chord for itself.
    Swallowed,
}

/// VS Code (as of 1.106 sources) for Windows and Linux. Over-approximating is
/// safe: an action whose canonical chord is listed here simply displays its
/// alias instead, which also works outside VS Code.
fn vscode_intercept(c: Chord) -> Option<Delivery> {
    use Delivery::*;
    let swallowed = Some(Swallowed);
    match (c.key, c.mods) {
        // workbench.action.terminal.paste
        (K::Char('v'), Mods::CTRL | Mods::CTRL_SHIFT) => Some(Paste),
        // terminal find, chord prefix (terminal.integrated.allowChords),
        // quick open, open view, toggle panel, terminal chat, recent directory
        // and terminal suggest.
        (K::Char('f' | 'k' | 'p' | 'e' | 'q' | 'j' | 'i' | 'g' | ' ' | '`'), Mods::CTRL) => swallowed,
        (K::Char('p' | 'b' | '`' | '5' | '\\'), Mods::CTRL_SHIFT) => swallowed,
        (K::Char('1'..='8'), Mods::CTRL) => swallowed,
        // Run recent command; Ctrl+Alt+G is turned into a plain ^G.
        (K::Char('r'), Mods::CTRL_ALT) => swallowed,
        (K::Char('g'), Mods::CTRL_ALT) => Some(Key(ctrl('g'))),
        (K::Char('z'), Mods::ALT) => swallowed,
        // Scroll to / select to previous and next command.
        (K::Up | K::Down, Mods::CTRL | Mods::CTRL_SHIFT) => swallowed,
        // Focus previous / next terminal, and editor history.
        (K::PageUp | K::PageDown, Mods::CTRL) => swallowed,
        (K::Tab, Mods::CTRL | Mods::CTRL_SHIFT) => swallowed,
        // Resize pane (Linux).
        (K::Left | K::Right, Mods::CTRL_SHIFT) => swallowed,
        (K::F(1 | 5 | 11), _) => swallowed,
        // Send-sequence rewrites that make shells' word motions work.
        (K::Up, Mods::ALT) => Some(Key(chord(K::Up, Mods::CTRL))),
        (K::Down, Mods::ALT) => Some(Key(chord(K::Down, Mods::CTRL))),
        (K::Left, Mods::ALT) => Some(Key(chord(K::Left, Mods::CTRL))),
        (K::Right, Mods::ALT) => Some(Key(chord(K::Right, Mods::CTRL))),
        (K::Backspace, Mods::CTRL) => Some(Key(ctrl('w'))),
        (K::Delete, Mods::CTRL) => Some(Key(alt('d'))),
        _ => None,
    }
}

/// What the traditional (non-kitty) encoding can transmit of a chord.
fn legacy_encoding(c: Chord) -> Chord {
    match (c.key, c.mods) {
        // Control bytes have no room for Shift.
        (K::Char(ch), m) if m.ctrl && m.shift && ch.is_ascii_alphabetic() => chord(c.key, Mods { shift: false, ..m }),
        (K::Enter, m) if !m.alt => plain(K::Enter),
        (K::Backspace, m) if m.ctrl => ctrl('h'),
        (K::Backspace, m) if m.shift => plain(K::Backspace),
        (K::Tab, Mods::CTRL) => plain(K::Tab),
        // Ctrl+i, Ctrl+m and Ctrl+[ share their bytes with Tab, Enter and Esc.
        (K::Char('i'), Mods::CTRL) => plain(K::Tab),
        (K::Char('m'), Mods::CTRL) => plain(K::Enter),
        (K::Char('['), Mods::CTRL) => plain(K::Esc),
        // Ctrl with punctuation that has no control byte is sent bare.
        (K::Char(ch), Mods::CTRL) if ch.is_ascii_punctuation() && !matches!(ch, '/' | '\\' | ']' | '_' | '@' | '^') => {
            plain(c.key)
        }
        _ => c,
    }
}

pub fn deliver(env: KeyEnv, c: Chord) -> Delivery {
    let after_host = match env.host {
        Host::VsCode { released } if !released.contains(&c) => vscode_intercept(c).unwrap_or(Delivery::Key(c)),
        Host::VsCode { .. } | Host::Other => Delivery::Key(c),
    };
    match after_host {
        Delivery::Key(c) if !env.kitty => Delivery::Key(legacy_encoding(c)),
        d => d,
    }
}

pub struct Keymap {
    by_chord: HashMap<Chord, Action>,
}

impl Keymap {
    pub fn new() -> Self {
        let by_chord = BINDINGS.iter().flat_map(|&(a, chords)| chords.iter().map(move |&c| (c, a))).collect();
        Self { by_chord }
    }

    pub fn lookup(&self, c: Chord) -> Option<Action> {
        self.by_chord.get(&c).copied()
    }

    /// Chords for `action` that work in `env`, canonical first.
    pub fn working_chords(&self, env: KeyEnv, action: Action) -> impl Iterator<Item = Chord> + '_ {
        let chords = BINDINGS.iter().find(|&&(a, _)| a == action).map_or(&[][..], |&(_, c)| c);
        chords.iter().copied().filter(move |&c| match deliver(env, c) {
            Delivery::Key(got) => self.lookup(got) == Some(action),
            Delivery::Paste => action == Action::Paste,
            Delivery::Swallowed => false,
        })
    }

    pub fn display_chord(&self, env: KeyEnv, action: Action) -> Option<Chord> {
        self.working_chords(env, action).next()
    }
}

/// The first of `chords` that survives delivery in `env` and still means the
/// same thing once received, as judged by `means_it`.
pub fn first_working(env: KeyEnv, chords: &[Chord], means_it: impl Fn(Chord) -> bool) -> Option<Chord> {
    chords.iter().copied().find(|&c| match deliver(env, c) {
        Delivery::Key(got) => means_it(got),
        Delivery::Paste | Delivery::Swallowed => false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ENVS: [KeyEnv; 4] = [
        KeyEnv { host: Host::VSCODE_DEFAULTS, kitty: true },
        KeyEnv { host: Host::VSCODE_DEFAULTS, kitty: false },
        KeyEnv { host: Host::Other, kitty: true },
        KeyEnv { host: Host::Other, kitty: false },
    ];

    #[test]
    fn no_chord_is_bound_twice() {
        let mut seen = HashMap::new();
        for &(action, chords) in BINDINGS {
            for &c in chords {
                if let Some(prev) = seen.insert(c, action) {
                    panic!("{c} bound to both {prev:?} and {action:?}");
                }
            }
        }
    }

    #[test]
    fn every_bound_action_is_reachable_in_every_terminal() {
        let keymap = Keymap::new();
        for env in ENVS {
            for &(action, chords) in BINDINGS {
                if !chords.is_empty() {
                    assert!(keymap.display_chord(env, action).is_some(), "{action:?} unreachable in {env:?}");
                }
            }
        }
    }

    #[test]
    fn vscode_users_are_shown_the_alt_twin_of_swallowed_chords() {
        let keymap = Keymap::new();
        let vscode = KeyEnv { host: Host::VSCODE_DEFAULTS, kitty: true };
        let plain_term = KeyEnv { host: Host::Other, kitty: true };
        assert_eq!(keymap.display_chord(vscode, Action::Find), Some(alt('f')));
        assert_eq!(keymap.display_chord(plain_term, Action::Find), Some(ctrl('f')));
        assert_eq!(keymap.display_chord(vscode, Action::Quit), Some(alt('q')));
        assert_eq!(keymap.display_chord(vscode, Action::Save), Some(ctrl('s')));
    }

    #[test]
    fn keys_released_from_vscode_are_used_and_shown() {
        let keymap = Keymap::new();
        const RELEASED: &[Chord] = &[ctrl('q'), ctrl('p'), ctrl('k'), plain(K::F(1)), alt('z'), chord(K::PageDown, Mods::CTRL)];
        let vscode = KeyEnv { host: Host::VsCode { released: RELEASED }, kitty: true };
        assert_eq!(keymap.display_chord(vscode, Action::Quit), Some(ctrl('q')));
        assert_eq!(keymap.display_chord(vscode, Action::Palette), Some(ctrl('p')));
        assert_eq!(keymap.display_chord(vscode, Action::Help), Some(plain(K::F(1))));
        assert_eq!(keymap.display_chord(vscode, Action::ToggleSoftWrap), Some(alt('z')));
        assert_eq!(keymap.display_chord(vscode, Action::NextBuffer), Some(chord(K::PageDown, Mods::CTRL)));
        assert_eq!(deliver(vscode, ctrl('k')), Delivery::Key(ctrl('k')));
        // Keys still held by VS Code keep their twins and behaviour.
        assert_eq!(keymap.display_chord(vscode, Action::Find), Some(alt('f')));
        assert_eq!(deliver(vscode, ctrl('v')), Delivery::Paste);
    }

    #[test]
    fn chords_read_back_from_their_displayed_form() {
        for &(_, chords) in BINDINGS {
            // Plain characters are text, not shortcuts, and display ambiguously (`A`).
            for &c in chords.iter().filter(|c| c.typed_char().is_none()) {
                assert_eq!(c.to_string().parse::<Chord>(), Ok(c), "{c}");
            }
        }
    }

    #[test]
    fn chord_notation_is_forgiving_but_rejects_nonsense() {
        assert_eq!("ctrl+shift+s".parse(), Ok(ctrl_shift('s')));
        assert_eq!("Alt+Shift+PageDown".parse(), Ok(chord(K::PageDown, Mods::ALT_SHIFT)));
        assert_eq!("Ctrl++".parse(), Ok(ctrl('+')));
        assert_eq!("Ctrl+Shift+?".parse(), Ok(ctrl('?')), "the symbol already includes Shift");
        for bad in ["", "Ctrl+", "Hyper+A", "Ctrl+Pg Up", "F25", "Ctrl+ab"] {
            assert!(bad.parse::<Chord>().is_err(), "{bad:?}");
        }
    }

    #[test]
    fn vscode_rewrites_land_on_the_intended_action() {
        let keymap = Keymap::new();
        let vscode = KeyEnv { host: Host::VSCODE_DEFAULTS, kitty: true };
        for (pressed, action) in [
            (chord(K::Up, Mods::ALT), Action::MoveLinesUp),
            (chord(K::Left, Mods::ALT), Action::Move(Motion::WordLeft)),
            (chord(K::Backspace, Mods::CTRL), Action::DeleteWordLeft),
            (chord(K::Delete, Mods::CTRL), Action::DeleteWordRight),
        ] {
            let Delivery::Key(got) = deliver(vscode, pressed) else { panic!("{pressed} not delivered") };
            assert_eq!(keymap.lookup(got), Some(action), "{pressed}");
        }
        assert_eq!(deliver(vscode, ctrl('v')), Delivery::Paste);
    }

    #[test]
    fn shift_only_chords_need_the_kitty_protocol() {
        let keymap = Keymap::new();
        let legacy = KeyEnv { host: Host::Other, kitty: false };
        let kitty = KeyEnv { host: Host::Other, kitty: true };
        assert_eq!(keymap.display_chord(kitty, Action::SaveAs), Some(ctrl_shift('s')));
        assert_eq!(keymap.display_chord(legacy, Action::SaveAs), Some(alt('s')));
    }

    #[test]
    fn crossterm_events_normalise_case_and_legacy_control_bytes() {
        let ev = |code, mods| KeyEvent::new(code, mods);
        assert_eq!(Chord::from_event(ev(KeyCode::Char('S'), KeyModifiers::CONTROL), false), Some(ctrl_shift('s')));
        assert_eq!(Chord::from_event(ev(KeyCode::Char('?'), KeyModifiers::SHIFT), false), Some(plain(K::Char('?'))));
        assert_eq!(Chord::from_event(ev(KeyCode::Char('7'), KeyModifiers::CONTROL), true), Some(ctrl('/')));
        assert_eq!(Chord::from_event(ev(KeyCode::Char('7'), KeyModifiers::CONTROL), false), Some(ctrl('7')));
        assert_eq!(Chord::from_event(ev(KeyCode::BackTab, KeyModifiers::SHIFT), false), Some(chord(K::Tab, Mods::SHIFT)));
    }

    #[test]
    fn typed_characters_keep_their_case() {
        for ch in ['A', 'İ', 'ẞ', '?'] {
            let c = Chord::from_event(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::SHIFT), false).unwrap();
            assert_eq!(c.typed_char(), Some(ch));
        }
        assert_eq!(ctrl('a').typed_char(), None);
    }
}
