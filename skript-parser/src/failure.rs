//! Structured provenance for failures produced by nested syntax parsing.

use std::cmp::Ordering;

use crate::{
    MappedSpan, MatchSpan, MatchSyntaxKind, PatternFailure, PatternPathSegment, TextRange,
};
use syntax_pattern_parser::syntax::Span as PatternSpan;

/// Execution was cancelled, independently of syntax mismatch or extension failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("native parsing was cancelled")]
pub struct ParseCancelled;

/// Finds cancellation through nested parser errors without inspecting message text.
pub fn parse_cancellation<'a>(
    mut error: &'a (dyn std::error::Error + 'static),
) -> Option<&'a ParseCancelled> {
    loop {
        if let Some(cancelled) = error.downcast_ref::<ParseCancelled>() {
            return Some(cancelled);
        }
        error = error.source()?;
    }
}

/// An extension execution failed; this is not an input mismatch or rejection.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("extension {component_id}/{subscription_id} failed during {phase}: {message}")]
pub struct ExtensionFault {
    pub component_id: String,
    pub subscription_id: String,
    pub phase: String,
    pub target: String,
    pub code: String,
    pub message: String,
}

/// Finds a typed extension fault without treating other parser errors as recoverable.
pub fn extension_fault<'a>(
    mut error: &'a (dyn std::error::Error + 'static),
) -> Option<&'a ExtensionFault> {
    loop {
        if let Some(fault) = error.downcast_ref::<ExtensionFault>() {
            return Some(fault);
        }
        error = error.source()?;
    }
}

/// Function resolution needs a namespace that the caller has not established.
/// This is dependency unavailability, not invalid input or a guest failure.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("Function namespace is incomplete; call {name} remains unresolved")]
pub struct FunctionNamespaceUnavailable {
    pub name: String,
    /// Exact native call range in this parser request's mapped source.
    pub span: MappedSpan,
}

/// Finds dependency unavailability through nested parser error wrappers.
pub fn function_namespace_unavailable<'a>(
    mut error: &'a (dyn std::error::Error + 'static),
) -> Option<&'a FunctionNamespaceUnavailable> {
    loop {
        if let Some(unavailable) = error.downcast_ref::<FunctionNamespaceUnavailable>() {
            return Some(unavailable);
        }
        error = error.source()?;
    }
}

/// Semantic role of one syntax frame in a nested failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureFrameRole {
    /// A structurally matched syntax candidate was rejected by semantic hooks.
    SemanticCandidate,
    /// A typed pattern capture or Function parameter failed during recursive Expression parsing.
    TypeExpressionCapture,
    /// A regex capture was reinterpreted as an Expression.
    ExpressionCapture { index: usize },
    /// A regex capture was reinterpreted as a Condition.
    ConditionCapture { index: usize },
    /// A regex capture was reinterpreted as an Effect.
    EffectCapture { index: usize },
}

/// Ranked candidate failures with an optional aggregate matcher fallback.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RankedFailures<T> {
    pub fallback: Option<FailureTrace>,
    pub candidates: Vec<T>,
}

impl<T> RankedFailures<T> {
    /// Returns the highest-ranked candidate failure.
    pub fn primary(&self) -> Option<&T> {
        self.candidates.first()
    }
}

/// Syntax and capture context surrounding one parse failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailureFrame {
    pub kind: MatchSyntaxKind,
    pub definition_id: String,
    pub registration_id: String,
    pub pattern_index: usize,
    pub pattern: String,
    pub element_path: Vec<PatternPathSegment>,
    pub pattern_span: Option<PatternSpan>,
    pub input_span: MatchSpan,
    pub role: FailureFrameRole,
}

/// Severity of a semantic diagnostic attached to one rejected candidate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SemanticDiagnosticSeverity {
    Error,
    Warning,
    Information,
    Hint,
}

/// Secondary source location that explains a semantic diagnostic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemanticRelatedSpan {
    pub message: String,
    pub span: MappedSpan,
}

/// Addon- or CoreLibrary-provided detail owned by one candidate failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemanticDiagnostic {
    pub code: String,
    pub message: String,
    pub severity: SemanticDiagnosticSeverity,
    pub span: MappedSpan,
    pub related: Vec<SemanticRelatedSpan>,
}

pub(crate) fn semantic_failure_span(
    fallback: &MatchSpan,
    diagnostics: &[SemanticDiagnostic],
) -> MatchSpan {
    let diagnostic = diagnostics
        .iter()
        .find(|diagnostic| diagnostic.severity == SemanticDiagnosticSeverity::Error)
        .or_else(|| diagnostics.first());
    let Some(diagnostic) = diagnostic else {
        return fallback.clone();
    };
    let virtual_range = diagnostic.span.virtual_range;
    let fallback_virtual = fallback.mapped.virtual_range;
    if virtual_range.start < fallback_virtual.start || virtual_range.end > fallback_virtual.end {
        return fallback.clone();
    }
    MatchSpan {
        local_range: TextRange::new(
            fallback.local_range.start + virtual_range.start - fallback_virtual.start,
            fallback.local_range.start + virtual_range.end - fallback_virtual.start,
        ),
        mapped: diagnostic.span.clone(),
    }
}

/// One failure with its parent syntax and optional more specific cause.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailureTrace {
    pub failure: PatternFailure,
    pub frame: Option<FailureFrame>,
    pub cause: Option<Box<FailureTrace>>,
    pub semantic_diagnostics: Vec<SemanticDiagnostic>,
}

impl FailureTrace {
    /// Creates a leaf trace without surrounding syntax context.
    pub fn leaf(failure: PatternFailure) -> Self {
        Self {
            failure,
            frame: None,
            cause: None,
            semantic_diagnostics: Vec::new(),
        }
    }

    /// Attaches semantic diagnostics to this exact failure frame.
    pub fn with_semantic_diagnostics(mut self, diagnostics: Vec<SemanticDiagnostic>) -> Self {
        self.semantic_diagnostics = diagnostics;
        self
    }

    /// Returns diagnostics from the deepest cause through its parent frames.
    pub fn semantic_diagnostics(&self) -> Vec<&SemanticDiagnostic> {
        let mut diagnostics = self
            .cause
            .as_deref()
            .map(FailureTrace::semantic_diagnostics)
            .unwrap_or_default();
        diagnostics.extend(self.semantic_diagnostics.iter());
        diagnostics
    }

    /// Returns whether this trace or any nested cause carries semantic diagnostics.
    pub fn has_semantic_diagnostics(&self) -> bool {
        !self.semantic_diagnostics.is_empty()
            || self
                .cause
                .as_deref()
                .is_some_and(FailureTrace::has_semantic_diagnostics)
    }

    /// Returns the deepest available cause, which is normally the best primary label.
    pub fn root_cause(&self) -> &Self {
        self.cause.as_deref().map_or(self, FailureTrace::root_cause)
    }

    /// Prepends a syntax frame while retaining the original failure summary.
    pub fn with_parent(self, frame: FailureFrame) -> Self {
        Self {
            failure: self.failure.clone(),
            frame: Some(frame),
            cause: Some(Box::new(self)),
            semantic_diagnostics: Vec::new(),
        }
    }

    pub(crate) fn specificity(&self) -> usize {
        let mut ranges = Vec::new();
        let mut current = Some(self);
        while let Some(trace) = current {
            if let Some(frame) = &trace.frame {
                let range = frame.input_span.mapped.virtual_range;
                if ranges.last() != Some(&range) {
                    ranges.push(range);
                }
            }
            current = trace.cause.as_deref();
        }
        let root = self.root_cause().failure.span.mapped.virtual_range;
        if ranges.last() != Some(&root) {
            ranges.push(root);
        }
        ranges.len()
    }

    pub(crate) fn progress(&self) -> usize {
        let root = self.root_cause();
        if self.conversion_unknown() {
            return self.failure.span.mapped.virtual_range.end;
        }
        if root
            .failure
            .reasons
            .iter()
            .any(|reason| matches!(reason, crate::PatternFailureReason::TypeMismatch { .. }))
            || self.is_event_restriction()
        {
            root.failure.span.mapped.virtual_range.end
        } else {
            root.failure.span.mapped.virtual_range.start
        }
    }

    pub(crate) fn conversion_unknown(&self) -> bool {
        matches!(
            self.root_cause().failure.reasons.as_slice(),
            [crate::PatternFailureReason::ConversionUnknown { .. }]
        )
    }

    pub(crate) fn unresolved_list(&self) -> bool {
        self.frame.is_none()
            && matches!(
                self.failure.reasons.as_slice(),
                [crate::PatternFailureReason::ConversionUnknown { list: true, .. }]
            )
    }

    // Rank by the validated list extent but label the unconverted element.
    pub(crate) fn in_unresolved_list(self, span: MatchSpan) -> Self {
        let mut failure = self.root_cause().failure.clone();
        failure.span = span;
        if let [crate::PatternFailureReason::ConversionUnknown { list, .. }] =
            failure.reasons.as_mut_slice()
        {
            *list = true;
        }
        Self {
            cause: Some(Box::new(self)),
            ..Self::leaf(failure)
        }
    }

    fn is_event_restriction(&self) -> bool {
        self.root_cause()
            .failure
            .reasons
            .iter()
            .any(|reason| matches!(reason, crate::PatternFailureReason::EventRestricted { .. }))
    }

    fn is_semantic_rejection(&self) -> bool {
        self.frame
            .as_ref()
            .is_some_and(|frame| frame.role == FailureFrameRole::SemanticCandidate)
            || self
                .cause
                .as_deref()
                .is_some_and(FailureTrace::is_semantic_rejection)
    }

    fn is_default_expression_failure(&self) -> bool {
        self.root_cause().failure.reasons.iter().any(|reason| {
            matches!(
                reason,
                crate::PatternFailureReason::DefaultExpression { .. }
            )
        })
    }
}

pub(crate) fn compare_failure_rank_at_progress(
    current_range: TextRange,
    current_progress: usize,
    current_specificity: usize,
    candidate_range: TextRange,
    candidate_progress: usize,
    candidate_specificity: usize,
) -> Ordering {
    let current_len = current_range.end.saturating_sub(current_range.start);
    let candidate_len = candidate_range.end.saturating_sub(candidate_range.start);

    match (current_len > 0, candidate_len > 0) {
        (false, true) => Ordering::Greater,
        (true, false) => Ordering::Less,
        (true, true) => candidate_progress
            .cmp(&current_progress)
            .then_with(|| candidate_specificity.cmp(&current_specificity))
            .then_with(|| candidate_range.start.cmp(&current_range.start))
            // At the same start, a narrow range identifies the bad token more precisely.
            .then_with(|| current_len.cmp(&candidate_len)),
        (false, false) => candidate_specificity
            .cmp(&current_specificity)
            .then_with(|| candidate_range.start.cmp(&current_range.start)),
    }
}

pub(crate) fn compare_failure_trace_rank(
    current: &FailureTrace,
    candidate: &FailureTrace,
) -> Ordering {
    let current_root = current.root_cause();
    let candidate_root = candidate.root_cause();
    let current_range = current_root.failure.span.mapped.virtual_range;
    let candidate_range = candidate_root.failure.span.mapped.virtual_range;
    // Defaults are initialized only after the complete pattern matched. Their
    // zero-width anchors describe missing arguments, not a lack of progress.
    // Preserve that evidence ahead of speculative token-parser failures.
    candidate
        .is_default_expression_failure()
        .cmp(&current.is_default_expression_failure())
        .then_with(|| {
            compare_failure_rank_at_progress(
                current_range,
                current.progress(),
                current.specificity(),
                candidate_range,
                candidate.progress(),
                candidate.specificity(),
            )
        })
        // A structurally complete candidate rejected by its semantic handler is
        // more actionable than a generic structural failure at the same rank.
        .then_with(|| {
            candidate
                .is_semantic_rejection()
                .cmp(&current.is_semantic_rejection())
        })
}

/// Keeps the most actionable of two recoverable parser failures.
pub fn choose_failure_trace(
    current: Option<FailureTrace>,
    candidate: Option<FailureTrace>,
) -> Option<FailureTrace> {
    match (current, candidate) {
        (None, value) | (value, None) => value,
        (Some(current), Some(candidate)) => {
            if compare_failure_trace_rank(&current, &candidate) == Ordering::Greater {
                Some(candidate)
            } else {
                Some(current)
            }
        }
    }
}

/// Selects failure evidence for one typed Expression request. A complete native
/// expression rejected against that request is stronger than a speculative
/// nested parse at the same progress. Candidate selection/adoption is unchanged.
/// Farther progress and completed omitted-argument failures retain precedence.
pub(crate) fn choose_expression_failure_trace(
    current: Option<FailureTrace>,
    candidate: Option<FailureTrace>,
) -> Option<FailureTrace> {
    match (current, candidate) {
        (None, value) | (value, None) => value,
        (Some(current), Some(candidate)) => {
            let current_range = current.root_cause().failure.span.mapped.virtual_range;
            let candidate_range = candidate.root_cause().failure.span.mapped.virtual_range;
            let rank = candidate
                .is_default_expression_failure()
                .cmp(&current.is_default_expression_failure())
                .then_with(
                    || match (!current_range.is_empty(), !candidate_range.is_empty()) {
                        (false, true) => Ordering::Greater,
                        (true, false) => Ordering::Less,
                        (true, true) => candidate.progress().cmp(&current.progress()),
                        (false, false) => Ordering::Equal,
                    },
                )
                .then_with(|| direct_type_mismatch(&candidate).cmp(&direct_type_mismatch(&current)))
                .then_with(|| compare_failure_trace_rank(&current, &candidate));
            if rank == Ordering::Greater {
                Some(candidate)
            } else {
                Some(current)
            }
        }
    }
}

fn direct_type_mismatch(trace: &FailureTrace) -> bool {
    if trace
        .root_cause()
        .failure
        .span
        .mapped
        .virtual_range
        .is_empty()
        || !trace
            .root_cause()
            .failure
            .reasons
            .iter()
            .any(|reason| matches!(reason, crate::PatternFailureReason::TypeMismatch { .. }))
    {
        return false;
    }
    let mut frame = Some(trace);
    while let Some(trace) = frame {
        if trace
            .frame
            .as_ref()
            .is_some_and(|frame| frame.role != FailureFrameRole::SemanticCandidate)
        {
            return false;
        }
        frame = trace.cause.as_deref();
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MappedSource, PatternFailureReason, TextRange};

    fn trace(
        source: &MappedSource,
        root_range: TextRange,
        parent_ranges: &[TextRange],
    ) -> FailureTrace {
        let span = MatchSpan {
            local_range: root_range,
            mapped: source.map_range(root_range).expect("range must map"),
        };
        parent_ranges.iter().copied().fold(
            FailureTrace::leaf(PatternFailure {
                span,
                reasons: vec![PatternFailureReason::Expression],
            }),
            |trace, input_range| {
                trace.with_parent(FailureFrame {
                    kind: MatchSyntaxKind::Expression,
                    definition_id: "definition".to_owned(),
                    registration_id: "registration".to_owned(),
                    pattern_index: 0,
                    pattern: "%objects% if <.+>[,] (otherwise|else) %objects%".to_owned(),
                    element_path: Vec::new(),
                    pattern_span: None,
                    input_span: MatchSpan {
                        local_range: input_range,
                        mapped: source.map_range(input_range).expect("range must map"),
                    },
                    role: FailureFrameRole::TypeExpressionCapture,
                })
            },
        )
    }

    fn mismatch(source: &MappedSource, range: TextRange, nested: bool) -> FailureTrace {
        let mut result = trace(source, range, &[]);
        result.failure.reasons = vec![PatternFailureReason::TypeMismatch {
            expected: vec![if nested { "nested" } else { "slot" }.into()],
            actual: vec!["actual".into()],
        }];
        if nested {
            let capture = trace(source, range, &[range]).frame.unwrap();
            let mut semantic = capture.clone();
            semantic.role = FailureFrameRole::SemanticCandidate;
            result.with_parent(semantic).with_parent(capture)
        } else {
            result
        }
    }

    #[test]
    fn typed_expression_error_lane_keeps_direct_proof_but_not_before_farther_progress() {
        let source = MappedSource::identity("0123456789");
        let direct = mismatch(&source, TextRange::new(0, 6), false);
        let nested = mismatch(&source, TextRange::new(0, 6), true);
        assert_eq!(nested.specificity(), direct.specificity());
        assert_eq!(
            choose_failure_trace(Some(nested.clone()), Some(direct.clone())),
            Some(nested.clone()),
            "a nested resolved child won the old generic same-progress comparison"
        );
        for (left, right) in [
            (direct.clone(), nested.clone()),
            (nested.clone(), direct.clone()),
        ] {
            assert_eq!(
                choose_expression_failure_trace(Some(left), Some(right)),
                Some(direct.clone())
            );
        }
        let later = trace(&source, TextRange::new(7, 8), &[]);
        for (left, right) in [(direct.clone(), later.clone()), (later.clone(), direct)] {
            assert_eq!(
                choose_expression_failure_trace(Some(left), Some(right)),
                Some(later.clone())
            );
        }
        assert_eq!(
            choose_expression_failure_trace(None, Some(nested.clone())),
            Some(nested)
        );
    }

    #[test]
    fn typed_expression_error_lane_order_stays_transitive_across_ranges_and_frames() {
        let source = MappedSource::identity("0123456789");
        let values = [
            mismatch(&source, TextRange::new(0, 6), false),
            mismatch(&source, TextRange::new(0, 6), true),
            mismatch(&source, TextRange::new(2, 6), true),
            mismatch(&source, TextRange::new(2, 6), false),
            mismatch(&source, TextRange::new(0, 8), true),
            trace(&source, TextRange::new(8, 9), &[]),
        ];
        let wins = |a: &FailureTrace, b: &FailureTrace| {
            choose_expression_failure_trace(Some(a.clone()), Some(b.clone())).as_ref() == Some(a)
        };
        for a in &values {
            for b in &values {
                for c in &values {
                    if wins(a, b) && wins(b, c) {
                        assert!(wins(a, c), "nontransitive: {a:?}; {b:?}; {c:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn completed_default_failure_survives_speculative_nonempty_failures_in_either_order() {
        let source = MappedSource::identity("emit value");
        let speculative = trace(&source, TextRange::new(5, 10), &[]);
        let mut default = trace(&source, TextRange::empty(10), &[]);
        default.failure.reasons = vec![PatternFailureReason::DefaultExpression {
            capture_index: 1,
            expression: syntax_pattern_parser::syntax::PatternTypeExpr {
                alternatives: Vec::new(),
                nullable: false,
                allow_literals: true,
                allow_expressions: true,
                time: 0,
            },
            kind: crate::DefaultExpressionFailureKind::Unresolved,
            reason: "context unavailable".to_owned(),
        }];
        assert_eq!(
            choose_expression_failure_trace(Some(speculative.clone()), Some(default.clone())),
            Some(default.clone())
        );
        assert_eq!(
            choose_expression_failure_trace(Some(default.clone()), Some(speculative.clone())),
            Some(default.clone())
        );
        assert_eq!(
            choose_failure_trace(Some(speculative.clone()), Some(default.clone())),
            Some(default.clone())
        );
        assert_eq!(
            choose_failure_trace(Some(default.clone()), Some(speculative)),
            Some(default)
        );
    }

    #[test]
    fn deeper_semantic_provenance_beats_a_later_shallow_failure() {
        let source = MappedSource::identity("send 1 if a < 5 else 2");
        let deeper = trace(
            &source,
            TextRange::new(10, 11),
            &[TextRange::new(7, 22), TextRange::new(0, 22)],
        );
        let later = trace(&source, TextRange::empty(22), &[]);

        assert_eq!(
            choose_failure_trace(Some(later), Some(deeper.clone())),
            Some(deeper)
        );
    }

    #[test]
    fn later_root_range_wins_at_equal_specificity() {
        let source = MappedSource::identity("0123456789");
        let earlier = trace(&source, TextRange::new(2, 3), &[]);
        let later = trace(&source, TextRange::new(7, 8), &[]);

        assert_eq!(
            choose_failure_trace(Some(earlier), Some(later.clone())),
            Some(later)
        );
    }

    #[test]
    fn later_concrete_failure_beats_earlier_deeper_concrete_failure() {
        let source = MappedSource::identity("send 1 and あ");
        let earlier = trace(
            &source,
            TextRange::new(5, 6),
            &[TextRange::new(5, 6), TextRange::new(0, 14)],
        );
        let later = trace(&source, TextRange::new(11, 14), &[TextRange::new(7, 14)]);

        assert_eq!(
            choose_failure_trace(Some(earlier), Some(later.clone())),
            Some(later)
        );
    }

    #[test]
    fn equal_root_start_prefers_non_empty_then_shorter_ranges() {
        let source = MappedSource::identity("0123456789");
        let empty = trace(&source, TextRange::empty(2), &[]);
        let non_empty = trace(&source, TextRange::new(2, 6), &[]);
        assert_eq!(
            choose_failure_trace(Some(empty), Some(non_empty.clone())),
            Some(non_empty)
        );

        let broad = trace(&source, TextRange::new(2, 8), &[]);
        let narrow = trace(&source, TextRange::new(2, 4), &[]);
        assert_eq!(
            choose_failure_trace(Some(broad), Some(narrow.clone())),
            Some(narrow)
        );
    }

    #[test]
    fn containing_event_restriction_wins_over_partial_syntax_failure() {
        let source = MappedSource::identity("final damage");
        let partial = trace(&source, TextRange::new(0, 5), &[]);
        let restricted = FailureTrace::leaf(PatternFailure {
            span: MatchSpan {
                local_range: TextRange::new(0, 12),
                mapped: source.map_range(TextRange::new(0, 12)).unwrap(),
            },
            reasons: vec![PatternFailureReason::EventRestricted {
                supported: vec!["EntityDamageEvent".to_owned()],
                current: Vec::new(),
            }],
        });

        assert_eq!(
            choose_failure_trace(Some(partial.clone()), Some(restricted.clone())),
            Some(restricted.clone())
        );
        assert_eq!(
            choose_failure_trace(Some(restricted.clone()), Some(partial)),
            Some(restricted)
        );
    }

    #[test]
    fn failure_trace_ranking_is_transitive_around_event_restrictions() {
        let source = MappedSource::identity("012345678901");
        let event = FailureTrace::leaf(PatternFailure {
            span: MatchSpan {
                local_range: TextRange::new(0, 10),
                mapped: source.map_range(TextRange::new(0, 10)).unwrap(),
            },
            reasons: vec![PatternFailureReason::EventRestricted {
                supported: vec!["TestEvent".to_owned()],
                current: Vec::new(),
            }],
        });
        let inner = trace(&source, TextRange::new(5, 6), &[]);
        let overlapping = trace(&source, TextRange::new(4, 12), &[]);

        assert_eq!(compare_failure_trace_rank(&event, &inner), Ordering::Less);
        assert_eq!(
            compare_failure_trace_rank(&inner, &overlapping),
            Ordering::Less
        );
        assert_eq!(
            compare_failure_trace_rank(&event, &overlapping),
            Ordering::Less
        );
    }

    #[test]
    fn semantic_diagnostics_follow_the_ranked_failure() {
        let source = MappedSource::identity("0123456789");
        let earlier = trace(&source, TextRange::new(2, 3), &[]).with_semantic_diagnostics(vec![
            SemanticDiagnostic {
                code: "earlier".to_owned(),
                message: "earlier candidate".to_owned(),
                severity: SemanticDiagnosticSeverity::Error,
                span: source.map_range(TextRange::new(2, 3)).unwrap(),
                related: Vec::new(),
            },
        ]);
        let later = trace(&source, TextRange::new(7, 8), &[]).with_semantic_diagnostics(vec![
            SemanticDiagnostic {
                code: "later".to_owned(),
                message: "later candidate".to_owned(),
                severity: SemanticDiagnosticSeverity::Warning,
                span: source.map_range(TextRange::new(7, 8)).unwrap(),
                related: Vec::new(),
            },
        ]);

        let selected = choose_failure_trace(Some(earlier), Some(later)).unwrap();
        let codes = selected
            .semantic_diagnostics()
            .into_iter()
            .map(|diagnostic| diagnostic.code.as_str())
            .collect::<Vec<_>>();
        assert_eq!(codes, ["later"]);
    }

    #[test]
    fn semantic_rejection_breaks_an_otherwise_equal_rank() {
        let source = MappedSource::identity("0123456789");
        let structural = trace(&source, TextRange::new(0, 10), &[]);
        let semantic = FailureTrace::leaf(PatternFailure {
            span: MatchSpan {
                local_range: TextRange::new(0, 10),
                mapped: source.map_range(TextRange::new(0, 10)).unwrap(),
            },
            reasons: vec![PatternFailureReason::HookRejected {
                reason: "semantic rejection".to_owned(),
            }],
        })
        .with_parent(FailureFrame {
            kind: MatchSyntaxKind::Expression,
            definition_id: "semantic-definition".to_owned(),
            registration_id: "semantic-registration".to_owned(),
            pattern_index: 0,
            pattern: "%objects% parsed as %classinfo%".to_owned(),
            element_path: Vec::new(),
            pattern_span: None,
            input_span: MatchSpan {
                local_range: TextRange::new(0, 10),
                mapped: source.map_range(TextRange::new(0, 10)).unwrap(),
            },
            role: FailureFrameRole::SemanticCandidate,
        });

        assert_eq!(
            choose_failure_trace(Some(structural), Some(semantic.clone())),
            Some(semantic)
        );
    }
}
