//! Source decisions over current, authenticated occurrences. Presentation,
//! owner discovery and transport stay with the caller.
use crate::{DocumentAnalysis, Occurrence};
use skript_parser::TextRange;

fn contains(range: TextRange, byte: usize) -> bool {
    range.start <= byte && byte < range.end
}

/// Prefer the narrowest, deepest original target. Equal ranks belonging to
/// different nodes are ambiguous, even if their descriptions happen to agree.
pub fn hover_target<K: Eq, T>(
    source: &str,
    byte: usize,
    blocked: &[TextRange],
    targets: impl IntoIterator<Item = (K, usize, TextRange, T)>,
) -> Option<(T, TextRange)> {
    if source.get(byte..)?.chars().next()?.is_whitespace()
        || blocked
            .iter()
            .any(|&r| contains(r, byte) || r.is_empty() && r.start == byte)
    {
        return None;
    }
    let mut selected = None;
    let mut ambiguous = false;
    for (key, depth, range, value) in targets {
        if !contains(range, byte) {
            continue;
        }
        let rank = (range.end - range.start, std::cmp::Reverse(depth));
        match &selected {
            Some((best, _, _, _)) if *best < rank => continue,
            Some((best, previous, _, _)) if *best == rank => ambiguous |= *previous != key,
            _ => {
                selected = Some((rank, key, value, range));
                ambiguous = false
            }
        }
    }
    if ambiguous {
        return None;
    }
    selected.map(|(_, _, value, range)| (value, range))
}

impl DocumentAnalysis {
    /// The selected occurrence retains registration, provider, type and
    /// multiplicity independently. Missing type evidence stays unknown.
    pub fn hover_at(&self, byte: usize) -> Option<&Occurrence> {
        let targets = self.occurrences_at(byte).filter_map(|o| {
            let range = o.exact?;
            let depth = std::iter::successors(o.parent, |p| self.occurrence(*p)?.parent).count();
            Some((o.id, depth, range, o))
        });
        hover_target(self.source(), byte, &self.index.blocked, targets).map(|(o, _)| o)
    }
}

use crate::{Access, Binding, Symbol, SymbolKind};
use parser_wasm::DocumentParseResult;

pub fn declared_name(
    result: &DocumentParseResult,
    declaration: &skript_parser::FunctionDeclaration,
) -> Option<TextRange> {
    let start = declaration
        .metadata
        .get("function.name.start")?
        .parse::<usize>()
        .ok()?;
    let end = declaration
        .metadata
        .get("function.name.end")?
        .parse::<usize>()
        .ok()?;
    let (start, end) = match declaration
        .metadata
        .get("function.name.range-version")
        .map(String::as_str)
    {
        None | Some("1") => (start, end),
        Some("2") => (
            declaration.span.start.checked_add(start)?,
            declaration.span.start.checked_add(end)?,
        ),
        _ => return None,
    };
    if start < declaration.span.start
        || end > declaration.span.end
        || start >= end
        || result.source.virtual_source().get(start..end)? != declaration.name
    {
        return None;
    }
    let span = result.source.map_range(TextRange::new(start, end)).ok()?;
    let [origin] = span.origins.as_slice() else {
        return None;
    };
    if origin.kind != skript_parser::OriginKind::Exact {
        return None;
    }

    Some(origin.original_range)
}

pub fn target_at<T>(byte: usize, sites: impl IntoIterator<Item = (TextRange, T)>) -> Option<T> {
    sites
        .into_iter()
        .filter(|(range, _)| contains(*range, byte))
        .min_by_key(|(range, _)| range.end - range.start)
        .map(|(_, value)| value)
}

/// Only explicit declarations are safe when flow analysis cannot establish
/// a reaching write. Never substitute all writes or the closest spelling.
pub fn local_definitions(
    reaching: &[TextRange],
    declarations: impl IntoIterator<Item = TextRange>,
) -> Vec<TextRange> {
    if !reaching.is_empty() {
        return reaching.to_vec();
    }
    let mut declarations = declarations.into_iter();
    let Some(first) = declarations.next() else {
        return vec![];
    };
    if declarations.all(|r| r == first) {
        vec![first]
    } else {
        vec![]
    }
}

pub fn reference_ranges<'a, K: Eq + 'a>(
    target: &K,
    include_declarations: bool,
    sites: impl IntoIterator<Item = (&'a K, TextRange, bool)>,
) -> Vec<TextRange> {
    let mut ranges = sites
        .into_iter()
        .filter_map(|(key, range, declaration)| {
            (key == target && (include_declarations || !declaration)).then_some(range)
        })
        .collect::<Vec<_>>();
    ranges.sort_by_key(|r| (r.start, r.end));
    ranges.dedup();
    ranges
}

impl DocumentAnalysis {
    pub(crate) fn bound(&self, byte: usize) -> Option<(&Occurrence, &Binding, &Symbol)> {
        if !self.source.is_char_boundary(byte) {
            return None;
        }
        target_at(
            byte,
            self.occurrences_at(byte).filter_map(|o| {
                let b = o.binding.as_ref()?;
                let s = self.symbol(b.symbol)?;
                let range = if matches!(s.kind, SymbolKind::Function { .. }) {
                    b.name_range?
                } else {
                    o.exact?
                };
                Some((range, (o, b, s)))
            }),
        )
    }

    /// Single-document targets. A project may supply further flow evidence or
    /// resolve an import using the symbol's owner and the session's imports.
    pub fn definitions_at(&self, byte: usize) -> Vec<TextRange> {
        let Some((o, b, s)) = self.bound(byte) else {
            return Vec::new();
        };
        let declaration = s.declaration.and_then(|id| self.occurrence(id)?.exact);
        let write = if matches!(b.access, Access::Write | Access::Mutation) {
            o.exact
        } else {
            b.value
                .reaching_write
                .and_then(|id| self.occurrence(id)?.exact)
        };
        local_definitions(write.as_slice(), declaration)
    }

    pub fn references_at(&self, byte: usize, include_declarations: bool) -> Vec<TextRange> {
        let Some((_, _, s)) = self.bound(byte) else {
            return vec![];
        };
        reference_ranges(
            &s.id,
            include_declarations,
            self.occurrences().iter().filter_map(|o| {
                let b = o.binding.as_ref()?;
                let range = if matches!(s.kind, SymbolKind::Function { .. }) {
                    b.name_range?
                } else {
                    o.exact?
                };
                Some((
                    &b.symbol,
                    range,
                    matches!(
                        b.access,
                        Access::Write | Access::Mutation | Access::Declaration
                    ),
                ))
            }),
        )
    }
}
