//! Runs the real binary in a pseudo-terminal, for behaviour that depends on
//! how the operating system treats terminals.
#![cfg(unix)]

use std::ffi::OsStr;
use std::fs::File;
use std::io::{Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::{FdFlags, fcntl_setfd};
use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
use rustix::termios::{Winsize, tcsetwinsize};

/// Far longer than any step takes; only a hang reaches it.
const DEADLINE: Duration = Duration::from_secs(10);

/// nib running in a terminal that this test plays the part of.
struct Session {
    nib: Child,
    terminal: File,
    output: Vec<u8>,
}

impl Session {
    /// Starts `nib arg` in `dir`, with `stdin` in place of the terminal if given.
    ///
    /// The terminal is not nib's controlling one, so closing it sends no
    /// SIGHUP: nib has to notice by itself.
    fn start(dir: &Path, arg: &str, stdin: Option<Stdio>) -> Self {
        let terminal = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).unwrap();
        // If nib inherited this end, its terminal could never hang up.
        fcntl_setfd(&terminal, FdFlags::CLOEXEC).unwrap();
        grantpt(&terminal).unwrap();
        unlockpt(&terminal).unwrap();
        let name = ptsname(&terminal, Vec::new()).unwrap();
        let nib_side = File::options()
            .read(true)
            .write(true)
            .custom_flags(OpenptFlags::NOCTTY.bits() as i32)
            .open(OsStr::from_bytes(name.as_bytes()))
            .unwrap();
        tcsetwinsize(&nib_side, Winsize { ws_row: 24, ws_col: 80, ws_xpixel: 0, ws_ypixel: 0 }).unwrap();
        let nib = Command::new(env!("CARGO_BIN_EXE_nib"))
            .arg(arg)
            .current_dir(dir)
            .env("XDG_CONFIG_HOME", dir)
            .env("TERM", "xterm-256color")
            .stdin(stdin.unwrap_or_else(|| nib_side.try_clone().unwrap().into()))
            .stdout(nib_side)
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        Self { nib, terminal: terminal.into(), output: Vec::new() }
    }

    fn press(&mut self, keys: &str) {
        self.terminal.write_all(keys.as_bytes()).unwrap();
    }

    /// Waits until nib writes `text`, ignoring everything before it. nib only
    /// redraws cells that change, so `text` must differ from what it covers.
    fn expect(&mut self, text: &str) {
        let deadline = Instant::now() + DEADLINE;
        loop {
            if let Some(at) = self.output.windows(text.len()).position(|w| w == text.as_bytes()) {
                self.output.drain(..at + text.len());
                return;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            let mut fds = [PollFd::new(&self.terminal, PollFlags::IN)];
            let ready = poll(&mut fds, Some(&Timespec::try_from(left).unwrap())).unwrap();
            assert!(ready > 0, "nib never wrote {text:?}, only {:?}", String::from_utf8_lossy(&self.output));
            let mut chunk = [0; 4096];
            let n = self.terminal.read(&mut chunk).unwrap();
            assert!(n > 0, "nib quit before writing {text:?}, only {:?}", String::from_utf8_lossy(&self.output));
            self.output.extend_from_slice(&chunk[..n]);
        }
    }

    /// Answers nib's two start-up queries (colours, then keyboard protocol)
    /// the way a terminal that supports neither does.
    fn finish_startup(&mut self) {
        for query in ["\x1b]11;?\x07\x1b[c", "\x1b[?u\x1b[c"] {
            self.expect(query);
            self.press("\x1b[?62c");
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.nib.kill();
        let _ = self.nib.wait();
    }
}

/// Only macOS: elsewhere crossterm reads keys from `/dev/tty`, which a process
/// without a controlling terminal does not have.
#[cfg(target_os = "macos")]
#[test]
fn keys_reach_nib_while_its_input_is_piped() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("piped"), "piped text\n").unwrap();
    let piped = File::open(dir.path().join("piped")).unwrap();
    let mut session = Session::start(dir.path(), "-", Some(piped.into()));
    session.finish_startup();
    session.expect("piped text");
    session.press("NEW");
    session.expect("NEW");
}

#[test]
fn unsaved_work_survives_the_terminal_vanishing_without_a_signal() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("work.txt"), "disk\n").unwrap();
    let mut session = Session::start(dir.path(), "work.txt", None);
    session.finish_startup();
    session.expect("disk");
    session.press("NEW");
    session.expect("NEW");

    session.terminal = File::open("/dev/null").unwrap();
    let deadline = Instant::now() + DEADLINE;
    while session.nib.try_wait().unwrap().is_none() {
        assert!(Instant::now() < deadline, "nib did not notice that its terminal is gone");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(std::fs::read_to_string(dir.path().join("work.txt.save")).unwrap(), "NEWdisk\n");
}
