//! The terminal side: detecting what we run in, entering and leaving
//! full-screen mode, and carrying out the editor's effects.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crossterm::event::{
    DisableBracketedPaste, DisableFocusChange, EnableBracketedPaste, EnableFocusChange, KeyboardEnhancementFlags,
    PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use crossterm::terminal::{self, EnterAlternateScreen, LeaveAlternateScreen};
use crossterm::{cursor, execute};

use crate::editor::{Effect, Env};
use crate::keymap::{Chord, Host, KeyEnv};
use crate::theme::{ColorDepth, Rgb, TerminalColors};

/// Whether we run in VS Code's terminal on Windows or Linux. VS Code on macOS
/// binds its commands to Cmd, leaving Ctrl chords to the terminal, so it
/// needs none of the Alt twins.
fn in_vscode() -> bool {
    std::env::var("TERM_PROGRAM").as_deref() == Ok("vscode") && !cfg!(target_os = "macos")
}

pub fn color_depth() -> ColorDepth {
    let colorterm = std::env::var("COLORTERM").unwrap_or_default();
    let term = std::env::var("TERM").unwrap_or_default();
    if matches!(colorterm.as_str(), "truecolor" | "24bit") || term.ends_with("-direct") || in_vscode() {
        ColorDepth::TrueColor
    } else {
        ColorDepth::Ansi256
    }
}

/// Asks the terminal for its default colours (OSC 10/11). Terminals that do
/// not answer are detected quickly via a device-attributes sentinel.
pub fn query_colors() -> Option<TerminalColors> {
    let mut options = terminal_colorsaurus::QueryOptions::default();
    options.timeout = Duration::from_millis(400);
    let palette = terminal_colorsaurus::color_palette(options).ok()?;
    let rgb = |c: terminal_colorsaurus::Color| {
        let (r, g, b) = c.scale_to_8bit();
        Rgb(r, g, b)
    };
    Some(TerminalColors { fg: rgb(palette.foreground), bg: rgb(palette.background) })
}

fn on_path(program: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?).map(|dir| dir.join(program)).find(|p| p.is_file())
}

/// Makes the terminal we draw on our standard input when that is something
/// else, such as a pipe or the `/dev/null` that `xargs` provides.
///
/// Crossterm would read keys from `/dev/tty` instead, but macOS cannot wait for
/// input on that alias, and crossterm retries the error forever.
#[cfg(target_os = "macos")]
fn claim_stdin() -> io::Result<()> {
    use std::io::IsTerminal;

    if io::stdin().is_terminal() {
        return Ok(());
    }
    let terminal = io::stdout();
    if !terminal.is_terminal() {
        return Err(io::Error::other("neither standard input nor output is a terminal"));
    }
    Ok(rustix::stdio::dup2_stdin(terminal)?)
}

/// Puts the terminal into full-screen editing mode; [`restore`] undoes it.
/// Returns whether the kitty keyboard protocol is active.
pub fn enter(mouse: bool) -> io::Result<bool> {
    #[cfg(target_os = "macos")]
    claim_stdin()?;
    terminal::enable_raw_mode()?;
    let mut out = io::stdout();
    execute!(out, EnterAlternateScreen, EnableBracketedPaste, EnableFocusChange, cursor::SetCursorStyle::BlinkingBar)?;
    if mouse {
        // Clicks, drags and wheel in SGR encoding. Unlike crossterm's
        // EnableMouseCapture this skips all-motion tracking (?1003), which
        // would wake us on every pointer movement.
        out.write_all(b"\x1b[?1000h\x1b[?1002h\x1b[?1006h")?;
        out.flush()?;
    }
    let kitty = terminal::supports_keyboard_enhancement().unwrap_or(false);
    if kitty {
        execute!(out, PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES))?;
    }
    Ok(kitty)
}

/// Leaves full-screen mode. Safe to call more than once (e.g. from a panic).
pub fn restore(kitty: bool) {
    let mut out = io::stdout();
    if kitty {
        let _ = execute!(out, PopKeyboardEnhancementFlags);
    }
    let _ = out.write_all(b"\x1b[?1006l\x1b[?1002l\x1b[?1000l");
    let _ = execute!(
        out,
        DisableFocusChange,
        DisableBracketedPaste,
        cursor::SetCursorStyle::DefaultUserShape,
        cursor::Show,
        LeaveAlternateScreen
    );
    let _ = terminal::disable_raw_mode();
}

/// `released` lists the chords the user freed in VS Code's settings.
pub fn env(kitty: bool, colors: Option<TerminalColors>, released: &'static [Chord]) -> Env {
    let vscode = in_vscode();
    Env {
        keys: KeyEnv { host: if vscode { Host::VsCode { released } } else { Host::Other }, kitty },
        vscode_cli: vscode && on_path("code").is_some(),
        colors,
        depth: color_depth(),
    }
}

pub fn set_title(title: &str) -> io::Result<()> {
    execute!(io::stdout(), terminal::SetTitle(title))
}

/// Carries out one effect; returns a message for the user on failure.
pub fn perform(effect: Effect) -> Result<(), String> {
    match effect {
        Effect::Clipboard(text) => execute!(io::stdout(), crossterm::clipboard::CopyToClipboard::to_clipboard_from(text))
            .map_err(|e| format!("Clipboard: {e}")),
        Effect::OpenInVsCode { path, line, col } => open_in_vscode(&path, line, col),
    }
}

fn open_in_vscode(path: &Path, line: usize, col: usize) -> Result<(), String> {
    let mut target = path.as_os_str().to_owned();
    target.push(format!(":{line}:{col}"));
    std::process::Command::new("code")
        .arg("--goto")
        .arg(target)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(drop)
        .map_err(|e| format!("Could not run `code`: {e}"))
}
