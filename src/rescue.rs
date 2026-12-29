//! Rescuing unsaved work when the terminal goes away.
//!
//! When a terminal tab is closed, nib gets SIGHUP; sometimes (orphaned
//! process groups, some SSH drops) it only notices that the tty hung up.
//! The main thread cannot be relied on in either case: crossterm 0.29 retries
//! forever when a hung-up tty keeps returning end-of-file, so the main loop
//! never regains control. A watchdog thread therefore owns the rescue: the
//! main loop publishes a snapshot of every modified buffer (cheap: ropes
//! share structure), and the watchdog writes it out and exits on a hangup
//! signal or a hung-up tty.

use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use ropey::Rope;

use crate::editor::Editor;
use crate::fs::{self, Format};

struct Unsaved {
    name: String,
    path: Option<PathBuf>,
    text: Rope,
    format: Format,
}

enum State {
    /// The latest unsaved work, kept current by the main loop.
    Live(Vec<Unsaved>),
    /// Already written out; later snapshots are ignored so nothing is
    /// rescued twice.
    Rescued,
}

#[derive(Clone)]
pub struct Rescue(Arc<Mutex<State>>);

impl Rescue {
    pub fn new() -> Self {
        Self(Arc::new(Mutex::new(State::Live(Vec::new()))))
    }

    pub fn publish(&self, editor: &Editor) {
        let unsaved = editor
            .buffers
            .iter()
            .filter(|b| b.modified())
            .map(|b| Unsaved { name: b.name(), path: b.path.clone(), text: b.text().clone(), format: b.format })
            .collect();
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let State::Live(_) = *state {
            *state = State::Live(unsaved);
        }
    }

    /// Writes the unsaved work to `.save` files (once) and reports where.
    pub fn save_all(&self) {
        let state = std::mem::replace(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner), State::Rescued);
        let State::Live(unsaved) = state else { return };
        for u in unsaved {
            let report = match fs::emergency_save(u.path.as_deref(), &u.text, u.format) {
                Ok(p) => format!("nib: unsaved changes to {} written to {}", u.name, p.display()),
                Err(e) => format!("nib: could not rescue unsaved changes to {}: {e}", u.name),
            };
            // Not `eprintln!`: it panics when stderr is the terminal that just
            // went away, which would kill the watchdog before it exits.
            let _ = writeln!(std::io::stderr(), "{report}");
        }
    }
}

/// Starts the watchdog: on SIGHUP, SIGTERM or a hung-up terminal it saves the
/// published work, restores the terminal (if it is still there) and exits.
#[cfg(unix)]
pub fn spawn_watchdog(rescue: Rescue, kitty: bool) -> std::io::Result<()> {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    use signal_hook::consts::{SIGHUP, SIGTERM};

    let mut signals = signal_hook::iterator::Signals::new([SIGHUP, SIGTERM])?;
    let tty = std::fs::File::open("/dev/tty").ok();
    std::thread::Builder::new().name("nib-watchdog".into()).spawn(move || {
        let tick = Timespec { tv_sec: 0, tv_nsec: 250_000_000 };
        loop {
            // Waits a quarter second unless the tty hangs up first; POLLHUP is
            // reported even when no events are requested.
            let hung_up = match &tty {
                Some(tty) => {
                    let mut fds = [PollFd::new(tty, PollFlags::empty())];
                    poll(&mut fds, Some(&tick)).is_ok() && fds[0].revents().intersects(PollFlags::HUP | PollFlags::ERR)
                }
                None => {
                    std::thread::sleep(std::time::Duration::from_millis(250));
                    false
                }
            };
            let signalled = signals.pending().next();
            if hung_up || signalled.is_some() {
                rescue.save_all();
                crate::term::restore(kitty);
                // Conventional status for death by signal: 128 + its number.
                std::process::exit(128 + signalled.unwrap_or(SIGHUP));
            }
        }
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::editor::{Env, OpenRequest};
    use crate::keymap::{Host, Key, KeyEnv, plain};
    use crate::theme::ColorDepth;

    #[test]
    fn unsaved_work_is_rescued_exactly_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("work.txt");
        std::fs::write(&path, "disk").unwrap();
        let env = Env { keys: KeyEnv { host: Host::Other, kitty: true }, vscode_cli: false, colors: None, depth: ColorDepth::TrueColor };
        let mut editor = Editor::new(&Config::default(), env, (80, 24));
        editor.open_initial(&[OpenRequest { path: path.clone(), line: None, col: None }]);
        editor.handle(crate::editor::Input::Key(plain(Key::Char('x'))), std::time::Instant::now());

        let rescue = Rescue::new();
        rescue.publish(&editor);
        rescue.save_all();
        let save = dir.path().join("work.txt.save");
        assert_eq!(std::fs::read_to_string(&save).unwrap(), "xdisk");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "disk", "the original is untouched");

        // A late snapshot from the main loop must not trigger a second copy.
        rescue.publish(&editor);
        rescue.save_all();
        assert!(!dir.path().join("work.txt.save.1").exists());
    }

    #[test]
    fn saved_work_needs_no_rescue() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("clean.txt");
        std::fs::write(&path, "disk").unwrap();
        let env = Env { keys: KeyEnv { host: Host::Other, kitty: true }, vscode_cli: false, colors: None, depth: ColorDepth::TrueColor };
        let mut editor = Editor::new(&Config::default(), env, (80, 24));
        editor.open_initial(&[OpenRequest { path, line: None, col: None }]);
        let rescue = Rescue::new();
        rescue.publish(&editor);
        rescue.save_all();
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
