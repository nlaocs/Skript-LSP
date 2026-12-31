//! Original byte ranges. Encoding conversions belong to clients.
use skript_parser::{TextRange, physical_lines};

/// Parser line contents, including an insertion point after the last terminator.
pub struct Lines(Vec<TextRange>);

impl Lines {
    pub fn new(source: &str) -> Self {
        let mut lines: Vec<_> = physical_lines(source)
            .into_iter()
            .map(|line| line.content_range)
            .collect();
        if source.is_empty() || source.ends_with(['\r', '\n']) {
            lines.push(TextRange::empty(source.len()));
        }
        Self(lines)
    }

    pub fn get(&self, line: usize) -> Option<TextRange> {
        self.0.get(line).copied()
    }

    /// The caller checks character boundaries. Never splits a CRLF.
    pub fn at(&self, offset: usize) -> Option<(usize, TextRange)> {
        let index = self
            .0
            .partition_point(|range| range.start <= offset)
            .checked_sub(1)?;
        let range = self.get(index)?;
        (offset <= range.end).then_some((index, range))
    }
}

use std::collections::HashSet;

#[derive(Clone, Copy)]
pub enum Lexical {
    Code(bool),
    String,
    Variable(usize),
    Comment,
}
pub fn lexical_context(text: &str) -> Lexical {
    let mut cursor = LexicalCursor::new(text);
    while cursor.next().is_some() {}
    cursor.state()
}

/// Possible local variable spans, independent of the selected expression tree.
/// A lexical match can veto an edit, but cannot authorize one.
fn local_variable_spans(source: &str, code: &[TextRange]) -> Option<HashSet<TextRange>> {
    let mut spans = HashSet::new();
    for range in code {
        let line = source.get(range.start..range.end)?;
        if line.contains(['\r', '\n']) {
            return None;
        }
        let mut cursor = LexicalCursor::new(line);
        while let Some(event) = cursor.next() {
            if let Lexical::Variable(start) = event.state
                && event.character == '}'
                && matches!(cursor.state(), Lexical::Code(_))
                && line[start + 1..event.offset]
                    .trim_start_matches(|c: char| c <= ' ')
                    .starts_with('_')
            {
                spans.insert(TextRange::new(
                    range.start + start,
                    range.start + event.offset + 1,
                ));
            }
        }
        if !matches!(cursor.state(), Lexical::Code(false) | Lexical::Comment) {
            return None;
        }
    }
    Some(spans)
}

pub struct Event {
    pub offset: usize,
    pub character: char,
    pub state: Lexical,
    pub depth: usize,
    pub after_depth: usize,
}
pub struct LexicalCursor<'a> {
    text: &'a str,
    offset: usize,
    frames: Vec<Lexical>,
}
impl<'a> LexicalCursor<'a> {
    pub fn new(text: &'a str) -> Self {
        Self {
            text,
            offset: 0,
            frames: vec![Lexical::Code(false)],
        }
    }
    pub fn state(&self) -> Lexical {
        *self.frames.last().unwrap()
    }
    pub fn depth(&self) -> usize {
        self.frames.len()
    }
}
impl Iterator for LexicalCursor<'_> {
    type Item = Event;
    fn next(&mut self) -> Option<Event> {
        if self.offset == self.text.len() || matches!(self.state(), Lexical::Comment) {
            return None;
        }
        let offset = self.offset;
        let character = self.text[offset..].chars().next()?;
        let state = self.state();
        let depth = self.frames.len();
        let doubled = self.text.as_bytes().get(offset + 1) == Some(&(character as u8));
        let mut advance = character.len_utf8();
        match state {
            Lexical::Code(interpolation) => match character {
                '%' if interpolation => {
                    self.frames.pop();
                }
                '"' => self.frames.push(Lexical::String),
                '{' => self.frames.push(Lexical::Variable(offset)),
                '#' if !interpolation && doubled => advance += 1,
                '#' if !interpolation => *self.frames.last_mut().unwrap() = Lexical::Comment,
                _ => {}
            },
            Lexical::String => match character {
                '"' | '%' if doubled => advance += 1,
                '"' => {
                    self.frames.pop();
                }
                '%' => self.frames.push(Lexical::Code(true)),
                _ => {}
            },
            Lexical::Variable(start) => match character {
                // Nested braces remain part of the one public variable name.
                '{' => self.frames.push(Lexical::Variable(start)),
                '}' => {
                    self.frames.pop();
                }
                '%' if doubled => advance += 1,
                '%' => self.frames.push(Lexical::Code(true)),
                _ => {}
            },
            Lexical::Comment => return None,
        }
        self.offset += advance;
        Some(Event {
            offset,
            character,
            state,
            depth,
            after_depth: self.frames.len(),
        })
    }
}

/// A lexical edit boundary, not a claim about a variable's value. Closed
/// names keep the full right suffix for the shared exact-suffix adapter.
/// With no closing brace, opaque syntax to the right is not safely replaceable;
/// nested syntax already in the typed prefix may still be completed at EOL.
pub fn variable_edit_end(text: &str, cursor: usize) -> Result<Option<usize>, ()> {
    if !text.starts_with('{') {
        return Err(());
    }
    let mut opaque_suffix = false;
    for event in LexicalCursor::new(text) {
        if event.offset == 0 {
            continue;
        }
        if event.offset >= cursor
            && (event.character == '{' || event.character == '%' && event.after_depth > event.depth)
        {
            opaque_suffix = true;
        }
        if event.character == '}' && event.after_depth == 1 {
            return Ok(Some(event.offset + 1));
        }
    }
    if opaque_suffix { Err(()) } else { Ok(None) }
}

/// Scope-wide veto on edits. The caller supplies authenticated identities and
/// code ranges excluding block comments. Each lexical site must match once.
pub struct LocalCoverage<'a> {
    source: &'a str,
    sites: HashSet<TextRange>,
    covered: HashSet<TextRange>,
    valid: bool,
}

impl<'a> LocalCoverage<'a> {
    /// Supply one original code slice per physical line, without terminators.
    pub fn new(source: &'a str, code: &[TextRange]) -> Option<Self> {
        Some(Self {
            source,
            sites: local_variable_spans(source, code)?,
            covered: HashSet::new(),
            valid: true,
        })
    }

    pub fn observe(
        &mut self,
        outer: TextRange,
        name: &str,
        list: bool,
        edit: Option<TextRange>,
    ) -> bool {
        self.valid &= if self.sites.contains(&outer) {
            self.covered.insert(outer) && matches_local_source(self.source, outer, name, list, edit)
        } else {
            // Parameters may have a binding but no brace-delimited site.
            edit.is_none()
        };
        self.valid
    }

    /// A variable occurrence must itself be one of the delimited local sites,
    /// even if the provider supplies no editable inner name.
    pub fn observe_variable(
        &mut self,
        outer: TextRange,
        name: &str,
        list: bool,
        edit: Option<TextRange>,
    ) -> bool {
        self.valid &= self.sites.contains(&outer);
        self.observe(outer, name, list, edit)
    }

    pub fn complete(&self) -> bool {
        self.valid && self.covered.len() == self.sites.len()
    }
}

/// Check an independently delimited local, even if the provider reports another
/// binding. Only the provider can supply an edit, never this source check.
fn matches_local_source(
    source: &str,
    outer: TextRange,
    expected: &str,
    list: bool,
    edit: Option<TextRange>,
) -> bool {
    let body = &source[outer.start + 1..outer.end - 1];
    let padding = |c: char| c <= ' '; // Java String.trim
    let Some(local) = body.trim_start_matches(padding).strip_prefix('_') else {
        return false;
    };
    let unpadded = local.trim_start_matches(padding);
    let name = unpadded.trim_end_matches(padding);
    if let Some(edit) = edit {
        let start = outer.end - 1 - unpadded.len();
        return !list
            && ascii_identifier(name)
            && expected == name
            && edit == TextRange::new(start, start + name.len());
    }
    // Static variable strings unescape doubled percent signs at runtime.
    expected == name.replace("%%", "%")
}

pub fn ascii_identifier(name: &str) -> bool {
    let mut characters = name.chars();
    characters
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && characters.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_comments_cannot_hide_a_later_line() {
        for separator in ["\r", "\r\n", "\n"] {
            let text = format!("{{_x}} # note{separator}{{_x}}");
            assert!(LocalCoverage::new(&text, &[TextRange::new(0, text.len())]).is_none());
        }
    }

    #[test]
    fn lexical_sites_only_veto_whole_name_edits() {
        let source = r##"## "😀%{ _ a }% {_skip}" + {_ab} # {_skip}"##;
        let sites = || LocalCoverage::new(source, &[TextRange::new(0, source.len())]).unwrap();
        let range = |text: &str| {
            let start = source.find(text).unwrap();
            TextRange::new(start, start + text.len())
        };
        assert!(!sites().observe_variable(range("{_skip}"), "skip", false, None));
        let mut verified = sites();
        assert!(verified.observe(range("{ _ a }"), "a", false, Some(range("a"))));
        assert!(!verified.complete());
        assert!(verified.observe(range("{_ab}"), "ab", false, Some(range("ab"))));
        assert!(verified.complete());
        assert!(!verified.observe(range("{_ab}"), "ab", false, None));
        assert!(!verified.complete());
        let ab = range("ab");
        for (outer, name, edit) in [
            (range("{_ab}"), "a", TextRange::new(ab.start, ab.start + 1)),
            (range("{_ab}"), "ab", range("a")),
            (range("{_ab}"), "ab", TextRange::new(ab.start + 1, ab.end)),
            (range("{_skip}"), "skip", range("skip")),
            (
                TextRange::new(range("{ _ a }").start, range("{_ab}").end),
                "a",
                range("a"),
            ),
        ] {
            assert!(!sites().observe(outer, name, false, Some(edit)));
        }
    }
}
