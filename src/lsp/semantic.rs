//! Revision-local semantic facts. Provider contracts supply meaning; native AST
//! captures and exact source projections supply geometry. No source grammar is
//! re-parsed here, and no runtime value or old document type is assumed.
use super::{
    positions::LineIndex,
    public_data::{VariableIdentity as IdentityData, parameter_bindings},
};
use lsp_types::{Location, Position, Range, Uri};
use parser_wasm::{
    DocumentParseResult,
    host::{AstNode, AstTree, CaptureValue, MappedSpan, SyntaxKind, source_geometry},
};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use skript_parser::{FunctionDefinition, FunctionScope, RawNodeKind, TextRange};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    sync::Arc,
};
use syntaxes::Catalog;
mod call_hierarchy;
mod change_dispatch;
mod document_symbols;
#[cfg(test)]
mod geometry_measurement;
mod history;
mod guards;
mod editor_types;
mod navigation;
mod type_knowledge;
mod transfer;
mod shared;
use history::{Invalidation, TypeHistory, historical_facts, invalidate, invalidate_where};
pub(super) use type_knowledge::{Certainty, Evidence, Support as TypeSupport};

const CHANGE: &str = "skript.semantic.variable-change";
const FLOW: &str = "skript.semantic.control-flow";
const IDENTITY: &str = "nlaocs.skript.variable-identity";
const PARAMETERS: &str = "skript.semantic.parameters";
const LOCAL_EFFECTS: &str = "skript.semantic.local-effects";
const EVALUATION_CONTEXT: &str = "skript.semantic.evaluation-context";
const OPERANDS: &str = "skript.semantic.operand-evaluation";
const VALUE_RESULT: &str = "skript.semantic.value-result";
const VARIABLE_READ: &str = "skript.semantic.variable-read";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum InferredType {
    Unknown,
    Values {
        classes: BTreeSet<String>,
        multiple: bool,
        maybe_unset: bool,
        support: TypeSupport,
    },
}
impl InferredType {
    fn unset() -> Self {
        Self::Values {
            classes: BTreeSet::new(),
            multiple: false,
            maybe_unset: true,
            support: TypeSupport::inferred(),
        }
    }
    fn join(&self, other: &Self) -> Self {
        match (self, other) {
            (
                Self::Values {
                    classes: left,
                    multiple: lm,
                    maybe_unset: lu,
                    support: ls,
                },
                Self::Values {
                    classes: right,
                    multiple: rm,
                    maybe_unset: ru,
                    support: rs,
                },
            ) => Self::Values {
                classes: left.union(right).cloned().collect(),
                multiple: *lm || *rm,
                maybe_unset: *lu || *ru,
                support: ls.join(rs),
            },
            (
                Self::Values {
                    classes,
                    multiple,
                    maybe_unset: _,
                    support,
                },
                Self::Unknown,
            )
            | (
                Self::Unknown,
                Self::Values {
                    classes,
                    multiple,
                    maybe_unset: _,
                    support,
                },
            ) => {
                let mut support = support.clone();
                support.candidates_complete = false;
                Self::Values {
                    classes: classes.clone(),
                    multiple: *multiple,
                    maybe_unset: true,
                    support,
                }
            }
            _ => Self::Unknown,
        }
    }
    fn with_evidence(mut self, evidence: Evidence) -> Self {
        if let Self::Values { support, .. } = &mut self {
            support.evidence.insert(evidence);
        }
        self
    }
    /// A complete current upper-bound set. Identity/effects/negative exclusion
    /// still require use-specific contracts; this is not an exact-class set.
    pub fn proven_types(&self) -> Option<(&BTreeSet<String>, bool)> {
        match self {
            Self::Values {
                classes,
                multiple,
                support,
                ..
            } if support.is_proof() && !classes.is_empty() => Some((classes, *multiple)),
            _ => None,
        }
    }
    pub fn proven_present(&self) -> Option<(&BTreeSet<String>, bool)> {
        if matches!(
            self,
            Self::Values {
                maybe_unset: false,
                ..
            }
        ) {
            self.proven_types()
        } else {
            None
        }
    }
    /// The legacy bool conversion relation cannot prove runtime non-overlap of
    /// a general declared bound (e.g. Entity may contain a Player subtype).
    pub fn exclusion_types(&self)->Option<(&BTreeSet<String>,bool)> {
        if matches!(self,Self::Values {support,..} if support.evidence.contains(&Evidence::DeclaredTransfer)) {return None;}
        self.proven_present()
    }
    pub fn description(&self, catalog: &Catalog) -> String {
        match self {
            Self::Unknown => "unknown (runtime value is not established here)".into(),
            Self::Values {
                classes,
                multiple,
                maybe_unset,
                support,
            } => {
                let mut names = classes
                    .iter()
                    .map(|class| super::hover_text::type_name(catalog, class))
                    .collect::<Vec<_>>();
                if *maybe_unset {
                    names.push("unset".into());
                }
                if !support.candidates_complete {
                    names.push("other types unresolved".into());
                }
                let names = names.join(" | ");
                let description = match support.certainty {
                    Certainty::Inferred => names,
                    Certainty::Heuristic => format!("heuristic candidates: {names}"),
                    Certainty::Unknown => format!("unverified candidates: {names}"),
                };
                if *multiple {
                    format!("{description} (list elements)")
                } else {
                    description
                }
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Dependency {
    Function {
        definition: String,
        registration: String,
    },
    FunctionName(String),
    GlobalVariable(String),
    UnknownVariableAlias,
}

#[derive(Clone, Debug)]
pub(super) struct FunctionSymbol {
    pub definition: FunctionDefinition,
    pub range: Range,
    pub local: bool,
    pub name_range: Option<Range>,
    body: Option<call_hierarchy::FunctionBody>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct VariableKey {
    local: bool,
    scope: u64,
    context: u64,
    name: String,
}
#[derive(Clone, Debug)]
struct Identity {
    key: VariableKey,
    alias: Option<String>,
    list: bool,
    edit_range: Option<TextRange>,
}
#[derive(Clone, Debug)]
struct Fact {
    ty: InferredType,
    definitions: Vec<TextRange>,
    alias: Option<String>,
    list: bool,
    history: Option<TypeHistory>,
    candidate: Option<shared::Candidate>,
}
impl Fact {
    // History-only keys are retained for hover, never as current flow inputs.
    fn has_current(&self) -> bool {
        !matches!(self.ty, InferredType::Unknown) || !self.definitions.is_empty()
    }
}
type Facts = BTreeMap<VariableKey, Fact>;

#[derive(Clone, Debug)]
enum Reference {
    Variable {
        identity: Identity,
        reaching: Vec<TextRange>,
    },
    Function {
        definition: String,
        registration: String,
        witness: Option<FunctionWitness>,
    },
}
#[derive(Clone, Debug)]
struct FunctionWitness {
    name: String,
    signature: String,
    owner: String,
    revision: String,
    source: Option<String>,
}
#[derive(Clone, Debug)]
struct Occurrence {
    node: u64,
    range: TextRange,
    reference: Reference,
    ty: InferredType,
    history: Option<TypeHistory>,
}
#[derive(Clone, Debug)]
struct Write {
    identity: Identity,
    range: TextRange,
    role: WriteRole,
    post_type: InferredType,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WriteRole {
    Binding,
    ExplicitDeclaration,
}

// A bounded view at an authenticated variable evaluation boundary, after all
// preceding operands have already updated/invalidated the existing flow facts.
#[derive(Clone)]
pub(super) struct CompletionOwner {
    pub range: TextRange,
    pub identity: String,
    pub parameter: usize,
}
struct CompletionPoint {
    owner: CompletionOwner,
    range: TextRange,
    requested_types: Vec<String>,
    types: BTreeMap<String, InferredType>,
}
const MAX_COMPLETION_TYPE_BINDINGS: usize = 16_384;

pub(super) struct Document {
    pub uri: Uri,
    pub source_witness: String,
    pub project_complete: bool,
    rename_complete: bool,
    name_edit_certificate: Option<parser_wasm::host::StaticNameRenameCertificate>,
    function_policy: skript_parser::FunctionVersionPolicy,
    unknown_variable_scopes: HashSet<u64>,
    local_scopes: HashMap<u64, Vec<TextRange>>,
    unavailable: Vec<TextRange>,
    native_owner: Option<String>,
    source: Arc<str>,
    lines: LineIndex,
    catalog: Arc<Catalog>,
    occurrences: Vec<Occurrence>,
    declaration_locations: Option<parser_wasm::DeclarationLocations>,
    declaration_uses: Vec<(TextRange, String)>,
    calls: Vec<call_hierarchy::CallSite>,
    symbols: Vec<lsp_types::DocumentSymbol>,
    // Lexical declaration information, never a replacement for current flow facts.
    declared_parameters: HashMap<VariableKey, InferredType>,
    completion_points: Vec<CompletionPoint>,
    completion_type_bindings: usize,
    editor_type_facts: Vec<parser_wasm::host::EditorCompletionTypeFact>,
    transfer_certificate:Option<parser_wasm::host::semantic_transfer::Certificate>,
    writes: Vec<Write>,
    pub functions: Vec<FunctionSymbol>,
    pub dependencies: BTreeSet<Dependency>,
}

impl Document {
    pub fn from_result(
        result: &DocumentParseResult,
        source: Arc<str>,
        uri: Uri,
        catalog: Arc<Catalog>,
    ) -> Result<Self, String> {
        Self::from_result_with_transfer(result,source,uri,catalog,None)
    }
    pub fn from_result_with_host(
        result:&DocumentParseResult,source:Arc<str>,uri:Uri,catalog:Arc<Catalog>,
        host:&mut parser_wasm::ParserHost,cancellation:Option<parser_wasm::DocumentCancellationToken>,
    )->Result<Self,String> {
        let mut resolver=host.semantic_transfer_session(result,cancellation);
        Self::from_result_with_transfer(result,source,uri,catalog,Some(&mut resolver))
    }
    fn from_result_with_transfer(
        result:&DocumentParseResult,source:Arc<str>,uri:Uri,catalog:Arc<Catalog>,
        transfer_resolver:Option<&mut dyn transfer::Resolver>,
    )->Result<Self,String> {
        if result.source.original() != source.as_ref() {
            return Err("semantic source differs from parsed revision".into());
        }
        let lines = LineIndex::new(&source);
        let mut blocked = Vec::new();
        for span in result.unresolved_spans() {
            for origin in &span.origins {
                let range = TextRange::new(
                    usize::try_from(origin.original_range.start)
                        .map_err(|_| "semantic fault range overflow")?,
                    usize::try_from(origin.original_range.end)
                        .map_err(|_| "semantic fault range overflow")?,
                );
                lines.range(&source, range)?;
                blocked.push(range);
            }
        }
        let witnesses = result.semantic_witnesses();
        let mut functions = Vec::new();
        for registration in result.functions.registrations() {
            let declaration = &registration.declaration;
            if declaration.source != result.source.virtual_source() {
                continue;
            }
            // Registrations precede AST macros. Export only declarations whose
            // current structure still has the native semantic forest witness.
            let mut owners = result.ast.nodes.iter().filter(|node| {
                node.kind == SyntaxKind::Structure
                    && node.span.virtual_range.start <= declaration.span.start as u64
                    && node.span.virtual_range.end >= declaration.span.end as u64
                    && witnesses.native_valid(node)
            });
            let Some(owner) = owners.next() else {
                continue;
            };
            let body = owners
                .next()
                .is_none()
                .then(|| call_hierarchy::body(owner, &result.raw_tree, &lines, &source))
                .flatten();
            let Ok(span) = result.source.map_range(declaration.span) else {
                continue;
            };
            let [origin] = span.origins.as_slice() else {
                continue;
            };
            if origin.kind != skript_parser::OriginKind::Exact
                || blocked
                    .iter()
                    .any(|range| overlaps(*range, origin.original_range))
            {
                continue;
            }
            functions.push(FunctionSymbol {
                body,
                definition: registration.definition.clone(),
                range: lines.range(&source, origin.original_range)?,
                local: declaration.scope == FunctionScope::Local,
                name_range: (|| {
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
                    lines.range(&source, origin.original_range).ok()
                })(),
            });
        }
        let mut ast = result.ast.clone();
        let originals = result
            .ast
            .nodes
            .iter()
            .map(|node| (node.id, node))
            .collect::<HashMap<_, _>>();
        let mut witnessed_nodes = HashSet::new();
        for node in &mut ast.nodes {
            let original = originals[&node.id];
            let provider = witnesses.unique_issuer(original);
            let trusted = witnesses.native_valid(original) || provider.is_some();
            if trusted { witnessed_nodes.insert(node.id); }
            let composed = original.metadata.iter().filter(|entry| witnesses.composed_metadata_valid(original, entry))
                .filter_map(|entry| entry.owner_component_id.as_ref().map(|owner|(owner.clone(),entry.key.clone())))
                .collect::<BTreeSet<_>>();
            retain_semantic_contracts_with_composition(node, provider, &composed);
            if !trusted {
                node.summary = None;
                node.function = None;
            } else if provider.is_none()
                && !witnesses.composed_public_data_valid(original, IDENTITY)
                && let Some(summary) = &mut node.summary
            {
                summary
                    .public_data
                    .retain(|record| record.schema_id != IDENTITY);
            }
        }
        let mut document = Self::from_ast(
            source,
            uri,
            catalog,
            &ast,
            &result.raw_tree,
            blocked,
            functions,
            Some(result.functions.document_id().to_owned()),
            Some(&result.source),
            witnessed_nodes,
            result.editor_completions.iter().flat_map(|batch|batch.inputs.iter()).filter(|input|input.is_current()).cloned().collect(),
            transfer_resolver,
        )?;
        document.declaration_locations = result.declaration_locations.clone();
        if let Some(locations) = &document.declaration_locations {
            for node in &ast.nodes {
                let Some(summary) = &node.summary else {continue;};
                let Some(id) = summary.registration_id.as_deref().filter(|id| summary.definition_id.as_deref()==Some(*id)) else {continue;};
                if locations.site(id).is_none() {continue;}
                if let Some(range) = exact_projection(&result.source, node) {
                    document.declaration_uses.push((range.original, id.into()));
                }
            }
        }
        document.symbols = document_symbols::collect(result, &document.lines, |node, entry| {
            // An outline is an authored presentation record, not a claim about
            // every child expression's semantics. Keep the sealed current
            // forest/entry and host-stamped owner checks for mixed bodies.
            witnesses.metadata_owner(node, entry).is_some()
        });
        for region in &result.dependency_unavailable {
            for origin in &region.span.origins {
                let range = TextRange::new(
                    origin
                        .original_range
                        .start
                        .try_into()
                        .map_err(|_| "dependency range overflow")?,
                    origin
                        .original_range
                        .end
                        .try_into()
                        .map_err(|_| "dependency range overflow")?,
                );
                document.lines.range(&document.source, range)?;
                document.unavailable.push(range);
            }
        }
        for lookup in result.functions.lookups() {
            document
                .dependencies
                .insert(Dependency::FunctionName(lookup.name.clone()));
            for definition in &lookup.definitions {
                document.dependencies.insert(Dependency::Function {
                    definition: definition.definition_id.clone(),
                    registration: definition.registration_id.clone(),
                });
            }
        }
        // Project discovery completeness alone does not certify reference coverage.
        // Recovery, faults and source-transforming macros require a richer rename
        // contract before they may participate in a source edit.
        document.rename_complete = result.function_namespace_complete
            && result.execution_status == parser_wasm::DocumentExecutionStatus::Complete
            && result.component_failures.is_empty()
            && result.unresolved_spans().next().is_none()
            && result.raw_tree.diagnostics.is_empty()
            && result.syntax.diagnostics.is_empty()
            && result.effects.diagnostics.iter().all(|diagnostic| {
                !matches!(
                    diagnostic.severity,
                    parser_wasm::host::DiagnosticSeverity::Error
                )
            })
            && result.source.virtual_source() == result.source.original()
            && result
                .text_macro_calls
                .iter()
                .all(|call| call.expansion.is_none())
            && result
                .tree_macro_calls
                .iter()
                .all(|call| call.expansion.is_none())
            && result
                .ast_macro_calls
                .iter()
                .all(|call| call.expansion.is_none());
        document.name_edit_certificate = result.static_name_rename.clone();
        document.function_policy = result.functions.policy();
        document.index_function_calls(&ast);
        Ok(document)
    }
    fn from_ast(
        source: Arc<str>,
        uri: Uri,
        catalog: Arc<Catalog>,
        ast: &AstTree,
        raw_tree: &skript_parser::RawTree,
        blocked: Vec<TextRange>,
        functions: Vec<FunctionSymbol>,
        native_owner: Option<String>,
        mapped_source: Option<&skript_parser::MappedSource>,
        witnessed_nodes: HashSet<u64>,
        editor_inputs: Vec<parser_wasm::host::EditorCompletionInput>,
        transfer_resolver: Option<&mut dyn transfer::Resolver>,
    ) -> Result<Self, String> {
        if mapped_source.is_some_and(|mapped| mapped.original()!=source.as_ref()) {
            return Err("semantic mapping differs from parsed source".into());
        }
        let lines = LineIndex::new(&source);
        let mut document = Self {
            uri,
            source_witness: format!("{:x}", Sha256::digest(source.as_bytes())),
            native_owner,
            project_complete: true,
            rename_complete: false,
            name_edit_certificate: None,
            function_policy: skript_parser::FunctionVersionPolicy::default(),
            unknown_variable_scopes: HashSet::new(),
            local_scopes: HashMap::new(),
            unavailable: Vec::new(),
            source,
            lines,
            catalog,
            occurrences: Vec::new(),
            declaration_locations: None,
            declaration_uses: Vec::new(),
            calls: Vec::new(),
            symbols: Vec::new(),
            declared_parameters: HashMap::new(),
            completion_points: Vec::new(),
            completion_type_bindings: 0,
            editor_type_facts: Vec::new(),
            transfer_certificate:None,
            writes: Vec::new(),
            functions,
            dependencies: BTreeSet::new(),
        };
        let nodes = ast
            .nodes
            .iter()
            .map(|node| (node.id, node))
            .collect::<HashMap<_, _>>();
        if nodes.len() != ast.nodes.len() {
            return Err("duplicate semantic AST node ID".into());
        }
        let projections = mapped_source.map(|mapped| ast.nodes.iter()
            .filter(|node| witnessed_nodes.contains(&node.id))
            .filter_map(|node| exact_projection(mapped, node))
            .collect::<Vec<_>>()).unwrap_or_default();
        let ambiguous_projections = projection_conflicts(&projections);
        let mut engine = Engine {
            document: &mut document,
            mapped_source,
            witnessed_nodes,
            ambiguous_projections,
            raw_tree,
            nodes,
            blocked,
            visiting: HashSet::new(),
            identities: HashMap::new(),
            pending_completion_owner: None,
            evaluation_context: None,
            context_preservation: HashMap::new(),
            editor_inputs,
            transfer_resolver,
            shared_isolated:false,
            guards:guards::State::default(),
        };
        // Each execution scope starts at an AST root, but its source extent
        // includes even statements or operands missing from the semantic index.
        let raw_scopes = raw_tree
            .roots
            .iter()
            .filter_map(|id| {
                let raw = raw_tree.get(*id)?;
                Some((raw.code_span.as_ref()?.virtual_range.start, raw))
            })
            .collect::<HashMap<_, _>>();
        for root in &ast.roots {
            if let Some(node) = engine.nodes.get(root)
                && let Some(header) = engine.exact(node)
                && let Some(&scope) = raw_scopes.get(&header.start)
                && header.end <= scope.line.span.virtual_range.end
            {
                // Only RawTree knows whether this version treats a line as
                // part of a block comment. Keep its original code columns.
                let mut code = Vec::new();
                let mut pending = vec![scope.id];
                while let Some(id) = pending.pop() {
                    let raw = raw_tree.get(id).ok_or("missing raw scope member")?;
                    if let Some(span) = &raw.code_span {
                        code.push(span.virtual_range);
                    }
                    pending.extend_from_slice(&raw.children);
                }
                engine.document.local_scopes.insert(*root, code);
            }
            let mut facts = Facts::new();
            engine.node(*root, *root, &mut facts)?;
        }
        document
            .occurrences
            .sort_by_key(|occurrence| (occurrence.range.start, occurrence.range.end));
        document
            .completion_points
            .sort_by_key(|point| (point.range.start, point.range.end));
        Ok(document)
    }
    pub fn is_current(&self)->bool {self.transfer_certificate.as_ref().is_none_or(|c|c.is_current())
        && self.declaration_locations.as_ref().is_none_or(|locations| locations.is_current())}
    pub fn transfer_certificate(&self)->Option<parser_wasm::host::semantic_transfer::Certificate> {self.transfer_certificate.clone()}
    pub fn editor_type_facts(&self) -> &[parser_wasm::host::EditorCompletionTypeFact] {if self.is_current(){&self.editor_type_facts}else{&[]}}

    /// Only this exact revision's authenticated operand boundary can certify a
    /// candidate's stored local type. No previous occurrence is extrapolated.
    pub fn completion_input(
        &self,
        source: &str,
        edit: TextRange,
        name: &str,
    ) -> Option<(&InferredType, &[String], &CompletionOwner)> {
        if !self.is_current() || source != self.source.as_ref() || self.unavailable.iter().any(|r| overlaps(*r, edit)) {
            return None;
        }
        let index = self
            .completion_points
            .binary_search_by_key(&(edit.start, edit.end), |p| (p.range.start, p.range.end))
            .ok()?;
        if index
            .checked_sub(1)
            .and_then(|i| self.completion_points.get(i))
            .is_some_and(|p| p.range == edit)
            || self
                .completion_points
                .get(index + 1)
                .is_some_and(|p| p.range == edit)
        {
            return None;
        }
        let point = &self.completion_points[index];
        Some((point.types.get(name)?, &point.requested_types, &point.owner))
    }

    #[cfg(test)]
    pub fn visit_type_facts_for_test(&mut self, mut visit: impl FnMut(&mut InferredType)) {
        for occurrence in &mut self.occurrences {
            visit(&mut occurrence.ty);
        }
        for point in &mut self.completion_points {
            for ty in point.types.values_mut() {
                visit(ty);
            }
        }
    }
    /// Only authenticated binding targets produce type hints. Declaration roles
    /// already have explicit annotations, while reads and object-property targets
    /// never enter this view. Geometry and facts share this document's revision.
    pub fn write_type_hints(&self) -> Vec<lsp_types::InlayHint> {
        if !self.is_current(){return Vec::new();}
        self.writes
            .iter()
            .filter(|write| write.role == WriteRole::Binding)
            .filter_map(|write| {
                let range = self.lines.range(&self.source, write.range).ok()?;
                Some(lsp_types::InlayHint {
                    position: range.end,
                    label: lsp_types::InlayHintLabel::String(format!(
                        ": {}",
                        super::type_display::compact(&write.post_type, &self.catalog)
                    )),
                    kind: Some(lsp_types::InlayHintKind::TYPE),
                    text_edits: None,
                    tooltip: Some(lsp_types::InlayHintTooltip::String(format!(
                        "Type after this binding write: {}",
                        write.post_type.description(&self.catalog)
                    ))),
                    padding_left: Some(false),
                    padding_right: Some(false),
                    data: None,
                })
            })
            .collect()
    }
    pub fn type_at(&self, position: Position) -> Option<(Range, &InferredType)> {
        if !self.is_current(){return None;}
        let occurrence = self.at(position)?;
        if !matches!(occurrence.reference, Reference::Variable { .. }) {
            return None;
        }
        Some((
            self.lines.range(&self.source, occurrence.range).ok()?,
            &occurrence.ty,
        ))
    }
    pub fn hover_fields(&self, position: Position) -> Option<(Range, Vec<(&'static str, String)>)> {
        let (range, ty) = self.type_at(position)?;
        let occurrence = self.at(position)?;
        let Reference::Variable { identity, .. } = &occurrence.reference else {
            return None;
        };
        let mut fields = Vec::new();
        if let Some(declared) = self.declared_parameters.get(&identity.key) {
            fields.push((
                "Declared parameter type",
                declared.description(&self.catalog),
            ));
        }
        let label = match ty {
            InferredType::Values { support, .. } if support.certainty == Certainty::Heuristic => {
                "Heuristic type candidates"
            }
            InferredType::Values { support, .. }
                if !support.candidates_complete || support.certainty == Certainty::Unknown =>
            {
                "Type candidates"
            }
            _ => "Inferred type",
        };
        fields.push((
            "Current type",
            super::type_display::compact(ty, &self.catalog),
        ));
        fields.push((label, ty.description(&self.catalog)));
        if let Some(history) = &occurrence.history {
            fields.push((
                "Previous type (history only)",
                history.ty.description(&self.catalog),
            ));
            fields.push((
                "Knowledge invalidated by",
                history.description(&self.source, &self.lines),
            ));
        }
        if let InferredType::Values { support, .. } = ty {
            let evidence = support
                .evidence
                .iter()
                .map(|evidence| match evidence {
                    Evidence::AcceptedResult => "accepted parser result",
                    Evidence::ParameterBinding => "parameter entry binding",
                    Evidence::Declaration => "parameter declaration",
                    Evidence::Assignment => "accepted assignment",
                    Evidence::StorageResult => "provider-certified post-storage type",
                    Evidence::DeclaredTransfer => "declared bounds after standard storage transfer",
                    Evidence::ControlFlowJoin => "merged current control-flow paths",
                    Evidence::TypeGuard => "condition-checked branch bound",
                })
                .collect::<Vec<_>>()
                .join("; ");
            if !evidence.is_empty() {
                fields.push(("Type evidence", evidence));
            }
        }
        Some((range, fields))
    }
    #[cfg(test)]
    pub fn hover(&self, position: Position) -> Option<(Range, String)> {
        let (range, fields) = self.hover_fields(position)?;
        Some((
            range,
            fields
                .iter()
                .map(|(label, value)| format!("{label}: {value}"))
                .collect::<Vec<_>>()
                .join("\n"),
        ))
    }
    /// Project documents must all be current published generations. The caller
    /// removes invalidated documents before passing this read-only set.
    pub fn project_definition_unavailable(&self, position: Position) -> bool {
        !self.project_complete
            && (self
                .lines
                .offset(&self.source, position)
                .is_some_and(|offset| {
                    self.unavailable
                        .iter()
                        .any(|range| range.start <= offset && offset < range.end)
                })
                || self.at(position).is_some_and(|occurrence| {
                    matches!(
                        &occurrence.reference,
                        Reference::Function { .. }
                            | Reference::Variable {
                                identity: Identity {
                                    key: VariableKey { local: false, .. },
                                    ..
                                },
                                ..
                            }
                    )
                }))
    }
    fn explicit_local_declaration(&self, identity: &Identity) -> Option<TextRange> {
        let mut declarations = self
            .writes
            .iter()
            .filter(|write| {
                write.role == WriteRole::ExplicitDeclaration && write.identity.key == identity.key
            })
            .map(|write| write.range);
        let first = declarations.next()?;
        declarations.all(|range| range == first).then_some(first)
    }

    fn declaration_definition_at(&self, position: Position, project: &[&Document]) -> Option<Location> {
        if !self.is_current() {return None;}
        let offset=self.lines.offset(&self.source,position)?;
        let (_,id)=self.declaration_uses.iter().filter(|(range,_)|range.start<=offset && offset<range.end)
            .min_by_key(|(range,_)|range.end-range.start)?;
        if self.declaration_uses.iter().any(|(range,other)|range.start<=offset && offset<range.end && other!=id) {return None;}
        let (source,header)=self.declaration_locations.as_ref()?.site(id)?;
        let owner=std::iter::once(self).chain(project.iter().copied().filter(|d|d.uri!=self.uri))
            .find(|document|document.uri.as_str()==source.uri() && document.source_witness==source.digest()
                && document.native_owner.as_deref()==Some(source.document_id()) && document.is_current())?;
        let [origin]=header.origins.as_slice() else {return None;};
        if !matches!(origin.kind, parser_wasm::bindings::nlaocs::skript_parser_addon::types::OriginKind::Exact) {return None;}
        let range=TextRange::new(usize::try_from(origin.original_range.start).ok()?,usize::try_from(origin.original_range.end).ok()?);
        Some(Location::new(owner.uri.clone(),owner.lines.range(&owner.source,range).ok()?))
    }

    pub fn definitions_at(&self, position: Position, project: &[&Document]) -> Vec<Location> {
        let Some(occurrence) = self.at(position) else {
            return self.declaration_definition_at(position, project).into_iter().collect();
        };
        let mut locations = Vec::new();
        match &occurrence.reference {
            Reference::Function {
                definition,
                registration,
                witness,
            } => {
                for document in std::iter::once(self)
                    .chain(project.iter().copied().filter(|d| d.uri != self.uri))
                {
                    for symbol in &document.functions {
                        if symbol.definition.definition_id == *definition
                            && symbol.definition.registration_id == *registration
                            && witness.as_ref().is_some_and(|witness| {
                                witness.matches(&symbol.definition, &document.source_witness)
                            })
                            && (!symbol.local || document.uri == self.uri)
                        {
                            locations.push(Location::new(document.uri.clone(), symbol.range));
                        }
                    }
                }
            }
            Reference::Variable { identity, reaching } => {
                if identity.key.local {
                    // Loss of reaching-value evidence is not permission to
                    // search every assignment, including later writes. An
                    // exact declaration remains a source binding even when
                    // its current value is unknown; ambiguous declarations do not.
                    let declaration = reaching
                        .is_empty()
                        .then(|| self.explicit_local_declaration(identity))
                        .flatten();
                    for range in reaching.iter().copied().chain(declaration) {
                        if let Ok(range) = self.lines.range(&self.source, range) {
                            locations.push(Location::new(self.uri.clone(), range));
                        }
                    }
                } else {
                    for document in std::iter::once(self)
                        .chain(project.iter().copied().filter(|d| d.uri != self.uri))
                    {
                        for write in &document.writes {
                            if definition_may_bind(&write.identity, identity) {
                                if let Ok(range) =
                                    document.lines.range(&document.source, write.range)
                                {
                                    locations.push(Location::new(document.uri.clone(), range));
                                }
                            }
                        }
                    }
                }
            }
        }
        locations.sort_by(|a, b| {
            (
                a.uri.as_str(),
                a.range.start.line,
                a.range.start.character,
                a.range.end.line,
                a.range.end.character,
            )
                .cmp(&(
                    b.uri.as_str(),
                    b.range.start.line,
                    b.range.start.character,
                    b.range.end.line,
                    b.range.end.character,
                ))
        });
        locations.dedup();
        locations
    }
    pub fn references_at(
        &self,
        position: Position,
        project: &[&Document],
        include_declaration: bool,
    ) -> Vec<Location> {
        let documents = std::iter::once(self)
            .chain(
                project
                    .iter()
                    .copied()
                    .filter(|document| document.uri != self.uri),
            )
            .collect::<Vec<_>>();
        let mut output = Vec::new();
        let at = self.at(position);
        let target = self.function_at(position, project);
        if let Some((owner, symbol)) = target {
            for document in &documents {
                for occurrence in &document.occurrences {
                    if let Reference::Function {
                        definition,
                        registration,
                        witness,
                    } = &occurrence.reference
                    {
                        if *definition == symbol.definition.definition_id
                            && *registration == symbol.definition.registration_id
                            && (!symbol.local || document.uri == owner.uri)
                            && witness.as_ref().is_some_and(|witness| {
                                witness.matches(&symbol.definition, &owner.source_witness)
                            })
                        {
                            if let Ok(range) =
                                document.lines.range(&document.source, occurrence.range)
                            {
                                output.push(Location::new(document.uri.clone(), range));
                            }
                        }
                    }
                }
            }
            if include_declaration {
                output.push(Location::new(
                    owner.uri.clone(),
                    symbol.name_range.unwrap_or(symbol.range),
                ));
            }
        } else if let Some(Occurrence {
            reference: Reference::Variable { identity, .. },
            ..
        }) = at
        {
            for document in &documents {
                if identity.key.local && document.uri != self.uri {
                    continue;
                }
                for occurrence in &document.occurrences {
                    let Reference::Variable {
                        identity: candidate,
                        ..
                    } = &occurrence.reference
                    else {
                        continue;
                    };
                    if candidate.key != identity.key {
                        continue;
                    }
                    let declaration = document.writes.iter().any(|write| {
                        write.range == occurrence.range && write.identity.key == identity.key
                    });
                    if declaration && !include_declaration {
                        continue;
                    }
                    if let Ok(range) = document.lines.range(&document.source, occurrence.range) {
                        output.push(Location::new(document.uri.clone(), range));
                    }
                }
            }
        }
        output.sort_by(|a, b| {
            (
                a.uri.as_str(),
                a.range.start.line,
                a.range.start.character,
                a.range.end.line,
                a.range.end.character,
            )
                .cmp(&(
                    b.uri.as_str(),
                    b.range.start.line,
                    b.range.start.character,
                    b.range.end.line,
                    b.range.end.character,
                ))
        });
        output.dedup();
        output
    }
    fn at(&self, position: Position) -> Option<&Occurrence> {
        let offset = self.lines.offset(&self.source, position)?;
        self.occurrences
            .iter()
            .filter(|occurrence| occurrence.range.start <= offset && offset < occurrence.range.end)
            .min_by_key(|occurrence| occurrence.range.end - occurrence.range.start)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Change {
    version: u32,
    mode: String,
    target_capture: u64,
    value_capture: Option<u64>,
    #[serde(default)]
    identity_delta: bool,
    #[serde(default)]
    identity_delta_types: Vec<String>,
    #[serde(default)]
    target_only: bool,
    #[serde(default)]
    storage_result: Option<StorageResult>,
    #[serde(default)]
    binding_role: String,
    #[serde(default)]
    dispatch_rules: Vec<change_dispatch::Rule>,
    #[serde(default)]
    declared_storage: Option<DeclaredStorage>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
struct DeclaredStorage {
    version:u32, basis:String, types:Vec<String>, complete:bool,
    maybe_unset:bool, preserves_local_bindings:bool,
}
impl DeclaredStorage {
    fn ty(&self)->Option<InferredType> {
        (self.version==1 && !self.basis.is_empty() && self.basis.len()<=256 && self.complete
            && !self.types.is_empty() && self.types.len()<=64
            && self.types.iter().all(|t|!t.is_empty()&&t.len()<=1024&&t!="java.lang.Object")
            && self.types.iter().collect::<BTreeSet<_>>().len()==self.types.len())
            .then(||InferredType::Values {classes:self.types.iter().cloned().collect(),multiple:false,maybe_unset:self.maybe_unset,
                support:TypeSupport::from(Evidence::DeclaredTransfer)})
    }
}

/// Result of the accepted provider's complete local-scalar storage operation.
/// Independent from the input expression type and from other binding effects.
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StorageResult {
    version: u32,
    scope: String,
    types: Vec<String>,
    complete: bool,
    multiple: bool,
    maybe_unset: bool,
    preserves_local_bindings: bool,
}
impl StorageResult {
    fn ty(&self) -> Option<InferredType> {
        (self.version == 1
            && self.scope == "local-scalar"
            && self.complete
            && !self.multiple
            && !self.types.is_empty()
            && self.types.len() <= 64
            && self
                .types
                .iter()
                .all(|ty| !ty.is_empty() && ty != "java.lang.Object")
            && self.types.iter().collect::<BTreeSet<_>>().len() == self.types.len())
        .then(|| InferredType::Values {
            classes: self.types.iter().cloned().collect(),
            multiple: false,
            maybe_unset: self.maybe_unset,
            support: TypeSupport::from(Evidence::StorageResult),
        })
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
struct Operands {
    version: u32,
    #[serde(default)]
    prefix: Vec<u64>,
    #[serde(default)]
    required_context: Option<ContextRequirement>,
    #[serde(default)]
    steps: Vec<OperandStep>,
    /// Certifies all intrinsic postprocessing as well as every listed child;
    /// each callback between children must be represented by its step barrier.
    #[serde(default)]
    complete: bool,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct OperandStep {
    child_index: usize,
    /// Exact runtime classes whose intermediate processing preserves local facts.
    preserve_types: Vec<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ContextRequirement {
    key: String,
    value: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EvaluationContext {
    version: u32,
    kind: String,
    key: Option<String>,
    value: Option<String>,
}
struct EvaluationStep {
    child: u64,
    preserve_types: Option<Vec<String>>,
}
struct EvaluationPlan {
    steps: Vec<EvaluationStep>,
    complete: bool,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct VariableRead {
    version: u32,
    requested_types: Vec<String>,
    may_refresh_player: bool,
    #[serde(default)]
    no_refresh_types: Vec<String>,
    #[serde(default)]
    missing_value: Option<MissingVariableValue>,
}
#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
enum MissingVariableValue { Empty }
#[derive(Clone,Copy,Deserialize,PartialEq,Eq)]
#[serde(rename_all="kebab-case")]
enum ConditionMode { All, Any }
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Flow {
    version: u32,
    kind: String,
    #[serde(default,rename="conditionCapture")] condition_capture:Option<u64>,
    #[serde(default,rename="bodyWhen")] body_when:Option<bool>,
    #[serde(default,rename="conditionMode")] condition_mode:Option<ConditionMode>,
    #[serde(default)] chain:Option<BranchRole>,
}
#[derive(Clone,Copy,Deserialize,PartialEq,Eq)]
#[serde(rename_all="kebab-case")]
enum BranchRole { Start, Next, Else, Then }
impl Flow {
    fn read(node:&AstNode)->Option<Self> {
        let flow:Self=serde_json::from_str(unique_metadata(node,FLOW)?).ok()?;
        match flow.version {
            1|2 if flow.chain.is_none()&&flow.condition_mode.is_none()=>Some(flow),
            3|4 if node.kind==SyntaxKind::Section && flow.kind=="branch"&&flow.condition_mode.is_none()
                && match flow.chain {
                    Some(BranchRole::Start)=>flow.condition_capture.is_some()&&flow.body_when.is_some(),
                    Some(BranchRole::Next)=>flow.version==4&&flow.condition_capture.is_some()&&flow.body_when.is_some(),
                    Some(BranchRole::Else)=>flow.condition_capture.is_none()&&flow.body_when.is_none(),
                    Some(BranchRole::Then)|None=>false,
                }=>Some(flow),
            5 if node.kind==SyntaxKind::Section&&flow.kind=="branch"=>match flow.chain {
                Some(BranchRole::Start|BranchRole::Next)=>match flow.condition_mode {
                    Some(_)=>flow.condition_capture.is_none()&&flow.body_when.is_none(),
                    None=>flow.condition_capture.is_some()&&flow.body_when.is_some(),
                }.then_some(flow),
                Some(BranchRole::Else|BranchRole::Then)=>
                    (flow.condition_capture.is_none()&&flow.body_when.is_none()&&flow.condition_mode.is_none()).then_some(flow),
                None=>None,
            },
            _=>None,
        }
    }
    fn alternative(node:&AstNode)->bool {
        Self::read(node).is_some_and(|flow|flow.chain==Some(BranchRole::Else))
            && body_nodes(node).is_ok_and(|body|node.children.iter().all(|id|body.contains(id)))
    }
    fn then_clause(node:&AstNode)->bool {
        Self::read(node).is_some_and(|flow|flow.chain==Some(BranchRole::Then))
            &&body_nodes(node).is_ok_and(|body|body==node.children)
    }
    fn condition(&self,node:&AstNode,nodes:&HashMap<u64,&AstNode>)->Option<(u64,bool)> {
        if !matches!(self.version,2|3|4|5)||self.condition_mode.is_some(){return None;}
        let body=body_nodes(node).ok()?;
        let id=capture_node(node,self.condition_capture?,nodes)?;
        let operands=node.children.iter().copied().filter(|id|!body.contains(id)).collect::<Vec<_>>();
        (operands==[id]&&nodes.get(&id)?.kind==SyntaxKind::Condition).then_some((id,self.body_when?))
    }
    fn compound_mode(&self,node:&AstNode,nodes:&HashMap<u64,&AstNode>)->Option<ConditionMode> {
        if self.version!=5||node.kind!=SyntaxKind::Section||!matches!(self.chain,Some(BranchRole::Start|BranchRole::Next)){return None;}
        let mode=self.condition_mode?;
        let body=body_nodes(node).ok()?;
        (body.len()>=2&&body.len()<=64&&body==node.children
            &&body.iter().all(|id|nodes.get(id).is_some_and(|child|child.kind==SyntaxKind::Condition)))
            .then_some(mode)
    }
    fn continuation(node:&AstNode,nodes:&HashMap<u64,&AstNode>)->bool {
        Self::read(node).is_some_and(|flow|flow.chain==Some(BranchRole::Next)
            &&(flow.condition(node,nodes).is_some()||flow.compound_mode(node,nodes).is_some()))
    }
}
#[derive(Clone,Copy,PartialEq,Eq)]
enum BranchMode { Independent, Capture, Continuation, Alternative, Then }
#[derive(Clone)]
struct BranchPaths { taken:Facts, bypass:Facts }
const PATH_TRUE:usize=0;
const PATH_FALSE:usize=1;
const PATH_UNKNOWN:usize=2;
fn merge_path(paths:&mut [Option<Facts>;3],outcome:usize,facts:Facts) {
    if let Some(current)=paths[outcome].take() {
        paths[outcome]=Some(join_facts(&current,&facts));
    } else {paths[outcome]=Some(facts);}
}
fn joined_paths(paths:&[Option<Facts>;3])->Option<Facts> {
    paths.iter().flatten().cloned().reduce(|left,right|join_facts(&left,&right))
}
fn combined_outcome(mode:ConditionMode,left:usize,right:usize)->usize {
    match mode {
        ConditionMode::All=>if left==PATH_FALSE||right==PATH_FALSE {PATH_FALSE}
            else if left==PATH_TRUE&&right==PATH_TRUE {PATH_TRUE}else{PATH_UNKNOWN},
        ConditionMode::Any=>if left==PATH_TRUE||right==PATH_TRUE {PATH_TRUE}
            else if left==PATH_FALSE&&right==PATH_FALSE {PATH_FALSE}else{PATH_UNKNOWN},
    }
}
fn short_circuits(mode:ConditionMode,outcome:usize)->bool {
    matches!((mode,outcome),(ConditionMode::All,PATH_FALSE)|(ConditionMode::Any,PATH_TRUE))
}
struct BranchExit { owner:String, version:u32, taken:Facts, bypass:Facts }

struct Engine<'a,'r> {
    guards:guards::State,
    shared_isolated:bool,
    document: &'a mut Document,
    mapped_source: Option<&'a skript_parser::MappedSource>,
    witnessed_nodes: HashSet<u64>,
    ambiguous_projections: Vec<TextRange>,
    raw_tree: &'a skript_parser::RawTree,
    nodes: HashMap<u64, &'a AstNode>,
    blocked: Vec<TextRange>,
    visiting: HashSet<u64>,
    identities: HashMap<(u64, u64), Option<Identity>>,
    pending_completion_owner: Option<CompletionOwner>,
    evaluation_context: Option<(String, String, String)>,
    context_preservation: HashMap<u64, bool>,
    editor_inputs: Vec<parser_wasm::host::EditorCompletionInput>,
    transfer_resolver:Option<&'r mut dyn transfer::Resolver>,
}
impl Engine<'_,'_> {
    fn node(&mut self, id: u64, scope: u64, facts: &mut Facts) -> Result<InferredType, String> {
        self.node_with_flow(id,scope,facts,BranchMode::Independent).map(|(ty,_)|ty)
    }
    fn node_with_flow(&mut self,id:u64,scope:u64,facts:&mut Facts,mode:BranchMode)
        ->Result<(InferredType,Option<BranchExit>),String> {
        if !self.visiting.insert(id) {
            return Err("cyclic semantic AST".into());
        }
        let node = *self.nodes.get(&id).ok_or("missing semantic AST node")?;
        self.guards.reset(id);
        let completion_owner = self.pending_completion_owner.take();
        let previous_shared_scope=self.shared_isolated;
        if node.kind==SyntaxKind::Structure {self.guards.changed();}
        if node.kind == SyntaxKind::Structure {
            self.shared_isolated=shared::isolated(node);
            self.evaluation_context = unique_metadata(node, EVALUATION_CONTEXT)
                .and_then(|json| serde_json::from_str::<EvaluationContext>(json).ok())
                .filter(|claim| claim.version == 1 && claim.kind == "scope")
                .and_then(|claim| {
                    Some((
                        metadata_owner(node, EVALUATION_CONTEXT)?.to_owned(),
                        claim.key?,
                        claim.value?,
                    ))
                });
        } else if !self.preserves_evaluation_context(node, &mut HashSet::new()) {
            self.evaluation_context = None;
        }
        let mut branch_exit=None;
        let answer = self.node_inner(node, scope, facts, completion_owner,mode,&mut branch_exit);
        if node.kind==SyntaxKind::Structure {shared::expire(facts,self.exact(node));self.shared_isolated=previous_shared_scope;}
        self.visiting.remove(&id);
        answer.map(|ty|(ty,branch_exit))
    }
    fn preserves_evaluation_context(
        &mut self,
        node: &AstNode,
        visiting: &mut HashSet<u64>,
    ) -> bool {
        if let Some(value) = self.context_preservation.get(&node.id) {
            return *value;
        }
        if !visiting.insert(node.id) {
            return false;
        }
        let intrinsic = unique_metadata(node, EVALUATION_CONTEXT)
            .and_then(|json| serde_json::from_str::<EvaluationContext>(json).ok())
            .is_some_and(|data| {
                data.version == 1
                    && data.kind == "preserve"
                    && data.key.is_none()
                    && data.value.is_none()
            });
        let grouped = node
            .summary
            .as_ref()
            .is_some_and(|summary| summary.kind == "grouped-expression")
            && node.children.len() == 1;
        let safe = self.evaluation_range(node).is_some()
            && (intrinsic || grouped)
            && node.children.iter().all(|id| {
                self.nodes
                    .get(id)
                    .copied()
                    .is_some_and(|child| self.preserves_evaluation_context(child, visiting))
            });
        visiting.remove(&node.id);
        self.context_preservation.insert(node.id, safe);
        safe
    }
    fn node_inner(
        &mut self,
        node: &AstNode,
        scope: u64,
        facts: &mut Facts,
        completion_owner: Option<CompletionOwner>,
        branch_mode:BranchMode,
        branch_exit:&mut Option<BranchExit>,
    ) -> Result<InferredType, String> {
        let range = self.exact(node);
        if self.evaluation_range(node).is_none() {
            invalidate(facts, None, Invalidation::Source);
            return Ok(InferredType::Unknown);
        }
        if node
            .metadata
            .iter()
            .any(|entry| entry.key == "parser.editor-recovery")
        {
            invalidate(facts, range, Invalidation::Source);
            return Ok(InferredType::Unknown);
        }
        if node.kind == SyntaxKind::Structure && let Some(range) = range {
            self.parameters(node, scope, range, facts);
        }
        if node.kind == SyntaxKind::Expression
            && let Some(range) = range
            && let Some(identity) = self.identity(node, scope)
        {
            let read = unique_metadata(node, VARIABLE_READ)
                .and_then(|json| serde_json::from_str::<VariableRead>(json).ok())
                .filter(|read| {
                    matches!(read.version, 1 | 2 | 3)
                        && !read.requested_types.is_empty()
                        && node.children.is_empty()
                });
            if let Some(read) = &read
                && identity.key.local
                && !identity.list
                && let Some(owner) = completion_owner
            {
                let remaining = MAX_COMPLETION_TYPE_BINDINGS
                    .saturating_sub(self.document.completion_type_bindings);
                // Snapshot only a bounded set of types, never clone Facts or
                // declaration/alias histories at each statement. Budget overflow
                // yields Unknown for this boundary rather than a partial map.
                let mut types = BTreeMap::new();
                let mut complete = true;
                for (key, fact) in facts.iter().filter(|(key, fact)| {
                    key.local
                        && key.scope == identity.key.scope
                        && key.context == identity.key.context
                        && fact.has_current()
                }) {
                    if types.len() == remaining {
                        complete = false;
                        break;
                    }
                    types.insert(key.name.clone(), fact.ty.clone());
                }
                if complete && !types.is_empty() {
                    self.document.completion_type_bindings += types.len();
                    self.document.completion_points.push(CompletionPoint {
                        owner,
                        range,
                        requested_types: read.requested_types.clone(),
                        types,
                    });
                }
            }
            let fact = facts.get(&identity.key).filter(|_|identity.key.local||self.shared_isolated);
            // This is the stored value at the authenticated lookup boundary,
            // before a typed Variable invokes converters or Player refresh.
            let ty = if read.is_some() {
                fact.map_or(InferredType::Unknown, |fact| fact.ty.clone())
            } else {
                InferredType::Unknown
            };
            let reaching = if read.is_some() {
                fact.map_or_else(Vec::new, |fact| fact.definitions.clone())
            } else {
                Vec::new()
            };
            let safe = read
                .as_ref()
                .is_some_and(|read| read_preserves_type_facts(read, &ty, &self.document.catalog));
            let previous=fact.cloned();
            let history=fact.and_then(|fact|fact.history.clone());
            let transferred=if identity.key.local&&!identity.list&&read.as_ref().is_some_and(|r|r.version==3&&r.missing_value==Some(MissingVariableValue::Empty))
                && metadata_owner(node,VARIABLE_READ)==metadata_owner(node,parser_wasm::host::semantic_transfer::METADATA) {
                self.transfer(node,&ty,transfer::Use::Flow)?
            } else {None};
            if !identity.key.local {
                self.document
                    .dependencies
                    .insert(Dependency::GlobalVariable(identity.key.name.clone()));
                self.document
                    .dependencies
                    .insert(Dependency::UnknownVariableAlias);
            }
            let identity_read=transferred.as_ref().is_some_and(|o|matches!(&o.source,transfer::SourceUpdate::Unchanged)
                && matches!(o.effects,transfer::BindingEffects::Preserve)&&o.source_writeback.is_none())
                && self.transfer_resolver.as_deref().is_some_and(|r|r.binding_identity(node.id));
            let returned=if identity_read {ty.clone()}else{transferred.as_ref().and_then(|o|transfer::inferred(&o.value)).unwrap_or_else(||ty.clone())};
            self.document.occurrences.push(Occurrence {
                range,
                reference: Reference::Variable { identity:identity.clone(), reaching },
                node: node.id,
                ty: returned.clone(),
                history,
            });
            if !identity.key.local && !shared::shared_preserved(node) {shared::expire(facts,Some(range));}
            if !identity_read {self.guards.changed();}
            if let Some(output)=&transferred {
                self.apply_read_transfer(&identity,output,previous,range,facts);
            } else if !safe {
                invalidate(facts, Some(range), Invalidation::Read);
            }
            if shared::local_invalidated(node) {invalidate_where(facts,Some(range),Invalidation::Provider,|key,_|key.local);}
            for child in &node.children {
                self.node(*child, scope, &mut Facts::new())?;
            }
            if identity_read&&!shared::local_invalidated(node) {self.guards.read(node.id,identity,ty.clone());}
            return Ok(if transferred.is_some() {returned}else if safe {ty}else{InferredType::Unknown});
        }
        if node
            .summary
            .as_ref()
            .is_some_and(|summary| summary.kind == "variable")
        {
            self.document
                .dependencies
                .insert(Dependency::UnknownVariableAlias);
            self.document.unknown_variable_scopes.insert(scope);
        }
        if let Some(call) = &node.function && let Some(range) = range {
            self.document.dependencies.insert(Dependency::Function {
                definition: call.definition_id.clone(),
                registration: call.registration_id.clone(),
            });
            if !call.name.is_empty() && node.text.starts_with(&call.name) {
                self.document.occurrences.push(Occurrence {
                    node: node.id,
                    range: TextRange::new(range.start, range.start + call.name.len()),
                    reference: Reference::Function {
                        definition: call.definition_id.clone(),
                        registration: call.registration_id.clone(),
                        witness: FunctionWitness::from_node(node, &call.name, self.document),
                    },
                    ty: known_type(node),
                    history: None,
                });
            }
        }
        let body = body_nodes(node)?;
        let change = (node.kind == SyntaxKind::Effect)
            .then(|| {
                unique_metadata(node, CHANGE)
                    .and_then(|json| serde_json::from_str::<Change>(json).ok())
                    .filter(|change| matches!(change.version, 1 | 2 | 3 | 4 | 5 | 6))
            })
            .flatten();
        let nonbody = node
            .children
            .iter()
            .copied()
            .filter(|child| !body.contains(child))
            .collect::<Vec<_>>();
        // A native one-child group delegates directly. Structures are execution
        // domain containers; their body is handled separately below.
        let transparent = node.kind == SyntaxKind::Structure
            || (node
                .summary
                .as_ref()
                .is_some_and(|summary| summary.kind == "grouped-expression")
                && nonbody.len() == 1
                && body.is_empty());
        let prefix = if transparent {
            Some(EvaluationPlan {
                steps: nonbody
                    .iter()
                    .map(|child| EvaluationStep {
                        child: *child,
                        preserve_types: None,
                    })
                    .collect(),
                complete: true,
            })
        } else if node.kind == SyntaxKind::Expression
            && self.witnessed_nodes.contains(&node.id)
            && node.syntax_id.starts_with("parser:arithmetic.")
            && node
                .summary
                .as_ref()
                .is_some_and(|s| s.kind == "arithmetic")
            && let [left, right] = nonbody.as_slice()
            && left != right
            && body.is_empty()
        {
            // ArithmeticChain reads its left operand first. A failed nested
            // chain can skip the right operand, so only certify the prefix.
            Some(EvaluationPlan {
                steps: vec![EvaluationStep {
                    child: *left,
                    preserve_types: None,
                }],
                complete: false,
            })
        } else {
            operand_prefix(node, &body, &self.nodes, self.evaluation_context.as_ref())
        };
        let preserves = preserves_locals(node);
        if !transparent && prefix.is_none() && (!preserves || !nonbody.is_empty()) {
            invalidate(facts, range, Invalidation::Provider);
        }
        let mut child_types = HashMap::new();
        let plan = prefix.unwrap_or(EvaluationPlan {
            steps: Vec::new(),
            complete: false,
        });
        let ordered = plan.steps.iter().map(|step| step.child).collect::<Vec<_>>();
        for step in &plan.steps {
            self.pending_completion_owner = self.completion_owner(node, step.child);
            let ty = self.node(step.child, scope, facts)?;
            if let Some(classes) = &step.preserve_types
                && !ty
                    .proven_present()
                    .is_some_and(|(actual, _)| actual.iter().all(|class| classes.contains(class)))
            {
                invalidate(
                    facts,
                    self.nodes
                        .get(&step.child)
                        .and_then(|child| self.exact(child)),
                    Invalidation::Formatter,
                );
            }
            child_types.insert(step.child, ty);
        }
        let unlisted = nonbody
            .iter()
            .filter(|child| !ordered.contains(child))
            .copied()
            .collect::<Vec<_>>();
        // The boundary is AFTER delta evaluation, before unknown target/callback
        // effects. History cannot establish either input to a dispatch rule.
        let mut dispatched = change.as_ref().and_then(|change| {
            if !matches!(change.version,4|5|6) || change.binding_role!="dispatch" || unlisted.len()!=1 { return None; }
            let target_id=capture_node(node,change.target_capture,&self.nodes)?;
            if unlisted[0]!=target_id { return None; }
            let identity=self.identity(self.nodes[&target_id],scope)?;
            if !identity.key.local || identity.list || self.exact(self.nodes[&target_id]).is_none() { return None; }
            let target=&facts.get(&identity.key)?.ty;
            let value=child_types.get(&capture_node(node,change.value_capture?,&self.nodes)?)?;
            if !identity_delta(change,value) { return None; }
            change_dispatch::resolve(&change.dispatch_rules,target,value).cloned().map(|result|(target_id,result))
        });
        for child in &unlisted {
            if dispatched.as_ref().is_some_and(|(target,_)|target==child) {
                let ty=self.node(*child,scope,facts)?;
                let valid=change.as_ref().and_then(|change|{
                    let value=child_types.get(&capture_node(node,change.value_capture?,&self.nodes)?)?;
                    change_dispatch::resolve(&change.dispatch_rules,&ty,value)
                }).is_some();
                child_types.insert(*child,ty);
                if !valid { dispatched=None; }
                continue;
            }
            // An opaque caller can evaluate these in any order, repeatedly, or
            // after a hidden callback. Never share current operand-local state.
            // Prior knowledge may still be explained as history; it cannot prove
            // the value read by this opaque operand or a reaching definition.
            let mut historical = historical_facts(facts);
            child_types.insert(*child, self.node(*child, scope, &mut historical)?);
        }
        shared::after_operation(node,facts,range);
        if !transparent&&(!guards::preserves_values(node)||change.is_some()||!unlisted.is_empty()||shared::local_invalidated(node)) {self.guards.changed();}
        self.remember_guard(node,scope);
        let transferred_storage=if let Some(change)=change.as_ref().filter(|c|c.version==6&&c.mode=="set"&&c.binding_role=="binding") {
            let value=change.value_capture.and_then(|index|capture_node(node,index,&self.nodes)).and_then(|id|child_types.get(&id));
            if metadata_owner(node,CHANGE)==metadata_owner(node,parser_wasm::host::semantic_transfer::METADATA) {
                if let Some(value)=value {self.transfer(node,value,transfer::Use::Flow)?}else{None}
            }else{None}
        }else{None};
        let candidate_storage=if let Some(change)=change.as_ref().filter(|c|c.version==6&&c.mode=="set"&&c.binding_role=="binding") {
            let value=change.value_capture.and_then(|index|capture_node(node,index,&self.nodes)).and_then(|id|child_types.get(&id));
            if metadata_owner(node,CHANGE)==metadata_owner(node,parser_wasm::host::semantic_transfer::METADATA) {
                if let Some(value)=value {self.transfer(node,value,transfer::Use::Completion)?}else{None}
            }else{None}
        }else{None};
        let target_only = dispatched.is_some() || transferred_storage.as_ref().is_some_and(|o|matches!(o.effects,transfer::BindingEffects::Preserve)) || change.as_ref().is_some_and(|change| {
            let value = change
                .value_capture
                .and_then(|index| capture_node(node, index, &self.nodes))
                .and_then(|id| child_types.get(&id));
            matches!(change.version, 2 | 3 | 4 | 5 | 6)
                && change.target_only
                && (change.mode == "delete"
                    || value.is_some_and(|value| identity_delta(change, value))
                    || storage_result(change).is_some_and(|result| result.preserves_local_bindings)
                    || declared_storage(change).is_some_and(|result|result.preserves_local_bindings))
        });
        if !transparent && !target_only && ((!preserves && !plan.complete) || !unlisted.is_empty())
        {
            invalidate(facts, range, Invalidation::Provider);
        }
        if node.kind == SyntaxKind::Effect {
            if let Some(change) = change {
                self.change(node, scope, facts, &change, &child_types, dispatched.as_ref().map(|(_,result)|result),transferred_storage.as_ref(),candidate_storage.as_ref())?;
            } else {
                // Unknown effects can invalidate locals; explicitly modeled
                // suspension preserves bindings after operand evaluation.
                if !shared::declared(node) {invalidate(facts, range, Invalidation::Provider);}
            }
        }
        let flow=Flow::read(node);
        // Empty current branches still carry an edge and editing inputs.
        if !body.is_empty() || flow.as_ref().is_some_and(|f|matches!(f.version,3|4|5)) {
            if node.kind == SyntaxKind::Structure {
                self.body(node,&body,scope,facts,None)?;
            } else if branch_mode==BranchMode::Alternative && Flow::alternative(node) {
                self.body(node,&body,scope,facts,None)?;
            } else if branch_mode==BranchMode::Then
                && flow.as_ref().is_some_and(|f|f.chain==Some(BranchRole::Then)) {
                // The parent body has already selected the composite-true path.
                self.body(node,&body,scope,facts,None)?;
            } else if flow.as_ref().is_some_and(|flow|flow.kind=="branch") {
                if let Some(mode)=flow.as_ref().and_then(|f|f.compound_mode(node,&self.nodes)) {
                    if let Some(paths)=self.body(node,&body,scope,facts,Some(mode))? {
                        *facts=join_facts(&paths.bypass,&paths.taken);
                        if let Some(flow)=flow.as_ref().filter(|f|match f.chain {
                            Some(BranchRole::Start)=>branch_mode==BranchMode::Capture,
                            Some(BranchRole::Next)=>branch_mode==BranchMode::Continuation,
                            _=>false,
                        }) && let Some(owner)=metadata_owner(node,FLOW) {
                            *branch_exit=Some(BranchExit {owner:owner.to_owned(),version:flow.version,
                                taken:paths.taken,bypass:paths.bypass});
                        }
                    } else {
                        invalidate(facts,range,Invalidation::ControlFlow);
                    }
                } else if flow.as_ref().is_some_and(|f|f.condition_mode.is_some()) {
                    // A malformed/oversized compound body cannot partially narrow.
                    let mut nested=Facts::new();
                    self.body(node,&body,scope,&mut nested,None)?;
                    invalidate(facts,range,Invalidation::ControlFlow);
                } else {
                    let mut branch=facts.clone();
                    let mut bypass=facts.clone();
                    let condition=flow.as_ref().and_then(|f|f.condition(node,&self.nodes));
                    if let Some((condition,truth))=condition {
                        // Materialize both paths now. Never rewind the guard epoch
                        // after evaluating the taken body.
                        self.guard_edge(condition,truth,&mut branch);
                        self.guard_edge(condition,!truth,&mut bypass);
                    }
                    self.body(node,&body,scope,&mut branch,None)?;
                    *facts=join_facts(&bypass,&branch);
                    if let Some(flow)=flow.as_ref().filter(|f|condition.is_some()&&match f.chain {
                        Some(BranchRole::Start)=>branch_mode==BranchMode::Capture,
                        Some(BranchRole::Next)=>branch_mode==BranchMode::Continuation,
                        _=>false,
                    }) && let Some(owner)=metadata_owner(node,FLOW) {
                        *branch_exit=Some(BranchExit {owner:owner.to_owned(),version:flow.version,taken:branch,bypass});
                    }
                }
            } else {
                // Loops may re-enter; other extension control flow is opaque.
                let mut nested=Facts::new();
                self.body(node,&body,scope,&mut nested,None)?;
                invalidate(facts,range,Invalidation::ControlFlow);
            }
        }
        let ty = match node.summary.as_ref().map(|summary| summary.kind.as_str()) {
            Some("grouped-expression") if child_types.len() == 1 => {
                child_types.into_values().next().unwrap()
            }
            Some("expression-list") if !child_types.is_empty() => native_cardinality(
                child_types
                    .into_values()
                    .reduce(|left, right| left.join(&right))
                    .unwrap(),
                node,
            ),
            _ => known_type(node),
        };
        if transparent&&node.children.len()==1 {self.guards.group(node.id,node.children[0]);}
        Ok(ty)
    }
    fn completion_owner(&self, parent: &AstNode, child: u64) -> Option<CompletionOwner> {
        if !matches!(parent.kind, SyntaxKind::Effect | SyntaxKind::Condition) {
            return None;
        }
        let summary = parent.summary.as_ref()?;
        let mut indices = parent.captures.iter().filter_map(|capture| {
            let (index, _) = capture.name.split_once(':')?;
            let index = index.parse::<u64>().ok()?;
            (capture_node(parent, index, &self.nodes) == Some(child)).then_some(index)
        });
        let index = indices.next()?;
        if indices.next().is_some() {
            return None;
        }
        Some(CompletionOwner {
            range: self.exact(parent)?,
            identity: format!(
                "{}:{}",
                summary.registration_id.as_ref()?,
                summary.pattern_index?
            ),
            parameter: usize::try_from(index).ok()?,
        })
    }
    fn body(
        &mut self,
        owner: &AstNode,
        ids: &[u64],
        scope: u64,
        facts: &mut Facts,
        condition_mode:Option<ConditionMode>,
    ) -> Result<Option<BranchPaths>, String> {
        let ordered = ids
            .iter()
            .map(|id| {
                let node = *self.nodes.get(id).ok_or("missing semantic body node")?;
                Ok((*id, self.evaluation_range(node).map(|range| range.start)))
            })
            .collect::<Result<Vec<_>, String>>()?;
        let original_order=ids.iter().filter_map(|id|self.nodes.get(id).and_then(|node|self.exact(node)).map(|range|range.start)).collect::<Vec<_>>();
        let reordered = original_order.windows(2).any(|pair|pair[0]>=pair[1]) || ordered
            .windows(2)
            .any(|pair| pair[0].1.is_none() || pair[1].1.is_none() || pair[0].1 >= pair[1].1);
        // Missing or rejected raw statements are barriers, even though no AST
        // node was published for them. Comments and blank lines are harmless.
        let mut owners=self.raw_tree.nodes.iter().filter(|raw| {
            raw.code_span.as_ref().is_some_and(|span|span.virtual_range.start as u64==owner.span.virtual_range.start
                && owner.span.virtual_range.end<=span.virtual_range.end as u64)
        });
        let raw_owner=owners.next();
        let unique_owner=owners.next().is_none();
        let membership=raw_owner.is_some_and(|raw_owner|ids.iter().all(|id| {
            let node=self.nodes[id];
            if node.span.virtual_range.start>=owner.span.virtual_range.start && node.span.virtual_range.end<=owner.span.virtual_range.end {
                // Native Structure body captures also contain parsed header operands.
                return owner.captures.iter().filter_map(|capture|capture.name.split_once(':')?.0.parse::<u64>().ok())
                    .any(|index|capture_node(owner,index,&self.nodes)==Some(*id));
            }
            let mut found=self.raw_tree.nodes.iter().filter(|raw|raw.code_span.as_ref().is_some_and(|span|
                span.virtual_range.start as u64==node.span.virtual_range.start && node.span.virtual_range.end<=span.virtual_range.end as u64));
            let Some(raw)=found.next() else { return false; };
            found.next().is_none() && raw.parent==Some(raw_owner.id)
                && raw_owner.children.iter().filter(|child|**child==raw.id).count()==1
        }));
        let opaque = reordered || !unique_owner || !membership || raw_owner.into_iter()
            .flat_map(|raw|raw.children.iter()).filter_map(|id|self.raw_tree.get(*id))
            .any(|raw|!matches!(raw.kind,RawNodeKind::Blank|RawNodeKind::Comment) && raw.code_span.is_none());
        let mut barriers = raw_owner
            .into_iter()
            .flat_map(|raw| raw.children.iter())
            .filter_map(|id| self.raw_tree.get(*id))
            .filter(|raw| !matches!(raw.kind, RawNodeKind::Blank | RawNodeKind::Comment))
            .filter_map(|raw| {
                let at = raw.code_span.as_ref()?.virtual_range.start;
                (!ordered.iter().any(|(_, start)| *start == Some(at)))
                    .then_some((at, self.original_point(at)))
            })
            .collect::<Vec<_>>();
        barriers.sort_unstable_by_key(|(at, _)| *at);
        // Read editing inputs at the same ordered boundary without advancing the
        // semantic barriers or changing the final flow/history. A preceding
        // unresolved line invalidates every local type, so that input is omitted.
        let mut editing=if !opaque {self.editor_inputs.iter().filter(|input| {
            raw_owner.is_some_and(|owner|owner.id.get()==input.owner_raw_node()
                && owner.children.iter().filter_map(|id|self.raw_tree.get(*id)).filter(|raw|
                    raw.parent==Some(owner.id) && raw.code_span.as_ref().is_some_and(|span|
                        span.virtual_range.start as u64==input.line_span().virtual_range.start
                        && span.virtual_range.end as u64==input.line_span().virtual_range.end
                        && self.mapped_source.is_some_and(|source|source.virtual_source().get(span.virtual_range.start..span.virtual_range.end)==Some(input.line_input())))).count()==1)
        }).cloned().collect::<Vec<_>>()}else{Vec::new()};
        editing.sort_by_key(|input|input.line_span().virtual_range.start);
        let composed_mode=condition_mode.filter(|_|!opaque&&barriers.is_empty()&&editing.is_empty()
            &&ids.len()>=2&&ids.len()<=64&&ids==owner.children
            &&ids.iter().all(|id|self.nodes.get(id).is_some_and(|node|node.kind==SyntaxKind::Condition)));
        let composition_blocked=condition_mode.is_some()&&composed_mode.is_none();
        let mut truth_paths=composed_mode.map(|mode|{
            let mut paths:[Option<Facts>;3]=[None,None,None];
            paths[if mode==ConditionMode::All {PATH_TRUE}else{PATH_FALSE}]=Some(facts.clone());
            paths
        });
        let mut editing=editing.into_iter().peekable();
        let mut barrier = 0;
        let mut branch_exit:Option<BranchExit>=None;
        for (id, start) in ordered {
            while editing.peek().is_some_and(|input|start.is_none_or(|at|input.line_span().virtual_range.start<=at as u64)) {
                let input=editing.next().expect("peeked input");
                if !barriers.get(barrier).is_some_and(|(at,_)|(*at as u64)<input.line_span().virtual_range.start) {
                    self.observe_editor_input(&input,scope,facts);
                }
            }
            if opaque {
                branch_exit=None;
                invalidate(facts, self.exact(owner), Invalidation::Source);
                self.evaluation_context = None;
            }
            while barriers
                .get(barrier)
                .is_some_and(|(at, _)| start.is_none_or(|start| *at < start))
            {
                branch_exit=None;
                invalidate(
                    facts,
                    barriers[barrier].1,
                    Invalidation::Source,
                );
                self.evaluation_context = None;
                barrier += 1;
            }
            let node=self.nodes[&id];
            if let Some(mode)=composed_mode {
                branch_exit=None;
                let paths=truth_paths.as_ref().expect("compound path state");
                let active=if mode==ConditionMode::All {[PATH_TRUE,PATH_UNKNOWN]}else{[PATH_FALSE,PATH_UNKNOWN]};
                let mut input=None;
                for index in active {
                    if let Some(path)=paths[index].as_ref(){
                        if let Some(current)=input.take(){input=Some(join_facts(&current,path));}
                        else{input=Some(path.clone());}
                    }
                }
                // Parse and analyze every source line once. If no path reaches
                // this condition, use Unknown inputs only for its editor facts.
                let mut evaluated=input.unwrap_or_default();
                self.node_with_flow(id,scope,&mut evaluated,BranchMode::Independent)?;
                let boolean=self.guards.boolean_result(id);
                let mut on_true=evaluated.clone();
                let mut on_false=evaluated.clone();
                self.guard_edge(id,true,&mut on_true);
                self.guard_edge(id,false,&mut on_false);
                let outcomes=[on_true,on_false,evaluated];
                let mut next:[Option<Facts>;3]=[None,None,None];
                let outcome_count=if boolean {2}else{3};
                for prefix in 0..3 {
                    let Some(path)=paths[prefix].as_ref() else{continue;};
                    if short_circuits(mode,prefix) {
                        merge_path(&mut next,prefix,path.clone());
                        continue;
                    }
                    for condition_outcome in 0..outcome_count {
                        let result=combined_outcome(mode,prefix,condition_outcome);
                        // A joined evaluation input can only widen path facts;
                        // it cannot import an edge from a skipped condition.
                        merge_path(&mut next,result,outcomes[condition_outcome].clone());
                    }
                }
                truth_paths=Some(next);
                *facts=joined_paths(truth_paths.as_ref().unwrap()).unwrap_or_default();
            } else {
                let flow=Flow::read(node);
                let alternative=Flow::alternative(node);
                let continuation=Flow::continuation(node,&self.nodes);
                let then_clause=Flow::then_clause(node);
                let previous=branch_exit.take().filter(|previous|!opaque
                    && metadata_owner(node,FLOW)==Some(previous.owner.as_str())
                    && flow.as_ref().is_some_and(|flow|flow.version==previous.version)
                    && (alternative||continuation||then_clause));
                if let Some(previous)=previous {
                    // This is another path, not another use of the taken body's
                    // checked/read links. Advance; never restore an old epoch.
                    if !then_clause { self.guards.changed(); }
                    if alternative {
                        *facts=previous.bypass;
                        self.node_with_flow(id,scope,facts,BranchMode::Alternative)?;
                        *facts=join_facts(&previous.taken,facts);
                    } else if then_clause {
                        *facts=previous.taken;
                        self.node_with_flow(id,scope,facts,BranchMode::Then)?;
                        let next=BranchExit {owner:previous.owner,version:previous.version,
                            taken:facts.clone(),bypass:previous.bypass};
                        *facts=join_facts(&next.bypass,&next.taken);
                        branch_exit=Some(next);
                    } else {
                        *facts=previous.bypass;
                        let (_,next)=self.node_with_flow(id,scope,facts,BranchMode::Continuation)?;
                        if let Some(mut next)=next {
                            next.taken=join_facts(&previous.taken,&next.taken);
                            // Keep a conservative exit at every continuation, even
                            // when editing leaves no final alternative.
                            *facts=join_facts(&next.taken,&next.bypass);
                            branch_exit=Some(next);
                        } else {
                            *facts=join_facts(&previous.taken,facts);
                        }
                    }
                } else {
                    let (_,next)=self.node_with_flow(id,scope,facts,BranchMode::Capture)?;
                    branch_exit=next;
                }
            }
        }
        for input in editing {
            if !barriers.get(barrier).is_some_and(|(at,_)|(*at as u64)<input.line_span().virtual_range.start) {
                self.observe_editor_input(&input,scope,facts);
            }
        }
        if opaque || barrier < barriers.len() {
            invalidate(facts, self.exact(owner), Invalidation::Source);
            self.evaluation_context = None;
        }
        let composed=truth_paths.map(|paths| {
            let taken=paths[PATH_TRUE].clone().unwrap_or_default();
            let bypass=match (&paths[PATH_FALSE],&paths[PATH_UNKNOWN]) {
                (Some(left),Some(right))=>join_facts(left,right),
                (Some(path),None)|(None,Some(path))=>path.clone(),
                (None,None)=>Facts::new(),
            };
            BranchPaths {taken,bypass}
        });
        if composition_blocked { Ok(None) } else { Ok(composed) }
    }
    fn change(
        &mut self,
        node: &AstNode,
        scope: u64,
        facts: &mut Facts,
        change: &Change,
        children: &HashMap<u64, InferredType>,
        dispatched: Option<&StorageResult>,
        transferred:Option<&transfer::Output>,
        candidate:Option<&transfer::Output>,
    ) -> Result<(), String> {
        if matches!(change.version,4|5|6) && change.binding_role!="binding" && dispatched.is_none() {
            // Unknown callback effects remain unknown, but no definite binding
            // occurrence or reaching-definition is invented for a value change.
            invalidate(facts,self.exact(node),Invalidation::Provider);
            self.evaluation_context=None;
            return Ok(());
        }
        if !matches!(
            change.mode.as_str(),
            "set" | "add" | "remove" | "remove-all" | "delete" | "reset"
        ) {
            invalidate(facts, self.exact(node), Invalidation::Write);
            return Ok(());
        }
        let Some(target_id) = capture_node(node, change.target_capture, &self.nodes) else {
            invalidate(facts, self.exact(node), Invalidation::Write);
            return Ok(());
        };
        let target = *self
            .nodes
            .get(&target_id)
            .ok_or("missing semantic change target")?;
        let Some(identity) = self.identity(target, scope) else {
            invalidate(facts, self.exact(node), Invalidation::Write);
            return Ok(());
        };
        let Some(range) = self.exact(target) else {
            invalidate(facts, self.exact(node), Invalidation::Write);
            return Ok(());
        };
        let previous = facts.get(&identity.key).cloned();
        if transferred.or(candidate).is_some_and(|o|matches!(o.effects,transfer::BindingEffects::Invalidate)) {
            invalidate(facts,Some(range),Invalidation::Provider);
        }
        // A list/prefix or dynamic alias can affect any element family. Keep no
        // scalar facts across it until the provider publishes disjoint families.
        if identity.list {
            invalidate(facts, self.exact(node), Invalidation::Write);
        } else {
            invalidate_where(facts, Some(range), Invalidation::Alias, |key, fact| {
                key != &identity.key
                    && (fact.list || may_alias(key, fact.alias.as_ref(), &identity))
            });
        }
        if !identity.key.local {
            let ty=if !identity.list&&self.shared_isolated&&shared::shared_preserved(node) {
                transferred.and_then(|o|transfer::inferred(&o.value)).unwrap_or(InferredType::Unknown)
            }else{InferredType::Unknown};
            if !identity.list {
                shared::global_write(&identity,ty.clone(),if change.mode=="delete" {None}else{candidate},facts);
                if change.mode=="delete" {if let Some(f)=facts.get_mut(&identity.key){f.candidate=None;}}
            }
            self.document.writes.push(Write {identity,range,role:WriteRole::Binding,post_type:ty});
            return Ok(());
        }
        let value = change
            .value_capture
            .and_then(|index| capture_node(node, index, &self.nodes))
            .and_then(|id| children.get(&id))
            .cloned()
            .unwrap_or(InferredType::Unknown);
        let identity_delta = identity_delta(change, &value);
        let stored = (!identity.list).then(|| storage_result(change)).flatten();
        let certified = matches!(change.version, 2 | 3 | 4 | 5 | 6)
            && change.target_only
            && (change.mode == "delete" || identity_delta);
        let mut ty = if let Some(output)=transferred {transfer::inferred(&output.value).unwrap_or(InferredType::Unknown)} else if let Some(result)=dispatched { result.ty().unwrap_or(InferredType::Unknown) } else { match change.mode.as_str() {
            "set" if stored.is_some() => stored.and_then(StorageResult::ty).unwrap(),
            "set" if !identity.list && declared_storage(change).is_some() => declared_storage(change).and_then(DeclaredStorage::ty).unwrap(),
            "set" if certified && identity_delta => value,
            "delete" if certified => InferredType::unset(),
            "add" if identity.list && certified && identity_delta => previous
                .as_ref()
                .filter(|fact| fact.has_current())
                .map_or(InferredType::Unknown, |fact| fact.ty.join(&value)),
            "remove" | "remove-all" if identity.list && certified && identity_delta => previous
                .as_ref()
                .map_or(InferredType::Unknown, |fact| fact.ty.clone()),
            _ => InferredType::Unknown,
        }};
        if identity.list
            && let InferredType::Values { multiple, .. } = &mut ty
        {
            *multiple = true;
        }
        if identity.list
            && matches!(change.mode.as_str(), "remove" | "remove-all")
            && let InferredType::Values { maybe_unset, .. } = &mut ty
        {
            *maybe_unset = true;
        }
        ty = ty.with_evidence(Evidence::Assignment);
        let history = matches!(ty, InferredType::Unknown)
            .then(|| previous.as_ref())
            .flatten()
            .and_then(|fact| {
                TypeHistory::from_current(fact, Some(range), Invalidation::Write)
                    .or_else(|| fact.history.clone())
            });
        self.document.writes.push(Write {
            identity: identity.clone(),
            range,
            role: WriteRole::Binding,
            post_type: ty.clone(),
        });
        facts.insert(
            identity.key.clone(),
            Fact {
                ty: ty.clone(),
                definitions: vec![range],
                alias: identity.alias.clone(),
                list: identity.list,
                history: history.clone(),
                candidate:None,
            },
        );
        // The target occurrence describes the value after this accepted write.
        if let Some(occurrence) = self
            .document
            .occurrences
            .iter_mut()
            .rev()
            .find(|occurrence| occurrence.node == target_id && matches!(&occurrence.reference, Reference::Variable { identity: found, .. } if found.key == identity.key))
        {
            occurrence.ty = ty;
            occurrence.history = history;
            if let Reference::Variable { reaching, .. } = &mut occurrence.reference {
                *reaching = vec![range];
            }
        }
        Ok(())
    }
    fn identity(&mut self, node: &AstNode, scope: u64) -> Option<Identity> {
        let key = (node.id, scope);
        if let Some(value) = self.identities.get(&key) {
            return value.clone();
        }
        let answer = (|| {
            if node.summary.as_ref()?.kind != "variable" {
                return None;
            }
            let mut records = node
                .summary
                .as_ref()?
                .public_data
                .iter()
                .filter(|record| record.schema_id == IDENTITY);
            let record = records.next()?;
            if records.next().is_some() || record.schema_version != 1 {
                return None;
            }
            let data: IdentityData = serde_json::from_str(&record.json).ok()?;
            let edit_range = data.name_range.as_ref().and_then(|name| {
                if name.grammar != "ascii-identifier-v1" {
                    return None;
                }
                let base = self.exact(node)?;
                let start = base.start.checked_add(usize::try_from(name.start).ok()?)?;
                let end = base.start.checked_add(usize::try_from(name.end).ok()?)?;
                (base.start <= start
                    && start < end
                    && end <= base.end
                    && self.document.source.get(start..end) == Some(data.name.as_str()))
                .then_some(TextRange::new(start, end))
            });
            // An invalid claim is not the same as an omitted edit (e.g. a list element).
            if data.scope == "local" && data.name_range.is_some() && edit_range.is_none() {
                self.document.unknown_variable_scopes.insert(scope);
            }
            let mut identity = identity_data(data, scope, node.syntax_context)?;
            identity.edit_range = edit_range;
            Some(identity)
        })();
        self.identities.insert(key, answer.clone());
        answer
    }
    fn parameters(&mut self, node: &AstNode, scope: u64, header: TextRange, facts: &mut Facts) {
        let Some(data) = parameter_bindings(
            node.metadata
                .iter()
                .map(|entry| (entry.key.as_str(), entry.value.as_str())),
        ) else {
            return;
        };
        let Some(header_length) = node
            .span
            .virtual_range
            .end
            .checked_sub(node.span.virtual_range.start)
        else {
            return;
        };
        let mut accepted = Vec::new();
        let mut names = HashSet::new();
        for parameter in data.parameters {
            let Some(identity) = identity_data(parameter.identity, scope, node.syntax_context)
            else {
                return;
            };
            if !identity.key.local
                || !names.insert(identity.key.clone())
                || parameter.class_name.is_empty()
                || parameter.start >= parameter.end
                || (data.version == 1
                    && (parameter.start < node.span.virtual_range.start
                        || parameter.end > node.span.virtual_range.end))
                || (data.version == 2 && parameter.end > header_length)
            {
                return;
            }
            let relative_start = if data.version == 1 {
                parameter.start - node.span.virtual_range.start
            } else {
                parameter.start
            };
            let relative_end = if data.version == 1 {
                parameter.end - node.span.virtual_range.start
            } else {
                parameter.end
            };
            let Ok(start) = usize::try_from(relative_start) else {
                return;
            };
            let Ok(end) = usize::try_from(relative_end) else {
                return;
            };
            let Some(start) = header.start.checked_add(start) else {
                return;
            };
            let Some(end) = header.start.checked_add(end) else {
                return;
            };
            if end > header.end || self.document.source.get(start..end).is_none() {
                return;
            }
            let declared = InferredType::Values {
                classes: BTreeSet::from([parameter.class_name.clone()]),
                multiple: !parameter.single,
                maybe_unset: false,
                support: TypeSupport::from(Evidence::Declaration),
            };
            let ty = if parameter.class_name == "java.lang.Object" {
                InferredType::Unknown
            } else {
                InferredType::Values {
                    classes: BTreeSet::from([parameter.class_name]),
                    multiple: !parameter.single,
                    maybe_unset: true,
                    support: TypeSupport::from(Evidence::ParameterBinding),
                }
            };
            accepted.push((identity, TextRange::new(start, end), ty, declared));
        }
        for (identity, range, ty, declared) in accepted {
            self.document
                .declared_parameters
                .insert(identity.key.clone(), declared);
            facts.insert(
                identity.key.clone(),
                Fact {
                    ty: ty.clone(),
                    definitions: vec![range],
                    alias: identity.alias.clone(),
                    list: identity.list,
                    history: None,
                    candidate:None,
                },
            );
            self.document.writes.push(Write {
                identity: identity.clone(),
                range,
                role: WriteRole::ExplicitDeclaration,
                post_type: ty.clone(),
            });
            self.document.occurrences.push(Occurrence {
                range,
                node: node.id,
                reference: Reference::Variable {
                    identity,
                    reaching: vec![range],
                },
                ty,
                history: None,
            });
        }
    }
    /// Semantic evaluation uses the current accepted virtual forest. Source UI
    /// still needs one Exact original range; a generated value is never an edit.
    fn evaluation_range(&self, node: &AstNode) -> Option<TextRange> {
        let range=TextRange::new(usize::try_from(node.span.virtual_range.start).ok()?,usize::try_from(node.span.virtual_range.end).ok()?);
        if let Some(mapped)=self.mapped_source {
            if !self.witnessed_nodes.contains(&node.id) || mapped.virtual_source().get(range.start..range.end)?!=node.text { return None; }
            let span=mapped.map_range(range).ok()?;
            if span.origins.iter().any(|origin|self.blocked.iter().any(|blocked|overlaps(*blocked,origin.original_range))) { return None; }
        } else { self.exact(node)?; }
        Some(range)
    }
    fn original_point(&self, at: usize) -> Option<TextRange> {
        let Some(mapped)=self.mapped_source else { return Some(TextRange::empty(at)); };
        let span=mapped.map_range(TextRange::empty(at)).ok()?;
        let [origin]=span.origins.as_slice() else { return None; };
        (origin.kind==skript_parser::OriginKind::Exact).then_some(origin.original_range)
    }
    fn exact(&self, node: &AstNode) -> Option<TextRange> {
        let range=if let Some(mapped)=self.mapped_source {
            if !self.witnessed_nodes.contains(&node.id) { return None; }
            let virtual_range=TextRange::new(usize::try_from(node.span.virtual_range.start).ok()?,usize::try_from(node.span.virtual_range.end).ok()?);
            if mapped.virtual_source().get(virtual_range.start..virtual_range.end)?!=node.text { return None; }
            let span=mapped.map_range(virtual_range).ok()?;
            let [origin]=span.origins.as_slice() else { return None; };
            if origin.kind!=skript_parser::OriginKind::Exact || !unique_projection(&self.ambiguous_projections,origin.original_range) { return None; }
            origin.original_range
        } else { exact_span(&node.span)? };
        (self.document.source.get(range.start..range.end)?==node.text
            && !self.blocked.iter().any(|blocked|overlaps(*blocked,range))).then_some(range)
    }
}

/// Only accepted final AST projections participate: TreeEdit can retain unused
/// old virtual bytes while appending the replacement fragment.
#[derive(Clone, Copy)]
struct ExactProjection { virtual_range: TextRange, original: TextRange, context: u64 }

fn exact_projection(mapped: &skript_parser::MappedSource, node: &AstNode) -> Option<ExactProjection> {
    let virtual_range=TextRange::new(node.span.virtual_range.start.try_into().ok()?,node.span.virtual_range.end.try_into().ok()?);
    if mapped.virtual_source().get(virtual_range.start..virtual_range.end)?!=node.text { return None; }
    let span=mapped.map_range(virtual_range).ok()?;
    let [origin]=span.origins.as_slice() else { return None; };
    (origin.kind==skript_parser::OriginKind::Exact).then_some(ExactProjection {virtual_range,original:origin.original_range,context:node.syntax_context})
}

/// Union each affine/hygiene family first so nested nodes count only once.
/// Then sweep half-open endpoints; more than one family means ambiguous origin.
fn projection_conflicts(active: &[ExactProjection]) -> Vec<TextRange> {
    let mut groups: BTreeMap<(i128,u64),Vec<TextRange>> = BTreeMap::new();
    for projection in active.iter().filter(|p|!p.original.is_empty()) {
        groups.entry((projection.virtual_range.start as i128-projection.original.start as i128,projection.context))
            .or_default().push(projection.original);
    }
    let mut events: BTreeMap<usize,i64> = BTreeMap::new();
    for ranges in groups.values_mut() {
        ranges.sort_by_key(|r|(r.start,r.end));
        let mut merged: Vec<TextRange> = Vec::new();
        for range in ranges.iter().copied() {
            if let Some(last)=merged.last_mut() && range.start<=last.end {
                last.end=last.end.max(range.end);
            } else { merged.push(range); }
        }
        for range in merged {
            *events.entry(range.start).or_default()+=1;
            *events.entry(range.end).or_default()-=1;
        }
    }
    let mut conflicts: Vec<TextRange> = Vec::new();
    let mut count=0i64;
    let mut previous=0;
    for (at,delta) in events {
        if count>1 && previous<at {
            if let Some(last)=conflicts.last_mut() && last.end==previous { last.end=at; }
            else { conflicts.push(TextRange::new(previous,at)); }
        }
        count+=delta;
        previous=at;
    }
    conflicts
}

fn unique_projection(conflicts: &[TextRange], original: TextRange) -> bool {
    if original.is_empty() { return false; }
    let next=conflicts.partition_point(|range|range.end<=original.start);
    conflicts.get(next).is_none_or(|range|range.start>=original.end)
}

impl FunctionWitness {
    fn from_node(node: &AstNode, name: &str, document: &Document) -> Option<Self> {
        let owner = unique_metadata(node, "function.document-id")?.to_owned();
        let source = if document.native_owner.as_deref() == Some(owner.as_str()) {
            Some(document.source_witness.clone())
        } else {
            unique_metadata(node, "function.source-witness").map(str::to_owned)
        };
        Some(Self {
            name: name.to_owned(),
            signature: unique_metadata(node, "function.signature")?.to_owned(),
            owner,
            revision: unique_metadata(node, "function.revision")?.to_owned(),
            source,
        })
    }
    fn matches(&self, definition: &FunctionDefinition, source: &str) -> bool {
        self.name == definition.name
            && self.signature == definition.signature_key()
            && definition.metadata.get("function.document-id") == Some(&self.owner)
            && (definition.metadata.get("function.revision") == Some(&self.revision)
                || self.source.as_deref() == Some(source))
    }
}

fn identity_data(data: IdentityData, scope: u64, context: u64) -> Option<Identity> {
    if data.resolution != "static"
        || data.name.is_empty()
        || !matches!(data.scope.as_str(), "local" | "global")
    {
        return None;
    }
    let local = data.scope == "local";
    Some(Identity {
        key: VariableKey {
            local,
            scope: if local { scope } else { 0 },
            context: if local { context } else { 0 },
            name: data.name,
        },
        alias: data.alias_key,
        list: data.list,
        edit_range: None,
    })
}

fn may_alias(key: &VariableKey, alias: Option<&String>, identity: &Identity) -> bool {
    if key.local != identity.key.local
        || key.scope != identity.key.scope
        || key.context != identity.key.context
    {
        return false;
    }
    match (alias, identity.alias.as_ref()) {
        (Some(a), Some(b)) => a == b,
        _ => true,
    }
}
fn definition_may_bind(write: &Identity, read: &Identity) -> bool {
    if write.key.local != read.key.local
        || write.key.scope != read.key.scope
        || write.key.context != read.key.context
    {
        return false;
    }
    write.key.name == read.key.name
        || read.key.local
            && match (&write.alias, &read.alias) {
                (Some(a), Some(b)) => a == b,
                _ => false,
            }
}
fn join_facts(left: &Facts, right: &Facts) -> Facts {
    let mut joined:Facts=left.iter()
        .filter_map(|(key, left)| {
            let right = right.get(key)?;
            let mut definitions = left.definitions.clone();
            definitions.extend(right.definitions.iter().copied());
            definitions.sort_by_key(|range| (range.start, range.end));
            definitions.dedup();
            if left.definitions.is_empty() || right.definitions.is_empty() {
                definitions.clear();
            }
            Some((
                key.clone(),
                Fact {
                    ty: if left.has_current() && right.has_current() {
                        left.ty
                            .join(&right.ty)
                            .with_evidence(Evidence::ControlFlowJoin)
                    } else {
                        InferredType::Unknown
                    },
                    definitions,
                    alias: if left.alias == right.alias {
                        left.alias.clone()
                    } else {
                        None
                    },
                    list: left.list || right.list,
                    history: TypeHistory::join(left.history.as_ref(), right.history.as_ref()),
                    candidate:shared::Candidate::join(left.candidate.as_ref(),right.candidate.as_ref()),
                },
            ))
        })
        .collect();
    // A candidate in only one branch is still a useful incomplete suggestion.
    // It never establishes that the binding is initialized on the other path.
    for (key,fact) in left.iter().chain(right.iter()) {
        if !key.local&&!joined.contains_key(key)&&fact.candidate.is_some() {
            if joined.len()>=4096 {break;}
            let mut copy=fact.clone();copy.ty=InferredType::Unknown;copy.definitions.clear();copy.history=None;
            joined.insert(key.clone(),copy);
        }
    }
    joined
}
// The issuer comes from the original node's accepted provider witness. Preserve
// duplicate contracts for the existing unique-metadata checks; do not deduplicate.
#[cfg(test)]
fn retain_semantic_contracts(node: &mut AstNode, issuer: Option<&str>) {
    retain_semantic_contracts_with_composition(node,issuer,&BTreeSet::new());
}
fn retain_semantic_contracts_with_composition(node: &mut AstNode, issuer: Option<&str>, composed:&BTreeSet<(String,String)>) {
    node.metadata.retain(|entry| {
        !matches!(
            entry.key.as_str(),
            CHANGE
                | FLOW
                | PARAMETERS
                | LOCAL_EFFECTS
                | guards::GUARD
                | guards::VALUES
                | guards::EVIDENCE
                | shared::BINDINGS
                | shared::SCOPE
                | OPERANDS
                | VALUE_RESULT
                | VARIABLE_READ
                | EVALUATION_CONTEXT
                | parser_wasm::host::semantic_transfer::METADATA
        ) || issuer.is_some_and(|issuer| entry.owner_component_id.as_deref() == Some(issuer))
            || entry.owner_component_id.as_ref().is_some_and(|owner| composed.contains(&(owner.clone(),entry.key.clone())))
    });
}
fn unique_metadata<'a>(node: &'a AstNode, key: &str) -> Option<&'a str> {
    let mut entries = node.metadata.iter().filter(|entry| entry.key == key);
    let value = entries.next()?;
    entries.next().is_none().then_some(value.value.as_str())
}
fn metadata_owner<'a>(node: &'a AstNode, key: &str) -> Option<&'a str> {
    let mut entries = node.metadata.iter().filter(|entry| entry.key == key);
    let entry = entries.next()?;
    if entries.next().is_some() {
        return None;
    }
    entry.owner_component_id.as_deref()
}
fn preserves_locals(node: &AstNode) -> bool {
    shared::local_preserved(node) || unique_metadata(node, LOCAL_EFFECTS)
        .and_then(|json| serde_json::from_str::<Flow>(json).ok())
        .is_some_and(|data| data.version == 1 && data.kind == "preserve")
}
fn identity_delta(change: &Change, value: &InferredType) -> bool {
    matches!(change.version, 2 | 3 | 4 | 5 | 6)
        && (change.identity_delta
            || value.proven_types().is_some_and(|(classes, _)| {
                classes
                    .iter()
                    .all(|class| change.identity_delta_types.contains(class))
            }))
}
fn storage_result(change: &Change) -> Option<&StorageResult> {
    (matches!(change.version, 3 | 4 | 5 | 6) && change.mode == "set")
        .then_some(change.storage_result.as_ref())
        .flatten()
        .filter(|result| result.ty().is_some())
}
fn declared_storage(change:&Change)->Option<&DeclaredStorage> {
    (matches!(change.version,5|6) && change.mode=="set").then_some(change.declared_storage.as_ref()).flatten().filter(|r|r.ty().is_some())
}
fn operand_prefix(
    node: &AstNode,
    body: &[u64],
    nodes: &HashMap<u64, &AstNode>,
    context: Option<&(String, String, String)>,
) -> Option<EvaluationPlan> {
    let contract: Operands = serde_json::from_str(unique_metadata(node, OPERANDS)?).ok()?;
    if let Some(required) = &contract.required_context {
        let (owner, key, value) = context?;
        if metadata_owner(node, OPERANDS) != Some(owner.as_str())
            || &required.key != key
            || &required.value != value
        {
            return None;
        }
    }
    let mut result = Vec::new();
    match contract.version {
        1 if contract.steps.is_empty() && !contract.complete => {
            let mut indices = HashSet::new();
            let mut children = HashSet::new();
            for index in contract.prefix {
                if !indices.insert(index) {
                    return None;
                }
                let child = capture_node(node, index, nodes)?;
                if body.contains(&child)
                    || !children.insert(child)
                    || node.children.iter().filter(|id| **id == child).count() != 1
                {
                    return None;
                }
                result.push(EvaluationStep {
                    child,
                    preserve_types: None,
                });
            }
            Some(EvaluationPlan {
                steps: result,
                complete: false,
            })
        }
        2 if contract.prefix.is_empty() && body.is_empty() => {
            let parent = exact_span(&node.span)?;
            let mut previous_end = parent.start;
            // Intrinsic children have no pattern captures. Their current native
            // forest, exact projection and provider receipt bind these indices.
            for (index, step) in contract.steps.into_iter().enumerate() {
                if step.child_index != index {
                    return None;
                }
                let child = *node.children.get(index)?;
                if node.children.iter().filter(|id| **id == child).count() != 1 {
                    return None;
                }
                let child_node = nodes.get(&child)?;
                let range = exact_span(&child_node.span)?;
                if child_node.syntax_context != node.syntax_context
                    || range.start < previous_end
                    || range.end > parent.end
                    || range.start >= range.end
                {
                    return None;
                }
                previous_end = range.end;
                result.push(EvaluationStep {
                    child,
                    preserve_types: Some(step.preserve_types),
                });
            }
            if contract.complete && result.len() != node.children.len() {
                return None;
            }
            Some(EvaluationPlan {
                steps: result,
                complete: contract.complete,
            })
        }
        _ => None,
    }
}
fn read_preserves_type_facts(read: &VariableRead, ty: &InferredType, catalog: &Catalog) -> bool {
    // Missing values may preserve a nullable bound only with an explicit lookup
    // contract. Do not infer the absence of defaults from the variable spelling
    // here; the authenticated provider owns that versioned semantic claim.
    let bound = if matches!(read.version,2|3) && read.missing_value == Some(MissingVariableValue::Empty) {
        ty.proven_types()
    } else {
        ty.proven_present()
    };
    let Some((classes, _)) = bound else {
        return false;
    };
    !classes.is_empty()
        && classes.iter().all(|class| {
            (!read.may_refresh_player || read.no_refresh_types.contains(class))
                && read
                    .requested_types
                    .iter()
                    .any(|requested| catalog.is_class_assignable(class, requested))
        })
}
pub(super) fn capture_node(
    node: &AstNode,
    index: u64,
    nodes: &HashMap<u64, &AstNode>,
) -> Option<u64> {
    if !source_geometry::pattern_capture_geometry_is_current(node) {
        return None;
    }
    let native = format!("{}{index}", source_geometry::PATTERN_CAPTURE_PREFIX);
    let mut slots = node
        .captures
        .iter()
        .filter(|capture| capture.name == native);
    let CaptureValue::Span(slot) = &slots.next()?.value else {
        return None;
    };
    if slots.next().is_some() {
        return None;
    }
    let prefix = format!("{index}:");
    let mut matches = node
        .captures
        .iter()
        .filter(|capture| capture.name.starts_with(&prefix));
    let capture = matches.next()?;
    if matches.next().is_some() {
        return None;
    }
    let CaptureValue::Node(id) = capture.value else {
        return None;
    };
    if !node.children.contains(&id) {
        return None;
    }
    let child = nodes.get(&id)?;
    (slot.virtual_range.start <= child.span.virtual_range.start
        && child.span.virtual_range.end <= slot.virtual_range.end)
        .then_some(id)
}
fn body_nodes(node: &AstNode) -> Result<Vec<u64>, String> {
    let mut captures = node
        .captures
        .iter()
        .filter(|capture| capture.name == "body");
    let Some(capture) = captures.next() else {
        return Ok(Vec::new());
    };
    if captures.next().is_some() {
        return Err("duplicate semantic body capture".into());
    }
    match &capture.value {
        CaptureValue::Nodes(ids) if ids.iter().all(|id| node.children.contains(id)) => {
            Ok(ids.clone())
        }
        _ => Err("semantic body capture references unavailable children".into()),
    }
}
fn known_type(node: &AstNode) -> InferredType {
    use parser_wasm::bindings::nlaocs::skript_parser_addon::types::DynamicMultiplicity;
    use parser_wasm::host::ExpressionPossibleReturnTypesState;
    let Some(summary) = &node.summary else {
        return InferredType::Unknown;
    };
    if summary.kind == "variable"
        || summary.possible_return_types_state != ExpressionPossibleReturnTypesState::Complete
    {
        return InferredType::Unknown;
    }
    let mut classes = summary
        .possible_return_types
        .iter()
        .cloned()
        .collect::<BTreeSet<_>>();
    if classes.is_empty() {
        classes.extend(summary.return_type.iter().cloned());
    }
    if classes.is_empty() || classes.contains("java.lang.Object") {
        return InferredType::Unknown;
    }
    let Some(multiplicity) = summary.multiplicity else {
        return InferredType::Unknown;
    };
    if multiplicity == DynamicMultiplicity::Both {
        return InferredType::Unknown;
    }
    InferredType::Values {
        classes,
        multiple: multiplicity == DynamicMultiplicity::Multiple,
        support: TypeSupport::inferred(),
        maybe_unset: !unique_metadata(node, VALUE_RESULT)
            .and_then(|json| serde_json::from_str::<Flow>(json).ok())
            .is_some_and(|value| value.version == 1 && value.kind == "non-empty"),
    }
}
fn native_cardinality(mut ty: InferredType, node: &AstNode) -> InferredType {
    use parser_wasm::bindings::nlaocs::skript_parser_addon::types::DynamicMultiplicity;
    let multiplicity = node
        .summary
        .as_ref()
        .and_then(|summary| summary.multiplicity);
    let multiple = match multiplicity {
        Some(DynamicMultiplicity::Single) => false,
        Some(DynamicMultiplicity::Multiple) => true,
        _ => return InferredType::Unknown,
    };
    if let InferredType::Values {
        multiple: value, ..
    } = &mut ty
    {
        *value = multiple;
    }
    ty
}
fn exact_span(span: &MappedSpan) -> Option<TextRange> {
    use parser_wasm::bindings::nlaocs::skript_parser_addon::types::OriginKind;
    let [origin] = span.origins.as_slice() else {
        return None;
    };
    if origin.kind != OriginKind::Exact {
        return None;
    }
    Some(TextRange::new(
        usize::try_from(origin.original_range.start).ok()?,
        usize::try_from(origin.original_range.end).ok()?,
    ))
}
fn overlaps(a: TextRange, b: TextRange) -> bool {
    a.start < b.end && b.start < a.end
}

#[cfg(test)]
#[path = "semantic_tests.rs"]
mod tests;

mod diagnostics;

#[cfg(test)]
mod type_fact_tests;
