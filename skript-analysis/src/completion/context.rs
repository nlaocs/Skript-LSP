//! Exact physical lines and editing domains from the current raw and syntax trees.
use crate::source::Lines;
use parser_wasm::DocumentParseResult;
use skript_parser::{RawNodeId, RawNodeKind, RawTriviaKind, TextRange};
use std::collections::{BTreeMap, HashMap, HashSet};
#[derive(Clone)]
pub struct Line {
    pub node: Option<RawNodeId>,
    pub scope: Scope,
    pub range: TextRange,
    pub code_start: usize,
    // Single Exact origin and original line bytes, from the current parsed tree.
    pub exact_source: bool,
    pub parent: Option<RawNodeId>,
    pub ancestors: Vec<RawNodeId>,
    pub root: bool,
    pub section: bool,
    pub blocked: bool,
    pub comments: Vec<TextRange>,
}

pub fn exact_native(span: &skript_parser::MappedSpan) -> Option<TextRange> {
    let [origin] = span.origins.as_slice() else {
        return None;
    };
    (origin.kind == skript_parser::OriginKind::Exact).then_some(origin.original_range)
}

pub fn raw_context(
    tree: &skript_parser::RawTree,
    source: &str,
    lines: &Lines,
    references: bool,
) -> Result<BTreeMap<u32, Line>, String> {
    let mut context = BTreeMap::new();
    let mut ambiguous = HashSet::new();
    for node in tree.iter() {
        let Some(range) = exact_native(&node.line.span) else {
            continue;
        };
        let Some(text) = source.get(range.start..range.end) else {
            continue;
        };
        let text = text.trim_end_matches('\n').trim_end_matches('\r');
        if text != node.line.raw_text || !text.starts_with(&node.line.indentation.text) {
            continue;
        }
        let row = u32::try_from(lines.at(range.start).ok_or("invalid line offset")?.0)
            .map_err(|_| "line index overflow")?;
        if context.contains_key(&row) {
            ambiguous.insert(row);
        }
        let mut ancestors = Vec::new();
        let mut editing_parent = node.parent;
        if node.kind == RawNodeKind::Blank {
            while let Some(parent) = editing_parent.and_then(|id| tree.get(id)) {
                if parent.line.indentation.text.len() < node.line.indentation.text.len() {
                    break;
                }
                editing_parent = parent.parent;
            }
        }
        let mut parent = if references { editing_parent } else { None };
        while let Some(id) = parent {
            if ancestors.len() >= tree.nodes.len() {
                return Err("cyclic completion RawTree".into());
            }
            let ancestor = tree.get(id).ok_or("missing completion parent")?;
            if exact_native(&ancestor.line.span).is_none() {
                ancestors.clear();
                break;
            }
            ancestors.push(id);
            parent = ancestor.parent;
        }
        context.insert(
            row,
            Line {
                node: Some(node.id),
                scope: if editing_parent.is_none() && node.line.indentation.text.is_empty() {
                    Scope::Statements
                } else if references {
                    Scope::Raw
                } else {
                    Scope::Pending
                },
                range: TextRange::new(range.start, range.start + text.len()),
                code_start: range.start + node.line.indentation.text.len(),
                exact_source: references,
                parent: editing_parent,
                ancestors,
                root: editing_parent.is_none() && node.line.indentation.text.is_empty(),
                section: node.kind == RawNodeKind::Section,
                blocked: matches!(node.kind, RawNodeKind::Comment | RawNodeKind::Invalid),
                comments: node
                    .line
                    .trailing_trivia
                    .iter()
                    .filter(|t| {
                        matches!(
                            t.kind,
                            RawTriviaKind::LineComment | RawTriviaKind::BlockComment
                        )
                    })
                    .flat_map(|t| t.span.origins.iter().map(|o| o.original_range))
                    .collect(),
            },
        );
    }
    for row in ambiguous {
        context.remove(&row);
    }
    Ok(context)
}
pub fn starts(text: &str, prefix: &str) -> bool {
    text.to_lowercase().starts_with(&prefix.to_lowercase())
}
pub fn word(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-')
}

use skript_parser::{StructureBody, StructureDocumentNode, StructureEntryValue};
use syntaxes::{EntryData, EntryKind, EntryValidator};

#[derive(Clone, Copy)]
pub enum Scope {
    Pending,
    Statements,
    Conditions,
    Entries(usize),
    Expressions,
    Raw,
}
#[derive(Clone)]
pub struct EntryScope {
    pub declarations: Vec<EntryData>,
    pub present: Vec<(usize, RawNodeId)>,
    pub aliases: HashMap<RawNodeId, String>,
    pub registration: String,
}

pub fn apply(result: &DocumentParseResult, context: &mut BTreeMap<u32, Line>) -> Vec<EntryScope> {
    let mut scopes = result
        .raw_tree
        .iter()
        .filter(|n| n.kind == RawNodeKind::Section)
        .map(|n| (n.id, Scope::Raw))
        .collect::<HashMap<_, _>>();
    let mut entries = Vec::new();
    let mut condition_entries = HashSet::new();
    for root in &result.syntax.roots {
        let StructureDocumentNode::Structure(matches) = root else {
            continue;
        };
        let candidate = matches
            .selected
            .as_ref()
            .or_else(|| matches.unknown.as_ref()?.partial.as_deref());
        let Some(candidate) = candidate else { continue };
        let Some(raw) = result.raw_tree.get(candidate.raw_node_id) else {
            continue;
        };
        if exact_native(&raw.line.span).is_none() {
            continue;
        }
        let entry_plans = skript_parser::validated_structure_entry_plans(
            candidate,
            &result.raw_tree,
            skript_parser::StructureBodyMode::Entries,
        )
        .ok();
        if let StructureBody::Entries(values) = &candidate.body {
            if let Some(plans) = &entry_plans {
                condition_entries.extend(plans.entries.iter().filter_map(|(id, plan)| {
                    (plan.mode == skript_parser::StructureEntryBodyMode::Conditions).then_some(*id)
                }));
            }
            condition_entry_ids(
                values,
                &candidate.entry_body_modes,
                &[],
                &mut condition_entries,
            );
        }
        match &candidate.body {
            StructureBody::Entries(values) => {
                if let Some(validator) = &candidate.entry_validator {
                    validator_scope(
                        &result.raw_tree,
                        raw.id,
                        validator,
                        values,
                        &candidate.matched.registration_id,
                        entry_plans.as_ref(),
                        &mut scopes,
                        &mut entries,
                        context,
                    );
                }
            }
            StructureBody::Trigger(body) => {
                scopes.insert(raw.id, Scope::Statements);
                executable_scopes(body, &mut scopes);
            }
            StructureBody::None | StructureBody::Raw(_) => {
                scopes.insert(raw.id, Scope::Raw);
            }
        }
    }
    for id in condition_entries {
        scopes.insert(id, Scope::Conditions);
    }
    for line in context.values_mut() {
        if line.root {
            continue;
        }
        line.scope = line
            .ancestors
            .iter()
            .find_map(|id| scopes.get(id).copied())
            .unwrap_or(Scope::Raw);
    }
    entries
}

pub fn validator_scope(
    tree: &skript_parser::RawTree,
    parent: RawNodeId,
    validator: &EntryValidator,
    values: &[skript_parser::StructureEntry],
    registration: &str,
    plans: Option<&skript_parser::StructureEntryPlans>,
    scopes: &mut HashMap<RawNodeId, Scope>,
    entries: &mut Vec<EntryScope>,
    context: &mut BTreeMap<u32, Line>,
) {
    let Some(_) = tree.get(parent) else {
        return;
    };
    let present = values
        .iter()
        .filter_map(|entry| Some((entry.declaration_index, entry.raw_node_id?)))
        .collect();
    scopes.insert(parent, Scope::Entries(entries.len()));
    entries.push(EntryScope {
        declarations: validator.entry_data.clone(),
        aliases: values
            .iter()
            .filter_map(|entry| {
                let id = entry.raw_node_id?;
                let plan = plans?.entries.get(&id)?;
                (plan.declaration_index == entry.declaration_index)
                    .then(|| plan.key_alias.clone())
                    .flatten()
                    .map(|key| (id, key))
            })
            .collect(),
        present,
        registration: registration.to_owned(),
    });
    for value in values {
        let Some(id) = value.raw_node_id else {
            continue;
        };
        let Some(data) = validator.entry_data.get(value.declaration_index) else {
            continue;
        };
        match &value.value {
            StructureEntryValue::Container(children) => {
                if let Some(nested) = &data.nested_validator {
                    validator_scope(
                        tree,
                        id,
                        nested,
                        children,
                        registration,
                        None,
                        scopes,
                        entries,
                        context,
                    );
                }
            }
            StructureEntryValue::Trigger(body) => {
                scopes.insert(id, Scope::Statements);
                executable_scopes(body, scopes);
            }
            StructureEntryValue::Section(_) | StructureEntryValue::Unknown(_) => {
                scopes.insert(id, Scope::Raw);
            }
            _ => {}
        }
    }
}

fn condition_entry_ids(
    values: &[skript_parser::StructureEntry],
    modes: &BTreeMap<Vec<String>, skript_parser::SectionBodyMode>,
    path: &[String],
    output: &mut HashSet<RawNodeId>,
) {
    for entry in values {
        let mut path = path.to_vec();
        path.push(entry.key.clone());
        if modes.get(&path) == Some(&skript_parser::SectionBodyMode::Conditions) {
            if let Some(id) = entry.raw_node_id {
                output.insert(id);
            }
        }
        if let StructureEntryValue::Container(children) = &entry.value {
            condition_entry_ids(children, modes, &path, output);
        }
    }
}

fn executable_scopes(
    body: &[skript_parser::SectionBodyNode],
    scopes: &mut HashMap<RawNodeId, Scope>,
) {
    for node in body {
        if let skript_parser::SectionBodyNode::Section(matches) = node {
            if let Some(section) = &matches.selected {
                scopes.insert(
                    section.raw_node_id,
                    if section.body_mode == skript_parser::SectionBodyMode::Conditions {
                        Scope::Conditions
                    } else {
                        Scope::Statements
                    },
                );
                executable_scopes(&section.body, scopes);
            }
        }
    }
}

pub fn structure_query_line(
    source: &str,
    entry_scopes: &[EntryScope],
    line: &Line,
    offset: usize,
) -> Line {
    let mut query = line.clone();
    if let Scope::Entries(index) = line.scope {
        let text = &source[line.code_start..line.range.end];
        let scope = &entry_scopes[index];
        let selected = line.node.and_then(|id| {
            scope
                .present
                .iter()
                .find(|(_, node)| *node == id)
                .map(|(index, _)| *index)
        });
        let declarations = scope
            .declarations
            .iter()
            .enumerate()
            .filter(|(index, _)| selected.is_none_or(|selected| selected == *index))
            .collect::<Vec<_>>();
        // A partial edit without a parsed owner must not pick between duplicate keys.
        for (_, data) in declarations.iter().copied().filter(|(_, data)| {
            selected.is_some()
                || declarations
                    .iter()
                    .filter(|(_, other)| other.key.eq_ignore_ascii_case(&data.key))
                    .count()
                    == 1
        }) {
            if matches!(
                data.kind,
                EntryKind::Trigger | EntryKind::Container | EntryKind::Section
            ) {
                continue;
            }
            let actual_key = selected
                .and_then(|_| line.node.and_then(|id| scope.aliases.get(&id)))
                .map(String::as_str)
                .unwrap_or(&data.key);
            let separator = data.separator.as_deref().unwrap_or(": ");
            let Some(key) = text.get(..actual_key.len()) else {
                continue;
            };
            if !key.eq_ignore_ascii_case(actual_key)
                || !text[actual_key.len()..].starts_with(separator)
            {
                continue;
            }
            let start = line.code_start + actual_key.len() + separator.len();
            if offset < start {
                continue;
            }
            query.code_start = start;
            query.scope = if data.kind == EntryKind::Expression && data.flags.unwrap_or(3) & 1 != 0
            {
                Scope::Expressions
            } else {
                Scope::Raw
            };
            break;
        }
    }
    query
}

pub fn blocked(line: &Line, offset: usize, excluded: &[TextRange]) -> bool {
    line.blocked
        || offset < line.code_start
        || offset > line.range.end
        || line
            .comments
            .iter()
            .any(|r| r.start <= offset && offset <= r.end)
        || line
            .comments
            .iter()
            .chain(excluded)
            .any(|r| r.start <= offset && offset < r.end || r.is_empty() && r.start == offset)
}

pub fn allows(kind: syntaxes::SyntaxKind, root: bool, expression: bool, scope: Scope) -> bool {
    use syntaxes::SyntaxKind::*;
    if root {
        matches!(kind, Structure | Event)
    } else if expression {
        kind == Expression
    } else if matches!(scope, Scope::Conditions) {
        kind == Condition
    } else {
        matches!(kind, Effect | Section | Condition)
    }
}
