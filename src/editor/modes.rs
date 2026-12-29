//! The editor's modal states besides plain editing, and their key tables.
//!
//! Each table maps chords to a [`PanelCmd`]; the same table drives key
//! dispatch and the context-sensitive shortcut bar, so what the bar shows is
//! exactly what the keys do.

use std::path::PathBuf;

use super::buffer::BufferId;
use super::input::LineInput;
use crate::keymap::{self, Action, Chord, Key, KeyEnv, Keymap, Mods, alt, chord, ctrl, ctrl_shift, plain};
use crate::text::CharIdx;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum PanelCmd {
    Accept,
    Cancel,
    Next,
    Prev,
    ToggleCase,
    ToggleRegex,
    ToggleWord,
    SwitchField,
    ReplaceAll,
    SelectAllMatches,
    Complete,
    Yes,
    No,
    Up,
    Down,
    PageUp,
    PageDown,
}

pub struct PanelKey {
    pub cmd: PanelCmd,
    pub chords: &'static [Chord],
    /// Bar label; empty for keys not worth a bar slot.
    pub label: &'static str,
}

const fn key(cmd: PanelCmd, chords: &'static [Chord], label: &'static str) -> PanelKey {
    PanelKey { cmd, chords, label }
}

use PanelCmd as P;

pub const FIND_KEYS: &[PanelKey] = &[
    key(P::Next, &[plain(Key::Enter), plain(Key::Down), plain(Key::F(3))], "Next"),
    key(P::Prev, &[chord(Key::Enter, Mods::SHIFT), plain(Key::Up), chord(Key::F(3), Mods::SHIFT)], "Previous"),
    key(P::Cancel, &[plain(Key::Esc)], "Close"),
    key(P::SelectAllMatches, &[chord(Key::Enter, Mods::ALT), ctrl_shift('l'), chord(Key::Char('l'), Mods::ALT_SHIFT)], "Select all"),
    key(P::ToggleCase, &[alt('c')], "Match case"),
    key(P::ToggleWord, &[alt('w')], "Whole word"),
    key(P::ToggleRegex, &[alt('r')], "Regex"),
];

pub const REPLACE_KEYS: &[PanelKey] = &[
    key(P::Accept, &[plain(Key::Enter)], "Replace"),
    key(P::ReplaceAll, &[alt('a'), chord(Key::Enter, Mods::CTRL_ALT)], "Replace all"),
    key(P::Next, &[plain(Key::Down), plain(Key::F(3))], "Skip"),
    key(P::Cancel, &[plain(Key::Esc)], "Close"),
    key(P::SwitchField, &[plain(Key::Tab), chord(Key::Tab, Mods::SHIFT)], "Switch field"),
    key(P::Prev, &[plain(Key::Up), chord(Key::F(3), Mods::SHIFT)], "Previous"),
    key(P::ToggleCase, &[alt('c')], "Match case"),
    key(P::ToggleRegex, &[alt('r')], "Regex"),
];

pub const PROMPT_KEYS: &[PanelKey] = &[
    key(P::Accept, &[plain(Key::Enter)], "Confirm"),
    key(P::Cancel, &[plain(Key::Esc)], "Cancel"),
];

pub const PATH_PROMPT_KEYS: &[PanelKey] = &[
    key(P::Accept, &[plain(Key::Enter)], "Confirm"),
    key(P::Complete, &[plain(Key::Tab)], "Complete"),
    key(P::Cancel, &[plain(Key::Esc)], "Cancel"),
];

pub const CONFIRM_KEYS: &[PanelKey] = &[
    key(P::Yes, &[plain(Key::Char('y')), plain(Key::Char('Y'))], "Yes"),
    key(P::No, &[plain(Key::Char('n')), plain(Key::Char('N'))], "No"),
    key(P::Cancel, &[plain(Key::Esc), plain(Key::Char('c')), plain(Key::Char('C'))], "Cancel"),
];

pub const PALETTE_KEYS: &[PanelKey] = &[
    key(P::Accept, &[plain(Key::Enter)], "Run"),
    key(P::Up, &[plain(Key::Up)], "Up"),
    key(P::Down, &[plain(Key::Down)], "Down"),
    key(P::PageUp, &[plain(Key::PageUp)], ""),
    key(P::PageDown, &[plain(Key::PageDown)], ""),
    key(P::Cancel, &[plain(Key::Esc), alt('p'), ctrl('p')], "Close"),
];

pub const HELP_KEYS: &[PanelKey] = &[
    key(P::Up, &[plain(Key::Up), plain(Key::Char('k'))], "Scroll up"),
    key(P::Down, &[plain(Key::Down), plain(Key::Char('j'))], "Scroll down"),
    key(P::PageUp, &[plain(Key::PageUp)], "Page up"),
    key(P::PageDown, &[plain(Key::PageDown), plain(Key::Char(' '))], "Page down"),
    key(P::Cancel, &[plain(Key::Esc), plain(Key::Char('q')), plain(Key::F(1)), alt('h')], "Close"),
];

pub fn lookup(table: &[PanelKey], c: Chord) -> Option<PanelCmd> {
    table.iter().find(|k| k.chords.contains(&c)).map(|k| k.cmd)
}

/// The chord to show for a panel command in this terminal.
pub fn display_chord(env: KeyEnv, table: &[PanelKey], cmd: PanelCmd) -> Option<Chord> {
    let chords = table.iter().find(|k| k.cmd == cmd).map_or(&[][..], |k| k.chords);
    keymap::first_working(env, chords, |got| lookup(table, got) == Some(cmd))
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Field {
    Query,
    Replacement,
}

pub struct FindPanel {
    pub query: LineInput,
    /// Present in find-and-replace mode.
    pub replacement: Option<LineInput>,
    pub focus: Field,
    /// Where incremental search starts looking as the query is typed.
    pub origin: CharIdx,
    pub error: Option<String>,
}

impl FindPanel {
    pub fn keys(&self) -> &'static [PanelKey] {
        match (self.replacement.is_some(), self.focus) {
            (true, Field::Replacement) => REPLACE_KEYS,
            // In replace mode the query field still takes Tab to switch.
            (true, Field::Query) => FIND_KEYS_WITH_SWITCH,
            (false, _) => FIND_KEYS,
        }
    }

    pub fn focused_input(&mut self) -> &mut LineInput {
        match (self.focus, &mut self.replacement) {
            (Field::Replacement, Some(r)) => r,
            _ => &mut self.query,
        }
    }
}

const FIND_KEYS_WITH_SWITCH: &[PanelKey] = &[
    key(P::Next, &[plain(Key::Enter), plain(Key::Down), plain(Key::F(3))], "Next"),
    key(P::Prev, &[chord(Key::Enter, Mods::SHIFT), plain(Key::Up), chord(Key::F(3), Mods::SHIFT)], "Previous"),
    key(P::SwitchField, &[plain(Key::Tab), chord(Key::Tab, Mods::SHIFT)], "Switch field"),
    key(P::Cancel, &[plain(Key::Esc)], "Close"),
    key(P::ReplaceAll, &[alt('a'), chord(Key::Enter, Mods::CTRL_ALT)], "Replace all"),
    key(P::ToggleCase, &[alt('c')], "Match case"),
    key(P::ToggleRegex, &[alt('r')], "Regex"),
];
/// What happens once a save or close question has been settled.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Continuation {
    Close(BufferId),
    QuitAll,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PromptKind {
    GoToLine,
    Open,
    SaveAs { buffer: BufferId, then: Option<Continuation> },
}

pub struct Prompt {
    pub kind: PromptKind,
    pub input: LineInput,
    pub error: Option<String>,
}

impl Prompt {
    pub fn label(&self) -> &'static str {
        match self.kind {
            PromptKind::GoToLine => "Go to line[:column]",
            PromptKind::Open => "Open file",
            PromptKind::SaveAs { .. } => "Save as",
        }
    }

    pub fn keys(&self) -> &'static [PanelKey] {
        match self.kind {
            PromptKind::GoToLine => PROMPT_KEYS,
            PromptKind::Open | PromptKind::SaveAs { .. } => PATH_PROMPT_KEYS,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Confirm {
    /// Save unsaved changes before closing the buffer?
    SaveChanges { buffer: BufferId, then: Continuation },
    /// The file changed on disk since we read it: overwrite anyway?
    OverwriteChanged { buffer: BufferId, then: Option<Continuation> },
    /// Save As onto an existing, different file?
    OverwriteExisting { buffer: BufferId, path: PathBuf, then: Option<Continuation> },
}

pub struct Palette {
    pub input: LineInput,
    pub selected: usize,
}

/// A palette entry that matched the filter.
pub struct PaletteItem {
    pub action: Action,
    pub title: String,
    pub chord: Option<Chord>,
    /// Char indices of `title` that matched, for highlighting.
    pub hits: Vec<usize>,
}

/// Case-insensitive subsequence match, preferring matches at word starts
/// and runs of consecutive characters. `None` if `query` does not match.
pub fn fuzzy_score(query: &str, title: &str) -> Option<(i32, Vec<usize>)> {
    let title_chars: Vec<char> = title.chars().collect();
    let mut hits = Vec::new();
    let mut score = 0;
    let mut from = 0;
    for q in query.chars().filter(|c| !c.is_whitespace()) {
        let q = q.to_lowercase().next().unwrap_or(q);
        let i = (from..title_chars.len()).find(|&i| title_chars[i].to_lowercase().next() == Some(q))?;
        let word_start = i == 0 || !title_chars[i - 1].is_alphanumeric();
        let consecutive = hits.last() == Some(&(i.wrapping_sub(1)));
        score += 1 + 8 * i32::from(word_start) + 4 * i32::from(consecutive) - (i - from).min(5) as i32;
        hits.push(i);
        from = i + 1;
    }
    Some((score, hits))
}

/// First visible entry of a list showing `visible` rows, so that the
/// selected entry is on screen.
pub fn list_offset(selected: usize, visible: usize) -> usize {
    selected.saturating_sub(visible.saturating_sub(1))
}

pub fn palette_items(keymap: &Keymap, env: KeyEnv, query: &str) -> Vec<PaletteItem> {
    let mut items: Vec<(i32, usize, PaletteItem)> = keymap::all_actions()
        .filter(|a| a.in_palette())
        .enumerate()
        .filter_map(|(order, action)| {
            let title = action.title();
            let (score, hits) = fuzzy_score(query, &title)?;
            Some((score, order, PaletteItem { action, chord: keymap.display_chord(env, action), title, hits }))
        })
        .collect();
    items.sort_by_key(|&(score, order, _)| (std::cmp::Reverse(score), order));
    items.into_iter().map(|(_, _, item)| item).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keymap::Host;

    #[test]
    fn fuzzy_matching_prefers_word_starts() {
        assert!(fuzzy_score("tc", "Toggle comment").is_some());
        assert!(fuzzy_score("xyz", "Toggle comment").is_none());
        let (word, _) = fuzzy_score("sa", "Save as…").unwrap();
        let (inner, _) = fuzzy_score("sa", "Close all saved").unwrap();
        assert!(word > inner);
    }

    #[test]
    fn the_palette_ranks_the_obvious_command_first() {
        let keymap = Keymap::new();
        let env = KeyEnv { host: Host::Other, kitty: true };
        assert_eq!(palette_items(&keymap, env, "save as")[0].action, Action::SaveAs);
        assert_eq!(palette_items(&keymap, env, "wrap")[0].action, Action::ToggleSoftWrap);
        assert!(palette_items(&keymap, env, "").len() > 30, "empty query lists everything");
    }

    #[test]
    fn every_panel_command_is_reachable_in_every_terminal() {
        for host in [Host::VSCODE_DEFAULTS, Host::Other] {
            for kitty in [true, false] {
                let env = KeyEnv { host, kitty };
                for table in [FIND_KEYS, FIND_KEYS_WITH_SWITCH, REPLACE_KEYS, PROMPT_KEYS, PATH_PROMPT_KEYS, CONFIRM_KEYS, PALETTE_KEYS, HELP_KEYS] {
                    for k in table {
                        assert!(display_chord(env, table, k.cmd).is_some(), "{:?} in {env:?}", k.cmd);
                    }
                }
            }
        }
    }
}
