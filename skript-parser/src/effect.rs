//! Effect parsing over lossless RawTree nodes and SSG registrations.
//!
//! The parser keeps source provenance and all ranked alternatives while sharing
//! the recursive Expression session used by standalone Expression parsing.
#![allow(missing_docs)] // Aggregate contracts are documented on their owning types.

use crate::expression::{
    capture_context, capture_expression_expected_types, capture_expression_flags,
    capture_expression_time_state,
};
use crate::{
    CandidateFailure, CandidateMatch, CandidateMatches, ConditionParseError,
    ExpressionParseContext, ExpressionParseEnvironment, ExpressionParseError,
    ExpressionParserConfig, ExpressionSession, FailureFrame, FailureFrameRole, FailureTrace,
    HOST_CONDITION_PARSER_ID, HOST_EFFECT_PARSER_ID, HOST_EXPRESSION_PARSER_ID, MappedSource,
    MatchSpan, MatchSyntaxKind, ParsedCapture, ParsedCaptureResult, ParsedCaptureStatus,
    ParsedCaptureValue, PatternCandidate, PatternCapture, PatternFailure, PatternFailureReason,
    RankedFailures, RawNode, RawNodeId, RawNodeKind, RegisteredSyntaxIdentity, TextRange,
    catalog_syntax_kind,
};
use std::collections::{BTreeMap, HashSet};
use syntaxes::{
    Catalog, CommonSyntax, DynamicSyntaxSnapshot, PossibleReturnTypesState, Syntax, SyntaxKind,
};
use thiserror::Error;

/// Input required to parse one lossless Simple node as an Effect.
pub struct EffectParseRequest<'a> {
    pub source: &'a MappedSource,
    pub node: &'a RawNode,
    pub context: ExpressionParseContext,
}

/// Resource budgets shared by Effect matching and nested Expression parsing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EffectParserConfig {
    pub expression: ExpressionParserConfig,
}

/// One valid Effect candidate in deterministic registration order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectCandidate {
    pub raw_node_id: RawNodeId,
    pub matched: CandidateMatch,
    /// All recursively parsed captures in pattern order.
    pub parsed_captures: Vec<ParsedCapture>,
    /// Opaque handler name for dynamically registered Effects.
    pub handler: Option<String>,
    /// Addon-owned metadata attached to a dynamic registration.
    pub metadata: BTreeMap<String, String>,
}

/// Fully parsed Effect candidate offered to CoreLibrary and addon semantics.
pub struct EffectSemanticRequest<'a> {
    /// Source text covered by the candidate's containing Effect node.
    pub input: &'a str,
    /// Context visible before the candidate is accepted.
    pub context: &'a ExpressionParseContext,
    /// Candidate with all recursively parsed captures.
    pub candidate: &'a EffectCandidate,
}

/// Semantic decision returned after an Effect candidate matched structurally.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EffectSemanticDecision {
    /// Accept the parser-owned candidate without changing it.
    UseCandidate,
    /// Accept the candidate with addon metadata and context for following nodes.
    Accepted {
        context: ExpressionParseContext,
        handler: Option<String>,
        metadata: BTreeMap<String, String>,
    },
    /// Reject this candidate while allowing lower-ranked candidates to continue.
    Reject {
        reason: String,
        diagnostics: Vec<crate::SemanticDiagnostic>,
    },
}

impl EffectCandidate {
    /// Iterates typed Expression captures without exposing parser-specific storage.
    pub fn expressions(&self) -> impl Iterator<Item = &crate::ExpressionNode> {
        self.parsed_captures.iter().filter_map(|capture| {
            if let Some(ParsedCaptureValue::Expression(expression)) = capture.result.value.as_ref()
            {
                Some(expression)
            } else {
                None
            }
        })
    }

    /// Iterates Condition captures resolved by any registered parser binding.
    pub fn conditions(&self) -> impl Iterator<Item = &crate::ConditionNode> {
        self.parsed_captures.iter().filter_map(|capture| {
            if let Some(ParsedCaptureValue::Condition(condition)) = capture.result.value.as_ref() {
                Some(condition)
            } else {
                None
            }
        })
    }

    /// Iterates nested Effect captures resolved by any registered parser binding.
    pub fn effects(&self) -> impl Iterator<Item = &EffectCandidate> {
        self.parsed_captures.iter().filter_map(|capture| {
            if let Some(ParsedCaptureValue::Effect(effect)) = capture.result.value.as_ref() {
                Some(effect.as_ref())
            } else {
                None
            }
        })
    }
}

/// A Simple node that no registered Effect accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownEffectNode {
    pub raw_node_id: RawNodeId,
    pub source: String,
    pub span: MatchSpan,
    /// Ranked rejected registrations and the aggregate matcher fallback.
    pub failures: RankedFailures<EffectCandidateFailure>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
/// Effect registration that matched a meaningful prefix but failed semantically.
pub struct EffectCandidateFailure {
    pub matched: CandidateFailure,
    pub element_class: Option<syntaxes::ClassName>,
    pub handler: Option<String>,
    pub metadata: BTreeMap<String, String>,
}

/// Selected Effect, later alternatives, or a source-preserving unknown node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectMatches {
    /// A native call is distinct from a registered Effect candidate.
    pub native_function: NativeFunctionMatch,
    pub selected: Option<EffectCandidate>,
    pub alternatives: Vec<EffectCandidate>,
    pub unknown: Option<UnknownEffectNode>,
}

/// Native function parsing precedes registered Effect matching.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum NativeFunctionMatch {
    #[default]
    NotCall,
    Selected {
        raw_node_id: RawNodeId,
        node: Box<crate::ExpressionNode>,
    },
    /// A complete call shape failed signature/argument resolution.
    Rejected,
    /// No binding was adopted; an argument needs unavailable conversion data.
    Unresolved,
}

impl EffectMatches {
    pub fn has_selection(&self) -> bool {
        self.selected.is_some() || self.selected_function().is_some()
    }

    pub fn selected_function(&self) -> Option<&crate::ExpressionNode> {
        match &self.native_function {
            NativeFunctionMatch::Selected { node, .. } => Some(node),
            _ => None,
        }
    }

    pub fn selected_raw_node_id(&self) -> Option<RawNodeId> {
        match &self.native_function {
            NativeFunctionMatch::Selected { raw_node_id, .. } => Some(*raw_node_id),
            _ => self
                .selected
                .as_ref()
                .map(|candidate| candidate.raw_node_id),
        }
    }

    pub fn function_rejected(&self) -> bool {
        matches!(self.native_function, NativeFunctionMatch::Rejected)
    }

    /// Consumes an accepted statement without inventing a registered Effect.
    pub fn into_selected_capture(
        mut self,
        catalog: &Catalog,
    ) -> Result<(crate::ParsedCaptureSemanticSummary, ParsedCaptureValue), Self> {
        if self.selected_function().is_some() {
            if let NativeFunctionMatch::Selected { node, .. } =
                std::mem::take(&mut self.native_function)
            {
                return Ok((
                    crate::expression::expression_semantic_summary(&node),
                    ParsedCaptureValue::Expression(*node),
                ));
            }
        }
        if let Some(selected) = self.selected.take() {
            return Ok((
                effect_semantic_summary(&selected, catalog),
                ParsedCaptureValue::Effect(Box::new(selected)),
            ));
        }
        Err(self)
    }
}

/// Failure while validating a RawTree node or parsing its Effect contents.
#[derive(Debug, Clone, Error)]
pub enum EffectParseError {
    #[error("Effect parsing requires a Simple RawTree node, got {actual:?}")]
    UnsupportedNodeKind { actual: RawNodeKind },
    #[error("Simple RawTree node {node_id} has no code span")]
    MissingCodeSpan { node_id: RawNodeId },
    #[error("Effect syntax context {node_context} does not match parser context {parser_context}")]
    SyntaxContextMismatch {
        node_context: u64,
        parser_context: u64,
    },
    #[error("Effect code range {range} is invalid for the mapped source")]
    InvalidCodeRange { range: TextRange },
    #[error("failed to map Effect code: {message}")]
    SourceMap { message: String },
    #[error(transparent)]
    Expression(#[from] ExpressionParseError),
    #[error(transparent)]
    Condition(#[from] ConditionParseError),
}

/// Parses one Simple node with static EffectSection and Effect registrations.
///
/// # Examples
///
/// ```no_run
/// use skript_parser::{
///     EffectParseRequest, EffectParserConfig, ExpressionParseContext, MappedSource,
///     NoopExpressionEnvironment, RawTreeOptions, parse_effect, parse_raw_tree,
/// };
/// use syntaxes::Catalog;
///
/// fn parse_line(catalog: &Catalog) -> Result<(), Box<dyn std::error::Error>> {
///     let source = MappedSource::identity("broadcast \"hello\"");
///     let tree = parse_raw_tree(&source, RawTreeOptions::for_skript_version(2, 15));
///     let node = tree.get(tree.roots[0]).expect("one source line");
///     let result = parse_effect(
///         catalog,
///         EffectParseRequest {
///             source: &source,
///             node,
///             context: ExpressionParseContext::default(),
///         },
///         &mut NoopExpressionEnvironment,
///         EffectParserConfig::default(),
///     )?;
///     assert!(result.selected.is_some() || result.unknown.is_some());
///     Ok(())
/// }
/// ```
///
/// # Errors
///
/// Returns [EffectParseError] when the node is not Simple, its source/context
/// does not match the request, or nested pattern/Expression parsing fails.
pub fn parse_effect<E: ExpressionParseEnvironment>(
    catalog: &Catalog,
    request: EffectParseRequest<'_>,
    environment: &mut E,
    config: EffectParserConfig,
) -> Result<EffectMatches, EffectParseError> {
    parse_effect_with_snapshot(catalog, None, request, environment, config)
}

/// Parses one Simple node with static EffectSections and static/dynamic Effects.
///
/// The complete code span must match one candidate. `%type%` captures recurse
/// through the same Expression session, so nested candidates share memoization,
/// resource limits, hook ordering, and transactional selection.
pub fn parse_effect_with_snapshot<E: ExpressionParseEnvironment>(
    catalog: &Catalog,
    dynamic_snapshot: Option<&DynamicSyntaxSnapshot>,
    request: EffectParseRequest<'_>,
    environment: &mut E,
    config: EffectParserConfig,
) -> Result<EffectMatches, EffectParseError> {
    if request.node.kind != RawNodeKind::Simple {
        return Err(EffectParseError::UnsupportedNodeKind {
            actual: request.node.kind,
        });
    }
    let node_context = u64::from(request.node.syntax_context.get());
    if node_context != request.context.syntax_context {
        return Err(EffectParseError::SyntaxContextMismatch {
            node_context,
            parser_context: request.context.syntax_context,
        });
    }
    let code_span = request
        .node
        .code_span
        .as_ref()
        .ok_or(EffectParseError::MissingCodeSpan {
            node_id: request.node.id,
        })?;
    let range = code_span.virtual_range;
    if !range.is_valid_for(request.source.virtual_source()) {
        return Err(EffectParseError::InvalidCodeRange { range });
    }

    let mut session = ExpressionSession::new(
        catalog,
        dynamic_snapshot,
        request.source,
        environment,
        request.context,
        config.expression,
    );
    parse_effect_range_with_session(&mut session, range, request.node.id, 0)
}

enum EffectCandidateResolution {
    Accepted(EffectCandidate),
    Rejected(EffectCandidateFailure),
}

pub(crate) fn parse_effect_range_with_session<E: ExpressionParseEnvironment>(
    session: &mut ExpressionSession<'_, E>,
    range: TextRange,
    raw_node_id: RawNodeId,
    depth: usize,
) -> Result<EffectMatches, EffectParseError> {
    session.ensure_depth(depth)?;
    // Captures can accept provider effects before Effect semantics run. A
    // rejected parent must not retain that RHS state or its writer receipts.
    // The existing boundary also unwinds cancellation/errors and stale memo.
    let checkpoint=session.begin_recovery_scope().map_err(|message|session.environment_error(message))?;
    let result=parse_effect_candidate_range_with_session(session,range,raw_node_id,depth);
    let accepted=result.as_ref().is_ok_and(|matches|matches.selected.is_some()
        || matches!(&matches.native_function,NativeFunctionMatch::Selected {..}));
    session.finish_recovery_scope(checkpoint,accepted).map_err(|message|session.environment_error(message))?;
    result
}

fn parse_effect_candidate_range_with_session<E: ExpressionParseEnvironment>(
    session: &mut ExpressionSession<'_, E>,
    range: TextRange,
    raw_node_id: RawNodeId,
    depth: usize,
) -> Result<EffectMatches, EffectParseError> {
    match crate::function::parse_function_statement(session, range, depth)? {
        crate::function::FunctionStatementParse::Selected(node) => {
            return Ok(EffectMatches {
                native_function: NativeFunctionMatch::Selected {
                    raw_node_id,
                    node: Box::new(node),
                },
                selected: None,
                alternatives: Vec::new(),
                unknown: None,
            });
        }
        crate::function::FunctionStatementParse::Unselected(failure) => {
            let span = session.map_range(range)?;
            let source = range
                .slice(session.source().virtual_source())
                .ok_or(EffectParseError::InvalidCodeRange { range })?
                .to_owned();
            return Ok(EffectMatches {
                native_function: if failure
                    .as_ref()
                    .is_some_and(crate::FailureTrace::conversion_unknown)
                {
                    NativeFunctionMatch::Unresolved
                } else {
                    NativeFunctionMatch::Rejected
                },
                selected: None,
                alternatives: Vec::new(),
                unknown: Some(UnknownEffectNode {
                    raw_node_id,
                    source,
                    span: span.clone(),
                    failures: RankedFailures {
                        fallback: Some(failure.unwrap_or_else(|| nested_failure_trace(span))),
                        candidates: Vec::new(),
                    },
                }),
            });
        }
        crate::function::FunctionStatementParse::NotCall => {}
    }
    let mut candidates = effect_pattern_candidates(session);
    session.retain_viable_patterns(range, &mut candidates)?;
    let matches = session.match_candidates_at_depth(range, &candidates, depth)?;
    let CandidateMatches {
        selected: matched_selected,
        alternatives: matched_alternatives,
        failures: mut matcher_failures,
    } = matches;
    let mut ranked = matched_selected
        .into_iter()
        .chain(matched_alternatives)
        .collect::<Vec<_>>();
    let mut accepted = Vec::new();
    let mut candidate_failures = Vec::new();
    let initial_context = session.context().clone();
    let mut selected_context = None;
    for matched in ranked.drain(..) {
        session.check_cancelled()?;
        session.replace_context(initial_context.clone());
        let resolved_order = candidates
            .iter()
            .find(|candidate| candidate.registration_id == matched.registration_id)
            .and_then(|candidate| candidate.resolved_order);
        let local = matched.matched.span.local_range;
        let span = session.map_range(TextRange::new(
            range.start + local.start,
            range.start + local.end,
        ))?;
        if let Some(trace) = session.event_restriction_failure(&matched.registration_id, span) {
            candidate_failures.push(effect_candidate_failure(
                session,
                semantic_candidate_failure(&matched, resolved_order, trace),
            ));
            continue;
        }
        session
            .begin_semantic_candidate()
            .map_err(|message| session.environment_error(message))?;
        let candidate = (|| {
            session
                .activate_pattern_candidate(&matched)
                .map_err(|message| session.environment_error(message))?;
            effect_candidate(raw_node_id, matched, resolved_order, session, range, depth)
        })();
        let keep = candidate.as_ref().is_ok_and(|candidate| {
            matches!(candidate, EffectCandidateResolution::Accepted(_)) && accepted.is_empty()
        });
        if keep {
            selected_context = Some(session.context().clone());
        }
        session
            .finish_semantic_candidate(keep)
            .map_err(|message| session.environment_error(message))?;
        match candidate? {
            EffectCandidateResolution::Accepted(candidate) => {
                accepted.push(candidate);
            }
            EffectCandidateResolution::Rejected(candidate) => {
                candidate_failures.push(candidate);
            }
        }
    }
    session.replace_context(selected_context.unwrap_or(initial_context));
    let selected = (!accepted.is_empty()).then(|| accepted.remove(0));
    let alternatives = accepted;
    if selected.is_none()
        && let Some(primary) = matcher_failures.primary().cloned()
        && let Some(mut candidate) = candidates
            .iter()
            .find(|candidate| candidate.registration_id == primary.registration_id)
            .cloned()
    {
        if let Some(pattern_index) = primary.pattern_index {
            candidate
                .patterns
                .retain(|pattern| pattern.pattern_index == pattern_index);
        }
        if let Some(recovered) =
            session.recover_candidate_failures_at_depth(range, &[candidate], depth)?
            && let Some(target) = matcher_failures.candidates.iter_mut().find(|candidate| {
                candidate.registration_id == recovered.registration_id
                    && candidate.pattern_index == recovered.pattern_index
            })
        {
            for trace in std::iter::once(recovered.trace).chain(recovered.related) {
                if trace != target.trace && !target.related.contains(&trace) {
                    target.related.push(trace);
                }
            }
            target.related.sort_by_key(|trace| {
                let range = trace.root_cause().failure.span.mapped.virtual_range;
                (range.start, range.end)
            });
        }
    }
    let unknown = if selected.is_none() {
        let source = range
            .slice(session.source().virtual_source())
            .ok_or(EffectParseError::InvalidCodeRange { range })?
            .to_owned();
        let mapped =
            session
                .source()
                .map_range(range)
                .map_err(|error| EffectParseError::SourceMap {
                    message: error.to_string(),
                })?;
        candidate_failures.extend(
            matcher_failures
                .candidates
                .into_iter()
                .map(|matched| effect_candidate_failure(session, matched)),
        );
        candidate_failures.sort_by(|current, candidate| {
            crate::failure::compare_failure_trace_rank(
                &current.matched.trace,
                &candidate.matched.trace,
            )
            .then_with(|| {
                (
                    std::cmp::Reverse(current.matched.literal_anchor),
                    current.matched.resolved_order.is_none(),
                    current.matched.resolved_order.unwrap_or(usize::MAX),
                    current.matched.priority,
                    current.matched.registration_order,
                )
                    .cmp(&(
                        std::cmp::Reverse(candidate.matched.literal_anchor),
                        candidate.matched.resolved_order.is_none(),
                        candidate.matched.resolved_order.unwrap_or(usize::MAX),
                        candidate.matched.priority,
                        candidate.matched.registration_order,
                    ))
            })
        });
        let mut seen = HashSet::new();
        candidate_failures.retain(|candidate| {
            seen.insert((
                candidate.matched.registration_id.clone(),
                candidate.matched.pattern_index,
            ))
        });
        Some(UnknownEffectNode {
            raw_node_id,
            source,
            span: MatchSpan {
                local_range: range,
                mapped,
            },
            failures: RankedFailures {
                fallback: matcher_failures.fallback,
                candidates: candidate_failures,
            },
        })
    } else {
        None
    };

    Ok(EffectMatches {
        native_function: NativeFunctionMatch::NotCall,
        selected,
        alternatives,
        unknown,
    })
}

fn effect_pattern_candidates<'a, E: ExpressionParseEnvironment>(
    session: &mut ExpressionSession<'a, E>,
) -> Vec<PatternCandidate<'a>> {
    // Skript tries EffectSection registrations before ordinary Effects.
    let mut candidates = session.syntax_candidates(SyntaxKind::Section);
    {
        let catalog = session.catalog();
        candidates.retain(|candidate| {
            effect_candidate_common(
                catalog,
                candidate.kind,
                &candidate.definition_id,
                &candidate.registration_id,
            )
            .is_some()
        });
    }
    candidates.extend(session.syntax_candidates(SyntaxKind::Effect));
    candidates
}

fn effect_candidate_common<'a>(
    catalog: &'a Catalog,
    kind: MatchSyntaxKind,
    definition_id: &str,
    registration_id: &str,
) -> Option<&'a CommonSyntax> {
    catalog
        .syntax_by_registration_id(registration_id)
        .into_iter()
        .find_map(|syntax| match (kind, syntax) {
            (MatchSyntaxKind::Effect, Syntax::Effect(effect))
                if effect.common.definition_id.as_str() == definition_id =>
            {
                Some(&effect.common)
            }
            (MatchSyntaxKind::Section, Syntax::Section(section))
                if section.effect_section
                    && section.common.definition_id.as_str() == definition_id =>
            {
                Some(&section.common)
            }
            _ => None,
        })
}

fn semantic_candidate_failure(
    matched: &CandidateMatch,
    resolved_order: Option<usize>,
    trace: FailureTrace,
) -> CandidateFailure {
    CandidateFailure {
        kind: matched.kind,
        definition_id: matched.definition_id.clone(),
        registration_id: matched.registration_id.clone(),
        priority: matched.priority,
        registration_order: matched.registration_order,
        resolved_order,
        literal_anchor: matched.literal_anchor,
        pattern_index: Some(matched.pattern_index),
        pattern: Some(matched.pattern.clone()),
        trace,
        related: Vec::new(),
    }
}

fn effect_candidate_failure<E: ExpressionParseEnvironment>(
    session: &ExpressionSession<'_, E>,
    matched: CandidateFailure,
) -> EffectCandidateFailure {
    let dynamic = session.dynamic_snapshot().and_then(|snapshot| {
        snapshot
            .definitions
            .values()
            .find(|definition| definition.id.qualified() == matched.registration_id)
    });
    let element_class = effect_candidate_common(
        session.catalog(),
        matched.kind,
        &matched.definition_id,
        &matched.registration_id,
    )
    .map(|common| common.element_class.clone());
    EffectCandidateFailure {
        matched,
        element_class,
        handler: dynamic.map(|definition| definition.handler.clone()),
        metadata: dynamic.map_or_else(BTreeMap::new, |definition| definition.metadata.clone()),
    }
}

pub(crate) fn effect_semantic_summary(
    candidate: &EffectCandidate,
    catalog: &Catalog,
) -> crate::ParsedCaptureSemanticSummary {
    crate::ParsedCaptureSemanticSummary {
        default_expression: None,
        kind: "effect".to_owned(),
        definition_id: Some(candidate.matched.definition_id.clone()),
        registration_id: Some(candidate.matched.registration_id.clone()),
        element_class: effect_candidate_common(
            catalog,
            candidate.matched.kind,
            &candidate.matched.definition_id,
            &candidate.matched.registration_id,
        )
        .map(|common| common.element_class.clone()),
        pattern_index: Some(candidate.matched.pattern_index),
        return_type: None,
        possible_return_types: Vec::new(),
        possible_return_types_state: PossibleReturnTypesState::Complete,
        multiplicity: None,
        public_data: Vec::new(),
        metadata: candidate.metadata.clone(),
    }
}

fn effect_candidate<E: ExpressionParseEnvironment>(
    raw_node_id: RawNodeId,
    matched: CandidateMatch,
    resolved_order: Option<usize>,
    session: &mut ExpressionSession<'_, E>,
    frame_range: TextRange,
    depth: usize,
) -> Result<EffectCandidateResolution, EffectParseError> {
    let frame_start = frame_range.start;
    let dynamic = session.dynamic_snapshot().and_then(|snapshot| {
        snapshot
            .definitions
            .values()
            .find(|definition| definition.id.qualified() == matched.registration_id)
    });
    let element_class = effect_candidate_common(
        session.catalog(),
        matched.kind,
        &matched.definition_id,
        &matched.registration_id,
    )
    .map(|common| common.element_class.clone());
    let handler = dynamic.map(|definition| definition.handler.clone());
    let dynamic_handler = dynamic.map(|definition| definition.handler.as_str());
    let metadata = dynamic.map_or_else(BTreeMap::new, |definition| definition.metadata.clone());
    let capture_bindings = session
        .environment()
        .registered_capture_bindings(RegisteredSyntaxIdentity {
            kind: catalog_syntax_kind(matched.kind),
            definition_id: &matched.definition_id,
            registration_id: &matched.registration_id,
            pattern_index: Some(matched.pattern_index),
            pattern_source: Some(&matched.pattern),
            tags: Some(&matched.matched.tags),
            mark: Some(matched.matched.mark),
            dynamic_handler,
        })
        .map_err(|message| EffectParseError::Expression(session.environment_error(message)))?;
    let children = matched
        .matched
        .captures
        .iter()
        .filter_map(|capture| match capture {
            PatternCapture::TypeExpression {
                resolution_id: Some(id),
                ..
            } => session.resolved_node(id).cloned(),
            PatternCapture::Regex { .. }
            | PatternCapture::TypeExpression {
                resolution_id: None,
                ..
            } => None,
        })
        .collect::<Vec<_>>();
    let mut parsed_captures = Vec::new();
    for capture in &matched.matched.captures {
        let capture_index = capture.capture_index();
        if let PatternCapture::TypeExpression {
            resolution_id: Some(id),
            ..
        } = capture
            && let Some(node) = session.resolved_node(id).cloned()
        {
            parsed_captures.push(crate::expression_parsed_capture(capture_index, node));
            continue;
        }
        let PatternCapture::Regex {
            pattern_span, span, ..
        } = capture
        else {
            continue;
        };
        let Some(binding) = capture_bindings
            .iter()
            .find(|binding| binding.capture_index == capture_index)
        else {
            continue;
        };
        let local = span.local_range;
        let range = TextRange::new(frame_start + local.start, frame_start + local.end);
        let parsed = match binding.parser_id.as_str() {
            HOST_EXPRESSION_PARSER_ID => {
                let context =
                    capture_context(session.context(), binding, &children).map_err(|message| {
                        EffectParseError::Expression(session.environment_error(message))
                    })?;
                let expected = capture_expression_expected_types(binding).map_err(|message| {
                    EffectParseError::Expression(session.environment_error(message))
                })?;
                let capture_time =
                    capture_expression_time_state(binding, 0).map_err(|message| {
                        EffectParseError::Expression(session.environment_error(message))
                    })?;
                let (allow_literals, allow_expressions) = capture_expression_flags(binding)
                    .map_err(|message| {
                        EffectParseError::Expression(session.environment_error(message))
                    })?;
                let previous = context.map(|context| session.replace_context(context));
                let parsed = session.parse_capture_expression_prefixes(
                    binding,
                    range,
                    &expected,
                    allow_literals,
                    allow_expressions,
                    capture_time,
                    depth + 1,
                );
                if let Some(previous) = previous {
                    session.replace_context(previous);
                }
                let parsed = parsed?;
                let cause = parsed.failure;
                let mut candidates = parsed
                    .candidates
                    .into_iter()
                    .filter(|candidate| candidate.node.span.local_range.end == range.end);
                match candidates.next() {
                    Some(candidate) => {
                        // Retain the selected child's deferred state and hook
                        // receipts inside this Effect candidate's transaction.
                        session.select_expression(&candidate.node)?;
                        session.check_cancelled()?;
                        let mut capture =
                            crate::expression_parsed_capture(capture_index, candidate.node);
                        capture.binding = binding.clone();
                        capture
                    }
                    None => {
                        let trace = cause
                            .unwrap_or_else(|| nested_failure_trace(span.clone()))
                            .with_parent(semantic_failure_frame(
                                &matched,
                                *pattern_span,
                                span.clone(),
                                FailureFrameRole::ExpressionCapture {
                                    index: capture_index,
                                },
                            ));
                        if binding.required {
                            return Ok(EffectCandidateResolution::Rejected(
                                semantic_effect_candidate_failure(
                                    &matched,
                                    resolved_order,
                                    trace,
                                    element_class.clone(),
                                    handler.clone(),
                                    metadata.clone(),
                                ),
                            ));
                        }
                        ParsedCapture {
                            capture_index,
                            binding: binding.clone(),
                            result: ParsedCaptureResult::failure(
                                binding.parser_id.clone(),
                                span.clone(),
                                "expression capture did not match",
                            ),
                        }
                    }
                }
            }
            HOST_CONDITION_PARSER_ID => {
                let context = session.capture_context(binding).map_err(|message| {
                    EffectParseError::Expression(session.environment_error(message))
                })?;
                let previous = context.map(|context| session.replace_context(context));
                let parsed =
                    crate::condition::parse_condition_with_session(session, range, depth + 1);
                if let Some(previous) = previous {
                    session.replace_context(previous);
                }
                let parsed = parsed?;
                match parsed.selected {
                    Some(selected) => {
                        let mut capture =
                            crate::condition_parsed_capture(capture_index, selected.node);
                        capture.binding = binding.clone();
                        capture
                    }
                    None => {
                        let cause = parsed
                            .unknown
                            .map(condition_failure_trace)
                            .unwrap_or_else(|| nested_failure_trace(span.clone()));
                        let trace = cause.with_parent(semantic_failure_frame(
                            &matched,
                            *pattern_span,
                            span.clone(),
                            FailureFrameRole::ConditionCapture {
                                index: capture_index,
                            },
                        ));
                        if binding.required {
                            return Ok(EffectCandidateResolution::Rejected(
                                semantic_effect_candidate_failure(
                                    &matched,
                                    resolved_order,
                                    trace,
                                    element_class.clone(),
                                    handler.clone(),
                                    metadata.clone(),
                                ),
                            ));
                        }
                        ParsedCapture {
                            capture_index,
                            binding: binding.clone(),
                            result: ParsedCaptureResult::failure(
                                binding.parser_id.clone(),
                                span.clone(),
                                "condition capture did not match",
                            ),
                        }
                    }
                }
            }
            HOST_EFFECT_PARSER_ID => {
                let context = session.capture_context(binding).map_err(|message| {
                    EffectParseError::Expression(session.environment_error(message))
                })?;
                let previous = context.map(|context| session.replace_context(context));
                let parsed =
                    parse_effect_range_with_session(session, range, raw_node_id, depth + 1);
                if let Some(previous) = previous {
                    session.replace_context(previous);
                }
                let parsed = parsed?;
                match parsed.into_selected_capture(session.catalog()) {
                    Ok((summary, value)) => ParsedCapture {
                        capture_index,
                        binding: binding.clone(),
                        result: ParsedCaptureResult::success(
                            binding.parser_id.clone(),
                            span.clone(),
                            Some(summary),
                            value,
                        ),
                    },
                    Err(parsed) => {
                        let cause = parsed
                            .unknown
                            .map(effect_failure_trace)
                            .unwrap_or_else(|| nested_failure_trace(span.clone()));
                        let trace = cause.with_parent(semantic_failure_frame(
                            &matched,
                            *pattern_span,
                            span.clone(),
                            FailureFrameRole::EffectCapture {
                                index: capture_index,
                            },
                        ));
                        if binding.required {
                            return Ok(EffectCandidateResolution::Rejected(
                                semantic_effect_candidate_failure(
                                    &matched,
                                    resolved_order,
                                    trace,
                                    element_class.clone(),
                                    handler.clone(),
                                    metadata.clone(),
                                ),
                            ));
                        }
                        ParsedCapture {
                            capture_index,
                            binding: binding.clone(),
                            result: ParsedCaptureResult::failure(
                                binding.parser_id.clone(),
                                span.clone(),
                                "effect capture did not match",
                            ),
                        }
                    }
                }
            }
            _ => {
                let result = ParsedCaptureResult::failure(
                    binding.parser_id.clone(),
                    span.clone(),
                    format!("no native parser route for {}", binding.parser_id),
                );
                if binding.required {
                    let trace =
                        nested_failure_trace(span.clone()).with_parent(semantic_failure_frame(
                            &matched,
                            *pattern_span,
                            span.clone(),
                            FailureFrameRole::EffectCapture {
                                index: capture_index,
                            },
                        ));
                    return Ok(EffectCandidateResolution::Rejected(
                        semantic_effect_candidate_failure(
                            &matched,
                            resolved_order,
                            trace,
                            element_class.clone(),
                            handler.clone(),
                            metadata.clone(),
                        ),
                    ));
                }
                ParsedCapture {
                    capture_index,
                    binding: binding.clone(),
                    result,
                }
            }
        };
        if parsed.result.status != ParsedCaptureStatus::Failed || !binding.required {
            parsed_captures.push(parsed);
        }
    }
    let mut candidate = EffectCandidate {
        raw_node_id,
        matched,
        parsed_captures,
        handler,
        metadata,
    };
    let input = frame_range
        .slice(session.source().virtual_source())
        .ok_or(EffectParseError::InvalidCodeRange { range: frame_range })?;
    let context = session.context().clone();
    let decision = session
        .environment_mut()
        .resolve_effect_candidate(EffectSemanticRequest {
            input,
            context: &context,
            candidate: &candidate,
        })
        .map_err(|message| EffectParseError::Expression(session.environment_error(message)))?;
    match decision {
        EffectSemanticDecision::UseCandidate => {}
        EffectSemanticDecision::Accepted {
            context,
            handler,
            metadata,
        } => {
            session.replace_context(context);
            candidate.handler = handler;
            candidate.metadata = metadata;
        }
        EffectSemanticDecision::Reject {
            reason,
            diagnostics,
        } => {
            let candidate_span = candidate.matched.matched.span.clone();
            let span = crate::failure::semantic_failure_span(&candidate_span, &diagnostics);
            let trace = FailureTrace::leaf(PatternFailure {
                span: span.clone(),
                reasons: vec![PatternFailureReason::HookRejected { reason }],
            })
            .with_parent(FailureFrame {
                kind: candidate.matched.kind,
                definition_id: candidate.matched.definition_id.clone(),
                registration_id: candidate.matched.registration_id.clone(),
                pattern_index: candidate.matched.pattern_index,
                pattern: candidate.matched.pattern.clone(),
                element_path: Vec::new(),
                pattern_span: None,
                input_span: candidate_span,
                role: FailureFrameRole::SemanticCandidate,
            })
            .with_semantic_diagnostics(diagnostics);
            return Ok(EffectCandidateResolution::Rejected(
                semantic_effect_candidate_failure(
                    &candidate.matched,
                    resolved_order,
                    trace,
                    element_class,
                    candidate.handler,
                    candidate.metadata,
                ),
            ));
        }
    }
    Ok(EffectCandidateResolution::Accepted(candidate))
}

fn semantic_effect_candidate_failure(
    matched: &CandidateMatch,
    resolved_order: Option<usize>,
    trace: FailureTrace,
    element_class: Option<syntaxes::ClassName>,
    handler: Option<String>,
    metadata: BTreeMap<String, String>,
) -> EffectCandidateFailure {
    EffectCandidateFailure {
        matched: semantic_candidate_failure(matched, resolved_order, trace),
        element_class,
        handler,
        metadata,
    }
}

fn semantic_failure_frame(
    matched: &CandidateMatch,
    pattern_span: syntax_pattern_parser::syntax::Span,
    input_span: MatchSpan,
    role: FailureFrameRole,
) -> FailureFrame {
    FailureFrame {
        kind: matched.kind,
        definition_id: matched.definition_id.clone(),
        registration_id: matched.registration_id.clone(),
        pattern_index: matched.pattern_index,
        pattern: matched.pattern.clone(),
        element_path: Vec::new(),
        pattern_span: Some(pattern_span),
        input_span,
        role,
    }
}

fn condition_failure_trace(unknown: crate::UnknownCondition) -> FailureTrace {
    unknown
        .failure
        .unwrap_or_else(|| nested_failure_trace(unknown.span))
}

pub(crate) fn effect_failure_trace(unknown: UnknownEffectNode) -> FailureTrace {
    let RankedFailures {
        fallback,
        candidates,
    } = unknown.failures;
    candidates
        .into_iter()
        .next()
        .map(|candidate| {
            let mut trace = candidate.matched.trace;
            for related in candidate.matched.related {
                trace
                    .semantic_diagnostics
                    .extend(related.semantic_diagnostics().into_iter().cloned());
            }
            trace
        })
        .or(fallback)
        .unwrap_or_else(|| nested_failure_trace(unknown.span))
}

pub(crate) fn nested_failure_trace(span: MatchSpan) -> FailureTrace {
    FailureTrace::leaf(PatternFailure {
        span,
        reasons: vec![crate::PatternFailureReason::TrailingInput],
    })
}
