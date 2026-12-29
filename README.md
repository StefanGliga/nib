# nib

A friendly, feature-rich terminal text editor meant to replace `nano`, and
built to feel native in VS Code's integrated terminal.

```
 Cargo.toml ×  main.rs ● ×
 1 fn main() {
 2     let greeting = "hello";
 3     println!("{greeting}, world"); // greet
 4 }
 5


 main.rs ●                     Ln 3, Col 44  │  Rust  │  Spaces: 4  │  LF  │  UTF-8
 Alt+H  Help     Ctrl+S  Save    Alt+F  Find        Ctrl+Z  Undo    Ctrl+C  Copy
 Alt+Q  Quit     Ctrl+O  Open    Ctrl+R  Replace    Ctrl+Y  Redo    Ctrl+V  Paste
```

## Highlights

- **Shortcut bar** at the bottom, nano style. It changes with what you do
  (editing, find/replace, prompts, questions), every cell is clickable, and
  it only ever shows keys that actually reach nib in *your* terminal.
- **Intuitive keys**: Ctrl+S/O/Z/Y/X/C/V/A/F/R/L like every desktop editor,
  plus nano habits (Ctrl+K cuts a line, Ctrl+U pastes, Alt+N toggles line
  numbers, `+LINE` on the command line).
- **Mouse**: click, drag, double-click word, triple-click line, Alt+click
  to add a cursor, Shift+click to extend (in terminals that pass it on), wheel (Shift+wheel sideways),
  gutter line selection, a draggable scrollbar, clickable tabs (middle-click
  or × closes), clickable palette and shortcut bar. Dragging past the edge
  auto-scrolls.
- **Rich colours**: syntax highlighting for ~200 languages, current line,
  matching brackets, search matches, selections. The background stays the
  terminal's own and surface tints are mixed from its real colours, so nib
  matches whatever VS Code theme you use; light and dark palettes are chosen
  automatically. 256-colour terminals get converted colours.
- **Multiple cursors**: Ctrl+D (next occurrence), Ctrl+Shift+L / Alt+Shift+L
  (all occurrences), Ctrl+Alt+↑/↓, Alt+click, or "Select all" in the find
  bar. Copy with N cursors and paste with N cursors gives each its own piece.
- **Find & replace**: incremental, match count, case / whole word / regex
  toggles, `$1` group references, replace all as one undo step.
- **Editing**: smart Home, auto-indent (with bracket expansion), indentation
  style detected per file, Tab/Shift+Tab block indent, toggle comment,
  move/duplicate/delete lines, word-wise deletion, grouped undo.
- **Command palette** (Ctrl+P / Alt+P) with fuzzy search, and a full help
  screen (F1 / Alt+H) generated from the live keymap.
- **Several files** in tabs; soft wrap; visible whitespace; optional ruler.
- **Safe with your files**: atomic saves (temp file + rename) that keep
  permissions, ownership, symlinks and hard links; CRLF and BOM round-trip;
  read-only protection for non-UTF-8 files; a warning before overwriting a
  file changed by another program, and silent reload of unmodified buffers
  when the terminal regains focus; `.save` copies of unsaved work if the
  terminal is closed or nib crashes.
- Fast: starts in ~50 ms, stays responsive on 200k-line files (highlighting
  catches up in idle time instead of blocking).

## VS Code integration

VS Code's terminal keeps many chords for itself (Ctrl+F opens its find
widget, Ctrl+K starts a chord, Ctrl+P is quick open, Ctrl+Q is "open view"
on Windows, Ctrl+G, Ctrl+J, Ctrl+↑/↓, Ctrl+PgUp/PgDn, F1, F5, F11, Alt+Z…)
and rewrites others (Alt+arrows become Ctrl+arrows, Ctrl+Backspace becomes
Ctrl+W). nib models this from VS Code's own keybinding sources:

- When `TERM_PROGRAM=vscode`, every swallowed shortcut has an
  **Alt+same-letter twin** (Alt+F find, Alt+Q quit, Alt+P palette, Alt+H
  help…), and the shortcut bar, help and palette show the twin.
- VS Code's rewrites land on the intended command (Alt+↑ still moves a line,
  Ctrl+Backspace still deletes a word).
- The **kitty keyboard protocol** (on by default in recent VS Code) is used
  when available, so Ctrl+Shift+S, Shift+Enter etc. arrive intact.
- **Clipboard**: copies go to the system clipboard through OSC 52 (works
  through WSL, SSH and dev containers); VS Code's Ctrl+V pastes the system
  clipboard into nib, and a line copied in nib still pastes as a whole line.
- **Alt+O** opens the current file in the VS Code editor at the cursor
  (`code --goto`).
- The tab title shows the file name and a ● when modified; the cursor is a
  bar; redraws use synchronized output, so nothing flickers.

On macOS, VS Code uses Cmd for its own commands, so the normal Ctrl keys
work and no twins are needed. If you SSH from a Mac into a Linux machine,
enable `terminal.integrated.macOptionIsMeta` so the Alt twins work.

Mouse selection belongs to nib; hold **Shift** while dragging to use the
terminal's own selection instead.

### Freeing VS Code's shortcuts

You can make VS Code pass its shortcuts on to programs in the terminal, then
tell nib, which then shows the usual Ctrl chords instead of the Alt twins
(the twins keep working). This releases everything nib uses except Ctrl+F,
which stays with VS Code's terminal find; nib's find is then Alt+F. In VS
Code's user `settings.json`:

```jsonc
"terminal.integrated.commandsToSkipShell": [
    "-workbench.action.quickOpen",                        // Ctrl+P
    "-workbench.action.showCommands",                     // F1, Ctrl+Shift+P
    "-workbench.action.quickOpenView",                    // Ctrl+Q
    "-workbench.action.terminal.goToRecentDirectory",     // Ctrl+G
    "-workbench.action.terminal.scrollToPreviousCommand", // Ctrl+Up
    "-workbench.action.terminal.scrollToNextCommand",     // Ctrl+Down
    "-workbench.action.terminal.focusPrevious",           // Ctrl+PgUp
    "-workbench.action.terminal.focusNext",               // Ctrl+PgDn
    "-workbench.action.terminal.sizeToContentWidth",      // Alt+Z
    "-workbench.action.terminal.resizePaneLeft",          // Ctrl+Shift+Left (Linux)
    "-workbench.action.terminal.resizePaneRight"          // Ctrl+Shift+Right (Linux)
],
"terminal.integrated.allowChords": false,                 // Ctrl+K
```

and in nib's config:

```toml
vscode_released_keys = [
    "Ctrl+K", "Ctrl+P", "Ctrl+Shift+P", "F1", "Ctrl+Q", "Ctrl+G",
    "Ctrl+Up", "Ctrl+Down", "Ctrl+PgUp", "Ctrl+PgDn", "Alt+Z",
    "Ctrl+Shift+Left", "Ctrl+Shift+Right",
]
```

The cost: while any terminal has focus, those keys no longer reach VS Code.
Quick open, VS Code's command palette, two-key Ctrl+K shortcuts
(Ctrl+K Ctrl+S…), switching terminals and jumping between commands then need
the mouse or another focused panel. The settings apply to every terminal, so
shells get these keys too (in bash, Ctrl+K deletes to the end of the line and
Ctrl+P recalls the previous command). Keep the two lists in step: nib cannot
read VS Code's settings. Leave out any line whose VS Code shortcut you want
to keep, together with its keys in nib's list. Avoid
`terminal.integrated.sendKeybindingsToShell`: it also turns VS Code's Ctrl+V
into a raw key, so pasting from other programs stops working.

## Install

```sh
cargo install --path .
```

Make it your default editor (git commits, `crontab -e`, `sudoedit`...):

```sh
export EDITOR=nib VISUAL=nib
```

## Usage

```sh
nib file.txt                 # open (or create) a file
nib +42,7 src/main.rs        # nano style: line 42, column 7
nib src/main.rs:42:7 b.py    # compiler style, several files
some-command | nib -         # edit standard input
nib --keys                   # print every shortcut as Markdown
nib --print-config           # print a documented example config
```

## Configuration

`~/.config/nib/config.toml` (or `$XDG_CONFIG_HOME/nib/config.toml`); every
key is optional:

```toml
theme = "auto"          # "auto" (match the terminal), "dark" or "light"
tab_width = 4           # display width of tabs, and spaces per indent level
indent = "auto"         # "auto" (detect per file), "tabs" or "spaces"
line_numbers = true
soft_wrap = false
show_whitespace = false
# ruler = 100           # draw a guide at this column
mouse = true
system_clipboard = true # copy via OSC 52 (works over SSH, WSL and in VS Code)
vscode_released_keys = [] # keys freed in VS Code, see "Freeing VS Code's shortcuts"
```

## Shortcuts

Generated by `nib --keys` (a test keeps this table in sync). The first key is
the one the shortcut bar shows.

<!-- keys:start -->

#### File

| Command | Keys | In VS Code's terminal |
|---|---|---|
| Save | `Ctrl+S` | `Ctrl+S` |
| Save as… | `Ctrl+Shift+S` `Alt+S` | `Ctrl+Shift+S` `Alt+S` |
| Open file… | `Ctrl+O` | `Ctrl+O` |
| New file | `Ctrl+N` `Ctrl+T` | `Ctrl+N` `Ctrl+T` |
| Close file | `Alt+W` | `Alt+W` |
| Quit | `Ctrl+Q` `Alt+Q` | `Alt+Q` |
| Next file | `Ctrl+PgDn` `Alt+.` | `Alt+.` |
| Previous file | `Ctrl+PgUp` `Alt+,` | `Alt+,` |
| Open in VS Code editor | `Alt+O` | `Alt+O` |

#### Edit

| Command | Keys | In VS Code's terminal |
|---|---|---|
| New line | `Enter` `Shift+Enter` | `Enter` `Shift+Enter` |
| Indent / insert tab | `Tab` | `Tab` |
| Outdent | `Shift+Tab` | `Shift+Tab` |
| Delete left | `Backspace` `Shift+Backspace` | `Backspace` `Shift+Backspace` |
| Delete right | `Del` | `Del` |
| Delete word left | `Ctrl+Backspace` `Ctrl+W` `Alt+Backspace` | `Ctrl+Backspace` `Ctrl+W` `Alt+Backspace` |
| Delete word right | `Ctrl+Del` `Alt+D` | `Ctrl+Del` `Alt+D` |
| Undo | `Ctrl+Z` | `Ctrl+Z` |
| Redo | `Ctrl+Y` `Ctrl+Shift+Z` | `Ctrl+Y` `Ctrl+Shift+Z` |
| Cut (line if no selection) | `Ctrl+X` `Ctrl+K` | `Ctrl+X` |
| Copy (line if no selection) | `Ctrl+C` | `Ctrl+C` |
| Paste | `Ctrl+V` `Ctrl+U` | `Ctrl+V` `Ctrl+U` |
| Duplicate line / selection | `Ctrl+Shift+D` `Alt+Shift+↓` | `Ctrl+Shift+D` `Alt+Shift+↓` |
| Delete line | `Ctrl+Shift+K` `Alt+K` | `Ctrl+Shift+K` `Alt+K` |
| Move line up | `Alt+↑` `Ctrl+↑` | `Alt+↑` |
| Move line down | `Alt+↓` `Ctrl+↓` | `Alt+↓` |
| Toggle comment | `Ctrl+/` | `Ctrl+/` |

#### Search & navigation

| Command | Keys | In VS Code's terminal |
|---|---|---|
| Find | `Ctrl+F` `Alt+F` | `Alt+F` |
| Find and replace | `Ctrl+R` `Ctrl+H` | `Ctrl+R` `Ctrl+H` |
| Find next | `F3` | `F3` |
| Find previous | `Shift+F3` | `Shift+F3` |
| Go to line… | `Ctrl+L` `Ctrl+G` | `Ctrl+L` |
| Go to matching bracket | `Ctrl+]` | `Ctrl+]` |
| Command palette | `Ctrl+P` `Alt+P` `Ctrl+Shift+P` | `Alt+P` |
| Help | `F1` `Alt+H` | `Alt+H` |

#### View

| Command | Keys | In VS Code's terminal |
|---|---|---|
| Toggle line numbers | `Alt+N` | `Alt+N` |
| Toggle soft wrap | `Alt+Z` `Alt+Shift+Z` | `Alt+Shift+Z` |
| Toggle visible whitespace | palette | palette |
| Switch colour theme | palette | palette |

#### Cursor & selection

| Command | Keys | In VS Code's terminal |
|---|---|---|
| Move character left | `←` | `←` |
| Move character right | `→` | `→` |
| Move line up | `↑` | `↑` |
| Move line down | `↓` | `↓` |
| Move word left | `Ctrl+←` `Alt+←` | `Ctrl+←` `Alt+←` |
| Move word right | `Ctrl+→` `Alt+→` | `Ctrl+→` `Alt+→` |
| Move line start | `Home` | `Home` |
| Move line end | `End` | `End` |
| Move page up | `PgUp` | `PgUp` |
| Move page down | `PgDn` | `PgDn` |
| Move file start | `Ctrl+Home` | `Ctrl+Home` |
| Move file end | `Ctrl+End` | `Ctrl+End` |
| Select character left | `Shift+←` | `Shift+←` |
| Select character right | `Shift+→` | `Shift+→` |
| Select line up | `Shift+↑` | `Shift+↑` |
| Select line down | `Shift+↓` | `Shift+↓` |
| Select word left | `Ctrl+Shift+←` `Alt+Shift+←` | `Alt+Shift+←` |
| Select word right | `Ctrl+Shift+→` `Alt+Shift+→` | `Alt+Shift+→` |
| Select line start | `Shift+Home` | `Shift+Home` |
| Select line end | `Shift+End` | `Shift+End` |
| Select page up | `Shift+PgUp` | `Shift+PgUp` |
| Select page down | `Shift+PgDn` | `Shift+PgDn` |
| Select file start | `Ctrl+Shift+Home` | `Ctrl+Shift+Home` |
| Select file end | `Ctrl+Shift+End` | `Ctrl+Shift+End` |
| Cancel / single cursor | `Esc` | `Esc` |
| Select all | `Ctrl+A` | `Ctrl+A` |
| Select line | `Alt+L` | `Alt+L` |
| Add selection at next occurrence | `Ctrl+D` | `Ctrl+D` |
| Select all occurrences | `Ctrl+Shift+L` `Alt+Shift+L` | `Ctrl+Shift+L` `Alt+Shift+L` |
| Add cursor above | `Ctrl+Alt+↑` | `Ctrl+Alt+↑` |
| Add cursor below | `Ctrl+Alt+↓` | `Ctrl+Alt+↓` |
<!-- keys:end -->

Panels have their own keys, always shown in the bar: in find, Enter / ↓ next,
Shift+Enter / ↑ previous, Alt+C case, Alt+W whole word, Alt+R regex,
Alt+Enter (or Alt+Shift+L) select all matches; in replace, Enter replaces and
moves on, Alt+A replaces all, Tab switches fields; Esc closes any panel.

## Design notes

- `src/text`: the pure core. A rope with transactional, coalescing undo
  (each content state has a revision id, which is how "modified" is exact
  even after undoing back to the saved state), multi-selection sets whose
  invariants live in the type, and editing operations that compute patches
  against one snapshot and apply them in a single pass.
- `src/keymap.rs`: chords, actions, bindings, and the key delivery model of
  VS Code and of legacy terminal encodings.
- `src/view.rs` / `src/layout.rs`: pure geometry (soft wrap, hit testing,
  screen regions) shared by drawing and the mouse.
- `src/editor`: modes (find, prompts, confirmations, palette, help), mouse,
  and the save/close/quit flows. It queues effects (clipboard, launching VS
  Code) instead of touching the terminal.
- `src/fs.rs`: safe loading and saving. `src/term.rs` and `src/main.rs`: the
  thin terminal shell.

Known limits: files must be UTF-8 (others open read-only), and very long
lines (minified files) are shown without highlighting.
