use lsp_types::{Position, Range};
use skript_analysis::source::Lines;
use skript_parser::TextRange;

/// Byte line starts for one immutable original source revision.
pub(super) struct LineIndex {
    lines: Lines,
}

impl LineIndex {
    pub fn new(source: &str) -> Self {
        Self {
            lines: Lines::new(source),
        }
    }

    pub fn position(&self, source: &str, offset: usize) -> Result<Position, String> {
        if offset > source.len() || !source.is_char_boundary(offset) {
            return Err(format!("invalid original UTF-8 offset {offset}"));
        }
        let (line, range) = self.lines.at(offset).ok_or("offset inside a line ending")?;
        let prefix = source
            .get(range.start..offset)
            .ok_or("invalid line start")?;
        Ok(Position::new(
            u32::try_from(line).map_err(|_| "too many lines")?,
            u32::try_from(prefix.encode_utf16().count()).map_err(|_| "line is too long")?,
        ))
    }

    pub fn range(&self, source: &str, range: TextRange) -> Result<Range, String> {
        if range.start > range.end {
            return Err("reversed original range".into());
        }
        Ok(Range::new(
            self.position(source, range.start)?,
            self.position(source, range.end)?,
        ))
    }

    /// Rejects out-of-line columns and positions inside a UTF-16 surrogate pair.
    pub fn offset(&self, source: &str, position: Position) -> Option<usize> {
        let line = usize::try_from(position.line).ok()?;
        let TextRange { start, end } = self.lines.get(line)?;
        let text = source.get(start..end)?;
        let mut units = 0;
        for (byte, character) in text.char_indices() {
            if units == position.character {
                return Some(start + byte);
            }
            units += u32::try_from(character.len_utf16()).ok()?;
            if units > position.character {
                return None;
            }
        }
        (units == position.character).then_some(start + text.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_lines_and_mixed_endings_round_trip_only_at_valid_boundaries() {
        for source in ["", "\r", "\r\r\n\n", "a\r😀\r\n\n日\r"] {
            let lines = LineIndex::new(source);
            for offset in 0..=source.len() {
                let position = lines.position(source, offset);
                if !source.is_char_boundary(offset)
                    || (source[..offset].ends_with('\r') && source[offset..].starts_with('\n'))
                {
                    assert!(position.is_err());
                } else {
                    assert_eq!(lines.offset(source, position.unwrap()), Some(offset));
                }
            }
        }
        let source = "a\r😀\r\n\n日\r";
        let index = LineIndex::new(source);
        assert_eq!(index.position(source, 6), Ok(Position::new(1, 2)));
        assert_eq!(
            index.position(source, source.len()),
            Ok(Position::new(4, 0))
        );
        assert_eq!(index.offset(source, Position::new(1, 1)), None);
        assert_eq!(index.offset(source, Position::new(1, 3)), None);
        assert!(index.range(source, TextRange::empty(7)).is_err());
    }

    #[test]
    fn inverse_positions_reject_surrogate_interiors_and_out_of_line_columns() {
        let source = "日本😀x\r\n\r\n終";
        let index = LineIndex::new(source);
        for byte in [0, 3, 6, 10, 11, 13, 15, 18] {
            let position = index.position(source, byte).unwrap();
            assert_eq!(index.offset(source, position), Some(byte));
        }
        assert_eq!(index.offset(source, Position::new(0, 3)), None);
        assert_eq!(index.offset(source, Position::new(0, 6)), None);
        assert_eq!(index.offset(source, Position::new(1, 1)), None);
        assert_eq!(index.offset(source, Position::new(3, 0)), None);
        assert_eq!(LineIndex::new("").offset("", Position::new(0, 0)), Some(0));
    }
}
