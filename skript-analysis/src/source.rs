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
