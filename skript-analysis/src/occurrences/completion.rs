use super::*;
use crate::source::{Lexical, ascii_identifier, lexical_context, variable_edit_end};

/// A speculative replacement, separate from declaration and reference lists.
/// The symbol identifies the source of the suggestion in this result.
#[derive(Debug, PartialEq, Eq)]
pub struct Completion {
    pub symbol: SymbolId,
    pub label: String,
    pub replace: TextRange,
    pub insert: String,
}

impl Analysis {
    /// Local scalar suggestions at an original UTF-8 insertion point.
    /// None denotes an invalid position. No parsing or publication occurs.
    pub fn completions_at(&self, byte: usize) -> Option<Vec<Completion>> {
        let (_, line) = self.index.lines.at(byte)?;
        self.source.get(line.start..byte)?;
        let mut candidates = Vec::new();
        let mut contexts = self
            .index
            .code
            .iter()
            .filter(|(range, _)| range.start <= byte && byte <= range.end);
        let Some(&(code, root)) = contexts.next() else {
            return Some(candidates);
        };
        if contexts.next().is_some() || code.start < line.start || code.end > line.end {
            return Some(candidates);
        }
        let Lexical::Variable(start) = lexical_context(&self.source[code.start..byte]) else {
            return Some(candidates);
        };
        let start = code.start + start;
        let prefix = &self.source[start..byte];
        let Some(typed) = prefix.strip_prefix("{_") else {
            return Some(candidates);
        };
        if !typed.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Some(candidates);
        }
        let tail = &self.source[start..code.end];
        let suffix = match variable_edit_end(tail, byte - start) {
            Ok(Some(end)) if end == prefix.len() + 1 => true,
            Ok(None) if byte == code.end => false,
            _ => return Some(candidates),
        };
        let Some(header) = self.syntax(root) else {
            return Some(candidates);
        };
        for symbol in self.symbols() {
            if symbol.kind
                != (SymbolKind::Local {
                    scope: root,
                    context: header.syntax_context,
                })
                || !ascii_identifier(&symbol.name)
                || !symbol.name.starts_with(typed)
            {
                continue;
            }
            let prior = symbol.declaration.iter().chain(&symbol.writes).any(|id| {
                self.occurrence(*id)
                    .and_then(|item| item.exact)
                    .is_some_and(|range| range.end <= start)
            });
            if !prior {
                continue;
            }
            let label = format!("{{_{}}}", symbol.name);
            let insert = if suffix {
                label[..label.len() - 1].to_owned()
            } else {
                label.clone()
            };
            candidates.push(Completion {
                symbol: symbol.id,
                label,
                replace: TextRange::new(start, byte),
                insert,
            });
        }
        Some(candidates)
    }
}
