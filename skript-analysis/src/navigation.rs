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
