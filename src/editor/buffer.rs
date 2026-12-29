//! An open file: its document, cursors, view position and caches.

use std::ops::Range;
use std::path::{Path, PathBuf};

use ropey::Rope;
use syntect::highlighting::Highlighter as ThemeHighlighter;

use crate::config::IndentChoice;
use crate::fs::{self, DiskStamp, Format, LoadIssue};
use crate::search::{Query, SearchOptions};
use crate::syntax::{Highlighter, Language};
use crate::text::document::{Document, RevisionId};
use crate::text::{CharIdx, IndentStyle, Selections};
use crate::view::VisualRow;

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct BufferId(pub u64);

/// The current search's matches, valid for one document revision.
struct MatchCache {
    pattern: String,
    options: SearchOptions,
    revision: RevisionId,
    matches: Vec<Range<CharIdx>>,
}

pub struct Buffer {
    pub id: BufferId,
    pub doc: Document,
    pub sels: Selections,
    pub path: Option<PathBuf>,
    pub format: Format,
    /// The file as we last read or wrote it; `None` if it is not on disk.
    pub stamp: Option<DiskStamp>,
    saved: RevisionId,
    /// Set when saving would lose data (the file was not valid UTF-8).
    pub read_only: bool,
    pub indent: IndentStyle,
    pub highlighter: Highlighter,
    pub top: VisualRow,
    pub left: usize,
    matches: Option<MatchCache>,
}

pub struct Opened {
    pub buffer: Buffer,
    pub issue: Option<LoadIssue>,
    pub is_new: bool,
}

fn indent_for(choice: IndentChoice, tab_width: u8, text: &Rope) -> IndentStyle {
    match choice {
        IndentChoice::Tabs => IndentStyle::Tabs,
        IndentChoice::Spaces => IndentStyle::Spaces(tab_width),
        IndentChoice::Auto => IndentStyle::detect(text).unwrap_or(IndentStyle::Spaces(tab_width)),
    }
}

impl Buffer {
    pub fn new(id: BufferId, path: Option<PathBuf>, text: Rope, format: Format, theme: &ThemeHighlighter<'_>, indent: (IndentChoice, u8)) -> Self {
        let first_line = text.lines().next().map(|l| l.to_string()).unwrap_or_default();
        let language = Language::detect(path.as_deref(), &first_line);
        let doc = Document::new(text);
        Self {
            id,
            indent: indent_for(indent.0, indent.1, doc.text()),
            saved: doc.revision(),
            doc,
            sels: Selections::point(CharIdx(0)),
            path,
            format,
            stamp: None,
            read_only: false,
            highlighter: Highlighter::new(language, theme),
            top: VisualRow::default(),
            left: 0,
            matches: None,
        }
    }

    /// Opens `path`, or starts an empty buffer for it if it does not exist.
    pub fn open(id: BufferId, path: &Path, theme: &ThemeHighlighter<'_>, indent: (IndentChoice, u8)) -> std::io::Result<Opened> {
        match fs::load(path)? {
            Some(loaded) => {
                let d = loaded.decoded;
                let mut buffer = Self::new(id, Some(path.to_owned()), Rope::from_str(&d.text), d.format, theme, indent);
                buffer.stamp = Some(loaded.stamp);
                buffer.read_only = d.issue == Some(LoadIssue::InvalidUtf8);
                Ok(Opened { buffer, issue: d.issue, is_new: false })
            }
            None => {
                let buffer = Self::new(id, Some(path.to_owned()), Rope::new(), Format::default(), theme, indent);
                Ok(Opened { buffer, issue: None, is_new: true })
            }
        }
    }

    pub fn text(&self) -> &Rope {
        self.doc.text()
    }

    pub fn modified(&self) -> bool {
        self.doc.revision() != self.saved
    }

    pub fn name(&self) -> String {
        self.path
            .as_deref()
            .and_then(Path::file_name)
            .map_or_else(|| "untitled".to_owned(), |n| n.to_string_lossy().into_owned())
    }

    pub fn language(&self) -> Language {
        self.highlighter.language()
    }

    /// Writes the buffer to its path (which must be set).
    pub fn save(&mut self) -> std::io::Result<()> {
        let path = self.path.clone().ok_or_else(|| std::io::Error::other("no file name"))?;
        self.stamp = Some(fs::save(&path, self.doc.text(), self.format)?);
        self.saved = self.doc.revision();
        self.doc.seal();
        Ok(())
    }

    /// Whether the file on disk differs from the version we last read or wrote.
    pub fn changed_on_disk(&self) -> bool {
        match (&self.path, &self.stamp) {
            (Some(path), Some(stamp)) => fs::stamp(path).ok().flatten().as_ref() != Some(stamp),
            _ => false,
        }
    }

    /// Re-reads the file, replacing the text (undo history starts afresh).
    pub fn reload(&mut self, theme: &ThemeHighlighter<'_>) -> std::io::Result<()> {
        let path = self.path.clone().ok_or_else(|| std::io::Error::other("no file name"))?;
        let Some(loaded) = fs::load(&path)? else { return Err(std::io::Error::other("file was deleted")) };
        let head = self.sels.primary().head;
        self.doc = Document::new(Rope::from_str(&loaded.decoded.text));
        self.saved = self.doc.revision();
        self.format = loaded.decoded.format;
        self.stamp = Some(loaded.stamp);
        self.read_only = loaded.decoded.issue == Some(LoadIssue::InvalidUtf8);
        self.sels = Selections::point(CharIdx(head.0.min(self.text().len_chars())));
        self.highlighter = Highlighter::new(self.language(), theme);
        Ok(())
    }

    /// Writes the buffer to a new path and, once that worked, makes it the
    /// buffer's file (re-detecting the language).
    pub fn save_as(&mut self, path: PathBuf, theme: &ThemeHighlighter<'_>) -> std::io::Result<()> {
        let stamp = fs::save(&path, self.doc.text(), self.format)?;
        let first_line = self.text().lines().next().map(|l| l.to_string()).unwrap_or_default();
        let language = Language::detect(Some(&path), &first_line);
        if language != self.language() {
            self.highlighter = Highlighter::new(language, theme);
        }
        self.path = Some(path);
        self.stamp = Some(stamp);
        // A converted copy of a non-UTF-8 file is ordinary UTF-8 text.
        self.read_only = false;
        self.saved = self.doc.revision();
        self.doc.seal();
        Ok(())
    }

    /// Brings derived state up to date after edits.
    pub fn sync_caches(&mut self) {
        if let Some(from) = self.doc.take_dirty() {
            let text = self.doc.text();
            let line = text.char_to_line(from.min(text.len_chars()));
            self.highlighter.invalidate_from(line);
        }
        self.sels = self.sels.clamped(self.doc.text().len_chars());
    }

    /// Matches of a search in this buffer, recomputed only when the search
    /// or the text changed.
    pub fn matches(&mut self, pattern: &str, options: SearchOptions) -> Result<&[Range<CharIdx>], String> {
        let revision = self.doc.revision();
        let fresh = self
            .matches
            .as_ref()
            .is_some_and(|m| m.pattern == pattern && m.options == options && m.revision == revision);
        if !fresh {
            let matches = match Query::compile(pattern, options)? {
                Some(q) => q.find_all(self.doc.text(), &self.doc.text().to_string()),
                None => Vec::new(),
            };
            self.matches = Some(MatchCache { pattern: pattern.to_owned(), options, revision, matches });
        }
        Ok(self.matches.as_ref().map_or(&[], |m| &m.matches))
    }
}
