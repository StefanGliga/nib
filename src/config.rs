//! User settings from `$XDG_CONFIG_HOME/nib/config.toml`
//! (default `~/.config/nib/config.toml`). Every key is optional.

use std::path::PathBuf;

use serde::Deserialize;

use crate::keymap::Chord;

#[derive(Copy, Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeChoice {
    /// Follow the terminal's background brightness.
    Auto,
    Dark,
    Light,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum IndentChoice {
    /// Follow the file, or use spaces for files without indentation.
    Auto,
    Tabs,
    Spaces,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub theme: ThemeChoice,
    /// Display width of a tab and number of spaces per indent level.
    pub tab_width: u8,
    pub indent: IndentChoice,
    pub line_numbers: bool,
    pub soft_wrap: bool,
    pub show_whitespace: bool,
    /// Column to draw a vertical guide at, e.g. 80 or 100.
    pub ruler: Option<u16>,
    pub mouse: bool,
    /// Copy to the system clipboard via the terminal (OSC 52).
    pub system_clipboard: bool,
    /// Chords the user stopped VS Code's terminal from intercepting, which
    /// nib can then use and show.
    pub vscode_released_keys: Vec<Chord>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            theme: ThemeChoice::Auto,
            tab_width: 4,
            indent: IndentChoice::Auto,
            line_numbers: true,
            soft_wrap: false,
            show_whitespace: false,
            ruler: None,
            mouse: true,
            system_clipboard: true,
            vscode_released_keys: Vec::new(),
        }
    }
}

pub fn path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("nib").join("config.toml"))
}

pub fn parse(source: &str) -> Result<Config, String> {
    let config: Config = toml::from_str(source).map_err(|e| e.message().to_owned())?;
    if !(1..=16).contains(&config.tab_width) {
        return Err(format!("tab_width must be between 1 and 16, not {}", config.tab_width));
    }
    Ok(config)
}

/// Loads the config. A broken file is reported, not fatal: the editor must
/// still open so the user can fix it.
pub fn load() -> (Config, Option<String>) {
    let Some(path) = path() else { return (Config::default(), None) };
    match std::fs::read_to_string(&path) {
        Ok(source) => match parse(&source) {
            Ok(c) => (c, None),
            Err(e) => (Config::default(), Some(format!("{}: {e}", path.display()))),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Config::default(), None),
        Err(e) => (Config::default(), Some(format!("{}: {e}", path.display()))),
    }
}

/// The documented example config, also printed by `nib --print-config`.
pub const EXAMPLE: &str = r#"# nib configuration: ~/.config/nib/config.toml
theme = "auto"          # "auto" (match the terminal), "dark" or "light"
tab_width = 4           # display width of tabs, and spaces per indent level
indent = "auto"         # "auto" (detect per file), "tabs" or "spaces"
line_numbers = true
soft_wrap = false
show_whitespace = false
# ruler = 100           # draw a guide at this column
mouse = true
system_clipboard = true # copy via OSC 52 (works over SSH, WSL and in VS Code)
# Keys you freed in VS Code's terminal settings (see the README), e.g.
# ["Ctrl+P", "Ctrl+Q", "F1"], so nib shows them instead of their Alt twins.
vscode_released_keys = []
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_documented_example_is_the_default() {
        assert_eq!(parse(EXAMPLE), Ok(Config::default()));
    }

    #[test]
    fn partial_configs_fill_in_defaults() {
        let c = parse("soft_wrap = true\nruler = 80").unwrap();
        assert!(c.soft_wrap);
        assert_eq!(c.ruler, Some(80));
        assert_eq!(c.tab_width, 4);
    }

    #[test]
    fn mistakes_are_explained() {
        assert!(parse("sof_wrap = true").unwrap_err().contains("unknown field"));
        assert!(parse("theme = \"purple\"").is_err());
        assert!(parse("tab_width = 0").unwrap_err().contains("tab_width"));
        assert!(parse("vscode_released_keys = [\"Ctrl+Pg Up\"]").unwrap_err().contains("Pg Up"));
    }

    #[test]
    fn released_keys_are_read_in_the_notation_nib_displays() {
        use crate::keymap::{Key, Mods, chord, ctrl, ctrl_shift};
        let c = parse(r#"vscode_released_keys = ["Ctrl+Q", "ctrl+shift+p", "Ctrl+↑", "Ctrl+Down", "F1"]"#).unwrap();
        let expected =
            [ctrl('q'), ctrl_shift('p'), chord(Key::Up, Mods::CTRL), chord(Key::Down, Mods::CTRL), chord(Key::F(1), Mods::NONE)];
        assert_eq!(c.vscode_released_keys, expected);
    }
}
