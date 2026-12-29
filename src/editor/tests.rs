//! Behaviour of the whole editor, driven the way a user drives it: keys,
//! pastes and mouse events in, files on disk and the drawn screen out.

use std::path::Path;
use std::time::{Duration, Instant};

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::style::Color;

use super::mouse::{Button, MouseInput, MouseKind};
use super::*;
use crate::keymap::{Host, Key, Mods, alt, chord, ctrl, plain};
use crate::theme::ColorDepth;

/// Test shorthand; everything still goes through `Editor::handle`.
trait Drive {
    fn handle_key(&mut self, c: Chord);
    fn handle_paste(&mut self, text: &str);
    fn handle_mouse(&mut self, m: MouseInput, at: Instant);
    fn handle_focus_gained(&mut self);
    fn handle_tick(&mut self);
}

impl Drive for Editor {
    fn handle_key(&mut self, c: Chord) {
        self.handle(Input::Key(c), Instant::now());
    }
    fn handle_paste(&mut self, text: &str) {
        self.handle(Input::Paste(text.to_owned()), Instant::now());
    }
    fn handle_mouse(&mut self, m: MouseInput, at: Instant) {
        self.handle(Input::Mouse(m), at);
    }
    fn handle_focus_gained(&mut self) {
        self.handle(Input::FocusGained, Instant::now());
    }
    fn handle_tick(&mut self) {
        self.handle(Input::Tick, Instant::now());
    }
}

fn env(host: Host) -> Env {
    Env { keys: KeyEnv { host, kitty: true }, vscode_cli: false, colors: None, depth: ColorDepth::TrueColor }
}

fn editor() -> Editor {
    Editor::new(&Config::default(), env(Host::Other), (80, 24))
}

fn editor_with(path: &Path) -> Editor {
    let mut ed = editor();
    ed.open_initial(&[OpenRequest { path: path.to_owned(), line: None, col: None }]);
    ed
}

fn type_str(ed: &mut Editor, s: &str) {
    for c in s.chars() {
        let key = if c == '\n' { plain(Key::Enter) } else { plain(Key::Char(c)) };
        ed.handle_key(key);
    }
}

fn text(ed: &Editor) -> String {
    ed.buf().text().to_string()
}

fn selected(ed: &Editor) -> Vec<String> {
    ed.buf().sels.iter().map(|s| ed.buf().text().slice(s.range()).to_string()).collect()
}

/// Draws a frame and returns the screen as lines of text.
fn draw(ed: &mut Editor) -> Vec<String> {
    let mut term = Terminal::new(TestBackend::new(ed.size.0, ed.size.1)).unwrap();
    term.draw(|f| crate::ui::render(f, ed)).unwrap();
    let buf = term.backend().buffer().clone();
    (0..buf.area.height)
        .map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol().to_owned()).collect::<String>())
        .collect()
}

fn click(ed: &mut Editor, col: u16, row: u16, at: Instant) {
    let ev = MouseInput { kind: MouseKind::Down(Button::Left), col, row, shift: false, alt: false, ctrl: false };
    ed.handle_mouse(ev, at);
    ed.handle_mouse(MouseInput { kind: MouseKind::Up(Button::Left), ..ev }, at);
}

#[test]
fn typing_and_saving_writes_the_file_and_clears_modified() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("note.txt");
    std::fs::write(&path, "world\n").unwrap();
    let mut ed = editor_with(&path);
    type_str(&mut ed, "Hello ");
    assert!(ed.buf().modified());
    ed.handle_key(ctrl('s'));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "Hello world\n");
    assert!(!ed.buf().modified());
}

#[test]
fn undoing_back_to_the_saved_state_is_unmodified() {
    let mut ed = editor();
    type_str(&mut ed, "abc");
    ed.handle_key(ctrl('z'));
    assert_eq!(text(&ed), "");
    assert!(!ed.buf().modified());
}

#[test]
fn quitting_with_unsaved_work_asks_first() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("f.txt");
    std::fs::write(&path, "x").unwrap();

    let mut ed = editor_with(&path);
    type_str(&mut ed, "changed ");
    ed.handle_key(ctrl('q'));
    assert!(!ed.quit, "must not quit before an answer");
    ed.handle_key(plain(Key::Esc));
    assert!(!ed.quit, "cancel keeps editing");

    ed.handle_key(ctrl('q'));
    ed.handle_key(plain(Key::Char('y')));
    assert!(ed.quit);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "changed x");

    let mut ed = editor_with(&path);
    type_str(&mut ed, "discard me");
    ed.handle_key(ctrl('q'));
    ed.handle_key(plain(Key::Char('n')));
    assert!(ed.quit);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "changed x");
}

#[test]
fn saving_an_untitled_buffer_asks_for_a_name_then_continues_quitting() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("new.txt");
    let mut ed = editor();
    type_str(&mut ed, "draft");
    ed.handle_key(ctrl('q'));
    ed.handle_key(plain(Key::Char('y')));
    type_str(&mut ed, path.to_str().unwrap());
    ed.handle_key(plain(Key::Enter));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "draft");
    assert!(ed.quit);
}

#[test]
fn saving_over_a_file_changed_elsewhere_needs_confirmation() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("shared.txt");
    std::fs::write(&path, "v1").unwrap();
    let mut ed = editor_with(&path);
    type_str(&mut ed, "mine ");
    std::thread::sleep(Duration::from_millis(20));
    std::fs::write(&path, "someone else's v2").unwrap();
    ed.handle_key(ctrl('s'));
    assert!(matches!(ed.mode, Mode::Confirm(_)));
    ed.handle_key(plain(Key::Char('n')));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "someone else's v2");
    ed.handle_key(ctrl('s'));
    ed.handle_key(plain(Key::Char('y')));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "mine v1");
}

#[test]
fn unmodified_buffers_follow_changes_on_disk_when_focus_returns() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("live.txt");
    std::fs::write(&path, "old").unwrap();
    let mut ed = editor_with(&path);
    std::thread::sleep(Duration::from_millis(20));
    std::fs::write(&path, "new content").unwrap();
    ed.handle_focus_gained();
    assert_eq!(text(&ed), "new content");
}

#[test]
fn incremental_find_selects_matches_and_wraps() {
    let mut ed = editor();
    type_str(&mut ed, "one foo two foo three");
    ed.handle_key(ctrl('a'));
    ed.handle_key(plain(Key::Left));
    ed.handle_key(ctrl('f'));
    type_str(&mut ed, "foo");
    assert_eq!(ed.buf().sels.primary().range(), 4..7);
    ed.handle_key(plain(Key::Enter));
    assert_eq!(ed.buf().sels.primary().range(), 12..15);
    ed.handle_key(plain(Key::Enter));
    assert_eq!(ed.buf().sels.primary().range(), 4..7, "wraps around");
    ed.handle_key(plain(Key::Esc));
    assert!(matches!(ed.mode, Mode::Edit));
    ed.handle_key(plain(Key::F(3)));
    assert_eq!(ed.buf().sels.primary().range(), 12..15, "F3 continues the search");
}

#[test]
fn replace_all_is_one_undo_step() {
    let mut ed = editor();
    type_str(&mut ed, "a-a-a");
    ed.handle_key(ctrl('r'));
    type_str(&mut ed, "a");
    ed.handle_key(plain(Key::Tab));
    type_str(&mut ed, "bb");
    ed.handle_key(alt('a'));
    assert_eq!(text(&ed), "bb-bb-bb");
    ed.handle_key(plain(Key::Esc));
    ed.handle_key(ctrl('z'));
    assert_eq!(text(&ed), "a-a-a");
}

#[test]
fn regex_replace_expands_groups() {
    let mut ed = editor();
    type_str(&mut ed, "x=1 y=2");
    ed.handle_key(ctrl('r'));
    ed.handle_key(alt('r'));
    type_str(&mut ed, r"(\w)=(\d)");
    ed.handle_key(plain(Key::Tab));
    type_str(&mut ed, "$2=$1");
    ed.handle_key(alt('a'));
    assert_eq!(text(&ed), "1=x 2=y");
}

#[test]
fn multi_cursor_editing_via_next_occurrence() {
    let mut ed = editor();
    type_str(&mut ed, "let foo = foo + bar;");
    ed.handle_key(chord(Key::Home, Mods::NONE));
    for _ in 0..5 {
        ed.handle_key(plain(Key::Right));
    }
    ed.handle_key(ctrl('d'));
    ed.handle_key(ctrl('d'));
    assert_eq!(selected(&ed), vec!["foo", "foo"]);
    type_str(&mut ed, "qux");
    assert_eq!(text(&ed), "let qux = qux + bar;");
    ed.handle_key(plain(Key::Esc));
    assert_eq!(ed.buf().sels.len(), 1);
}

#[test]
fn find_can_turn_every_match_into_a_cursor() {
    let mut ed = editor();
    type_str(&mut ed, "a1 a2 a3");
    ed.handle_key(ctrl('f'));
    type_str(&mut ed, "a");
    ed.handle_key(chord(Key::Char('l'), Mods::ALT_SHIFT));
    assert!(matches!(ed.mode, Mode::Edit));
    type_str(&mut ed, "b");
    assert_eq!(text(&ed), "b1 b2 b3");
}

#[test]
fn copy_paste_round_trips_through_the_system_clipboard() {
    let mut ed = editor();
    type_str(&mut ed, "line one\nline two");
    ed.handle_key(ctrl('c'));
    let effects = ed.take_effects();
    assert_eq!(effects, vec![Effect::Clipboard("line two\n".into())], "line copied to the system clipboard");
    // VS Code turns Ctrl+V into a bracketed paste of that clipboard; it must
    // still paste as a whole line above the cursor.
    ed.handle_paste("line two\n");
    assert_eq!(text(&ed), "line one\nline two\nline two");
}

#[test]
fn foreign_pastes_insert_verbatim_with_normalised_breaks() {
    let mut ed = editor();
    ed.handle_paste("a\r\nb");
    assert_eq!(text(&ed), "a\nb");
}

#[test]
fn go_to_line_prompt_moves_the_cursor() {
    let mut ed = editor();
    type_str(&mut ed, "a\nbb\nccc");
    ed.handle_key(ctrl('l'));
    type_str(&mut ed, "2:2");
    ed.handle_key(plain(Key::Enter));
    assert_eq!(ed.buf().sels.primary().head, CharIdx(3));
    ed.handle_key(ctrl('l'));
    type_str(&mut ed, "nonsense");
    ed.handle_key(plain(Key::Enter));
    assert!(matches!(ed.mode, Mode::Prompt(_)), "bad input keeps the prompt open");
}

#[test]
fn the_palette_runs_commands_by_name() {
    let mut ed = editor();
    let before = ed.settings.line_numbers;
    ed.handle_key(ctrl('p'));
    type_str(&mut ed, "line numbers");
    ed.handle_key(plain(Key::Enter));
    assert_eq!(ed.settings.line_numbers, !before);
    assert!(matches!(ed.mode, Mode::Edit));
}

#[test]
fn mouse_clicks_place_and_select() {
    let mut ed = editor();
    type_str(&mut ed, "hello world\nsecond line");
    draw(&mut ed);
    let text_area = ed.screen().text;
    let t0 = Instant::now();
    click(&mut ed, text_area.x + 6, text_area.y, t0);
    assert_eq!(ed.buf().sels.primary().head, CharIdx(6));
    click(&mut ed, text_area.x + 7, text_area.y, t0 + Duration::from_millis(500));
    click(&mut ed, text_area.x + 7, text_area.y, t0 + Duration::from_millis(600));
    assert_eq!(selected(&ed), vec!["world"], "double click selects the word");
    click(&mut ed, text_area.x + 7, text_area.y, t0 + Duration::from_millis(700));
    assert_eq!(selected(&ed), vec!["hello world\n"], "triple click selects the line");
}

#[test]
fn dragging_selects_and_alt_click_adds_cursors() {
    let mut ed = editor();
    type_str(&mut ed, "abcdef\nghijkl");
    draw(&mut ed);
    let a = ed.screen().text;
    let down = MouseInput { kind: MouseKind::Down(Button::Left), col: a.x + 1, row: a.y, shift: false, alt: false, ctrl: false };
    ed.handle_mouse(down, Instant::now());
    ed.handle_mouse(MouseInput { kind: MouseKind::Drag(Button::Left), col: a.x + 3, row: a.y + 1, ..down }, Instant::now());
    ed.handle_mouse(MouseInput { kind: MouseKind::Up(Button::Left), ..down }, Instant::now());
    assert_eq!(selected(&ed), vec!["bcdef\nghi"]);

    click(&mut ed, a.x, a.y, Instant::now() + Duration::from_secs(5));
    let alt_click = MouseInput { kind: MouseKind::Down(Button::Left), col: a.x, row: a.y + 1, shift: false, alt: true, ctrl: false };
    ed.handle_mouse(alt_click, Instant::now() + Duration::from_secs(10));
    assert_eq!(ed.buf().sels.len(), 2);
    type_str(&mut ed, ">");
    assert_eq!(text(&ed), ">abcdef\n>ghijkl");
}

#[test]
fn clicking_a_shortcut_bar_cell_runs_its_command() {
    let mut ed = editor();
    draw(&mut ed);
    let items = ed.bar_items();
    let cells = super::bar::cells(&items, ed.screen().bar);
    let i = items.iter().position(|it| it.label == "Find").unwrap();
    click(&mut ed, cells[i].x + 2, cells[i].y, Instant::now());
    assert!(matches!(ed.mode, Mode::Find(_)));
}

#[test]
fn the_shortcut_bar_shows_keys_that_work_in_the_terminal() {
    let mut plain_term = editor();
    let screen = draw(&mut plain_term).join("\n");
    assert!(screen.contains("Ctrl+F") && screen.contains("Find"));
    assert!(screen.contains("Ctrl+Q") && screen.contains("Quit"));

    let mut vscode = Editor::new(&Config::default(), env(Host::VSCODE_DEFAULTS), (80, 24));
    let screen = draw(&mut vscode).join("\n");
    assert!(screen.contains("Alt+F"), "VS Code takes Ctrl+F for its own find widget");
    assert!(screen.contains("Alt+Q"));
    assert!(!screen.contains("Ctrl+F "));
    assert!(screen.contains("Ctrl+S"), "unaffected chords stay canonical");
}

#[test]
fn panels_show_their_own_shortcuts() {
    let mut ed = editor();
    ed.handle_key(ctrl('f'));
    let screen = draw(&mut ed).join("\n");
    assert!(screen.contains("Match case") && screen.contains("Close"));
    assert!(!screen.contains("Quit"));
}

#[test]
fn source_code_is_highlighted() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.rs");
    std::fs::write(&path, "fn main() {}\n").unwrap();
    let mut ed = editor_with(&path);
    let mut term = Terminal::new(TestBackend::new(80, 24)).unwrap();
    term.draw(|f| crate::ui::render(f, &mut ed)).unwrap();
    let a = ed.screen().text;
    let buf = term.backend().buffer();
    let fg = |dx: u16| buf[(a.x + dx, a.y)].fg;
    assert!(matches!(fg(0), Color::Rgb(..)), "the `fn` keyword is coloured");
    assert_ne!(fg(0), fg(3), "keyword and function name differ");
}

#[test]
fn status_line_reports_position_and_cursors() {
    let mut ed = editor();
    type_str(&mut ed, "ab\ncd");
    let screen = draw(&mut ed).join("\n");
    assert!(screen.contains("Ln 2, Col 3"));
    ed.handle_key(chord(Key::Up, Mods::CTRL_ALT));
    let screen = draw(&mut ed).join("\n");
    assert!(screen.contains("2 cursors"));
}

#[test]
fn closing_the_last_buffer_quits() {
    let mut ed = editor();
    ed.handle_key(alt('w'));
    assert!(ed.quit);
}

#[test]
fn soft_wrap_keeps_long_lines_on_screen() {
    let mut ed = Editor::new(&Config::default(), env(Host::Other), (30, 12));
    let long = "word ".repeat(20);
    type_str(&mut ed, &long);
    ed.handle_key(chord(Key::Char('z'), Mods::ALT));
    let screen = draw(&mut ed);
    let rows_with_words = screen.iter().filter(|l| l.contains("word")).count();
    assert!(rows_with_words >= 4, "{screen:#?}");
}

// ----- regressions found in review ---------------------------------------

#[test]
fn reloading_never_reuses_stale_search_results() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("r.txt");
    std::fs::write(&path, "foo zz XXXXXXXXXXXXXXXXXXXX").unwrap();
    let mut ed = editor_with(&path);
    ed.handle_key(ctrl('f'));
    type_str(&mut ed, "foo");
    ed.handle_key(plain(Key::Esc));
    std::thread::sleep(Duration::from_millis(20));
    std::fs::write(&path, "aaaa bbbb foo").unwrap();
    ed.handle_focus_gained();
    ed.handle_key(ctrl('r'));
    ed.handle_key(plain(Key::Tab));
    type_str(&mut ed, "Q");
    ed.handle_key(alt('a'));
    assert_eq!(text(&ed), "aaaa bbbb Q");
}

#[test]
fn input_between_frames_never_sees_a_view_past_the_end() {
    let mut ed = editor();
    type_str(&mut ed, &"line\n".repeat(500));
    draw(&mut ed);
    // Delete everything and scroll and click before the next frame is drawn.
    ed.handle_key(ctrl('a'));
    ed.handle_key(plain(Key::Backspace));
    let a = ed.screen().text;
    click(&mut ed, a.x + 1, a.y, Instant::now());
    assert_eq!(text(&ed), "");

    // Soft wrap lays out every row it steps over.
    type_str(&mut ed, &"word ".repeat(2000));
    ed.handle_key(chord(Key::Char('z'), Mods::ALT));
    draw(&mut ed);
    ed.handle_key(ctrl('a'));
    ed.handle_key(plain(Key::Backspace));
    let wheel = MouseInput { kind: MouseKind::ScrollDown, col: a.x + 1, row: a.y, shift: false, alt: false, ctrl: false };
    ed.handle_mouse(wheel, Instant::now());
    ed.handle_key(plain(Key::PageDown));
}

#[test]
fn save_as_saves_the_buffer_that_asked_even_after_switching_tabs() {
    let dir = tempfile::tempdir().unwrap();
    let other = dir.path().join("other.txt");
    std::fs::write(&other, "OTHER").unwrap();
    let mut ed = editor();
    type_str(&mut ed, "draft");
    ed.open_initial(&[OpenRequest { path: other.clone(), line: None, col: None }]);
    ed.active = 0;
    ed.handle_key(ctrl('q'));
    ed.handle_key(plain(Key::Char('y')));
    // While the Save As prompt is open, click the other tab.
    draw(&mut ed);
    let tab = ed.tab_spans().into_iter().find(|s| ed.buffers[s.index].path.as_deref() == Some(other.as_path())).unwrap();
    let ev = MouseInput { kind: MouseKind::Down(Button::Left), col: tab.x + 1, row: 0, shift: false, alt: false, ctrl: false };
    ed.handle_mouse(ev, Instant::now());
    let target = dir.path().join("draft.txt");
    type_str(&mut ed, target.to_str().unwrap());
    ed.handle_key(plain(Key::Enter));
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "draft");
    assert_eq!(std::fs::read_to_string(&other).unwrap(), "OTHER");
}

#[test]
fn a_failed_save_as_keeps_the_original_file_name() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("notes.txt");
    std::fs::write(&path, "n").unwrap();
    let mut ed = editor_with(&path);
    type_str(&mut ed, "x");
    ed.handle_key(alt('s'));
    type_str(&mut ed, dir.path().join("missing/notes.txt").to_str().unwrap());
    ed.handle_key(plain(Key::Enter));
    assert_eq!(ed.buf().path.as_deref(), Some(path.as_path()));
    ed.handle_key(ctrl('s'));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "xn");
}

#[test]
fn saving_from_a_question_does_not_drop_the_pending_quit() {
    let mut ed = editor();
    type_str(&mut ed, "draft");
    ed.handle_key(ctrl('q'));
    ed.handle_key(ctrl('s'));
    assert!(matches!(ed.mode, Mode::Confirm(_)), "the question stays until answered");
}

#[test]
fn dragging_in_a_terminal_too_small_for_text_is_harmless() {
    let mut ed = editor();
    type_str(&mut ed, "abc");
    let down = MouseInput { kind: MouseKind::Down(Button::Left), col: 5, row: 1, shift: false, alt: false, ctrl: false };
    ed.handle_mouse(down, Instant::now());
    ed.handle(Input::Resize(80, 2), Instant::now());
    ed.handle_mouse(MouseInput { kind: MouseKind::Drag(Button::Left), row: 5, ..down }, Instant::now());
    ed.handle_tick();
}

#[test]
fn shifted_letters_type_exactly_what_the_keyboard_produced() {
    let mut ed = editor();
    for c in ['İ', 'ẞ', 'ϴ', 'A'] {
        let ev = crossterm::event::KeyEvent::new(crossterm::event::KeyCode::Char(c), crossterm::event::KeyModifiers::SHIFT);
        ed.handle_key(Chord::from_event(ev, false).unwrap());
    }
    assert_eq!(text(&ed), "İẞϴA");
}
