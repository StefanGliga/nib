//! The nano-style shortcut bar: which commands it offers in each mode, with
//! the chord that works in the current terminal. Cells are clickable.

use super::modes::{self, PanelCmd};
use super::{Editor, Mode};
use crate::keymap::{Action, Chord};

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum BarTarget {
    Action(Action),
    Panel(PanelCmd),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BarItem {
    pub chord: Chord,
    pub label: &'static str,
    pub target: BarTarget,
}

/// Editing-mode bar, in column-major order: each pair shares a column.
const EDIT_BAR: &[Action] = &[
    Action::Help,
    Action::Quit,
    Action::Save,
    Action::Open,
    Action::Find,
    Action::Replace,
    Action::Undo,
    Action::Redo,
    Action::Copy,
    Action::Paste,
    Action::Cut,
    Action::GoToLine,
    Action::ToggleComment,
    Action::AddNextOccurrence,
    Action::Palette,
    Action::CloseBuffer,
];

impl BarItem {
    /// Columns needed: the keycap, the label and a separating blank.
    pub fn width(&self) -> u16 {
        use unicode_width::UnicodeWidthStr;
        (self.chord.to_string().width() + self.label.width() + 4) as u16
    }
}

/// Where each shortcut-bar item is drawn.
pub fn cells(items: &[BarItem], bar: ratatui::layout::Rect) -> Vec<ratatui::layout::Rect> {
    let widths: Vec<u16> = items.iter().map(BarItem::width).collect();
    crate::layout::bar_cells(bar, &widths)
}

impl Editor {
    pub fn bar_items(&self) -> Vec<BarItem> {
        let env = self.env.keys;
        let panel = |table: &'static [modes::PanelKey]| -> Vec<BarItem> {
            table
                .iter()
                .filter(|k| !k.label.is_empty())
                .filter_map(|k| {
                    let chord = modes::display_chord(env, table, k.cmd)?;
                    Some(BarItem { chord, label: k.label, target: BarTarget::Panel(k.cmd) })
                })
                .collect()
        };
        match &self.mode {
            Mode::Edit => EDIT_BAR
                .iter()
                .filter_map(|&a| {
                    let chord = self.keymap.display_chord(env, a)?;
                    Some(BarItem { chord, label: a.label(), target: BarTarget::Action(a) })
                })
                .collect(),
            Mode::Find(p) => panel(p.keys()),
            Mode::Prompt(p) => panel(p.keys()),
            Mode::Confirm(_) => panel(modes::CONFIRM_KEYS),
            Mode::Palette(_) => panel(modes::PALETTE_KEYS),
            Mode::Help { .. } => panel(modes::HELP_KEYS),
        }
    }

    pub fn activate(&mut self, target: BarTarget) {
        self.message = None;
        match target {
            BarTarget::Action(a) => self.run(a),
            BarTarget::Panel(cmd) => self.panel_cmd(cmd),
        }
    }
}
