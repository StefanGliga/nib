//! nib — a friendly terminal text editor.

mod config;
mod editor;
mod fs;
mod keymap;
mod layout;
mod rescue;
mod search;
mod syntax;
mod term;
mod text;
mod theme;
mod ui;
mod view;

use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::Context;
use clap::Parser;
use crossterm::event::{self, Event, MouseButton, MouseEvent, MouseEventKind};
use ratatui::backend::CrosstermBackend;
use ratatui::{Terminal, TerminalOptions, Viewport};

use crate::editor::mouse::{Button, MouseInput, MouseKind};
use crate::editor::{Editor, Input, OpenRequest};
use crate::keymap::Chord;
use crate::rescue::Rescue;

/// A friendly terminal text editor with mouse support, multiple cursors and
/// syntax highlighting, at home in VS Code's integrated terminal.
#[derive(Parser, Debug)]
#[command(version, after_help = "Inside nib, press F1 (Alt+H in VS Code) for every shortcut.")]
struct Cli {
    /// Files to open. `+LINE[,COL]` before a file jumps there (as in nano);
    /// `FILE:LINE[:COL]` works too. `-` reads standard input.
    #[arg(value_name = "FILE")]
    files: Vec<String>,

    /// Print an example configuration file and where it belongs, then exit.
    #[arg(long)]
    print_config: bool,

    /// Print every command and its shortcuts as a Markdown table, then exit.
    #[arg(long)]
    keys: bool,
}

/// The keymap as Markdown, with the chords that work in a plain modern
/// terminal next to those that work in VS Code's (Windows/Linux) terminal.
fn keys_markdown() -> String {
    use keymap::{Host, KeyEnv, Keymap};
    let keymap = Keymap::new();
    let chords = |env: KeyEnv, a| {
        let list: Vec<String> = keymap.working_chords(env, a).map(|c| format!("`{c}`")).collect();
        if list.is_empty() { "palette".to_owned() } else { list.join(" ") }
    };
    let other = KeyEnv { host: Host::Other, kitty: true };
    let vscode = KeyEnv { host: Host::VSCODE_DEFAULTS, kitty: true };
    let mut actions: Vec<_> = keymap::all_actions().collect();
    actions.sort_by_key(|a| a.category());
    let mut out = String::new();
    let mut category = None;
    for a in actions {
        if category != Some(a.category()) {
            category = Some(a.category());
            out.push_str(&format!("\n#### {}\n\n| Command | Keys | In VS Code's terminal |\n|---|---|---|\n", a.category().title()));
        }
        out.push_str(&format!("| {} | {} | {} |\n", a.title(), chords(other, a), chords(vscode, a)));
    }
    out
}

/// What the command line asks to open.
#[derive(Debug, PartialEq, Eq)]
enum Target {
    File(OpenRequest),
    Stdin,
}

fn parse_position(s: &str) -> Option<(usize, Option<usize>)> {
    let mut parts = s.splitn(2, [',', ':']);
    let line = parts.next()?.parse().ok()?;
    let col = match parts.next() {
        Some(c) => Some(c.parse().ok()?),
        None => None,
    };
    Some((line, col))
}

/// Interprets the file arguments. `exists` decides whether `a.txt:3` is a
/// file of that name or `a.txt` at line 3.
fn parse_targets(args: &[String], exists: impl Fn(&Path) -> bool) -> Vec<Target> {
    let mut pending: Option<(usize, Option<usize>)> = None;
    let mut targets = Vec::new();
    for arg in args {
        if let Some(pos) = arg.strip_prefix('+').and_then(parse_position) {
            pending = Some(pos);
            continue;
        }
        if arg == "-" {
            targets.push(Target::Stdin);
            continue;
        }
        let (path, pos) = match arg.split_once(':').filter(|_| !exists(Path::new(arg))) {
            Some((p, rest)) if !p.is_empty() => match parse_position(rest) {
                Some(pos) => (PathBuf::from(p), Some(pos)),
                None => (PathBuf::from(arg), None),
            },
            _ => (PathBuf::from(arg), None),
        };
        let (line, col) = pending.take().or(pos).map_or((None, None), |(l, c)| (Some(l), c));
        targets.push(Target::File(OpenRequest { path, line, col }));
    }
    targets
}

fn convert_mouse(m: MouseEvent) -> Option<MouseInput> {
    let button = |b| match b {
        MouseButton::Left => Button::Left,
        MouseButton::Right => Button::Right,
        MouseButton::Middle => Button::Middle,
    };
    let kind = match m.kind {
        MouseEventKind::Down(b) => MouseKind::Down(button(b)),
        MouseEventKind::Up(b) => MouseKind::Up(button(b)),
        MouseEventKind::Drag(b) => MouseKind::Drag(button(b)),
        MouseEventKind::ScrollUp => MouseKind::ScrollUp,
        MouseEventKind::ScrollDown => MouseKind::ScrollDown,
        MouseEventKind::ScrollLeft => MouseKind::ScrollLeft,
        MouseEventKind::ScrollRight => MouseKind::ScrollRight,
        MouseEventKind::Moved => return None,
    };
    use crossterm::event::KeyModifiers as M;
    Some(MouseInput {
        kind,
        col: m.column,
        row: m.row,
        shift: m.modifiers.contains(M::SHIFT),
        alt: m.modifiers.contains(M::ALT),
        ctrl: m.modifiers.contains(M::CONTROL),
    })
}

/// Translates a terminal event into editor input, if it is one.
fn to_input(ev: Event, kitty: bool) -> Option<Input> {
    match ev {
        Event::Key(k) => Chord::from_event(k, !kitty).map(Input::Key),
        Event::Paste(text) => Some(Input::Paste(text)),
        Event::Mouse(m) => convert_mouse(m).map(Input::Mouse),
        Event::Resize(w, h) => Some(Input::Resize(w, h)),
        Event::FocusGained => Some(Input::FocusGained),
        Event::FocusLost => None,
    }
}

type Term = Terminal<CrosstermBackend<io::Stdout>>;

/// The main loop: draw, wait for input, react, and keep the rescue snapshot
/// current. Returns when the user quits.
fn run(terminal: &mut Term, editor: &mut Editor, kitty: bool, rescue: &Rescue) -> anyhow::Result<()> {
    let mut title = String::new();
    let mut dirty = true;
    loop {
        if dirty {
            crossterm::execute!(io::stdout(), crossterm::terminal::BeginSynchronizedUpdate)?;
            terminal.draw(|f| ui::render(f, editor))?;
            crossterm::execute!(io::stdout(), crossterm::terminal::EndSynchronizedUpdate)?;
            dirty = false;
            for effect in editor.take_effects() {
                if let Err(msg) = term::perform(effect) {
                    editor.error(msg);
                    dirty = true;
                }
            }
            let t = editor.title();
            if t != title {
                term::set_title(&t)?;
                title = t;
            }
        }
        if editor.quit {
            return Ok(());
        }
        // Wake often while auto-scrolling, and at once while highlighting has
        // catching up to do; otherwise sleep until input arrives.
        let timeout = if editor.wants_ticks() {
            Duration::from_millis(40)
        } else if editor.highlight_pending() {
            Duration::ZERO
        } else {
            Duration::from_secs(3600)
        };
        if !event::poll(timeout)? {
            if editor.wants_ticks() {
                editor.handle(Input::Tick, Instant::now());
                dirty = true;
            } else if editor.highlight_pending() {
                // Small slices keep typing responsive while big files catch up.
                dirty |= editor.advance_highlighting(Duration::from_millis(12));
            }
            continue;
        }
        // Handle everything already queued (fast typing, key repeat) before
        // drawing again.
        loop {
            if let Some(input) = to_input(event::read()?, kitty) {
                editor.handle(input, Instant::now());
            }
            if !event::poll(Duration::ZERO)? {
                break;
            }
        }
        rescue.publish(editor);
        dirty = true;
    }
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    if cli.keys {
        print!("{}", keys_markdown());
        return Ok(());
    }
    if cli.print_config {
        let path = config::path().map_or_else(|| "(no home directory)".to_owned(), |p| p.display().to_string());
        print!("# Save as {path}\n{}", config::EXAMPLE);
        return Ok(());
    }
    let targets = parse_targets(&cli.files, Path::exists);
    let stdin_bytes = if targets.contains(&Target::Stdin) {
        let mut bytes = Vec::new();
        io::stdin().read_to_end(&mut bytes).context("reading standard input")?;
        Some(bytes)
    } else {
        None
    };
    let (config, config_error) = config::load();

    // Ask about colours before raw mode: the query manages the tty itself.
    let colors = term::query_colors();
    let kitty = term::enter(config.mouse).context("setting up the terminal")?;
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        term::restore(kitty);
        default_hook(info);
    }));

    let rescue = Rescue::new();
    #[cfg(unix)]
    rescue::spawn_watchdog(rescue.clone(), kitty)?;

    let backend = CrosstermBackend::new(io::stdout());
    let mut terminal = Terminal::with_options(backend, TerminalOptions { viewport: Viewport::Fullscreen })?;
    let size = terminal.size()?;
    let released = config.vscode_released_keys.clone().leak();
    let mut editor = Editor::new(&config, term::env(kitty, colors, released), (size.width, size.height));
    let requests: Vec<OpenRequest> = targets
        .iter()
        .filter_map(|t| match t {
            Target::File(r) => Some(r.clone()),
            Target::Stdin => None,
        })
        .collect();
    editor.open_initial(&requests);
    if let Some(bytes) = stdin_bytes {
        editor.open_bytes(bytes);
    }
    if let Some(e) = config_error {
        editor.warn(format!("Config ignored: {e}"));
    }

    rescue.publish(&editor);
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&mut terminal, &mut editor, kitty, &rescue)));
    term::restore(kitty);
    match outcome {
        Ok(Ok(())) => Ok(()),
        Ok(Err(e)) => {
            // Typically the terminal went away mid-read.
            rescue.publish(&editor);
            rescue.save_all();
            Err(e)
        }
        Err(panic) => {
            // The editor may be mid-update; its last published state is safe.
            rescue.save_all();
            std::panic::resume_unwind(panic)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str, line: Option<usize>, col: Option<usize>) -> Target {
        Target::File(OpenRequest { path: PathBuf::from(path), line, col })
    }

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn nano_style_positions_apply_to_the_next_file() {
        let t = parse_targets(&args(&["+12,3", "a.rs", "b.rs"]), |_| false);
        assert_eq!(t, vec![file("a.rs", Some(12), Some(3)), file("b.rs", None, None)]);
    }

    #[test]
    fn compiler_style_positions_are_understood() {
        let t = parse_targets(&args(&["src/main.rs:40:7", "x.py:9"]), |_| false);
        assert_eq!(t, vec![file("src/main.rs", Some(40), Some(7)), file("x.py", Some(9), None)]);
    }

    #[test]
    fn existing_files_with_colons_are_taken_literally() {
        let t = parse_targets(&args(&["notes:1"]), |p| p == Path::new("notes:1"));
        assert_eq!(t, vec![file("notes:1", None, None)]);
        let t = parse_targets(&args(&["C:stuff"]), |_| false);
        assert_eq!(t, vec![file("C:stuff", None, None)], "not a position, so a plain name");
    }

    #[test]
    fn the_readme_key_table_matches_the_keymap() {
        let readme = include_str!("../README.md");
        let start = readme.find("<!-- keys:start -->\n").expect("start marker") + "<!-- keys:start -->\n".len();
        let end = readme.find("<!-- keys:end -->").expect("end marker");
        assert!(
            readme[start..end] == keys_markdown(),
            "README shortcut table is stale: replace it with the output of `nib --keys`"
        );
    }

    #[test]
    fn a_dash_means_standard_input() {
        assert_eq!(parse_targets(&args(&["-"]), |_| false), vec![Target::Stdin]);
    }
}
