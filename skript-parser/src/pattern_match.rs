//! Backtracking matcher for parsed Skript registration patterns.
//!
//! Matching supports typed resolver and hook extension points, bounded resource use,
//! deterministic candidate ranking, captures, and provenance-aware diagnostics.
#![allow(missing_docs)] // Type-level docs describe aggregate field contracts.

use crate::{
    FailureFrame, FailureFrameRole, FailureTrace, MappedSource, MappedSpan, OriginKind,
    RankedFailures, TextRange,
};
use fancy_regex::{Error as FancyRegexError, Regex, RegexBuilder, RuntimeError};
use std::collections::{BTreeSet, HashMap, HashSet};
use syntax_pattern_parser::syntax::{
    ParseResult, PatternElement, PatternTypeExpr, Span as PatternSpan, SpannedPatternElement,
};

#[derive(Debug, Clone)]
enum MatchInputMapping<'a> {
    Source {
        source: &'a MappedSource,
        source_range: TextRange,
    },
    Fixed(MappedSpan),
}

/// Pattern input with both node-local byte offsets and editor-facing provenance.
#[derive(Debug, Clone)]
pub struct MatchInput<'a> {
    text: &'a str,
    mapping: MatchInputMapping<'a>,
}

impl<'a> MatchInput<'a> {
    /// Borrows a valid virtual-source range and preserves its composed mapping.
    pub fn from_source(
        source: &'a MappedSource,
        range: TextRange,
    ) -> Result<Self, PatternMatchError> {
        let text = range
            .slice(source.virtual_source())
            .ok_or(PatternMatchError::InvalidInputRange { range })?;
        Ok(Self {
            text,
            mapping: MatchInputMapping::Source {
                source,
                source_range: range,
            },
        })
    }

    /// Creates matcher input whose ranges map to a fixed generated call site.
    pub fn generated(text: &'a str, call_site: MappedSpan) -> Self {
        Self {
            text,
            mapping: MatchInputMapping::Fixed(call_site),
        }
    }

    /// Returns the node-local text presented to the matcher.
    pub const fn text(&self) -> &'a str {
        self.text
    }

    /// Converts a node-local range into editor-facing provenance.
    pub fn map_range(&self, local_range: TextRange) -> Result<MatchSpan, PatternMatchError> {
        if !local_range.is_valid_for(self.text) {
            return Err(PatternMatchError::InvalidInputRange { range: local_range });
        }
        let mapped = match &self.mapping {
            MatchInputMapping::Source {
                source,
                source_range,
            } => source
                .map_range(TextRange::new(
                    source_range.start + local_range.start,
                    source_range.start + local_range.end,
                ))
                .map_err(|error| PatternMatchError::SourceMap {
                    message: error.to_string(),
                })?,
            MatchInputMapping::Fixed(call_site) => call_site.clone(),
        };
        Ok(MatchSpan {
            local_range,
            mapped,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
/// Matched local range paired with mapped original-source provenance.
pub struct MatchSpan {
    pub local_range: TextRange,
    pub mapped: MappedSpan,
}

/// Anchors absent source text without discarding any contributing origin.
pub(crate) fn implicit_capture_span(mut span: MatchSpan) -> MatchSpan {
    span.local_range = TextRange::empty(span.local_range.end);
    span.mapped.virtual_range = TextRange::empty(span.mapped.virtual_range.end);
    for origin in &mut span.mapped.origins {
        origin.original_range = TextRange::empty(origin.original_range.end);
        if origin.expansion.is_some() {
            origin.kind = OriginKind::Anchored;
        }
    }
    span
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
/// Syntax category order used by candidate ranking and hooks.
pub enum MatchSyntaxKind {
    Event,
    Condition,
    Effect,
    Expression,
    Type,
    Function,
    Section,
    Structure,
}

#[derive(Debug, Clone, Copy)]
/// Borrowed source and parsed AST for one registration pattern.
pub struct MatchPattern<'a> {
    /// Original pattern position in the syntax registration.
    pub pattern_index: usize,
    pub source: &'a str,
    pub parsed: &'a ParseResult,
}

#[derive(Debug, Clone)]
/// One definition/registration and all patterns eligible for matching.
pub struct PatternCandidate<'a> {
    pub kind: MatchSyntaxKind,
    pub definition_id: String,
    pub registration_id: String,
    /// Lower values run first, matching the syntax priority model.
    pub priority: i32,
    pub registration_order: usize,
    /// Resolved order after before/after constraints, when supplied by a registry.
    pub resolved_order: Option<usize>,
    pub patterns: Vec<MatchPattern<'a>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
/// One nonempty prefix accepted by recursive typed-expression parsing.
/// Structural omissions are retained separately, never as selected resolutions.
pub struct TypeExpressionResolution {
    /// Raw matcher consumption, including permitted Java-trim padding.
    /// The selected expression keeps its own precise semantic span.
    pub range: TextRange,
    pub alternative_index: Option<usize>,
    pub resolution_id: Option<String>,
}

/// Resolved prefixes and the most specific failure discovered while exploring them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TypeExpressionOutcome {
    pub resolutions: Vec<TypeExpressionResolution>,
    pub failure: Option<FailureTrace>,
}

impl From<Vec<TypeExpressionResolution>> for TypeExpressionOutcome {
    fn from(resolutions: Vec<TypeExpressionResolution>) -> Self {
        Self {
            resolutions,
            failure: None,
        }
    }
}

/// Context supplied to the recursive typed-expression resolver.
pub struct TypeExpressionRequest<'a> {
    pub input: &'a str,
    pub expression: &'a PatternTypeExpr,
    pub pattern_span: PatternSpan,
    pub remaining: TextRange,
    /// Legal Skript split points in runtime traversal order.
    pub candidate_ends: &'a [usize],
}

/// Extension point that resolves `%type%` placeholders at legal split points.
pub trait TypeExpressionResolver {
    fn resolve(
        &mut self,
        request: TypeExpressionRequest<'_>,
    ) -> Result<TypeExpressionOutcome, String>;
}

#[derive(Debug, Default)]
/// Resolver that rejects every typed placeholder without failing the matcher.
pub struct RejectTypeExpressions;

impl TypeExpressionResolver for RejectTypeExpressions {
    fn resolve(
        &mut self,
        _request: TypeExpressionRequest<'_>,
    ) -> Result<TypeExpressionOutcome, String> {
        Ok(TypeExpressionOutcome::default())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
/// Matcher hierarchy at which a WASM or native hook is invoked.
pub enum PatternHookScope {
    Definition,
    Registration,
    Pattern,
    Element,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
/// Whether a hook runs before or after native matching for its scope.
pub enum PatternHookTiming {
    Before,
    After,
}

#[derive(Debug, Clone, PartialEq, Eq)]
/// Native or overridden result visible to an after-hook.
pub enum PatternHookOutcome {
    Pending,
    Matched { range: TextRange },
    Failed { reason: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
/// Stable route to a nested element or choice branch in the pattern AST.
pub enum PatternPathSegment {
    Element(u32),
    Branch(u32),
}

/// Complete typed context delivered for one matcher hook invocation.
pub struct PatternHookEvent<'a> {
    pub kind: MatchSyntaxKind,
    pub definition_id: &'a str,
    pub registration_id: &'a str,
    pub pattern_index: Option<usize>,
    pub pattern: Option<&'a str>,
    pub element_path: &'a [PatternPathSegment],
    pub pattern_span: Option<PatternSpan>,
    pub scope: PatternHookScope,
    pub timing: PatternHookTiming,
    pub input_range: TextRange,
    pub input_span: MatchSpan,
    pub outcome: PatternHookOutcome,
}

#[derive(Debug, Clone, PartialEq, Eq)]
/// Decision returned by a matcher hook.
pub enum PatternHookControl {
    Continue,
    Match(TextRange),
    Fail(String),
}

/// Observer/override interface spanning definition through element scopes.
pub trait PatternMatchHooks {
    /// Cooperative probe. Once requested, cancellation remains active for this parse.
    fn cancellation_requested(&mut self) -> bool {
        false
    }

    /// Retrieves a cancellation cause forwarded through an environment String error.
    fn take_parse_cancellation(&mut self) -> Option<crate::ParseCancelled> {
        None
    }

    /// Retrieves neutral dependency unavailability forwarded through a String error.
    fn take_function_namespace_unavailable(
        &mut self,
    ) -> Option<crate::FunctionNamespaceUnavailable> {
        None
    }

    /// Retrieves the typed cause of an environment error, if it is an extension fault.
    fn take_extension_fault(&mut self) -> Option<crate::ExtensionFault> {
        None
    }

    /// Starts one matcher invocation, including recursive re-entry.
    fn begin_match(&mut self) -> Result<(), String> {
        Ok(())
    }

    /// Finalizes one matcher invocation and its selected candidate state.
    /// On `accepted == false`, discard unadopted state, including unfinished
    /// hook scopes after an error. See [`PatternMatchEnvironment::dispatch_hook`].
    fn finish_match(&mut self, accepted: bool) -> Result<(), String> {
        let _ = accepted;
        Ok(())
    }

    /// Captures extension-owned state for one matcher backtracking branch.
    fn checkpoint_branch(&mut self) -> Result<Option<u64>, String> {
        Ok(None)
    }

    /// Restores extension-owned state before exploring a saved branch.
    fn restore_branch(&mut self, _checkpoint: u64) -> Result<(), String> {
        Ok(())
    }

    /// Returns whether native matching may evaluate a pattern containing regex elements.
    fn allows_regex_pattern(
        &mut self,
        _kind: MatchSyntaxKind,
        _registration_id: &str,
        _pattern_index: usize,
    ) -> Result<bool, String> {
        Ok(true)
    }

    /// Returns whether a matching hook may synthesize a result for this registration.
    fn may_override_pattern(
        &self,
        _kind: MatchSyntaxKind,
        _registration_id: &str,
        _pattern_index: usize,
    ) -> bool {
        false
    }

    /// Dispatches a scope event with the transaction ownership described by
    /// [`PatternMatchEnvironment::dispatch_hook`].
    fn dispatch(&mut self, event: PatternHookEvent<'_>) -> Result<PatternHookControl, String>;
}

/// Owned, optional diagnostic cleanup independent of parser state.
#[doc(hidden)]
#[derive(Default)]
#[must_use]
pub struct ParserMeasurementScope {
    _guard: Option<Box<dyn std::any::Any>>,
}

impl ParserMeasurementScope {
    /// Owns diagnostic cleanup, including on early return. Parsing does not
    /// inspect this value. No allocation occurs for the default inactive guard.
    pub fn new(guard: impl std::any::Any) -> Self {
        Self { _guard: Some(Box::new(guard)) }
    }
}

/// Unified extension environment used by recursive pattern matching.
///
/// Keeping typed-expression resolution and hook dispatch behind one mutable
/// value lets a resolver re-enter the matcher without borrowing a separate
/// hook host. This is particularly important for WASM-backed expression
/// parsing, where both operations share one transactional parse session.
pub trait PatternMatchEnvironment {
    /// Optional diagnostic timing only. The default does not allocate or read a
    /// clock. An observer must not change parsing state, and its owned guard
    /// cannot borrow the environment across recursive mutable parsing.
    #[doc(hidden)]
    fn measurement_scope(&self, _name: &'static str) -> ParserMeasurementScope {
        ParserMeasurementScope::default()
    }

    /// Cooperative probe. Once requested, cancellation remains active for this parse.
    fn cancellation_requested(&mut self) -> bool {
        false
    }

    /// Retrieves a cancellation cause forwarded through an environment String error.
    fn take_parse_cancellation(&mut self) -> Option<crate::ParseCancelled> {
        None
    }

    /// Retrieves neutral dependency unavailability forwarded through a String error.
    fn take_function_namespace_unavailable(
        &mut self,
    ) -> Option<crate::FunctionNamespaceUnavailable> {
        None
    }

    /// Retrieves the typed cause of an environment error, if it is an extension fault.
    fn take_extension_fault(&mut self) -> Option<crate::ExtensionFault> {
        None
    }

    /// Resolves omitted typed captures before accepting a complete pattern.
    ///
    /// The matcher retains every typed slot, including unselected branches. A
    /// returned trace rejects only this complete branch; later branches and
    /// patterns remain eligible. The default implementation keeps omissions
    /// visible without applying language-specific default semantics.
    fn complete_typed_captures(
        &mut self,
        _candidate: &PatternCandidate<'_>,
        _pattern: &MatchPattern<'_>,
        _matched: &mut PatternMatch,
    ) -> Result<Option<FailureTrace>, String> {
        Ok(None)
    }

    /// Detaches the latest successful match's state for later semantic selection.
    fn take_pattern_candidate_state(&mut self) -> Option<crate::ExpressionEffects> {
        None
    }

    /// Restores the selected match before running its semantic handlers.
    fn restore_pattern_candidate_state(
        &mut self,
        _state: &crate::ExpressionEffects,
    ) -> Result<(), String> {
        Ok(())
    }

    /// Activates only the deferred work owned by this typed branch.
    fn select_type_resolution(
        &mut self,
        _resolution: &TypeExpressionResolution,
    ) -> Result<(), String> {
        Ok(())
    }
    /// Starts one matcher invocation, including recursive re-entry.
    fn begin_pattern_match(&mut self) -> Result<(), String> {
        Ok(())
    }

    /// Finalizes one matcher invocation and its selected candidate state.
    /// On `accepted == false`, discard unadopted state, including unfinished
    /// hook scopes after an error.
    fn finish_pattern_match(&mut self, accepted: bool) -> Result<(), String> {
        let _ = accepted;
        Ok(())
    }

    /// Captures extension-owned state for branch backtracking or failed default
    /// completion. Scope rejection is handled by [`Self::dispatch_hook`], not
    /// by restoring a branch checkpoint after the scope has already rolled back.
    fn checkpoint_pattern_branch(&mut self) -> Result<Option<u64>, String> {
        Ok(None)
    }

    /// Restores extension-owned state before exploring a saved branch.
    fn restore_pattern_branch(&mut self, _checkpoint: u64) -> Result<(), String> {
        Ok(())
    }

    /// Returns whether native matching may evaluate a pattern containing regex elements.
    fn allows_regex_pattern(
        &mut self,
        _kind: MatchSyntaxKind,
        _registration_id: &str,
        _pattern_index: usize,
    ) -> Result<bool, String> {
        Ok(false)
    }

    /// Returns whether a matching hook may synthesize a result for this registration.
    fn may_override_pattern(
        &self,
        _kind: MatchSyntaxKind,
        _registration_id: &str,
        _pattern_index: usize,
    ) -> bool {
        false
    }

    /// Resolves one typed placeholder at the legal split points supplied by the matcher.
    fn resolve_type(
        &mut self,
        request: TypeExpressionRequest<'_>,
    ) -> Result<TypeExpressionOutcome, String>;

    /// Dispatches one matcher lifecycle event.
    ///
    /// Stateful environments own scope transactions: open them on `Before`,
    /// then adopt or discard their state on `After` according to the final
    /// outcome and returned control. Rejected scopes discard both explicit
    /// and default child effects before the next scope's `Before` event.
    fn dispatch_hook(&mut self, event: PatternHookEvent<'_>) -> Result<PatternHookControl, String>;
}

struct SplitPatternMatchEnvironment<'a, R, H> {
    resolver: &'a mut R,
    hooks: &'a mut H,
}

impl<R: TypeExpressionResolver, H: PatternMatchHooks> PatternMatchEnvironment
    for SplitPatternMatchEnvironment<'_, R, H>
{
    fn cancellation_requested(&mut self) -> bool {
        self.hooks.cancellation_requested()
    }

    fn take_parse_cancellation(&mut self) -> Option<crate::ParseCancelled> {
        self.hooks.take_parse_cancellation()
    }

    fn take_function_namespace_unavailable(
        &mut self,
    ) -> Option<crate::FunctionNamespaceUnavailable> {
        self.hooks.take_function_namespace_unavailable()
    }

    fn take_extension_fault(&mut self) -> Option<crate::ExtensionFault> {
        self.hooks.take_extension_fault()
    }

    fn begin_pattern_match(&mut self) -> Result<(), String> {
        self.hooks.begin_match()
    }

    fn finish_pattern_match(&mut self, accepted: bool) -> Result<(), String> {
        self.hooks.finish_match(accepted)
    }

    fn checkpoint_pattern_branch(&mut self) -> Result<Option<u64>, String> {
        self.hooks.checkpoint_branch()
    }

    fn restore_pattern_branch(&mut self, checkpoint: u64) -> Result<(), String> {
        self.hooks.restore_branch(checkpoint)
    }

    fn allows_regex_pattern(
        &mut self,
        kind: MatchSyntaxKind,
        registration_id: &str,
        pattern_index: usize,
    ) -> Result<bool, String> {
        self.hooks
            .allows_regex_pattern(kind, registration_id, pattern_index)
    }

    fn may_override_pattern(
        &self,
        kind: MatchSyntaxKind,
        registration_id: &str,
        pattern_index: usize,
    ) -> bool {
        self.hooks
            .may_override_pattern(kind, registration_id, pattern_index)
    }

    fn resolve_type(
        &mut self,
        request: TypeExpressionRequest<'_>,
    ) -> Result<TypeExpressionOutcome, String> {
        self.resolver.resolve(request)
    }

    fn dispatch_hook(&mut self, event: PatternHookEvent<'_>) -> Result<PatternHookControl, String> {
        self.hooks.dispatch(event)
    }
}

#[derive(Debug, Default)]
/// Hook implementation that always continues native matching.
pub struct NoopPatternMatchHooks;

impl PatternMatchHooks for NoopPatternMatchHooks {
    fn dispatch(&mut self, _event: PatternHookEvent<'_>) -> Result<PatternHookControl, String> {
        Ok(PatternHookControl::Continue)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
/// Resource counter that may terminate bounded backtracking.
pub enum PatternMatchLimit {
    States,
    Backtracks,
    RegexExecutions,
    RegexEvaluatedBytes,
    RegexBacktracks,
}

#[derive(Debug, Clone, PartialEq, Eq)]
/// Hard limits applied to one matcher invocation.
pub struct PatternMatcherConfig {
    pub max_states: usize,
    pub max_backtracks: usize,
    pub max_regex_executions: usize,
    pub max_regex_evaluated_bytes: usize,
    pub max_regex_backtracks: usize,
    pub max_candidate_failures: usize,
    /// Continues past failed typed captures to collect independent diagnostics.
    /// Recovered matches are never returned as successful syntax candidates.
    pub recover_type_expression_failures: bool,
}

impl Default for PatternMatcherConfig {
    fn default() -> Self {
        Self {
            max_states: 100_000,
            max_backtracks: 50_000,
            max_regex_executions: 10_000,
            max_regex_evaluated_bytes: 8 * 1024 * 1024,
            max_regex_backtracks: 1_000_000,
            max_candidate_failures: 256,
            recover_type_expression_failures: false,
        }
    }
}

impl PatternMatcherConfig {
    fn validate(&self) -> Result<(), PatternMatchError> {
        if self.max_states == 0
            || self.max_backtracks == 0
            || self.max_regex_executions == 0
            || self.max_regex_evaluated_bytes == 0
            || self.max_regex_backtracks == 0
            || self.max_candidate_failures == 0
        {
            Err(PatternMatchError::InvalidConfiguration)
        } else {
            Ok(())
        }
    }
}

#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
/// Configuration, extension, regex, mapping, or resource failure.
pub enum PatternMatchError {
    #[error("{0}")]
    Cancelled(#[from] crate::ParseCancelled),
    #[error("{0}")]
    ExtensionFault(#[from] crate::ExtensionFault),
    #[error("{0}")]
    FunctionNamespaceUnavailable(#[from] crate::FunctionNamespaceUnavailable),
    #[error("pattern matcher limits must be greater than zero")]
    InvalidConfiguration,
    #[error("input range {range} is not valid for the matcher input")]
    InvalidInputRange { range: TextRange },
    #[error("source mapping failed: {message}")]
    SourceMap { message: String },
    #[error("invalid regular expression at pattern bytes {pattern_span:?}: {message}")]
    InvalidRegex {
        pattern_span: PatternSpan,
        message: String,
    },
    #[error("type expression resolver failed at pattern bytes {pattern_span:?}: {message}")]
    TypeResolver {
        pattern_span: PatternSpan,
        message: String,
    },
    #[error("pattern hook failed: {message}")]
    Hook { message: String },
    #[error("pattern matcher exceeded the {kind:?} limit of {limit}")]
    LimitExceeded {
        kind: PatternMatchLimit,
        limit: usize,
    },
    #[error("type expression resolver returned invalid range {range}")]
    InvalidTypeResolution { range: TextRange },
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
/// Expected construct recorded at the selected failed input range.
pub enum PatternFailureReason {
    Literal {
        expected: String,
    },
    Regex {
        pattern: String,
    },
    Expression,
    TypeExpression {
        expected: Vec<String>,
    },
    /// A parsed expression has complete, known types incompatible with this capture.
    TypeMismatch {
        expected: Vec<String>,
        actual: Vec<String>,
    },
    /// The argument parsed, but the available converters cannot settle its type.
    ConversionUnknown {
        expected: Vec<String>,
        actual: Vec<String>,
        /// The conversion belongs to a complete list with an unresolved child.
        list: bool,
    },
    DefaultExpression {
        capture_index: usize,
        expression: PatternTypeExpr,
        kind: crate::DefaultExpressionFailureKind,
        reason: String,
    },
    EventRestricted {
        supported: Vec<String>,
        current: Vec<String>,
    },
    TypeParserUnresolved {
        definition_id: String,
        registration_id: String,
        parser_class: Option<String>,
        reason: String,
        required_provider: Option<String>,
    },
    TrailingInput,
    HookRejected {
        reason: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
/// Selected diagnostic for one unsuccessful candidate.
pub struct PatternFailure {
    pub span: MatchSpan,
    pub reasons: Vec<PatternFailureReason>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
/// Highest-ranked registration that made meaningful progress before failing.
pub struct CandidateFailure {
    pub kind: MatchSyntaxKind,
    pub definition_id: String,
    pub registration_id: String,
    pub priority: i32,
    pub registration_order: usize,
    pub resolved_order: Option<usize>,
    pub literal_anchor: bool,
    pub pattern_index: Option<usize>,
    pub pattern: Option<String>,
    pub trace: FailureTrace,
    /// Additional independent failures found while recovering this same pattern.
    pub related: Vec<FailureTrace>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
/// One numbered regex group and its optional matched span.
pub struct RegexGroupCapture {
    pub index: usize,
    pub value: Option<String>,
    pub span: Option<MatchSpan>,
}

/// Why native matching left a typed slot without source input.
/// This is immutable matching evidence, not an inferred optional default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PatternOmissionKind {
    SkippedOption,
    UnselectedChoice,
    HookBypassed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PatternOmission {
    pub kind: PatternOmissionKind,
    pub pattern_span: PatternSpan,
}

/// Presence and resolution state of one typed pattern slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TypeCaptureState {
    /// A nonempty source expression was supplied by the user.
    Explicit,
    /// The pattern branch omitted a non-nullable slot that needs a default.
    Omitted,
    /// The slot was omitted instead of selected; its `-` flag suppresses a default.
    Null,
    /// A provider supplied an implicit expression for the omitted slot.
    Default,
}

#[derive(Debug, Clone, PartialEq, Eq)]
/// Typed value captured by a regex or `%type%` element.
pub enum PatternCapture {
    Regex {
        capture_index: usize,
        pattern_span: PatternSpan,
        value: String,
        span: MatchSpan,
        groups: Vec<RegexGroupCapture>,
    },
    TypeExpression {
        capture_index: usize,
        state: TypeCaptureState,
        omission: Option<PatternOmission>,
        pattern_span: PatternSpan,
        expression: PatternTypeExpr,
        value: String,
        span: MatchSpan,
        alternative_index: Option<usize>,
        resolution_id: Option<String>,
    },
}

impl PatternCapture {
    /// Stable zero-based slot among every capture in the registration pattern.
    pub const fn capture_index(&self) -> usize {
        match self {
            Self::Regex { capture_index, .. } | Self::TypeExpression { capture_index, .. } => {
                *capture_index
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
/// Parse tag value and the input position where it became active.
pub struct ParseTagCapture {
    pub value: String,
    pub pattern_span: PatternSpan,
    pub input_span: MatchSpan,
    pub implicit: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
/// One parse mark and its accumulated XOR value.
pub struct ParseMarkCapture {
    pub value: i32,
    pub pattern_span: PatternSpan,
    pub input_span: MatchSpan,
    pub accumulated: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
/// Complete match result for one registration pattern.
pub struct PatternMatch {
    pub span: MatchSpan,
    pub captures: Vec<PatternCapture>,
    pub tags: Vec<ParseTagCapture>,
    pub mark: i32,
    pub marks: Vec<ParseMarkCapture>,
    /// Typed captures skipped only during bounded diagnostic recovery.
    pub recovered_failures: Vec<FailureTrace>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
/// Successful syntax candidate with identity, ranking, and captures.
pub struct CandidateMatch {
    /// Opaque matcher state, including typed-child effects, for semantic fallback.
    pub extension_state: Option<crate::ExpressionEffects>,
    pub kind: MatchSyntaxKind,
    pub definition_id: String,
    pub registration_id: String,
    pub priority: i32,
    pub registration_order: usize,
    pub literal_anchor: bool,
    pub pattern_index: usize,
    pub pattern: String,
    pub matched: PatternMatch,
}

#[derive(Debug, Clone, PartialEq, Eq)]
/// Selected candidate, later alternatives, and ranked failures.
pub struct CandidateMatches {
    pub selected: Option<CandidateMatch>,
    pub alternatives: Vec<CandidateMatch>,
    pub failures: RankedFailures<CandidateFailure>,
}

impl CandidateMatches {
    /// Returns the best candidate-specific trace, or the aggregate matcher fallback.
    pub fn primary_failure(&self) -> Option<&FailureTrace> {
        self.failures
            .primary()
            .map(|candidate| &candidate.trace)
            .or(self.failures.fallback.as_ref())
    }
}

#[derive(Debug, Clone)]
struct PendingImplicitTag {
    pattern_span: PatternSpan,
    input_span: MatchSpan,
}

#[derive(Debug, Clone)]
struct MatchState {
    cursor: usize,
    captures: Vec<PatternCapture>,
    tags: Vec<ParseTagCapture>,
    mark: i32,
    marks: Vec<ParseMarkCapture>,
    pending_implicit_tag: Option<PendingImplicitTag>,
    recovered_failures: Vec<FailureTrace>,
    extension_checkpoint: Option<u64>,
}

impl MatchState {
    fn new(cursor: usize) -> Self {
        Self {
            cursor,
            captures: Vec::new(),
            tags: Vec::new(),
            mark: 0,
            marks: Vec::new(),
            pending_implicit_tag: None,
            recovered_failures: Vec::new(),
            extension_checkpoint: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TailPrefix {
    text: String,
    dynamic: bool,
}

fn sequence_tail_prefixes(
    elements: &[SpannedPatternElement],
    continuation: &[TailPrefix],
) -> Vec<TailPrefix> {
    let mut result = Vec::new();
    for prefix in leading_tail_prefixes(elements) {
        if prefix.dynamic {
            push_tail_prefix(&mut result, prefix);
            continue;
        }
        for suffix in continuation {
            let mut text = prefix.text.clone();
            text.push_str(&suffix.text);
            push_tail_prefix(
                &mut result,
                TailPrefix {
                    text,
                    dynamic: suffix.dynamic,
                },
            );
        }
    }
    result
}

fn leading_tail_prefixes(elements: &[SpannedPatternElement]) -> Vec<TailPrefix> {
    let mut states = vec![TailPrefix {
        text: String::new(),
        dynamic: false,
    }];
    for element in elements {
        let mut next = Vec::new();
        for state in states {
            if state.dynamic {
                push_tail_prefix(&mut next, state);
                continue;
            }
            match &element.value {
                PatternElement::Literal(value) => {
                    let mut state = state;
                    state.text.push_str(value);
                    push_tail_prefix(&mut next, state);
                }
                PatternElement::Regex(_) | PatternElement::TypeExpr(_) => {
                    let mut state = state;
                    state.dynamic = true;
                    push_tail_prefix(&mut next, state);
                }
                PatternElement::Group(children) => {
                    append_tail_prefixes(&state, leading_tail_prefixes(children), &mut next);
                }
                PatternElement::Option(children) => {
                    push_tail_prefix(&mut next, state.clone());
                    append_tail_prefixes(&state, leading_tail_prefixes(children), &mut next);
                }
                PatternElement::Choice(branches) => {
                    for branch in branches {
                        append_tail_prefixes(&state, leading_tail_prefixes(branch), &mut next);
                    }
                }
                PatternElement::ParseTag(_)
                | PatternElement::ParseMark(_)
                | PatternElement::Empty => push_tail_prefix(&mut next, state),
            }
        }
        if next.len() > 256 {
            return vec![TailPrefix {
                text: String::new(),
                dynamic: true,
            }];
        }
        states = next;
    }
    states
}

fn append_tail_prefixes(
    parent: &TailPrefix,
    children: Vec<TailPrefix>,
    output: &mut Vec<TailPrefix>,
) {
    for child in children {
        let mut text = parent.text.clone();
        text.push_str(&child.text);
        push_tail_prefix(
            output,
            TailPrefix {
                text,
                dynamic: child.dynamic,
            },
        );
    }
}

fn push_tail_prefix(output: &mut Vec<TailPrefix>, value: TailPrefix) {
    if !output.contains(&value) {
        output.push(value);
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct TransitionKey {
    pattern_source: String,
    path: Vec<PatternPathSegment>,
    cursor: usize,
}

#[derive(Debug, Clone)]
enum CachedTransition {
    Literal {
        end: usize,
    },
    Regex {
        range: TextRange,
        groups: Vec<Option<TextRange>>,
    },
}

#[derive(Debug, Default)]
struct FailureTracker {
    offset: usize,
    range: Option<TextRange>,
    reasons: BTreeSet<PatternFailureReason>,
    frame: Option<FailureFrame>,
    cause: Option<Box<FailureTrace>>,
    initialized: bool,
}

impl FailureTracker {
    fn record(&mut self, offset: usize, reason: PatternFailureReason) {
        self.record_range(offset, None, reason);
    }

    fn record_range(
        &mut self,
        offset: usize,
        range: Option<TextRange>,
        reason: PatternFailureReason,
    ) {
        self.record_detailed(offset, range, reason, None, None);
    }

    fn record_detailed(
        &mut self,
        offset: usize,
        range: Option<TextRange>,
        reason: PatternFailureReason,
        frame: Option<FailureFrame>,
        cause: Option<FailureTrace>,
    ) {
        let specificity = cause.as_ref().map_or(0, FailureTrace::specificity);
        let current_specificity = self.cause.as_deref().map_or(0, FailureTrace::specificity);
        let candidate_range = cause
            .as_ref()
            .map(|trace| trace.root_cause().failure.span.mapped.virtual_range)
            .or(range)
            .unwrap_or_else(|| TextRange::empty(offset));
        let current_range = self
            .cause
            .as_deref()
            .map(|trace| trace.root_cause().failure.span.mapped.virtual_range)
            .or(self.range)
            .unwrap_or_else(|| TextRange::empty(self.offset));
        // A completed candidate's omitted-argument failure is authoritative even
        // when its zero-width anchor is less concrete than an explored token.
        let completed = frame
            .as_ref()
            .is_some_and(|frame| frame.role == FailureFrameRole::SemanticCandidate);
        let current_completed = self
            .frame
            .as_ref()
            .is_some_and(|frame| frame.role == FailureFrameRole::SemanticCandidate);
        let rank = completed.cmp(&current_completed).then_with(|| {
            crate::failure::compare_failure_rank_at_progress(
                current_range,
                self.cause
                    .as_deref()
                    .map_or(current_range.start, FailureTrace::progress),
                current_specificity,
                candidate_range,
                cause
                    .as_ref()
                    .map_or(candidate_range.start, FailureTrace::progress),
                specificity,
            )
        });
        if !self.initialized || rank == std::cmp::Ordering::Greater {
            self.offset = offset;
            self.range = range;
            self.reasons.clear();
            self.reasons.insert(reason);
            self.frame = frame.clone();
            self.cause = cause.clone().map(Box::new);
            self.initialized = true;
            return;
        }
        let selected_specificity = self.cause.as_deref().map_or(0, FailureTrace::specificity);
        if rank == std::cmp::Ordering::Equal
            && specificity == selected_specificity
            && offset == self.offset
        {
            if self.range.is_none() {
                self.range = range;
            }
            if self.frame.is_none() || (self.cause.is_none() && cause.is_some()) {
                self.frame = frame;
                self.cause = cause.map(Box::new);
            }
            self.reasons.insert(reason);
        }
    }

    fn merge(&mut self, other: Self) {
        if !other.initialized {
            return;
        }
        let specificity = self.cause.as_deref().map_or(0, FailureTrace::specificity);
        let other_specificity = other.cause.as_deref().map_or(0, FailureTrace::specificity);
        let current_range = self
            .cause
            .as_deref()
            .map(|trace| trace.root_cause().failure.span.mapped.virtual_range)
            .or(self.range)
            .unwrap_or_else(|| TextRange::empty(self.offset));
        let other_range = other
            .cause
            .as_deref()
            .map(|trace| trace.root_cause().failure.span.mapped.virtual_range)
            .or(other.range)
            .unwrap_or_else(|| TextRange::empty(other.offset));
        let completed = self
            .frame
            .as_ref()
            .is_some_and(|frame| frame.role == FailureFrameRole::SemanticCandidate);
        let other_completed = other
            .frame
            .as_ref()
            .is_some_and(|frame| frame.role == FailureFrameRole::SemanticCandidate);
        let rank = other_completed.cmp(&completed).then_with(|| {
            crate::failure::compare_failure_rank_at_progress(
                current_range,
                self.cause
                    .as_deref()
                    .map_or(current_range.start, FailureTrace::progress),
                specificity,
                other_range,
                other
                    .cause
                    .as_deref()
                    .map_or(other_range.start, FailureTrace::progress),
                other_specificity,
            )
        });
        if !self.initialized || rank == std::cmp::Ordering::Greater {
            *self = other;
            return;
        }
        if rank == std::cmp::Ordering::Equal
            && other_specificity == specificity
            && other.offset == self.offset
        {
            if self.range.is_none() {
                self.range = other.range;
            }
            self.reasons.extend(other.reasons);
            if self.frame.is_none() || (self.cause.is_none() && other.cause.is_some()) {
                self.frame = other.frame;
                self.cause = other.cause;
            }
        }
    }
}

struct CandidateContext<'a> {
    candidate: &'a PatternCandidate<'a>,
    pattern_index: Option<usize>,
    pattern: Option<&'a MatchPattern<'a>>,
    capture_indices: HashMap<PatternSpan, usize>,
}

impl<'a> CandidateContext<'a> {
    fn new(candidate: &'a PatternCandidate<'a>, pattern: Option<&'a MatchPattern<'a>>) -> Self {
        Self {
            candidate,
            pattern_index: pattern.map(|pattern| pattern.pattern_index),
            pattern,
            capture_indices: pattern
                .map(|pattern| pattern_capture_indices(&pattern.parsed.elements))
                .unwrap_or_default(),
        }
    }
}

struct MatchEngine<'input, 'candidate, 'ext, E> {
    input: MatchInput<'input>,
    environment: &'ext mut E,
    config: PatternMatcherConfig,
    failure: FailureTracker,
    states: usize,
    backtracks: usize,
    regex_executions: usize,
    regex_evaluated_bytes: usize,
    transitions: HashMap<TransitionKey, Vec<CachedTransition>>,
    regexes: HashMap<String, Result<Regex, String>>,
    trim_range: TextRange,
    current: Option<CandidateContext<'candidate>>,
}

/// Matches and deterministically ranks all candidates against one complete input.
///
/// A candidate succeeds only when one of its patterns consumes the complete
/// trimmed input. Syntax kinds follow their first appearance in `candidates`;
/// within a kind, ordering uses resolved registry order, priority, generator
/// registration order, and declaration order. If none match, ranked failures
/// prefer concrete spans, parse progress, and semantic specificity, retaining
/// enclosing capture provenance for diagnostics.
///
/// # Examples
///
/// This example parses a registration pattern, matches it, and reads the regex
/// capture with its editor-facing source span:
///
/// ~~~
/// use skript_parser::{
///     match_pattern_candidates, MappedSource, MatchInput, MatchPattern,
///     MatchSyntaxKind, NoopPatternMatchHooks, PatternCandidate, PatternCapture,
///     PatternMatcherConfig, RejectTypeExpressions, TextRange,
/// };
/// use syntax_pattern_parser::syntax::{self, PluralRules};
///
/// # let rules = PluralRules::from_json(r#"{
/// #     "algorithm": "singular-aware",
/// #     "pluralOverrideSupported": false,
/// #     "rules": [{
/// #         "ruleOrder": 0, "singular": "", "plural": "s",
/// #         "completeWord": false, "origin": "built-in",
/// #         "addon": { "name": "Skript", "version": "example" }
/// #     }]
/// # }"#).unwrap();
/// let pattern_source = "announce <(.+)>";
/// let parsed = syntax::parse(pattern_source, &rules)?;
/// let candidate = PatternCandidate {
///     kind: MatchSyntaxKind::Effect,
///     definition_id: "effect:announce".to_owned(),
///     registration_id: "effect:announce#0".to_owned(),
///     priority: 0,
///     registration_order: 12,
///     resolved_order: None,
///     patterns: vec![MatchPattern {
///         pattern_index: 0,
///         source: pattern_source,
///         parsed: &parsed,
///     }],
/// };
///
/// let source = MappedSource::identity("announce 日本語");
/// let input = MatchInput::from_source(
///     &source,
///     TextRange::new(0, source.virtual_source().len()),
/// )?;
/// let matches = match_pattern_candidates(
///     input,
///     &[candidate],
///     &mut RejectTypeExpressions,
///     &mut NoopPatternMatchHooks,
///     PatternMatcherConfig::default(),
/// )?;
///
/// let selected = matches.selected.expect("the effect matches");
/// assert_eq!(selected.registration_id, "effect:announce#0");
/// let PatternCapture::Regex { value, span, .. } = &selected.matched.captures[0]
/// else {
///     panic!("regex capture expected");
/// };
/// assert_eq!(value, "日本語");
/// assert_eq!(span.local_range.slice(source.virtual_source()), Some("日本語"));
/// assert_eq!(
///     span.mapped.primary_origin().unwrap().original_range,
///     span.local_range,
/// );
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ~~~
///
/// # Errors
///
/// Returns [PatternMatchError] for invalid resource limits, regex compilation or
/// execution failures, invalid source mappings, resolver failures, hook
/// failures, or an exceeded backtracking/resource budget.
pub fn match_pattern_candidates<R: TypeExpressionResolver, H: PatternMatchHooks>(
    input: MatchInput<'_>,
    candidates: &[PatternCandidate<'_>],
    resolver: &mut R,
    hooks: &mut H,
    config: PatternMatcherConfig,
) -> Result<CandidateMatches, PatternMatchError> {
    let mut environment = SplitPatternMatchEnvironment { resolver, hooks };
    match_pattern_candidates_with_environment(input, candidates, &mut environment, config)
}

/// Matches candidates using one extension environment for resolution and hooks.
///
/// Unlike [`match_pattern_candidates`], this entry point stores both extension
/// operations behind a single mutable borrow. Recursive parsers can therefore
/// call the matcher again while preserving one host session and transaction.
pub fn match_pattern_candidates_with_environment<E: PatternMatchEnvironment>(
    input: MatchInput<'_>,
    candidates: &[PatternCandidate<'_>],
    environment: &mut E,
    config: PatternMatcherConfig,
) -> Result<CandidateMatches, PatternMatchError> {
    let _measurement = environment.measurement_scope("native.pattern_match");
    config.validate()?;
    if environment.cancellation_requested() {
        return Err(crate::ParseCancelled.into());
    }
    environment.begin_pattern_match().map_err(|message| {
        pattern_environment_error(environment, PatternMatchError::Hook { message })
    })?;
    let result = match_pattern_candidates_in_environment(input, candidates, environment, config);
    let accepted = result
        .as_ref()
        .is_ok_and(|matches| matches.selected.is_some());
    environment
        .finish_pattern_match(accepted)
        .map_err(|message| {
            pattern_environment_error(environment, PatternMatchError::Hook { message })
        })?;
    result
}

fn pattern_environment_error<E: PatternMatchEnvironment>(
    environment: &mut E,
    error: PatternMatchError,
) -> PatternMatchError {
    if let Some(cancelled) = environment.take_parse_cancellation() {
        return cancelled.into();
    }
    if let Some(unavailable) = environment.take_function_namespace_unavailable() {
        return unavailable.into();
    }
    environment
        .take_extension_fault()
        .map_or(error, PatternMatchError::ExtensionFault)
}

fn match_pattern_candidates_in_environment<E: PatternMatchEnvironment>(
    input: MatchInput<'_>,
    candidates: &[PatternCandidate<'_>],
    environment: &mut E,
    config: PatternMatcherConfig,
) -> Result<CandidateMatches, PatternMatchError> {
    let trim_range = java_trim_range(input.text());
    let mut engine = MatchEngine {
        input,
        environment,
        config,
        failure: FailureTracker::default(),
        states: 0,
        backtracks: 0,
        regex_executions: 0,
        regex_evaluated_bytes: 0,
        transitions: HashMap::new(),
        regexes: HashMap::new(),
        trim_range,
        current: None,
    };

    // Different syntax kinds represent parser phases, not one shared registry.
    // Preserve the caller's first-seen kind order, then apply registry ordering
    // within each phase.
    let measurement = engine.environment.measurement_scope("native.pattern_rank");
    let mut kind_order = HashMap::new();
    for candidate in candidates {
        let next = kind_order.len();
        kind_order.entry(candidate.kind).or_insert(next);
    }
    let mut ranked = candidates.iter().enumerate().collect::<Vec<_>>();
    ranked.sort_by_key(|(declaration_order, candidate)| {
        (
            kind_order[&candidate.kind],
            candidate.resolved_order.is_none(),
            candidate.resolved_order.unwrap_or(usize::MAX),
            candidate.priority,
            candidate.registration_order,
            *declaration_order,
        )
    });

    drop(measurement);
    let mut matches = Vec::new();
    let mut aggregate_failure = FailureTracker::default();
    let mut candidate_failures = Vec::new();
    for (_, candidate) in ranked {
        if engine.environment.cancellation_requested() {
            return Err(crate::ParseCancelled.into());
        }
        engine.failure = FailureTracker::default();
        let matched = engine.match_candidate(candidate)?;
        let candidate_failure = std::mem::take(&mut engine.failure);
        if matched.is_none()
            && candidate_failure.initialized
            && candidate_failure.offset > trim_range.start
            && candidate_has_matching_literal_anchor(candidate, engine.input.text(), trim_range)
        {
            let failure = tracker_failure(&engine.input, &candidate_failure)?;
            let trace = tracker_trace(&candidate_failure, &failure);
            let value = CandidateFailure {
                kind: candidate.kind,
                definition_id: candidate.definition_id.clone(),
                registration_id: candidate.registration_id.clone(),
                priority: candidate.priority,
                registration_order: candidate.registration_order,
                resolved_order: candidate.resolved_order,
                literal_anchor: true,
                pattern_index: candidate_failure
                    .frame
                    .as_ref()
                    .map(|frame| frame.pattern_index),
                pattern: candidate_failure
                    .frame
                    .as_ref()
                    .map(|frame| frame.pattern.clone()),
                trace,
                related: Vec::new(),
            };
            candidate_failures.push(value);
        }
        aggregate_failure.merge(candidate_failure);
        if let Some(mut value) = matched {
            value.extension_state = engine.environment.take_pattern_candidate_state();
            if value.matched.recovered_failures.is_empty() {
                matches.push(value);
            } else {
                let mut recovered = value.matched.recovered_failures.clone();
                let trace = recovered.remove(0);
                candidate_failures.push(CandidateFailure {
                    kind: value.kind,
                    definition_id: value.definition_id,
                    registration_id: value.registration_id,
                    priority: value.priority,
                    registration_order: value.registration_order,
                    resolved_order: candidate.resolved_order,
                    literal_anchor: value.literal_anchor,
                    pattern_index: Some(value.pattern_index),
                    pattern: Some(value.pattern),
                    trace,
                    related: recovered,
                });
            }
        }
    }

    let _measurement = engine.environment.measurement_scope("native.pattern_results");
    engine.failure = aggregate_failure;

    let selected = (!matches.is_empty()).then(|| matches.remove(0));
    let fallback = if selected.is_none() && engine.failure.initialized {
        let failure = tracker_failure(&engine.input, &engine.failure)?;
        Some(tracker_trace(&engine.failure, &failure))
    } else {
        None
    };
    candidate_failures.sort_by(|current, candidate| {
        crate::failure::compare_failure_trace_rank(&current.trace, &candidate.trace).then_with(
            || {
                (
                    current.resolved_order.is_none(),
                    current.resolved_order.unwrap_or(usize::MAX),
                    current.priority,
                    current.registration_order,
                )
                    .cmp(&(
                        candidate.resolved_order.is_none(),
                        candidate.resolved_order.unwrap_or(usize::MAX),
                        candidate.priority,
                        candidate.registration_order,
                    ))
            },
        )
    });
    candidate_failures.truncate(engine.config.max_candidate_failures);
    Ok(CandidateMatches {
        selected,
        alternatives: matches,
        failures: RankedFailures {
            fallback,
            candidates: candidate_failures,
        },
    })
}

fn tracker_failure(
    input: &MatchInput<'_>,
    tracker: &FailureTracker,
) -> Result<PatternFailure, PatternMatchError> {
    let span = input.map_range(
        tracker
            .range
            .unwrap_or_else(|| TextRange::empty(tracker.offset)),
    )?;
    Ok(PatternFailure {
        span,
        reasons: tracker.reasons.iter().cloned().collect(),
    })
}

fn tracker_trace(tracker: &FailureTracker, failure: &PatternFailure) -> FailureTrace {
    FailureTrace {
        failure: failure.clone(),
        frame: tracker.frame.clone(),
        cause: tracker.cause.clone(),
        semantic_diagnostics: Vec::new(),
    }
}

fn candidate_has_matching_literal_anchor(
    candidate: &PatternCandidate<'_>,
    input: &str,
    complete: TextRange,
) -> bool {
    candidate.patterns.iter().any(|pattern| {
        leading_tail_prefixes(&pattern.parsed.elements)
            .into_iter()
            .filter(|prefix| prefix.text.chars().any(|character| character != ' '))
            .any(|prefix| {
                match_pattern_literal(input, complete, complete.start, &prefix.text).is_ok()
            })
    })
}

impl<'input, 'candidate, 'ext, E: PatternMatchEnvironment>
    MatchEngine<'input, 'candidate, 'ext, E>
{
    fn match_candidate(
        &mut self,
        candidate: &'candidate PatternCandidate<'candidate>,
    ) -> Result<Option<CandidateMatch>, PatternMatchError> {
        self.current = Some(CandidateContext::new(candidate, None));

        match self.scope_before(PatternHookScope::Definition)? {
            ScopeDecision::Failed => {
                let after = self.scope_after_failed(
                    PatternHookScope::Definition,
                    "definition hook rejected the candidate",
                )?;
                return if matches!(after, ScopeDecision::Matched(range) if range == self.trim_range)
                {
                    self.first_synthetic_candidate_match(candidate)
                } else {
                    Ok(None)
                };
            }
            ScopeDecision::Matched(range) if range == self.trim_range => {
                let matched = self.first_synthetic_candidate_match(candidate)?;
                if matched.is_none() {
                    self.scope_after_failed(
                        PatternHookScope::Definition,
                        "definition hook matched a candidate without patterns",
                    )?;
                    return Ok(None);
                }
                return if self.scope_after_matched(PatternHookScope::Definition, range)? {
                    Ok(matched)
                } else {
                    Ok(None)
                };
            }
            ScopeDecision::Matched(_) | ScopeDecision::Continue => {}
        }

        match self.scope_before(PatternHookScope::Registration)? {
            ScopeDecision::Failed => {
                let registration_after = self.scope_after_failed(
                    PatternHookScope::Registration,
                    "registration hook rejected the candidate",
                )?;
                if matches!(
                    registration_after,
                    ScopeDecision::Matched(range) if range == self.trim_range
                ) {
                    let matched = self.first_synthetic_candidate_match(candidate)?;
                    if matched.is_none() {
                        self.scope_after_failed(
                            PatternHookScope::Definition,
                            "registration override has no valid completed pattern",
                        )?;
                        return Ok(None);
                    }
                    if self.scope_after_matched(PatternHookScope::Definition, self.trim_range)? {
                        return Ok(matched);
                    }
                    return Ok(None);
                }

                let definition_after = self.scope_after_failed(
                    PatternHookScope::Definition,
                    "registration hook rejected the candidate",
                )?;
                return if matches!(
                    definition_after,
                    ScopeDecision::Matched(range) if range == self.trim_range
                ) {
                    self.first_synthetic_candidate_match(candidate)
                } else {
                    Ok(None)
                };
            }
            ScopeDecision::Matched(range) if range == self.trim_range => {
                let matched = self.first_synthetic_candidate_match(candidate)?;
                if matched.is_none() {
                    self.scope_after_failed(
                        PatternHookScope::Registration,
                        "registration hook matched a candidate without patterns",
                    )?;
                    self.scope_after_failed(
                        PatternHookScope::Definition,
                        "registration hook matched a candidate without patterns",
                    )?;
                    return Ok(None);
                }
                let registration_accepted =
                    self.scope_after_matched(PatternHookScope::Registration, range)?;
                if registration_accepted
                    && self.scope_after_matched(PatternHookScope::Definition, range)?
                {
                    return Ok(matched);
                }
                if !registration_accepted {
                    let definition_after = self.scope_after_failed(
                        PatternHookScope::Definition,
                        "registration hook rejected the candidate after matching",
                    )?;
                    if matches!(
                        definition_after,
                        ScopeDecision::Matched(replacement) if replacement == self.trim_range
                    ) {
                        return Ok(matched);
                    }
                }
                return Ok(None);
            }
            ScopeDecision::Matched(_) | ScopeDecision::Continue => {}
        }

        let mut matched = None;
        for pattern in &candidate.patterns {
            if pattern_contains_regex(&pattern.parsed.elements)
                && !self
                    .environment
                    .allows_regex_pattern(
                        candidate.kind,
                        &candidate.registration_id,
                        pattern.pattern_index,
                    )
                    .map_err(|message| {
                        pattern_environment_error(
                            self.environment,
                            PatternMatchError::Hook { message },
                        )
                    })?
            {
                continue;
            }
            self.current = Some(CandidateContext::new(candidate, Some(pattern)));

            match self.scope_before(PatternHookScope::Pattern)? {
                ScopeDecision::Failed => {
                    let after = self.scope_after_failed(
                        PatternHookScope::Pattern,
                        "pattern hook rejected the pattern",
                    )?;
                    if matches!(after, ScopeDecision::Matched(range) if range == self.trim_range) {
                        matched = self.synthetic_candidate_match(candidate, pattern)?;
                        if matched.is_some() {
                            break;
                        }
                    }
                    continue;
                }
                ScopeDecision::Matched(range) if range == self.trim_range => {
                    let Some(value) = self.synthetic_candidate_match(candidate, pattern)? else {
                        let after = self.scope_after_failed(
                            PatternHookScope::Pattern,
                            "pattern default expression completion failed",
                        )?;
                        if matches!(after, ScopeDecision::Matched(range) if range == self.trim_range)
                        {
                            matched = self.synthetic_candidate_match(candidate, pattern)?;
                            if matched.is_some() {
                                break;
                            }
                        }
                        continue;
                    };
                    if self.scope_after_matched(PatternHookScope::Pattern, range)? {
                        matched = Some(value);
                        break;
                    }
                    continue;
                }
                ScopeDecision::Matched(_) | ScopeDecision::Continue => {}
            }

            let mut path = Vec::new();
            let pattern_end = [TailPrefix {
                text: String::new(),
                dynamic: false,
            }];
            let states = self.match_sequence(
                &pattern.parsed.elements,
                0,
                MatchState::new(self.trim_range.start),
                &mut path,
                &pattern_end,
            )?;
            let mut has_complete_state = false;
            let mut completed_match = None;
            let trim_end = self.trim_range.end;
            for state in states.iter().filter(|state| state.cursor == trim_end) {
                has_complete_state = true;
                if let Some(checkpoint) = state.extension_checkpoint {
                    self.environment
                        .restore_pattern_branch(checkpoint)
                        .map_err(|message| {
                            pattern_environment_error(
                                self.environment,
                                PatternMatchError::Hook { message },
                            )
                        })?;
                }
                let mut value = CandidateMatch {
                    extension_state: None,
                    kind: candidate.kind,
                    definition_id: candidate.definition_id.to_owned(),
                    registration_id: candidate.registration_id.to_owned(),
                    priority: candidate.priority,
                    registration_order: candidate.registration_order,
                    literal_anchor: candidate_has_matching_literal_anchor(
                        candidate,
                        self.input.text(),
                        self.trim_range,
                    ),
                    pattern_index: pattern.pattern_index,
                    pattern: pattern.source.to_owned(),
                    matched: PatternMatch {
                        span: self.input.map_range(self.trim_range)?,
                        captures: state.captures.clone(),
                        tags: state.tags.clone(),
                        mark: state.mark,
                        marks: state.marks.clone(),
                        recovered_failures: state.recovered_failures.clone(),
                    },
                };
                if !self.complete_candidate_match(candidate, pattern, &mut value.matched)? {
                    continue;
                }
                completed_match = Some(value);
                break;
            }
            // Matching hooks bracket a pattern, not each complete branch. Try
            // other branches only until defaults are valid, then close once.
            if let Some(value) = completed_match {
                if self.scope_after_matched(PatternHookScope::Pattern, self.trim_range)? {
                    matched = Some(value);
                    break;
                }
                continue;
            }
            if !has_complete_state {
                for state in &states {
                    self.failure
                        .record(state.cursor, PatternFailureReason::TrailingInput);
                }
            }
            let reason = if has_complete_state {
                "pattern default expression completion failed"
            } else {
                "pattern did not consume the complete input"
            };
            let after = self.scope_after_failed(PatternHookScope::Pattern, reason)?;
            if matches!(after, ScopeDecision::Matched(range) if range == self.trim_range) {
                matched = self.synthetic_candidate_match(candidate, pattern)?;
                if matched.is_some() {
                    break;
                }
            }
        }

        let matched_pattern = matched.as_ref().and_then(|value| {
            candidate
                .patterns
                .iter()
                .find(|pattern| pattern.pattern_index == value.pattern_index)
        });
        self.current = Some(CandidateContext::new(candidate, matched_pattern));

        if let Some(matched) = matched {
            let registration_accepted =
                self.scope_after_matched(PatternHookScope::Registration, self.trim_range)?;
            if registration_accepted {
                return if self.scope_after_matched(PatternHookScope::Definition, self.trim_range)? {
                    Ok(Some(matched))
                } else {
                    Ok(None)
                };
            }

            let definition_after = self.scope_after_failed(
                PatternHookScope::Definition,
                "registration hook rejected the candidate after matching",
            )?;
            return if matches!(
                definition_after,
                ScopeDecision::Matched(range) if range == self.trim_range
            ) {
                Ok(Some(matched))
            } else {
                Ok(None)
            };
        }

        let registration_after = self.scope_after_failed(
            PatternHookScope::Registration,
            "no registered pattern matched",
        )?;
        if matches!(
            registration_after,
            ScopeDecision::Matched(range) if range == self.trim_range
        ) {
            let matched = self.first_synthetic_candidate_match(candidate)?;
            if matched.is_none() {
                self.scope_after_failed(
                    PatternHookScope::Definition,
                    "registration override has no valid completed pattern",
                )?;
                return Ok(None);
            }
            if self.scope_after_matched(PatternHookScope::Definition, self.trim_range)? {
                return Ok(matched);
            }
            return Ok(None);
        }

        let definition_after = self.scope_after_failed(
            PatternHookScope::Definition,
            "no registered pattern matched",
        )?;
        if matches!(
            definition_after,
            ScopeDecision::Matched(range) if range == self.trim_range
        ) {
            return self.first_synthetic_candidate_match(candidate);
        }
        Ok(None)
    }

    fn first_synthetic_candidate_match(
        &mut self,
        candidate: &'candidate PatternCandidate<'candidate>,
    ) -> Result<Option<CandidateMatch>, PatternMatchError> {
        for pattern in &candidate.patterns {
            self.current = Some(CandidateContext::new(candidate, Some(pattern)));
            if let Some(matched) = self.synthetic_candidate_match(candidate, pattern)? {
                return Ok(Some(matched));
            }
        }
        Ok(None)
    }

    fn synthetic_candidate_match(
        &mut self,
        candidate: &PatternCandidate<'_>,
        pattern: &MatchPattern<'_>,
    ) -> Result<Option<CandidateMatch>, PatternMatchError> {
        let mut value = CandidateMatch {
            extension_state: None,
            kind: candidate.kind,
            definition_id: candidate.definition_id.to_owned(),
            registration_id: candidate.registration_id.to_owned(),
            priority: candidate.priority,
            registration_order: candidate.registration_order,
            literal_anchor: candidate_has_matching_literal_anchor(
                candidate,
                self.input.text(),
                self.trim_range,
            ),
            pattern_index: pattern.pattern_index,
            pattern: pattern.source.to_owned(),
            matched: PatternMatch {
                span: self.input.map_range(self.trim_range)?,
                captures: Vec::new(),
                tags: Vec::new(),
                mark: 0,
                marks: Vec::new(),
                recovered_failures: Vec::new(),
            },
        };
        Ok(self
            .complete_candidate_match(candidate, pattern, &mut value.matched)?
            .then_some(value))
    }

    fn complete_candidate_match(
        &mut self,
        candidate: &PatternCandidate<'_>,
        pattern: &MatchPattern<'_>,
        matched: &mut PatternMatch,
    ) -> Result<bool, PatternMatchError> {
        // Native skipped branches supply their insertion position. Captures
        // bypassed by hook overrides use the matched input's end as an anchor.
        self.retain_omitted_captures(
            &pattern.parsed.elements,
            matched.span.local_range.end,
            &mut matched.captures,
            None,
        )?;
        matched.captures.sort_by_key(PatternCapture::capture_index);
        if !matched.captures.iter().any(|capture| {
            matches!(
                capture,
                PatternCapture::TypeExpression {
                    state: TypeCaptureState::Omitted,
                    ..
                }
            )
        }) {
            return Ok(true);
        }
        let checkpoint = self
            .environment
            .checkpoint_pattern_branch()
            .map_err(|message| {
                pattern_environment_error(self.environment, PatternMatchError::Hook { message })
            })?;
        let result = self
            .environment
            .complete_typed_captures(candidate, pattern, matched)
            .map_err(|message| {
                pattern_environment_error(self.environment, PatternMatchError::Hook { message })
            });
        if !matches!(result, Ok(None))
            && let Some(checkpoint) = checkpoint
        {
            self.environment
                .restore_pattern_branch(checkpoint)
                .map_err(|message| {
                    pattern_environment_error(self.environment, PatternMatchError::Hook { message })
                })?;
        }
        if let Some(trace) = result? {
            let frame = self.failure_frame(
                &[],
                None,
                self.trim_range,
                FailureFrameRole::SemanticCandidate,
            )?;
            let reason = trace.failure.reasons.first().cloned().unwrap_or_else(|| {
                PatternFailureReason::HookRejected {
                    reason: "omitted typed capture could not be resolved".to_owned(),
                }
            });
            self.failure.record_detailed(
                self.trim_range.end,
                Some(trace.failure.span.local_range),
                reason,
                frame,
                Some(trace),
            );
            return Ok(false);
        }
        Ok(true)
    }

    fn retain_omitted_captures(
        &self,
        elements: &[SpannedPatternElement],
        anchor: usize,
        captures: &mut Vec<PatternCapture>,
        omission: Option<PatternOmission>,
    ) -> Result<(), PatternMatchError> {
        for element in elements {
            match &element.value {
                PatternElement::TypeExpr(expression) => {
                    let capture_index = self.current_capture_index(element.span);
                    if captures
                        .iter()
                        .any(|capture| capture.capture_index() == capture_index)
                    {
                        continue;
                    }
                    captures.push(PatternCapture::TypeExpression {
                        capture_index,
                        state: if expression.nullable {
                            TypeCaptureState::Null
                        } else {
                            TypeCaptureState::Omitted
                        },
                        omission: Some(omission.unwrap_or(PatternOmission {
                            kind: PatternOmissionKind::HookBypassed,
                            pattern_span: element.span,
                        })),
                        pattern_span: element.span,
                        expression: expression.clone(),
                        value: String::new(),
                        span: implicit_capture_span(
                            self.input.map_range(TextRange::empty(anchor))?,
                        ),
                        alternative_index: None,
                        resolution_id: None,
                    });
                }
                PatternElement::Group(children) | PatternElement::Option(children) => {
                    self.retain_omitted_captures(children, anchor, captures, omission)?;
                }
                PatternElement::Choice(branches) => {
                    for branch in branches {
                        self.retain_omitted_captures(branch, anchor, captures, omission)?;
                    }
                }
                PatternElement::Literal(_)
                | PatternElement::Regex(_)
                | PatternElement::ParseTag(_)
                | PatternElement::ParseMark(_)
                | PatternElement::Empty => {}
            }
        }
        Ok(())
    }

    fn scope_before(
        &mut self,
        scope: PatternHookScope,
    ) -> Result<ScopeDecision, PatternMatchError> {
        let control = self.dispatch_hook(
            scope,
            PatternHookTiming::Before,
            &[],
            None,
            self.trim_range,
            PatternHookOutcome::Pending,
        )?;
        Ok(match control {
            PatternHookControl::Continue => ScopeDecision::Continue,
            PatternHookControl::Match(range) => {
                self.validate_hook_range(range, self.trim_range)?;
                ScopeDecision::Matched(range)
            }
            PatternHookControl::Fail(reason) => {
                self.failure.record(
                    self.trim_range.start,
                    PatternFailureReason::HookRejected { reason },
                );
                ScopeDecision::Failed
            }
        })
    }

    fn scope_after_matched(
        &mut self,
        scope: PatternHookScope,
        range: TextRange,
    ) -> Result<bool, PatternMatchError> {
        match self.dispatch_hook(
            scope,
            PatternHookTiming::After,
            &[],
            None,
            range,
            PatternHookOutcome::Matched { range },
        )? {
            PatternHookControl::Fail(reason) => {
                self.failure
                    .record(range.end, PatternFailureReason::HookRejected { reason });
                Ok(false)
            }
            PatternHookControl::Match(replacement) => {
                self.validate_hook_range(replacement, self.trim_range)?;
                Ok(replacement == self.trim_range)
            }
            PatternHookControl::Continue => Ok(true),
        }
    }

    fn scope_after_failed(
        &mut self,
        scope: PatternHookScope,
        reason: &str,
    ) -> Result<ScopeDecision, PatternMatchError> {
        let control = self.dispatch_hook(
            scope,
            PatternHookTiming::After,
            &[],
            None,
            TextRange::empty(self.trim_range.start),
            PatternHookOutcome::Failed {
                reason: reason.to_owned(),
            },
        )?;
        Ok(match control {
            PatternHookControl::Continue => ScopeDecision::Continue,
            PatternHookControl::Match(range) => {
                self.validate_hook_range(range, self.trim_range)?;
                ScopeDecision::Matched(range)
            }
            PatternHookControl::Fail(reason) => {
                self.failure.record(
                    self.trim_range.start,
                    PatternFailureReason::HookRejected { reason },
                );
                ScopeDecision::Failed
            }
        })
    }

    fn match_sequence(
        &mut self,
        elements: &[SpannedPatternElement],
        index: usize,
        state: MatchState,
        path: &mut Vec<PatternPathSegment>,
        outer_tail: &[TailPrefix],
    ) -> Result<Vec<MatchState>, PatternMatchError> {
        if let Some(checkpoint) = state.extension_checkpoint {
            self.environment
                .restore_pattern_branch(checkpoint)
                .map_err(|message| {
                    pattern_environment_error(self.environment, PatternMatchError::Hook { message })
                })?;
        }
        self.visit_state()?;
        if index == elements.len() {
            return Ok(vec![state]);
        }

        path.push(PatternPathSegment::Element(
            u32::try_from(index).unwrap_or(u32::MAX),
        ));
        let element = &elements[index];
        let tail = matches!(
            &element.value,
            PatternElement::TypeExpr(_)
                | PatternElement::Group(_)
                | PatternElement::Option(_)
                | PatternElement::Choice(_)
        )
        .then(|| sequence_tail_prefixes(&elements[index + 1..], outer_tail));
        let transitions =
            self.match_element(element, state, path, tail.as_deref().unwrap_or(outer_tail))?;
        path.pop();
        self.add_backtracks(transitions.len().saturating_sub(1))?;

        let mut matches = Vec::new();
        for transition in transitions {
            let mut nested =
                self.match_sequence(elements, index + 1, transition, path, outer_tail)?;
            matches.append(&mut nested);
        }
        Ok(matches)
    }

    fn match_element(
        &mut self,
        element: &SpannedPatternElement,
        state: MatchState,
        path: &mut Vec<PatternPathSegment>,
        tail: &[TailPrefix],
    ) -> Result<Vec<MatchState>, PatternMatchError> {
        let start = state.cursor;
        let control = self.dispatch_hook(
            PatternHookScope::Element,
            PatternHookTiming::Before,
            path,
            Some(element.span),
            TextRange::empty(start),
            PatternHookOutcome::Pending,
        )?;
        let mut state = state;
        if let Some(checkpoint) =
            self.environment
                .checkpoint_pattern_branch()
                .map_err(|message| {
                    pattern_environment_error(self.environment, PatternMatchError::Hook { message })
                })?
        {
            state.extension_checkpoint = Some(checkpoint);
        }
        let original = state.clone();
        let mut transitions = match control {
            PatternHookControl::Continue => {
                self.match_element_default(element, state, path, tail)?
            }
            PatternHookControl::Match(range) => {
                self.validate_hook_range(range, TextRange::new(start, self.trim_range.end))?;
                let mut state = state;
                state.cursor = range.end;
                vec![state]
            }
            PatternHookControl::Fail(reason) => {
                self.failure
                    .record(start, PatternFailureReason::HookRejected { reason });
                Vec::new()
            }
        };

        if transitions.is_empty() {
            if let Some(checkpoint) = original.extension_checkpoint {
                self.environment
                    .restore_pattern_branch(checkpoint)
                    .map_err(|message| {
                        pattern_environment_error(
                            self.environment,
                            PatternMatchError::Hook { message },
                        )
                    })?;
            }
            match self.dispatch_hook(
                PatternHookScope::Element,
                PatternHookTiming::After,
                path,
                Some(element.span),
                TextRange::empty(start),
                PatternHookOutcome::Failed {
                    reason: "pattern element did not match".to_owned(),
                },
            )? {
                PatternHookControl::Match(range) => {
                    self.validate_hook_range(range, TextRange::new(start, self.trim_range.end))?;
                    let mut state = original;
                    state.cursor = range.end;
                    if let Some(checkpoint) =
                        self.environment
                            .checkpoint_pattern_branch()
                            .map_err(|message| {
                                pattern_environment_error(
                                    self.environment,
                                    PatternMatchError::Hook { message },
                                )
                            })?
                    {
                        state.extension_checkpoint = Some(checkpoint);
                    }
                    transitions.push(state);
                }
                PatternHookControl::Fail(reason) => self
                    .failure
                    .record(start, PatternFailureReason::HookRejected { reason }),
                PatternHookControl::Continue => {}
            }
            return Ok(transitions);
        }

        let mut accepted = Vec::with_capacity(transitions.len());
        for mut transition in transitions {
            if let Some(checkpoint) = transition.extension_checkpoint {
                self.environment
                    .restore_pattern_branch(checkpoint)
                    .map_err(|message| {
                        pattern_environment_error(
                            self.environment,
                            PatternMatchError::Hook { message },
                        )
                    })?;
            }
            let range = TextRange::new(start, transition.cursor);
            let keep = match self.dispatch_hook(
                PatternHookScope::Element,
                PatternHookTiming::After,
                path,
                Some(element.span),
                range,
                PatternHookOutcome::Matched { range },
            )? {
                PatternHookControl::Continue => true,
                PatternHookControl::Match(replacement) => {
                    self.validate_hook_range(
                        replacement,
                        TextRange::new(start, self.trim_range.end),
                    )?;
                    transition.cursor = replacement.end;
                    true
                }
                PatternHookControl::Fail(reason) => {
                    self.failure.record(
                        transition.cursor,
                        PatternFailureReason::HookRejected { reason },
                    );
                    false
                }
            };
            if keep {
                if let Some(checkpoint) =
                    self.environment
                        .checkpoint_pattern_branch()
                        .map_err(|message| {
                            pattern_environment_error(
                                self.environment,
                                PatternMatchError::Hook { message },
                            )
                        })?
                {
                    transition.extension_checkpoint = Some(checkpoint);
                }
                accepted.push(transition);
            }
        }
        Ok(accepted)
    }

    fn match_element_default(
        &mut self,
        element: &SpannedPatternElement,
        mut state: MatchState,
        path: &mut Vec<PatternPathSegment>,
        tail: &[TailPrefix],
    ) -> Result<Vec<MatchState>, PatternMatchError> {
        match &element.value {
            PatternElement::Literal(literal) => {
                if let Some(pending) = state.pending_implicit_tag.take() {
                    let value = literal.trim().to_owned();
                    if !value.is_empty() {
                        state.tags.push(ParseTagCapture {
                            value,
                            pattern_span: pending.pattern_span,
                            input_span: pending.input_span,
                            implicit: true,
                        });
                    }
                }
                self.match_literal(literal, state, path)
            }
            PatternElement::Choice(branches) => {
                self.add_backtracks(branches.len().saturating_sub(1))?;
                let mut matches = Vec::new();
                for (index, branch) in branches.iter().enumerate() {
                    path.push(PatternPathSegment::Branch(
                        u32::try_from(index).unwrap_or(u32::MAX),
                    ));
                    let mut branch_matches =
                        self.match_sequence(branch, 0, state.clone(), path, tail)?;
                    path.pop();
                    for branch_match in &mut branch_matches {
                        for (omitted_index, omitted_branch) in branches.iter().enumerate() {
                            if omitted_index != index {
                                self.retain_omitted_captures(
                                    omitted_branch,
                                    state.cursor,
                                    &mut branch_match.captures,
                                    Some(PatternOmission {
                                        kind: PatternOmissionKind::UnselectedChoice,
                                        pattern_span: element.span,
                                    }),
                                )?;
                            }
                        }
                    }
                    matches.append(&mut branch_matches);
                }
                Ok(matches)
            }
            PatternElement::Group(elements) => self.match_sequence(elements, 0, state, path, tail),
            PatternElement::Option(elements) => {
                let mut matches = self.match_sequence(elements, 0, state.clone(), path, tail)?;
                state.pending_implicit_tag = None;
                self.retain_omitted_captures(
                    elements,
                    state.cursor,
                    &mut state.captures,
                    Some(PatternOmission {
                        kind: PatternOmissionKind::SkippedOption,
                        pattern_span: element.span,
                    }),
                )?;
                matches.push(state);
                Ok(matches)
            }
            PatternElement::Regex(pattern) => {
                state.pending_implicit_tag = None;
                self.match_regex(element.span, pattern, state, path)
            }
            PatternElement::TypeExpr(expression) => {
                state.pending_implicit_tag = None;
                self.match_type_expression(element.span, expression, state, path, tail)
            }
            PatternElement::ParseTag(tag) => {
                let input_span = self.input.map_range(TextRange::empty(state.cursor))?;
                if tag.is_empty() {
                    state.pending_implicit_tag = Some(PendingImplicitTag {
                        pattern_span: element.span,
                        input_span,
                    });
                } else {
                    state.tags.push(ParseTagCapture {
                        value: tag.clone(),
                        pattern_span: element.span,
                        input_span: input_span.clone(),
                        implicit: false,
                    });
                    if let Ok(mark) = tag.parse::<i32>() {
                        state.mark ^= mark;
                        state.marks.push(ParseMarkCapture {
                            value: mark,
                            pattern_span: element.span,
                            input_span,
                            accumulated: state.mark,
                        });
                    }
                    state.pending_implicit_tag = None;
                }
                Ok(vec![state])
            }
            PatternElement::ParseMark(mark) => {
                state.pending_implicit_tag = None;
                state.mark ^= *mark;
                state.marks.push(ParseMarkCapture {
                    value: *mark,
                    pattern_span: element.span,
                    input_span: self.input.map_range(TextRange::empty(state.cursor))?,
                    accumulated: state.mark,
                });
                Ok(vec![state])
            }
            PatternElement::Empty => {
                state.pending_implicit_tag = None;
                Ok(vec![state])
            }
        }
    }

    fn match_literal(
        &mut self,
        literal: &str,
        mut state: MatchState,
        path: &[PatternPathSegment],
    ) -> Result<Vec<MatchState>, PatternMatchError> {
        let key = self.transition_key(path, state.cursor);
        let transitions = if let Some(value) = self.transitions.get(&key) {
            value.clone()
        } else {
            let value = match match_pattern_literal(
                self.input.text(),
                self.trim_range,
                state.cursor,
                literal,
            ) {
                Ok(end) => vec![CachedTransition::Literal { end }],
                Err(offset) => {
                    self.failure.record(
                        offset,
                        PatternFailureReason::Literal {
                            expected: literal.to_owned(),
                        },
                    );
                    Vec::new()
                }
            };
            self.transitions.insert(key, value.clone());
            value
        };

        let Some(CachedTransition::Literal { end }) = transitions.first() else {
            self.failure.record(
                state.cursor,
                PatternFailureReason::Literal {
                    expected: literal.to_owned(),
                },
            );
            return Ok(Vec::new());
        };
        state.cursor = *end;
        Ok(vec![state])
    }

    fn current_capture_index(&self, pattern_span: PatternSpan) -> usize {
        *self
            .current
            .as_ref()
            .and_then(|current| current.capture_indices.get(&pattern_span))
            .expect("matched capture must belong to the current pattern")
    }

    fn match_regex(
        &mut self,
        pattern_span: PatternSpan,
        pattern: &str,
        state: MatchState,
        path: &[PatternPathSegment],
    ) -> Result<Vec<MatchState>, PatternMatchError> {
        let capture_index = self.current_capture_index(pattern_span);
        let key = self.transition_key(path, state.cursor);
        let transitions = if let Some(value) = self.transitions.get(&key) {
            value.clone()
        } else {
            let regex = self.regex(pattern, pattern_span)?;
            let mut values = Vec::new();
            for end in
                expression_split_boundaries(self.input.text(), state.cursor, self.trim_range.end)
            {
                if self.environment.cancellation_requested() {
                    return Err(crate::ParseCancelled.into());
                }
                self.regex_executions = self.regex_executions.saturating_add(1);
                if self.regex_executions > self.config.max_regex_executions {
                    return Err(PatternMatchError::LimitExceeded {
                        kind: PatternMatchLimit::RegexExecutions,
                        limit: self.config.max_regex_executions,
                    });
                }
                self.regex_evaluated_bytes = self
                    .regex_evaluated_bytes
                    .saturating_add(end.saturating_sub(state.cursor));
                if self.regex_evaluated_bytes > self.config.max_regex_evaluated_bytes {
                    return Err(PatternMatchError::LimitExceeded {
                        kind: PatternMatchLimit::RegexEvaluatedBytes,
                        limit: self.config.max_regex_evaluated_bytes,
                    });
                }
                let Some(subject) = self.input.text().get(state.cursor..end) else {
                    continue;
                };
                let captures = match regex.captures(subject) {
                    Ok(Some(captures)) => captures,
                    Ok(None) => continue,
                    Err(FancyRegexError::RuntimeError(RuntimeError::BacktrackLimitExceeded)) => {
                        return Err(PatternMatchError::LimitExceeded {
                            kind: PatternMatchLimit::RegexBacktracks,
                            limit: self.config.max_regex_backtracks,
                        });
                    }
                    Err(error) => {
                        return Err(PatternMatchError::InvalidRegex {
                            pattern_span,
                            message: error.to_string(),
                        });
                    }
                };
                let groups = (1..captures.len())
                    .map(|index| {
                        captures.get(index).map(|capture| {
                            TextRange::new(
                                state.cursor + capture.start(),
                                state.cursor + capture.end(),
                            )
                        })
                    })
                    .collect();
                values.push(CachedTransition::Regex {
                    range: TextRange::new(state.cursor, end),
                    groups,
                });
            }
            self.transitions.insert(key, values.clone());
            values
        };

        if transitions.is_empty() {
            self.failure.record(
                state.cursor,
                PatternFailureReason::Regex {
                    pattern: pattern.to_owned(),
                },
            );
            return Ok(Vec::new());
        }

        transitions
            .into_iter()
            .map(|transition| {
                let CachedTransition::Regex { range, groups } = transition else {
                    unreachable!("transition keys include the complete pattern and element path");
                };
                let mut next = state.clone();
                next.cursor = range.end;
                next.captures.push(PatternCapture::Regex {
                    capture_index,
                    pattern_span,
                    value: range
                        .slice(self.input.text())
                        .expect("validated regex range")
                        .to_owned(),
                    span: self.input.map_range(range)?,
                    groups: groups
                        .into_iter()
                        .enumerate()
                        .map(|(index, range)| {
                            let value = range
                                .and_then(|range| range.slice(self.input.text()))
                                .map(ToOwned::to_owned);
                            let span =
                                range.map(|range| self.input.map_range(range)).transpose()?;
                            Ok(RegexGroupCapture {
                                index: index + 1,
                                value,
                                span,
                            })
                        })
                        .collect::<Result<Vec<_>, PatternMatchError>>()?,
                });
                Ok(next)
            })
            .collect()
    }

    fn match_type_expression(
        &mut self,
        pattern_span: PatternSpan,
        expression: &PatternTypeExpr,
        state: MatchState,
        path: &[PatternPathSegment],
        tail: &[TailPrefix],
    ) -> Result<Vec<MatchState>, PatternMatchError> {
        let capture_index = self.current_capture_index(pattern_span);
        let boundaries =
            expression_split_boundaries(self.input.text(), state.cursor, self.trim_range.end)
                .into_iter()
                .filter(|boundary| self.boundary_allows_tail(*boundary, tail))
                .collect::<Vec<_>>();
        let anchored_failure_end = boundaries
            .iter()
            .copied()
            .filter_map(|boundary| {
                self.tail_literal_specificity(boundary, tail)
                    .map(|specificity| (boundary, specificity))
            })
            .max_by_key(|(boundary, specificity)| {
                (
                    *specificity,
                    std::cmp::Reverse(boundary.saturating_sub(state.cursor)),
                )
            })
            .map(|(boundary, _)| boundary);
        let failure_end = anchored_failure_end
            .or_else(|| boundaries.iter().copied().find(|end| *end > state.cursor));
        let failure_range = failure_end.map(|end| TextRange::new(state.cursor, end));
        // A selected type element must parse source input. The `-` flag only
        // suppresses defaults for slots omitted by optional/choice structure.
        let potential_range = TextRange::new(
            state.cursor,
            boundaries.iter().copied().max().unwrap_or(state.cursor),
        );
        let outcome = self
            .environment
            .resolve_type(TypeExpressionRequest {
                input: self.input.text(),
                expression,
                pattern_span,
                remaining: TextRange::new(state.cursor, self.trim_range.end),
                candidate_ends: &boundaries,
            })
            .map_err(|message| {
                pattern_environment_error(
                    self.environment,
                    PatternMatchError::TypeResolver {
                        pattern_span,
                        message,
                    },
                )
            })?;
        let resolution_checkpoint = if outcome.resolutions.is_empty() {
            None
        } else {
            self.environment
                .checkpoint_pattern_branch()
                .map_err(|message| {
                    pattern_environment_error(self.environment, PatternMatchError::Hook { message })
                })?
        };
        let cause = outcome.failure;

        let recovery_boundaries = boundaries.clone();
        let legal = boundaries.into_iter().collect::<HashSet<_>>();
        let mut matches = Vec::new();
        for resolution in outcome.resolutions {
            let range = resolution.range;
            if range.start != state.cursor
                || range.is_empty()
                || range.end > self.trim_range.end
                || !range.is_valid_for(self.input.text())
                || !legal.contains(&range.end)
                || resolution
                    .alternative_index
                    .is_some_and(|index| index >= expression.alternatives.len())
            {
                return Err(PatternMatchError::InvalidTypeResolution { range });
            }
            let mut next = state.clone();
            if let Some(checkpoint) = resolution_checkpoint {
                self.environment
                    .restore_pattern_branch(checkpoint)
                    .map_err(|message| {
                        pattern_environment_error(
                            self.environment,
                            PatternMatchError::Hook { message },
                        )
                    })?;
            }
            self.environment
                .select_type_resolution(&resolution)
                .map_err(|message| {
                    pattern_environment_error(self.environment, PatternMatchError::Hook { message })
                })?;
            next.extension_checkpoint =
                self.environment
                    .checkpoint_pattern_branch()
                    .map_err(|message| {
                        pattern_environment_error(
                            self.environment,
                            PatternMatchError::Hook { message },
                        )
                    })?;
            next.cursor = range.end;
            next.captures.push(PatternCapture::TypeExpression {
                capture_index,
                state: TypeCaptureState::Explicit,
                pattern_span,
                expression: expression.clone(),
                value: range
                    .slice(self.input.text())
                    .expect("validated type expression range")
                    .to_owned(),
                span: self.input.map_range(range)?,
                omission: None,
                alternative_index: resolution.alternative_index,
                resolution_id: resolution.resolution_id,
            });
            matches.push(next);
        }

        if let Some(checkpoint) = resolution_checkpoint {
            self.environment
                .restore_pattern_branch(checkpoint)
                .map_err(|message| {
                    pattern_environment_error(self.environment, PatternMatchError::Hook { message })
                })?;
        }

        if matches.is_empty() || cause.is_some() {
            let cause_range = anchored_failure_end
                .map(|end| TextRange::new(state.cursor, end))
                .unwrap_or(potential_range);
            let cause_virtual_range = self.input.map_range(cause_range)?.mapped.virtual_range;
            let cause = cause.filter(|cause| {
                let has_semantic_diagnostics = cause.has_semantic_diagnostics();
                let root_cause = cause.root_cause();
                let root = root_cause.failure.span.mapped.virtual_range;
                let actionable_same_range =
                    root_cause
                        .failure
                        .reasons
                        .iter()
                        .any(|reason| match reason {
                            PatternFailureReason::EventRestricted { .. }
                            | PatternFailureReason::TypeParserUnresolved { .. }
                            | PatternFailureReason::ConversionUnknown { .. }
                            | PatternFailureReason::TypeMismatch { .. } => true,
                            PatternFailureReason::HookRejected { .. } => has_semantic_diagnostics,
                            _ => false,
                        });
                (root != cause_virtual_range || actionable_same_range)
                    && root.start >= cause_virtual_range.start
                    && root.end <= cause_virtual_range.end
            });
            let input_range = if cause.is_some() {
                potential_range
            } else {
                failure_range.unwrap_or_else(|| TextRange::empty(state.cursor))
            };
            let frame = self.failure_frame(
                path,
                Some(pattern_span),
                input_range,
                FailureFrameRole::TypeExpressionCapture,
            )?;
            let reason = PatternFailureReason::TypeExpression {
                expected: expression
                    .alternatives
                    .iter()
                    .map(|alternative| alternative.name.clone())
                    .collect(),
            };
            self.failure.record_detailed(
                state.cursor,
                failure_range,
                reason.clone(),
                frame.clone(),
                cause.clone(),
            );
            if matches.is_empty() && self.config.recover_type_expression_failures {
                let failure_span = self
                    .input
                    .map_range(failure_range.unwrap_or_else(|| TextRange::empty(state.cursor)))?;
                let trace = FailureTrace {
                    failure: PatternFailure {
                        span: failure_span,
                        reasons: vec![reason],
                    },
                    frame,
                    cause: cause.map(Box::new),
                    semantic_diagnostics: Vec::new(),
                };
                for end in recovery_boundaries {
                    if end <= state.cursor {
                        continue;
                    }
                    let range = TextRange::new(state.cursor, end);
                    let mut next = state.clone();
                    next.cursor = end;
                    next.captures.push(PatternCapture::TypeExpression {
                        capture_index,
                        state: TypeCaptureState::Explicit,
                        omission: None,
                        pattern_span,
                        expression: expression.clone(),
                        value: range
                            .slice(self.input.text())
                            .expect("validated recovery range")
                            .to_owned(),
                        span: self.input.map_range(range)?,
                        alternative_index: None,
                        resolution_id: None,
                    });
                    next.recovered_failures.push(trace.clone());
                    matches.push(next);
                }
            }
        }
        Ok(matches)
    }

    fn failure_frame(
        &self,
        path: &[PatternPathSegment],
        pattern_span: Option<PatternSpan>,
        input_range: TextRange,
        role: FailureFrameRole,
    ) -> Result<Option<FailureFrame>, PatternMatchError> {
        let Some(current) = &self.current else {
            return Ok(None);
        };
        let (Some(pattern_index), Some(pattern)) = (current.pattern_index, current.pattern) else {
            return Ok(None);
        };
        Ok(Some(FailureFrame {
            kind: current.candidate.kind,
            definition_id: current.candidate.definition_id.clone(),
            registration_id: current.candidate.registration_id.clone(),
            pattern_index,
            pattern: pattern.source.to_owned(),
            element_path: path.to_vec(),
            pattern_span,
            input_span: self.input.map_range(input_range)?,
            role,
        }))
    }

    fn boundary_allows_tail(&self, boundary: usize, tail: &[TailPrefix]) -> bool {
        tail.is_empty()
            || tail.iter().any(|prefix| {
                if prefix.text.is_empty() {
                    prefix.dynamic || boundary == self.trim_range.end
                } else {
                    self.boundary_matches_tail_prefix(boundary, prefix)
                }
            })
    }

    fn tail_literal_specificity(&self, boundary: usize, tail: &[TailPrefix]) -> Option<usize> {
        tail.iter()
            .filter(|prefix| {
                !prefix.text.trim().is_empty()
                    && self.boundary_matches_tail_prefix(boundary, prefix)
            })
            .map(|prefix| prefix.text.len())
            .max()
    }

    fn boundary_matches_tail_prefix(&self, boundary: usize, prefix: &TailPrefix) -> bool {
        if prefix.text.starts_with(' ')
            && boundary > self.trim_range.start
            && self.input.text().as_bytes().get(boundary - 1) == Some(&b' ')
        {
            return false;
        }
        match_pattern_literal(self.input.text(), self.trim_range, boundary, &prefix.text).is_ok()
    }

    fn regex(
        &mut self,
        pattern: &str,
        pattern_span: PatternSpan,
    ) -> Result<Regex, PatternMatchError> {
        let compiled = self.regexes.entry(pattern.to_owned()).or_insert_with(|| {
            let mut builder = RegexBuilder::new(&format!(r"\A(?:{pattern})\z"));
            builder.backtrack_limit(self.config.max_regex_backtracks);
            builder.build().map_err(|error| error.to_string())
        });
        compiled
            .clone()
            .map_err(|message| PatternMatchError::InvalidRegex {
                pattern_span,
                message,
            })
    }

    fn transition_key(&self, path: &[PatternPathSegment], cursor: usize) -> TransitionKey {
        let pattern_source = self
            .current
            .as_ref()
            .and_then(|current| current.pattern)
            .map_or_else(String::new, |pattern| pattern.source.to_owned());
        TransitionKey {
            pattern_source,
            path: path.to_vec(),
            cursor,
        }
    }

    fn dispatch_hook(
        &mut self,
        scope: PatternHookScope,
        timing: PatternHookTiming,
        element_path: &[PatternPathSegment],
        pattern_span: Option<PatternSpan>,
        input_range: TextRange,
        outcome: PatternHookOutcome,
    ) -> Result<PatternHookControl, PatternMatchError> {
        let current = self
            .current
            .as_ref()
            .expect("hooks only run while matching a candidate");
        self.environment
            .dispatch_hook(PatternHookEvent {
                kind: current.candidate.kind,
                definition_id: &current.candidate.definition_id,
                registration_id: &current.candidate.registration_id,
                pattern_index: current.pattern_index,
                pattern: current.pattern.map(|pattern| pattern.source),
                element_path,
                pattern_span,
                scope,
                timing,
                input_range,
                input_span: self.input.map_range(input_range)?,
                outcome,
            })
            .map_err(|message| {
                pattern_environment_error(self.environment, PatternMatchError::Hook { message })
            })
    }

    fn validate_hook_range(
        &self,
        range: TextRange,
        allowed: TextRange,
    ) -> Result<(), PatternMatchError> {
        if !range.is_valid_for(self.input.text())
            || range.start != allowed.start
            || range.end > allowed.end
        {
            Err(PatternMatchError::InvalidInputRange { range })
        } else {
            Ok(())
        }
    }

    fn visit_state(&mut self) -> Result<(), PatternMatchError> {
        if self.environment.cancellation_requested() {
            return Err(crate::ParseCancelled.into());
        }
        self.states = self.states.saturating_add(1);
        if self.states > self.config.max_states {
            Err(PatternMatchError::LimitExceeded {
                kind: PatternMatchLimit::States,
                limit: self.config.max_states,
            })
        } else {
            Ok(())
        }
    }

    fn add_backtracks(&mut self, amount: usize) -> Result<(), PatternMatchError> {
        self.backtracks = self.backtracks.saturating_add(amount);
        if self.backtracks > self.config.max_backtracks {
            Err(PatternMatchError::LimitExceeded {
                kind: PatternMatchLimit::Backtracks,
                limit: self.config.max_backtracks,
            })
        } else {
            Ok(())
        }
    }
}

fn pattern_contains_regex(elements: &[SpannedPatternElement]) -> bool {
    elements.iter().any(|element| match &element.value {
        PatternElement::Regex(_) => true,
        PatternElement::Group(children) | PatternElement::Option(children) => {
            pattern_contains_regex(children)
        }
        PatternElement::Choice(branches) => {
            branches.iter().any(|branch| pattern_contains_regex(branch))
        }
        PatternElement::Literal(_)
        | PatternElement::TypeExpr(_)
        | PatternElement::ParseTag(_)
        | PatternElement::ParseMark(_)
        | PatternElement::Empty => false,
    })
}

fn pattern_capture_indices(elements: &[SpannedPatternElement]) -> HashMap<PatternSpan, usize> {
    fn collect(
        elements: &[SpannedPatternElement],
        next_index: &mut usize,
        indices: &mut HashMap<PatternSpan, usize>,
    ) {
        for element in elements {
            match &element.value {
                PatternElement::Regex(_) | PatternElement::TypeExpr(_) => {
                    indices.insert(element.span, *next_index);
                    *next_index += 1;
                }
                PatternElement::Group(children) | PatternElement::Option(children) => {
                    collect(children, next_index, indices);
                }
                PatternElement::Choice(branches) => {
                    for branch in branches {
                        collect(branch, next_index, indices);
                    }
                }
                PatternElement::Literal(_)
                | PatternElement::ParseTag(_)
                | PatternElement::ParseMark(_)
                | PatternElement::Empty => {}
            }
        }
    }

    let mut indices = HashMap::new();
    let mut next_index = 0;
    collect(elements, &mut next_index, &mut indices);
    indices
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScopeDecision {
    Continue,
    Matched(TextRange),
    Failed,
}

/// Native Java-style trim boundaries (code points at most U+0020).
/// Editor proofs must preserve other Unicode whitespace inside parser input.
pub fn java_trim_range(input: &str) -> TextRange {
    let start = input
        .char_indices()
        .find_map(|(index, ch)| ((ch as u32) > 0x20).then_some(index))
        .unwrap_or(input.len());
    let end = input
        .char_indices()
        .rev()
        .find_map(|(index, ch)| ((ch as u32) > 0x20).then_some(index + ch.len_utf8()))
        .unwrap_or(start);
    TextRange::new(start, end)
}

/// Native literal and boundary-space matching, shared with bounded editor proofs.
pub fn match_pattern_literal(
    input: &str,
    complete: TextRange,
    mut cursor: usize,
    literal: &str,
) -> Result<usize, usize> {
    for expected in literal.chars() {
        if expected == ' ' {
            if cursor == complete.start || cursor == complete.end {
                continue;
            }
            if input.as_bytes().get(cursor) == Some(&b' ') {
                cursor += 1;
                continue;
            }
            if cursor > complete.start && input.as_bytes().get(cursor - 1) == Some(&b' ') {
                continue;
            }
            return Err(cursor);
        }

        let Some(actual) = input
            .get(cursor..complete.end)
            .and_then(|remaining| remaining.chars().next())
        else {
            return Err(cursor);
        };
        if !char_eq_ignore_case(expected, actual) {
            return Err(cursor);
        }
        cursor += actual.len_utf8();
    }
    Ok(cursor)
}

fn char_eq_ignore_case(left: char, right: char) -> bool {
    left == right || left.to_lowercase().eq(right.to_lowercase())
}

/// Returns legal expression split points in Skript traversal order.
pub fn expression_split_boundaries(input: &str, start: usize, end: usize) -> Vec<usize> {
    if start >= end || input.get(start..end).is_none() {
        return Vec::new();
    }
    let mut boundaries = Vec::new();
    let mut cursor = start;
    while cursor < end {
        let Some(next) = skript_next(input, cursor, end) else {
            break;
        };
        if next <= cursor || next > end {
            break;
        }
        boundaries.push(next);
        cursor = next;
    }
    boundaries
}

fn skript_next(input: &str, start: usize, end: usize) -> Option<usize> {
    let current = input.get(start..end)?.chars().next()?;
    match current {
        '"' => find_quote_end(input, start + current.len_utf8(), end)
            .map(|index| index + '"'.len_utf8()),
        '{' => find_variable_end(input, start + current.len_utf8(), end)
            .map(|index| index + '}'.len_utf8()),
        '(' => find_parenthesis_end(input, start + current.len_utf8(), end)
            .map(|index| index + ')'.len_utf8()),
        _ => Some(start + current.len_utf8()),
    }
}

pub(crate) fn find_quote_end(input: &str, mut cursor: usize, end: usize) -> Option<usize> {
    let mut in_expression = false;
    while cursor < end {
        let ch = input.get(cursor..end)?.chars().next()?;
        if ch == '"' && !in_expression {
            let next = cursor + ch.len_utf8();
            if input.as_bytes().get(next) == Some(&b'"') {
                cursor = next + 1;
                continue;
            }
            return Some(cursor);
        }
        if ch == '%' {
            in_expression = !in_expression;
        }
        cursor += ch.len_utf8();
    }
    None
}

pub(crate) fn find_variable_end(input: &str, mut cursor: usize, end: usize) -> Option<usize> {
    let mut depth = 0usize;
    while cursor < end {
        let ch = input.get(cursor..end)?.chars().next()?;
        match ch {
            '{' => depth = depth.saturating_add(1),
            '}' if depth == 0 => return Some(cursor),
            '}' => depth -= 1,
            _ => {}
        }
        cursor += ch.len_utf8();
    }
    None
}

pub(crate) fn find_parenthesis_end(input: &str, mut cursor: usize, end: usize) -> Option<usize> {
    let mut depth = 0usize;
    while cursor < end {
        let ch = input.get(cursor..end)?.chars().next()?;
        match ch {
            '"' => {
                cursor = find_quote_end(input, cursor + ch.len_utf8(), end)? + ch.len_utf8();
                continue;
            }
            '{' => {
                cursor = find_variable_end(input, cursor + ch.len_utf8(), end)? + '}'.len_utf8();
                continue;
            }
            '(' => depth = depth.saturating_add(1),
            ')' if depth == 0 => return Some(cursor),
            ')' => depth -= 1,
            _ => {}
        }
        cursor += ch.len_utf8();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use syntax_pattern_parser::syntax::{self, PluralRules};

    #[test]
    fn implicit_capture_span_preserves_every_origin_and_expansion() {
        let original = MatchSpan {
            local_range: TextRange::new(0, 5),
            mapped: MappedSpan {
                virtual_range: TextRange::new(10, 15),
                origins: vec![
                    crate::SourceOrigin::replaced(
                        TextRange::new(2, 6),
                        Some(crate::ExpansionId::new(1)),
                    ),
                    crate::SourceOrigin::replaced(
                        TextRange::new(20, 30),
                        Some(crate::ExpansionId::new(2)),
                    ),
                ],
            },
        };
        let anchored = implicit_capture_span(original.clone());
        assert_eq!(anchored.local_range, TextRange::empty(5));
        assert_eq!(anchored.mapped.virtual_range, TextRange::empty(15));
        assert_eq!(anchored.mapped.origins.len(), 2);
        for (origin, previous) in anchored.mapped.origins.iter().zip(original.mapped.origins) {
            assert_eq!(origin.kind, OriginKind::Anchored);
            assert_eq!(
                origin.original_range,
                TextRange::empty(previous.original_range.end)
            );
            assert_eq!(origin.expansion, previous.expansion);
        }
    }

    #[test]
    fn implicit_capture_span_keeps_identity_source_exact() {
        let original = MatchSpan {
            local_range: TextRange::new(0, 5),
            mapped: MappedSpan {
                virtual_range: TextRange::new(10, 15),
                origins: vec![crate::SourceOrigin::exact(TextRange::new(20, 25), None)],
            },
        };

        let implicit = implicit_capture_span(original);

        assert_eq!(implicit.local_range, TextRange::empty(5));
        assert_eq!(implicit.mapped.virtual_range, TextRange::empty(15));
        assert_eq!(
            implicit.mapped.primary_origin(),
            Some(crate::SourceOrigin::exact(TextRange::empty(25), None))
        );
        assert!(!implicit.mapped.is_generated());
    }

    #[test]
    fn tail_prefixes_keep_literals_beside_dynamic_choices() {
        let rules = PluralRules::from_json(include_str!(
            "../../syntax-pattern-parser/tests/data/PluralRules-2.15.4.json"
        ))
        .unwrap();
        let parsed = syntax::parse(
            "[:force] teleport %entities% (to|%direction%) %location% [[while] retaining %-teleportflags%]",
            &rules,
        )
        .unwrap();
        let type_index = parsed
            .elements
            .iter()
            .position(|element| matches!(element.value, PatternElement::TypeExpr(_)))
            .unwrap();
        let prefixes = sequence_tail_prefixes(
            &parsed.elements[type_index + 1..],
            &[TailPrefix {
                text: String::new(),
                dynamic: false,
            }],
        );

        assert!(
            prefixes.iter().any(|prefix| prefix.text == " to "),
            "{prefixes:#?}"
        );
    }
}
