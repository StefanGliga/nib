//! Find and replace over a document.

use std::ops::Range;

use regex::{Regex, RegexBuilder};
use ropey::Rope;

use crate::text::CharIdx;

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchOptions {
    pub case_sensitive: bool,
    pub regex: bool,
    pub whole_word: bool,
}

/// A compiled, non-empty search.
#[derive(Clone, Debug)]
pub struct Query {
    re: Regex,
    regex: bool,
}

/// More matches than this are counted as "N+" and not all highlighted; it
/// keeps a pathological pattern on a huge file from stalling typing.
pub const MATCH_LIMIT: usize = 100_000;

impl Query {
    /// Compiles a pattern; `Ok(None)` for an empty pattern.
    pub fn compile(pattern: &str, opts: SearchOptions) -> Result<Option<Self>, String> {
        if pattern.is_empty() {
            return Ok(None);
        }
        let body = if opts.regex { pattern.to_owned() } else { regex::escape(pattern) };
        let body = if opts.whole_word { format!(r"\b(?:{body})\b") } else { body };
        RegexBuilder::new(&body)
            .case_insensitive(!opts.case_sensitive)
            .multi_line(true)
            .build()
            .map(|re| Some(Self { re, regex: opts.regex }))
            .map_err(|e| match e {
                regex::Error::Syntax(s) => s.lines().last().unwrap_or("invalid pattern").trim().to_owned(),
                other => other.to_string(),
            })
    }

    /// All non-empty matches in document order, as char ranges, up to `MATCH_LIMIT`.
    pub fn find_all(&self, text: &Rope, haystack: &str) -> Vec<Range<CharIdx>> {
        self.re
            .find_iter(haystack)
            .filter(|m| !m.is_empty())
            .take(MATCH_LIMIT)
            .map(|m| CharIdx(text.byte_to_char(m.start()))..CharIdx(text.byte_to_char(m.end())))
            .collect()
    }

    /// The text that replaces the match at `range`: `$1`-style references
    /// expand in regex mode, literal mode inserts the replacement verbatim.
    pub fn expand(&self, text: &Rope, haystack: &str, range: &Range<CharIdx>, replacement: &str) -> String {
        if !self.regex {
            return replacement.to_owned();
        }
        let start = text.char_to_byte(range.start.0);
        match self.re.captures_at(haystack, start) {
            Some(caps) => {
                let mut out = String::new();
                caps.expand(replacement, &mut out);
                out
            }
            None => replacement.to_owned(),
        }
    }
}

/// Index of the first match at or after `from`, wrapping to the start.
pub fn next_match(matches: &[Range<CharIdx>], from: CharIdx) -> Option<usize> {
    if matches.is_empty() {
        return None;
    }
    Some(matches.partition_point(|m| m.start < from) % matches.len())
}

/// Index of the last match starting before `from`, wrapping to the end.
pub fn prev_match(matches: &[Range<CharIdx>], from: CharIdx) -> Option<usize> {
    if matches.is_empty() {
        return None;
    }
    let i = matches.partition_point(|m| m.start < from);
    Some(if i == 0 { matches.len() - 1 } else { i - 1 })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find(text: &str, pattern: &str, opts: SearchOptions) -> Vec<(usize, usize)> {
        let rope = Rope::from_str(text);
        let q = Query::compile(pattern, opts).unwrap().unwrap();
        q.find_all(&rope, text).into_iter().map(|r| (r.start.0, r.end.0)).collect()
    }

    #[test]
    fn literal_search_escapes_regex_syntax_and_ignores_case_by_default() {
        assert_eq!(find("a.b A.B axb", "a.b", SearchOptions::default()), vec![(0, 3), (4, 7)]);
    }

    #[test]
    fn options_narrow_the_matches() {
        let case = SearchOptions { case_sensitive: true, ..Default::default() };
        assert_eq!(find("Foo foo", "foo", case), vec![(4, 7)]);
        let word = SearchOptions { whole_word: true, ..Default::default() };
        assert_eq!(find("cat catalog cat", "cat", word), vec![(0, 3), (12, 15)]);
        let re = SearchOptions { regex: true, ..Default::default() };
        assert_eq!(find("a1 b22 c", r"\d+", re), vec![(1, 2), (4, 6)]);
    }

    #[test]
    fn match_positions_are_in_chars_not_bytes() {
        assert_eq!(find("日本語 abc", "abc", SearchOptions::default()), vec![(4, 7)]);
    }

    #[test]
    fn empty_matches_are_skipped_and_bad_patterns_explain_themselves() {
        let re = SearchOptions { regex: true, ..Default::default() };
        assert_eq!(find("aab", "a*", re), vec![(0, 2)]);
        assert!(Query::compile("(", re).is_err());
        assert!(Query::compile("", re).unwrap().is_none());
    }

    #[test]
    fn regex_replacements_expand_groups_but_literal_ones_do_not() {
        let text = "key=value";
        let rope = Rope::from_str(text);
        let re = Query::compile(r"(\w+)=(\w+)", SearchOptions { regex: true, ..Default::default() }).unwrap().unwrap();
        let m = re.find_all(&rope, text).remove(0);
        assert_eq!(re.expand(&rope, text, &m, "$2=$1"), "value=key");
        let lit = Query::compile("key", SearchOptions::default()).unwrap().unwrap();
        let m = lit.find_all(&rope, text).remove(0);
        assert_eq!(lit.expand(&rope, text, &m, "$1"), "$1");
    }

    #[test]
    fn navigation_wraps_around() {
        let ms = vec![CharIdx(2)..CharIdx(3), CharIdx(8)..CharIdx(9)];
        assert_eq!(next_match(&ms, CharIdx(0)), Some(0));
        assert_eq!(next_match(&ms, CharIdx(3)), Some(1));
        assert_eq!(next_match(&ms, CharIdx(9)), Some(0));
        assert_eq!(prev_match(&ms, CharIdx(8)), Some(0));
        assert_eq!(prev_match(&ms, CharIdx(2)), Some(1));
    }
}
