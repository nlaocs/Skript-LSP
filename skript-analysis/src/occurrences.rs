//! Queries over the final accepted tree. Editor recovery trees and failed
//! alternatives never enter this index.
use crate::{Analysis, Definition, DocumentAnalysis, Error, evidence::*, source::Lines};
use parser_wasm::{
    DocumentParseResult,
    host::{AstNode, CaptureValue, semantic_proof::SemanticWitnesses},
};
use skript_parser::{MappedSpan, TextRange};
use std::{
    collections::{HashMap, HashSet},
    sync::atomic::{AtomicU64, Ordering},
};

mod bindings;
mod completion;
pub use completion::Completion;

/// Opaque and meaningful only on the exact result that issued it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct OccurrenceId(u64, usize);
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SymbolId(u64, usize);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChildRole {
    Root,
    Parameter(usize),
    Left,
    Right,
    Capture(String),
    Body(usize),
    Child(usize),
}

#[derive(Debug)]
pub struct Selection {
    pub syntax_id: String,
    pub definition: Option<String>,
    pub registration: Option<String>,
    pub pattern_index: Option<u64>,
    pub pattern: Option<String>,
    /// Unique accepted semantic writer, if witnessed.
    pub provider: Option<String>,
    pub native: bool,
    pub syntax_context: u64,
    pub return_type: Option<String>,
    pub multiplicity:
        Option<parser_wasm::bindings::nlaocs::skript_parser_addon::types::DynamicMultiplicity>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Declaration,
    Write,
    /// Binding change that does not independently introduce a completion.
    Mutation,
    Read,
    Call,
    Unknown,
}

/// A static binding is independent of control flow and runtime values.
/// None means unknown. In particular, a singleton write list alone proves
/// neither a reaching write nor execution.
#[derive(Debug, Default)]
pub struct ValueEvidence {
    pub reaching_write: Option<OccurrenceId>,
    pub executed: Option<bool>,
    pub concrete_value: Option<String>,
}

#[derive(Debug)]
pub struct Binding {
    pub symbol: SymbolId,
    pub access: Access,
    pub evidence: &'static str,
    pub name_range: Option<TextRange>,
    pub(crate) alias_known: bool,
    pub(crate) list: bool,
    pub value: ValueEvidence,
}

#[derive(Debug)]
pub struct ParameterType {
    pub class_name: String,
    pub single: bool,
    pub(crate) alias_known: bool,
}
#[derive(Debug)]
pub struct Occurrence {
    pub id: OccurrenceId,
    pub scope: OccurrenceId,
    pub parent: Option<OccurrenceId>,
    pub role: ChildRole,
    pub children: Vec<OccurrenceId>,
    /// Includes replaced, anchored and multi-origin spans for inspection.
    pub span: Option<MappedSpan>,
    /// Unique verified byte geometry only. Never an authorization to edit.
    pub exact: Option<TextRange>,
    /// Parameters are supplied by their enclosing header's provider.
    pub selection: Option<Selection>,
    pub parameter: Option<ParameterType>,
    pub binding: Option<Binding>,
    node: Option<usize>,
}

#[derive(Debug, PartialEq, Eq, Hash)]
pub enum SymbolKind {
    Local {
        scope: OccurrenceId,
        context: u64,
    },
    Function {
        registration: String,
        definition: String,
        document: String,
    },
}

#[derive(Debug)]
pub struct Symbol {
    pub id: SymbolId,
    pub name: String,
    pub kind: SymbolKind,
    pub declaration: Option<OccurrenceId>,
    /// Index in Analysis::imports for an external function declaration.
    pub import: Option<usize>,
    pub writes: Vec<OccurrenceId>,
    pub references: Vec<OccurrenceId>,
}

impl DocumentAnalysis {
    pub fn occurrences(&self) -> &[Occurrence] {
        &self.index.items
    }
    pub fn symbols(&self) -> &[Symbol] {
        &self.index.symbols
    }
    pub fn occurrence(&self, id: OccurrenceId) -> Option<&Occurrence> {
        self.occurrences().get(id.1).filter(|item| item.id == id)
    }
    pub fn symbol(&self, id: SymbolId) -> Option<&Symbol> {
        self.symbols().get(id.1).filter(|symbol| symbol.id == id)
    }
    /// Includes enclosing syntax. Original ranges are half open.
    pub fn occurrences_at(&self, byte: usize) -> impl Iterator<Item = &Occurrence> {
        self.occurrences().iter().filter(move |item| {
            self.source.is_char_boundary(byte)
                && item.span.as_ref().is_some_and(|span| {
                    span.origins.iter().any(|origin| {
                        (origin.original_range.start..origin.original_range.end).contains(&byte)
                    })
                })
        })
    }
}
impl Analysis {
    /// Accepted metadata, capture slots and public records behind a selection.
    pub fn syntax(&self, id: OccurrenceId) -> Option<&AstNode> {
        self.result.ast.nodes.get(self.occurrence(id)?.node?)
    }
}

pub(crate) struct Index {
    generation: u64,
    items: Vec<Occurrence>,
    symbols: Vec<Symbol>,
    pub(crate) lines: Lines,
    pub(crate) code: Vec<(TextRange, OccurrenceId)>,
    pub(crate) uncertain: HashSet<OccurrenceId>,
    pub(crate) blocked: Vec<TextRange>,
}

impl Index {
    pub fn build(
        result: &DocumentParseResult,
        source: &str,
        imports: &[Definition],
    ) -> Result<Self, Error> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        // Keep compatibility with toolchains predating AtomicU64::try_update.
        #[allow(deprecated)]
        let generation = NEXT
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .map_err(|_| Error::Exhausted)?;
        let mut index = Self {
            generation,
            items: vec![],
            symbols: vec![],
            lines: Lines::new(source),
            code: vec![],
            uncertain: HashSet::new(),
            blocked: vec![],
        };
        let witnesses = result.semantic_witnesses();
        let nodes: HashMap<_, _> = result
            .ast
            .nodes
            .iter()
            .map(|node| (node.id, node))
            .collect();
        let positions: HashMap<_, _> = result
            .ast
            .nodes
            .iter()
            .enumerate()
            .map(|(i, n)| (n.id, i))
            .collect();
        let projections: Vec<_> = result
            .ast
            .nodes
            .iter()
            .filter_map(|n| exact_projection(&result.source, n))
            .collect();
        index.blocked = projection_conflicts(&projections);
        for span in result.unresolved_spans() {
            for origin in &span.origins {
                if let (Ok(start), Ok(end)) = (
                    origin.original_range.start.try_into(),
                    origin.original_range.end.try_into(),
                ) {
                    index.blocked.push(TextRange::new(start, end));
                }
            }
        }
        let mut pending: Vec<_> = result
            .ast
            .roots
            .iter()
            .rev()
            .map(|root| (*root, None::<OccurrenceId>, ChildRole::Root))
            .collect();
        let mut seen = HashSet::new();
        while let Some((key, parent, role)) = pending.pop() {
            let Some(&node) = nodes.get(&key) else {
                continue;
            };
            if !seen.insert(key) {
                continue;
            }
            let id = OccurrenceId(generation, index.items.len());
            let scope = if let Some(parent) = parent {
                let owner = &mut index.items[parent.1];
                owner.children.push(id);
                owner.scope
            } else {
                id
            };
            let selection = selection(node, &witnesses);
            let span = virtual_range(node).and_then(|range| result.source.map_range(range).ok());
            let exact = exact_projection(&result.source, node)
                .map(|p| p.original)
                .filter(|range| {
                    selection.native
                        && !range.is_empty()
                        && source.get(range.start..range.end) == Some(node.text.as_str())
                        && !blocked(&index.blocked, *range)
                });
            for (ordinal, &child) in node.children.iter().enumerate().rev() {
                pending.push((
                    child,
                    Some(id),
                    child_role(node, ordinal, child, selection.native),
                ));
            }
            index.items.push(Occurrence {
                id,
                scope,
                parent,
                role,
                children: vec![],
                span,
                exact,
                selection: Some(selection),
                parameter: None,
                binding: None,
                node: Some(positions[&key]),
            });
        }
        index.bind(result, source, imports, &nodes, &witnesses);
        Ok(index)
    }
}

fn blocked(exclusions: &[TextRange], range: TextRange) -> bool {
    exclusions.iter().any(|other| {
        if other.is_empty() {
            range.start <= other.start && other.start <= range.end
        } else {
            range.start < other.end && other.start < range.end
        }
    })
}

fn virtual_range(node: &AstNode) -> Option<TextRange> {
    let range = &node.span.virtual_range;
    Some(TextRange::new(
        range.start.try_into().ok()?,
        range.end.try_into().ok()?,
    ))
}

fn selection(node: &AstNode, witnesses: &SemanticWitnesses<'_>) -> Selection {
    let native = witnesses.native_valid(node);
    let summary = node.summary.as_ref().filter(|_| native);
    let call = node.function.as_ref().filter(|_| native);
    let metadata = |key: &str| {
        let mut entries = node.metadata.iter().filter(|e| e.key == key);
        let entry = entries.next()?;
        (native && entry.owner_component_id.is_none() && entries.next().is_none())
            .then(|| entry.value.clone())
    };
    Selection {
        syntax_id: node.syntax_id.clone(),
        definition: summary
            .and_then(|s| s.definition_id.clone())
            .or_else(|| call.map(|f| f.definition_id.clone())),
        registration: summary
            .and_then(|s| s.registration_id.clone())
            .or_else(|| call.map(|f| f.registration_id.clone()))
            .or_else(|| metadata("arithmetic.operation-registration-id")),
        pattern_index: summary.and_then(|s| s.pattern_index),
        pattern: metadata("parser.pattern"),
        provider: witnesses.unique_issuer(node).map(str::to_owned),
        native,
        syntax_context: node.syntax_context,
        return_type: summary.and_then(|s| s.return_type.clone()),
        multiplicity: summary.and_then(|s| s.multiplicity),
    }
}

fn child_role(node: &AstNode, ordinal: usize, id: u64, trusted: bool) -> ChildRole {
    if trusted {
        if node
            .summary
            .as_ref()
            .is_some_and(|s| s.kind == "arithmetic")
            && node.children.len() == 2
        {
            return if ordinal == 0 {
                ChildRole::Left
            } else {
                ChildRole::Right
            };
        }
        for capture in &node.captures {
            match &capture.value {
                CaptureValue::Node(child) if *child == id => {
                    return ChildRole::Capture(capture.name.clone());
                }
                CaptureValue::Nodes(children) if capture.name == "body" => {
                    if let Some(i) = children.iter().position(|child| *child == id) {
                        return ChildRole::Body(i);
                    }
                }
                _ => {}
            }
        }
    }
    ChildRole::Child(ordinal)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ambiguous_sources_and_fault_points_block_replacements() {
        let range = TextRange::new(11, 18);
        let projection = ExactProjection {
            original: range,
            virtual_range: range,
            context: 0,
        };
        let duplicate = ExactProjection {
            context: 1,
            ..projection
        };
        assert!(blocked(
            &projection_conflicts(&[projection, duplicate]),
            range
        ));
        for point in [11, 14, 18] {
            assert!(blocked(&[TextRange::empty(point)], range));
        }
        assert!(!blocked(&[TextRange::new(0, 11)], range));
    }
}
