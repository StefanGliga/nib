//! Language detection and incremental syntax highlighting.

use std::collections::HashMap;
use std::path::Path;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use ropey::Rope;
use syntect::highlighting::{HighlightIterator, HighlightState, Highlighter as ThemeHighlighter, Style};
use syntect::parsing::{ParseState, ScopeStack, SyntaxReference, SyntaxSet};

use crate::text::ops::CommentStyle;

fn syntax_set() -> &'static SyntaxSet {
    static SET: OnceLock<SyntaxSet> = OnceLock::new();
    SET.get_or_init(two_face::syntax::extra_newlines)
}

#[derive(Copy, Clone, Debug)]
pub struct Language {
    syntax: &'static SyntaxReference,
}

impl PartialEq for Language {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self.syntax, other.syntax)
    }
}

impl Language {
    pub fn plain() -> Self {
        Self { syntax: syntax_set().find_syntax_plain_text() }
    }

    /// Picks a language from the file name (extension or well-known names
    /// like `Makefile`), falling back to the first line (shebangs, modelines).
    pub fn detect(path: Option<&Path>, first_line: &str) -> Self {
        let set = syntax_set();
        let by_name = path.and_then(|p| {
            let file_name = p.file_name()?.to_str()?;
            let ext = p.extension().and_then(|e| e.to_str());
            set.find_syntax_by_extension(file_name).or_else(|| ext.and_then(|e| set.find_syntax_by_extension(e)))
        });
        let syntax = by_name.or_else(|| set.find_syntax_by_first_line(first_line)).unwrap_or_else(|| set.find_syntax_plain_text());
        Self { syntax }
    }

    pub fn name(&self) -> &'static str {
        &self.syntax.name
    }

    pub fn is_plain(&self) -> bool {
        *self == Self::plain()
    }

    pub fn comment(&self) -> Option<CommentStyle> {
        use CommentStyle::{Block, Line};
        Some(match self.name() {
            "Rust" | "C" | "C++" | "C#" | "Java" | "JavaScript" | "JavaScript (Babel)" | "TypeScript"
            | "TypeScriptReact" | "Go" | "Gomod" | "Swift" | "Kotlin" | "Scala" | "Dart" | "Groovy" | "D"
            | "Objective-C" | "Objective-C++" | "PHP" | "PHP Source" | "Zig" | "Odin" | "Solidity"
            | "Protocol Buffer" | "GLSL" | "WGSL" | "jsonnet" | "QML" | "F#" | "Less" | "SCSS" | "Stylus"
            | "Verilog" | "SystemVerilog" | "Pascal" | "ActionScript" | "CUE" | "Graphviz (DOT)" | "Typst"
            | "Typst Code" | "GraphQL" | "JSON (Terraform)" => Line("//"),
            "Python" | "Ruby" | "Perl" | "R" | "Bourne Again Shell (bash)" | "Shell-Unix-Generic" | "Fish"
            | "Makefile" | "CMake" | "Dockerfile" | "Dockerfile (with bash)" | "YAML" | "TOML" | "Nix"
            | "PowerShell" | "Elixir" | "Julia" | "Crystal" | "Nim" | "CoffeeScript" | "Tcl" | "AWK"
            | "Apache Conf" | "nginx" | "DotENV" | "Git Ignore" | "Git Attributes" | "Git Config" | "Git Commit"
            | "Requirements.txt" | "Puppet" | "Rego" | "Salt State (SLS)" | "Terraform" | "Caddyfile"
            | "Crontab" | "GDScript (Godot Engine)" | "Vyper" | "Robot Framework" | "Ninja" | "SSH Config"
            | "SSHD Config" | "Hosts File" | "fstab" | "Java Properties" | "JQ" | "Protocol Buffer (TEXT)"
            | "gnuplot" | "Gosum" => Line("#"),
            "SQL" | "Lua" | "Haskell" | "Ada" | "Elm" | "PureScript" | "Idris" | "Cabal" | "VHDL"
            | "AppleScript" | "Lean 4" => Line("--"),
            "Lisp" | "Clojure" | "Racket" | "x86_64 Assembly" | "ARM Assembly" | "INI" | "LLVM" | "NSIS" => {
                Line(";")
            }
            "LaTeX" | "TeX" | "Erlang" | "MATLAB" | "BibTeX" => Line("%"),
            "VimL" => Line("\""),
            "Fortran (Modern)" => Line("!"),
            "Batch File" => Line("REM"),
            "HTML" | "XML" | "Markdown" | "MultiMarkdown" | "Vue Component" | "Svelte" => Block("<!--", "-->"),
            "CSS" => Block("/*", "*/"),
            "OCaml" | "SML" => Block("(*", "*)"),
            "Jinja2" | "HTML (Jinja2)" | "HTML (Twig)" => Block("{#", "#}"),
            _ => return None,
        })
    }
}

/// A highlighted run within a line: style applies up to byte `end`.
#[derive(Clone, Debug)]
pub struct Span {
    pub end: usize,
    pub style: Style,
}

/// Lines longer than this are left unhighlighted: regex grammars can be
/// quadratic on minified files, and colour is of little use there anyway.
const LONG_LINE_BYTES: usize = 20_000;
/// Parser state is remembered at the start of every this-many lines.
const CHECKPOINT: usize = 64;
/// How far above a line to start parsing when guessing its highlighting.
const SYNC_LINES: usize = 150;
/// Highlighted lines kept around for redrawing; beyond this the cache resets.
const SPAN_CACHE_LIMIT: usize = 4096;

type State = (ParseState, HighlightState);

/// Per-buffer highlighting.
///
/// Exact highlighting needs the parser state at the start of a line, which
/// depends on every line above. States are kept at checkpoints and extended
/// toward the viewport in small slices of idle time ([`Highlighter::advance`]),
/// so the editor never blocks on a big file. Lines beyond the exact frontier
/// are shown with a guess: parsed from a fresh state a little above them,
/// which is right except inside long multi-line constructs, and is replaced
/// once the frontier arrives.
pub struct Highlighter {
    language: Language,
    initial: State,
    /// `checkpoints[i]` is the state at the start of line `i * CHECKPOINT`.
    /// Never empty.
    checkpoints: Vec<State>,
    exact: HashMap<usize, Vec<Span>>,
    guessed: HashMap<usize, Vec<Span>>,
}

/// Highlights one line (with its line break), advancing `state` past it.
fn highlight_line(state: &mut State, src: &str, theme: &ThemeHighlighter<'_>) -> Vec<Span> {
    let (parse, highlight) = state;
    if src.len() > LONG_LINE_BYTES {
        return Vec::new();
    }
    let Ok(ops) = parse.parse_line(src, syntax_set()) else { return Vec::new() };
    let mut end = 0;
    HighlightIterator::new(highlight, &ops, src, theme)
        .map(|(style, piece)| {
            end += piece.len();
            Span { end, style }
        })
        .collect()
}

impl Highlighter {
    pub fn new(language: Language, theme: &ThemeHighlighter<'_>) -> Self {
        let initial = (ParseState::new(language.syntax), HighlightState::new(theme, ScopeStack::new()));
        Self { language, checkpoints: vec![initial.clone()], initial, exact: HashMap::new(), guessed: HashMap::new() }
    }

    pub fn language(&self) -> Language {
        self.language
    }

    pub fn invalidate_from(&mut self, line: usize) {
        self.checkpoints.truncate(line / CHECKPOINT + 1);
        self.exact.retain(|&l, _| l < line);
        self.guessed.retain(|&l, _| l < line);
    }

    fn is_exact(&self, line: usize) -> bool {
        line / CHECKPOINT < self.checkpoints.len()
    }

    /// Spans for `line`: exact if the checkpoints reach it, else a guess.
    pub fn line(&mut self, text: &Rope, line: usize, theme: &ThemeHighlighter<'_>) -> &[Span] {
        if self.language.is_plain() || line >= text.len_lines() {
            return &[];
        }
        if self.exact.len() + self.guessed.len() > SPAN_CACHE_LIMIT {
            self.exact.clear();
            self.guessed.clear();
        }
        if self.is_exact(line) {
            if !self.exact.contains_key(&line) {
                let block = line / CHECKPOINT;
                let mut state = self.checkpoints[block].clone();
                for l in block * CHECKPOINT..=line {
                    let spans = highlight_line(&mut state, &text.line(l).to_string(), theme);
                    self.exact.insert(l, spans);
                }
                if (line + 1).is_multiple_of(CHECKPOINT) && self.checkpoints.len() == (line + 1) / CHECKPOINT {
                    self.checkpoints.push(state);
                }
            }
            return self.exact.get(&line).map_or(&[], Vec::as_slice);
        }
        if !self.guessed.contains_key(&line) {
            let mut state = self.initial.clone();
            for l in line.saturating_sub(SYNC_LINES)..=line {
                let spans = highlight_line(&mut state, &text.line(l).to_string(), theme);
                self.guessed.insert(l, spans);
            }
        }
        self.guessed.get(&line).map_or(&[], Vec::as_slice)
    }

    /// Whether lines up to `until` are not yet exactly highlighted.
    pub fn pending(&self, text: &Rope, until: usize) -> bool {
        !self.language.is_plain() && !self.is_exact(until.min(text.len_lines() - 1))
    }

    /// Extends exact highlighting toward line `until` for at most `budget`.
    /// Returns true once it gets there, meaning guessed lines on screen
    /// should be redrawn.
    pub fn advance(&mut self, text: &Rope, until: usize, theme: &ThemeHighlighter<'_>, budget: Duration) -> bool {
        let until = until.min(text.len_lines() - 1);
        let deadline = Instant::now() + budget;
        while !self.is_exact(until) && Instant::now() < deadline {
            let block = self.checkpoints.len() - 1;
            let mut state = self.checkpoints[block].clone();
            for l in block * CHECKPOINT..(block + 1) * CHECKPOINT {
                highlight_line(&mut state, &text.line(l).to_string(), theme);
            }
            self.checkpoints.push(state);
        }
        let arrived = self.is_exact(until);
        if arrived {
            self.guessed.clear();
        }
        arrived
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_languages_by_extension_name_and_shebang() {
        assert_eq!(Language::detect(Some(Path::new("src/main.rs")), "").name(), "Rust");
        assert_eq!(Language::detect(Some(Path::new("Makefile")), "").name(), "Makefile");
        assert_eq!(Language::detect(Some(Path::new("deploy")), "#!/usr/bin/env python3").name(), "Python");
        assert!(Language::detect(Some(Path::new("notes.unknownext")), "hello").is_plain());
        assert!(Language::detect(None, "").is_plain());
    }

    #[test]
    fn common_languages_know_their_comment_syntax() {
        let comment = |p: &str| Language::detect(Some(Path::new(p)), "").comment();
        assert_eq!(comment("a.rs"), Some(CommentStyle::Line("//")));
        assert_eq!(comment("a.py"), Some(CommentStyle::Line("#")));
        assert_eq!(comment("a.toml"), Some(CommentStyle::Line("#")));
        assert_eq!(comment("a.ts"), Some(CommentStyle::Line("//")));
        assert_eq!(comment("a.sql"), Some(CommentStyle::Line("--")));
        assert_eq!(comment("a.html"), Some(CommentStyle::Block("<!--", "-->")));
        assert_eq!(comment("a.json"), None);
    }

    fn theme() -> syntect::highlighting::Theme {
        use std::str::FromStr;
        use syntect::highlighting::{Color, ScopeSelectors, StyleModifier, ThemeItem};
        let red = Color { r: 255, g: 0, b: 0, a: 255 };
        syntect::highlighting::Theme {
            scopes: vec![ThemeItem {
                scope: ScopeSelectors::from_str("comment").unwrap(),
                style: StyleModifier { foreground: Some(red), background: None, font_style: None },
            }],
            ..Default::default()
        }
    }

    #[test]
    fn distant_lines_are_guessed_then_made_exact_by_advancing() {
        let theme = theme();
        let th = ThemeHighlighter::new(&theme);
        let red = |spans: &[Span]| spans.iter().any(|s| s.style.foreground.r == 255);
        // A block comment opened far above the target line: only exact
        // highlighting (state carried from the top) knows it is a comment.
        let mut src = String::from("/*\n");
        src.push_str(&"inside\n".repeat(1000));
        src.push_str("still inside */\n");
        let text = Rope::from_str(&src);
        let target = 900;
        let mut hl = Highlighter::new(Language::detect(Some(Path::new("x.rs")), ""), &th);
        assert!(hl.pending(&text, target));
        assert!(!red(hl.line(&text, target, &th)), "a guess from nearby cannot see the opener");
        while !hl.advance(&text, target, &th, Duration::from_millis(5)) {}
        assert!(!hl.pending(&text, target));
        assert!(red(hl.line(&text, target, &th)), "exact once the frontier arrives");
    }

    #[test]
    fn multi_line_constructs_carry_state_and_edits_invalidate_it() {
        let theme = theme();
        let th = ThemeHighlighter::new(&theme);
        let red = |spans: &[Span]| spans.iter().any(|s| s.style.foreground.r == 255);
        let mut text = Rope::from_str("let a = 1;\n/* start\nstill comment\nend */\nlet b = 2;\n");
        let mut hl = Highlighter::new(Language::detect(Some(Path::new("x.rs")), ""), &th);
        assert!(red(hl.line(&text, 2, &th)), "inside the block comment");
        assert!(!red(hl.line(&text, 4, &th)), "after the block comment");
        // Turning the opener into ordinary code un-comments the following lines.
        text.remove(11..13);
        hl.invalidate_from(1);
        assert!(!red(hl.line(&text, 2, &th)));
    }
}
