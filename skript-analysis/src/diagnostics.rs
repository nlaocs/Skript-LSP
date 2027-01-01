use parser_wasm::{DocumentParseResult, host};
use serde_json::json;
use skript_parser::{
    FailureTrace, MappedSpan, RawDiagnosticSeverity, RawNodeId, SectionBodyNode,
    SectionDiagnosticKind, StructureBody, StructureDiagnosticKind, StructureDocumentNode,
    StructureEntry, StructureEntryValue, TextRange,
};
use std::collections::{BTreeSet, HashMap};
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
    Information,
    Hint,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiagnosticStage {
    Raw,
    Syntax(StructureDiagnosticKind),
    Provider,
    TextMacro,
    TreeMacro,
    AstMacro,
    ComponentFailure,
    ExtensionFault,
    DependencyUnavailable,
}

/// The parser may retain a trace without identifying a registration.
/// The frame, causes and mapped input spans stay attached to that trace.
#[derive(Debug, PartialEq, Eq)]
pub struct Rejection {
    pub registration: Option<String>,
    pub pattern_index: Option<usize>,
    pub pattern: Option<String>,
    pub trace: FailureTrace,
}

impl Rejection {
    fn from_trace(trace: &FailureTrace) -> Self {
        let frame = trace.frame.as_ref();
        Self {
            registration: frame.map(|f| f.registration_id.clone()),
            pattern_index: frame.map(|f| f.pattern_index),
            pattern: frame.map(|f| f.pattern.clone()),
            trace: trace.clone(),
        }
    }
}

impl crate::Analysis {
    /// Session-level gaps reported by the caller. Never assign these to a
    /// failed syntax candidate without evidence of a causal link.
    pub fn acquisition_gaps(&self) -> impl Iterator<Item = &crate::Acquisition> {
        self.environment().acquisitions.iter().filter(|a| {
            matches!(
                a.status,
                crate::AcquisitionStatus::Failed | crate::AcquisitionStatus::Partial(_)
            )
        })
    }
}

/// A parser problem and its original byte ranges, if available. The full
/// failure traces and provider diagnostics remain available on the parse.
#[derive(Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub code: String,
    pub severity: Severity,
    pub related: Vec<(String, TextRange)>,
    pub data: Option<serde_json::Value>,
    pub stage: DiagnosticStage,
    pub rejected: Vec<Rejection>,
    pub message: String,
    pub ranges: Vec<TextRange>,
}

enum Failure<'a> {
    Trace(&'a FailureTrace),
    Effect(&'a skript_parser::UnknownEffectNode),
}

impl Failure<'_> {
    fn rejections(&self) -> Vec<Rejection> {
        match self {
            Self::Trace(trace) => vec![Rejection::from_trace(trace)],
            Self::Effect(effect) => {
                let mut rejected = Vec::new();
                for candidate in &effect.failures.candidates {
                    let matched = &candidate.matched;
                    for trace in std::iter::once(&matched.trace).chain(&matched.related) {
                        rejected.push(Rejection {
                            registration: Some(matched.registration_id.clone()),
                            pattern_index: matched.pattern_index,
                            pattern: matched.pattern.clone(),
                            trace: trace.clone(),
                        });
                    }
                }
                if rejected.is_empty()
                    && let Some(trace) = &effect.failures.fallback
                {
                    rejected.push(Rejection::from_trace(trace));
                }
                rejected
            }
        }
    }
}

/// Join by the parser's raw node identity. Nearby or equal text is insufficient.
fn failures(result: &DocumentParseResult) -> HashMap<RawNodeId, Failure<'_>> {
    let mut out = HashMap::new();
    for root in &result.syntax.roots {
        let StructureDocumentNode::Structure(matches) = root else {
            continue;
        };
        if let Some(unknown) = &matches.unknown
            && let Some(trace) = &unknown.failure
        {
            out.insert(unknown.raw_node_id, Failure::Trace(trace));
        }
        // A rejected structure can still contribute body diagnostics.
        // Its retained candidate is never a source of accepted occurrences.
        if let Some(candidate) = matches
            .selected
            .as_ref()
            .or_else(|| matches.unknown.as_ref()?.partial.as_deref())
        {
            match &candidate.body {
                StructureBody::Trigger(nodes) => body(nodes, &mut out),
                StructureBody::Entries(items) => entries(items, &mut out),
                _ => {}
            }
        }
    }
    out
}

fn entries<'a>(items: &'a [StructureEntry], out: &mut HashMap<RawNodeId, Failure<'a>>) {
    for item in items {
        match &item.value {
            StructureEntryValue::Trigger(nodes) => body(nodes, out),
            StructureEntryValue::Container(children) => entries(children, out),
            _ => {}
        }
    }
}

fn body<'a>(nodes: &'a [SectionBodyNode], out: &mut HashMap<RawNodeId, Failure<'a>>) {
    for node in nodes {
        match node {
            SectionBodyNode::Condition {
                raw_node_id,
                matches,
            } => {
                if let Some(trace) = matches.unknown.as_ref().and_then(|u| u.failure.as_ref()) {
                    out.insert(*raw_node_id, Failure::Trace(trace));
                }
            }
            SectionBodyNode::Effect(matches) => {
                if let Some(unknown) = &matches.unknown {
                    out.insert(unknown.raw_node_id, Failure::Effect(unknown));
                }
            }
            SectionBodyNode::Section(matches) => {
                if let Some(selected) = &matches.selected {
                    body(&selected.body, out);
                } else if let Some(unknown) = &matches.unknown {
                    if let Some(trace) = &unknown.failure {
                        out.insert(unknown.raw_node_id, Failure::Trace(trace));
                    }
                    body(&unknown.body, out);
                }
            }
            _ => {}
        }
    }
}

struct Collector<'a> {
    stage: DiagnosticStage,
    node: Option<RawNodeId>,
    failures: HashMap<RawNodeId, Failure<'a>>,
    statements: HashMap<RawNodeId, Vec<TextRange>>,
    source: &'a str,

    diagnostics: Vec<Diagnostic>,
    unclaimed: Vec<(Option<RawNodeId>, usize)>,
    explained_body_nodes: BTreeSet<RawNodeId>,
}
impl<'a> Collector<'a> {
    fn new(source: &'a str) -> Self {
        Self {
            stage: DiagnosticStage::Raw,
            node: None,
            failures: HashMap::new(),
            statements: HashMap::new(),
            source,

            diagnostics: Vec::new(),
            unclaimed: Vec::new(),
            explained_body_nodes: BTreeSet::new(),
        }
    }
    fn finish(self) -> Vec<Diagnostic> {
        let mut diagnostics = Vec::new();
        let redundant = self
            .unclaimed
            .into_iter()
            .filter(|(node, _)| node.is_some_and(|node| self.explained_body_nodes.contains(&node)))
            .map(|(_, index)| index)
            .collect::<BTreeSet<_>>();
        for (index, diagnostic) in self.diagnostics.into_iter().enumerate() {
            if !redundant.contains(&index) && !diagnostics.contains(&diagnostic) {
                diagnostics.push(diagnostic);
            }
        }
        diagnostics
    }
    fn hook(&mut self, diagnostic: &host::Diagnostic) -> Result<(), String> {
        let related = diagnostic
            .related
            .iter()
            .map(|related| Ok((related.message.clone(), wit_origins(&related.span)?)))
            .collect::<Result<_, String>>()?;
        self.add(
            &diagnostic.code,
            &diagnostic.message,
            match diagnostic.severity {
                host::DiagnosticSeverity::Error => Severity::Error,
                host::DiagnosticSeverity::Warning => Severity::Warning,
                host::DiagnosticSeverity::Information => Severity::Information,
                host::DiagnosticSeverity::Hint => Severity::Hint,
            },
            wit_origins(&diagnostic.span)?,
            related,
        )
    }
    fn macro_decision(&mut self, stage: &str, decision: &host::HookDecision) -> Result<(), String> {
        if let host::HookDecision::Reject(rejection) = decision {
            if !rejection
                .diagnostics
                .iter()
                .any(|d| matches!(d.severity, host::DiagnosticSeverity::Error))
            {
                self.add(
                    "parser.macro-rejected",
                    &format!("{stage} macro rejected the document: {}", rejection.reason),
                    Severity::Error,
                    vec![TextRange::new(0, self.source.len())],
                    Vec::new(),
                )?;
            }
            for diagnostic in &rejection.diagnostics {
                self.hook(diagnostic)?;
            }
        }
        Ok(())
    }
    fn body_trace(
        &mut self,
        node: RawNodeId,
        trace: &skript_parser::FailureTrace,
    ) -> Result<(), String> {
        // Causal ownership survives macro mapping and narrower capture ranges.
        // A root/header failure or an unrelated overlapping diagnostic cannot
        // explain this child just because it has the same original position.
        self.node = Some(node);
        self.stage = DiagnosticStage::Syntax(StructureDiagnosticKind::Unclaimed);
        if self.trace(trace)? {
            self.explained_body_nodes.insert(node);
        }
        Ok(())
    }
    fn trace(&mut self, trace: &skript_parser::FailureTrace) -> Result<bool, String> {
        let semantic = trace.semantic_diagnostics();
        let explained;
        if !semantic.is_empty() {
            explained = semantic.iter().any(|diagnostic| {
                diagnostic.severity == skript_parser::SemanticDiagnosticSeverity::Error
            });
            for diagnostic in semantic {
                let severity = match diagnostic.severity {
                    skript_parser::SemanticDiagnosticSeverity::Error => Severity::Error,
                    skript_parser::SemanticDiagnosticSeverity::Warning => Severity::Warning,
                    skript_parser::SemanticDiagnosticSeverity::Information => Severity::Information,
                    skript_parser::SemanticDiagnosticSeverity::Hint => Severity::Hint,
                };
                self.add(
                    &diagnostic.code,
                    &diagnostic.message,
                    severity,
                    native_origins(&diagnostic.span),
                    diagnostic
                        .related
                        .iter()
                        .map(|related| (related.message.clone(), native_origins(&related.span)))
                        .collect(),
                )?;
            }
        } else {
            let mut deepest = trace;
            while let Some(cause) = deepest.cause.as_deref() {
                deepest = cause;
            }
            let reasons = deepest
                .failure
                .reasons
                .iter()
                .map(failure_reason)
                .collect::<Vec<_>>();
            explained = !reasons.is_empty();
            let message = if reasons.is_empty() {
                "No registered syntax accepted this input".to_owned()
            } else {
                reasons.join("; ")
            };
            let types = deepest
                .failure
                .reasons
                .iter()
                .find_map(|reason| match reason {
                    skript_parser::PatternFailureReason::TypeMismatch { expected, actual }
                    | skript_parser::PatternFailureReason::ConversionUnknown {
                        expected,
                        actual,
                        ..
                    } => Some((expected, actual)),
                    _ => None,
                });
            let (code, severity) = match deepest.failure.reasons.as_slice() {
                [skript_parser::PatternFailureReason::ConversionUnknown { .. }] => {
                    ("parser.conversion-unknown", Severity::Warning)
                }
                _ if types.is_some() => ("parser.type-mismatch", Severity::Error),
                _ => ("parser.syntax-incomplete", Severity::Error),
            };
            self.add(
                code,
                &message,
                severity,
                native_origins(&deepest.failure.span.mapped),
                Vec::new(),
            )?;
            if let Some((expected, actual)) = types {
                self.diagnostics
                    .last_mut()
                    .expect("just added diagnostic")
                    .data = Some(json!({
                    "expectedTypes": expected,
                    "actualTypes": actual,
                }));
            }
        }
        Ok(explained)
    }
    fn add(
        &mut self,
        code: &str,
        message: &str,
        severity: Severity,
        origins: Vec<TextRange>,
        related: Vec<(String, Vec<TextRange>)>,
    ) -> Result<(), String> {
        let diagnostic = self.make_diagnostic(code, message, severity, origins, related)?;
        // Equal payloads can have different owners. Deduplicate only after
        // redundant summaries have been removed, so a concrete addon error
        // cannot disappear together with an identical parser summary.
        self.diagnostics.push(diagnostic);
        Ok(())
    }
    fn make_diagnostic(
        &self,
        code: &str,
        message: &str,
        severity: Severity,
        origins: Vec<TextRange>,
        related: Vec<(String, Vec<TextRange>)>,
    ) -> Result<Diagnostic, String> {
        let primary = *origins
            .first()
            .ok_or("diagnostic has no original source origin")?;
        let mut information = origins
            .iter()
            .skip(1)
            .filter(|&&r| r != primary)
            .map(|&r| ("Also originates here".to_owned(), r))
            .collect::<Vec<_>>();
        for (message, ranges) in related {
            information.extend(ranges.into_iter().map(|r| (message.clone(), r)));
        }
        let rejected = self
            .node
            .and_then(|node| self.failures.get(&node))
            .map(Failure::rejections)
            .unwrap_or_default();
        Ok(Diagnostic {
            stage: self.stage.clone(),
            rejected,
            code: code.into(),
            severity,
            // Preserve enclosing statement evidence after a more specific
            // failure takes the place of the generic recovery summary.
            ranges: {
                let mut ranges = origins;
                if let Some(context) = self.node.and_then(|n| self.statements.get(&n)) {
                    for &range in context {
                        if !ranges.contains(&range) {
                            ranges.push(range)
                        }
                    }
                }
                ranges
            },
            related: information,
            message: message.into(),
            data: None,
        })
    }
    fn unclaimed(
        &mut self,
        node: Option<RawNodeId>,
        code: &str,
        message: &str,
        span: &MappedSpan,
    ) -> Result<(), String> {
        let diagnostic = self.make_diagnostic(
            code,
            message,
            Severity::Error,
            native_origins(span),
            Vec::new(),
        )?;
        self.unclaimed.push((node, self.diagnostics.len()));
        self.diagnostics.push(diagnostic);
        Ok(())
    }
    fn structure(&mut self, diagnostic: &skript_parser::StructureDiagnostic) -> Result<(), String> {
        self.node = diagnostic.raw_node_id;
        self.stage = DiagnosticStage::Syntax(diagnostic.kind.clone());
        if diagnostic.kind == StructureDiagnosticKind::Unclaimed {
            return self.unclaimed(
                diagnostic.raw_node_id,
                "parser.structure.unclaimed",
                &diagnostic.message,
                &diagnostic.span.mapped,
            );
        }
        let kind = match diagnostic.kind {
            StructureDiagnosticKind::ExtensionFault => "extension-fault",
            StructureDiagnosticKind::Unclaimed => "unclaimed",
            StructureDiagnosticKind::MultipleClaims => "multiple-claims",
            StructureDiagnosticKind::MissingRequiredEntry => "missing-required-entry",
            StructureDiagnosticKind::DuplicateEntry => "duplicate-entry",
            StructureDiagnosticKind::InvalidEntryValue => "invalid-entry-value",
            StructureDiagnosticKind::UnknownEntryData => "unknown-entry-data",
        };
        self.add(
            &format!("parser.structure.{kind}"),
            &diagnostic.message,
            Severity::Error,
            native_origins(&diagnostic.span.mapped),
            Vec::new(),
        )
    }
    fn body(&mut self, body: &StructureBody) -> Result<(), String> {
        match body {
            StructureBody::Trigger(nodes) => self.section_body(nodes)?,
            StructureBody::Entries(entries) => self.entries(entries)?,
            _ => {}
        }
        Ok(())
    }
    fn entries(&mut self, entries: &[skript_parser::StructureEntry]) -> Result<(), String> {
        for entry in entries {
            match &entry.value {
                StructureEntryValue::Trigger(nodes) => self.section_body(nodes)?,
                StructureEntryValue::Container(entries) => self.entries(entries)?,
                _ => {}
            }
        }
        Ok(())
    }
    fn section_body(&mut self, nodes: &[SectionBodyNode]) -> Result<(), String> {
        for node in nodes {
            if let SectionBodyNode::Condition {
                raw_node_id,
                matches,
            } = node
            {
                if let Some(trace) = matches
                    .unknown
                    .as_ref()
                    .and_then(|unknown| unknown.failure.as_ref())
                {
                    self.body_trace(*raw_node_id, trace)?;
                }
            }
            if let SectionBodyNode::Effect(matches) = node {
                if let Some(unknown) = &matches.unknown {
                    if let Some(primary) = unknown.failures.primary() {
                        self.body_trace(unknown.raw_node_id, &primary.matched.trace)?;
                        for related in &primary.matched.related {
                            self.body_trace(unknown.raw_node_id, related)?;
                        }
                    } else if let Some(fallback) = &unknown.failures.fallback {
                        self.body_trace(unknown.raw_node_id, fallback)?;
                    }
                }
            }
            if let SectionBodyNode::Section(matches) = node {
                if let Some(unknown) = &matches.unknown {
                    if let Some(trace) = &unknown.failure {
                        self.body_trace(unknown.raw_node_id, trace)?;
                    }
                }
                for diagnostic in &matches.diagnostics {
                    self.node = Some(diagnostic.raw_node_id);
                    self.stage = DiagnosticStage::Syntax(match diagnostic.kind {
                        SectionDiagnosticKind::Unclaimed => StructureDiagnosticKind::Unclaimed,
                        SectionDiagnosticKind::ExtensionFault => {
                            StructureDiagnosticKind::ExtensionFault
                        }
                        SectionDiagnosticKind::MultipleClaims => {
                            StructureDiagnosticKind::MultipleClaims
                        }
                    });
                    if diagnostic.kind == SectionDiagnosticKind::Unclaimed {
                        self.unclaimed(
                            Some(diagnostic.raw_node_id),
                            "parser.section.unclaimed",
                            "No registered syntax accepted this statement or section",
                            &diagnostic.span.mapped,
                        )?;
                        continue;
                    }
                    let (kind, message) = match diagnostic.kind {
                        SectionDiagnosticKind::ExtensionFault => (
                            "extension-fault",
                            "Extension execution failed; this region remains unresolved",
                        ),
                        SectionDiagnosticKind::Unclaimed => (
                            "unclaimed",
                            "No registered syntax accepted this statement or section",
                        ),
                        SectionDiagnosticKind::MultipleClaims => (
                            "multiple-claims",
                            "More than one syntax accepted this section",
                        ),
                    };
                    self.add(
                        &format!("parser.section.{kind}"),
                        message,
                        Severity::Error,
                        native_origins(&diagnostic.span.mapped),
                        Vec::new(),
                    )?;
                }
                if let Some(selected) = &matches.selected {
                    self.section_body(&selected.body)?;
                } else if let Some(unknown) = &matches.unknown {
                    self.section_body(&unknown.body)?;
                }
            }
        }
        Ok(())
    }
}

fn failure_reason(reason: &skript_parser::PatternFailureReason) -> String {
    use skript_parser::PatternFailureReason as Reason;
    match reason {
        Reason::Literal { expected } => format!("Expected {expected:?}"),
        Reason::Regex { .. } => "Input does not match the registered text pattern".into(),
        Reason::Expression => "Expected an expression".into(),
        Reason::TypeExpression { expected } => {
            format!("Expected expression type: {}", expected.join(", "))
        }
        Reason::ConversionUnknown {
            expected, actual, ..
        } => format!(
            "Incomplete converter data: cannot verify conversion from {} to {}",
            actual.join(" or "),
            expected.join(" or ")
        ),
        Reason::TypeMismatch { expected, actual } => {
            format!(
                "Expected {}, found {}",
                expected.join(" or "),
                actual.join(" or ")
            )
        }
        Reason::DefaultExpression { reason, .. }
        | Reason::TypeParserUnresolved { reason, .. }
        | Reason::HookRejected { reason } => reason.clone(),
        Reason::EventRestricted { supported, current } => format!(
            "Available in events [{}], current events [{}]",
            supported.join(", "),
            current.join(", ")
        ),
        Reason::TrailingInput => "Unexpected trailing input".into(),
    }
}

fn native_origins(span: &MappedSpan) -> Vec<TextRange> {
    span.origins
        .iter()
        .map(|origin| origin.original_range)
        .collect()
}
fn wit_origins(span: &host::MappedSpan) -> Result<Vec<TextRange>, String> {
    span.origins
        .iter()
        .map(|origin| {
            Ok(TextRange::new(
                usize::try_from(origin.original_range.start)
                    .map_err(|_| "source offset overflow")?,
                usize::try_from(origin.original_range.end).map_err(|_| "source offset overflow")?,
            ))
        })
        .collect()
}

pub fn collect(result: &DocumentParseResult) -> Result<Vec<Diagnostic>, String> {
    let mut collector = Collector::new(result.source.original());
    collector.failures = failures(result);
    for diagnostic in &result.syntax.diagnostics {
        if diagnostic.kind == StructureDiagnosticKind::Unclaimed
            && let Some(node) = diagnostic.raw_node_id
        {
            collector
                .statements
                .insert(node, native_origins(&diagnostic.span.mapped));
        }
    }
    for diagnostic in &result.raw_tree.diagnostics {
        collector.add(
            &format!("parser.raw-tree.{}", diagnostic.code.as_str()),
            &diagnostic.message,
            match diagnostic.severity {
                RawDiagnosticSeverity::Error => Severity::Error,
                RawDiagnosticSeverity::Warning => Severity::Warning,
            },
            native_origins(&diagnostic.span),
            diagnostic
                .related
                .iter()
                .map(|related| (related.message.clone(), native_origins(&related.span)))
                .collect(),
        )?;
    }
    for diagnostic in &result.syntax.diagnostics {
        collector.structure(diagnostic)?;
    }
    for root in &result.syntax.roots {
        if let StructureDocumentNode::Structure(matches) = root {
            if let Some(trace) = matches
                .unknown
                .as_ref()
                .and_then(|unknown| unknown.failure.as_ref())
            {
                collector.node = matches.unknown.as_ref().map(|u| u.raw_node_id);
                collector.stage = DiagnosticStage::Syntax(StructureDiagnosticKind::Unclaimed);
                collector.trace(trace)?;
            }
            for diagnostic in &matches.diagnostics {
                collector.structure(diagnostic)?;
            }
            if let Some(selected) = &matches.selected {
                collector.body(&selected.body)?;
            } else if let Some(partial) = matches
                .unknown
                .as_ref()
                .and_then(|unknown| unknown.partial.as_ref())
            {
                collector.body(&partial.body)?;
            }
        }
    }
    collector.node = None;
    collector.stage = DiagnosticStage::Provider;
    for diagnostic in &result.effects.diagnostics {
        collector.hook(diagnostic)?;
    }
    // Rejection diagnostics belong to the decision, rather than HookEffects.
    // Keep them even though the macro's edits and speculative effects rolled back.
    for (stage, decision) in [
        ("text", &result.text_macro_decision),
        ("tree", &result.tree_macro_decision),
        ("AST", &result.ast_macro_decision),
    ] {
        collector.stage = match stage {
            "text" => DiagnosticStage::TextMacro,
            "tree" => DiagnosticStage::TreeMacro,
            _ => DiagnosticStage::AstMacro,
        };
        collector.macro_decision(stage, decision)?;
    }
    collector.stage = DiagnosticStage::ExtensionFault;
    for region in &result.fault_regions {
        collector.add(
            &region.fault.code,
            &format!("{}; this region remains unresolved", region.fault),
            Severity::Error,
            wit_origins(&region.span)?,
            Vec::new(),
        )?;
    }
    // Even failures without a mapped affected span must remain visible.
    collector.stage = DiagnosticStage::ComponentFailure;
    for failure in &result.component_failures {
        // The host can retain both a component failure and the fault region
        // projected from it. Keep the richer region for that same failure.
        if result.fault_regions.iter().any(|region| {
            let fault = &region.fault;
            if let parser_wasm::HostError::ExtensionFault(inner) = &failure.error {
                return inner == fault
                    && failure.affected_span.as_ref().is_none_or(|span| {
                        wit_origins(span).ok() == wit_origins(&region.span).ok()
                    });
            }
            fault.component_id == failure.component_id
                && fault.subscription_id == failure.subscription_id
                && fault.message == failure.error.to_string()
                && match &failure.affected_span {
                    Some(span) => wit_origins(span).ok() == wit_origins(&region.span).ok(),
                    None => fault.target == "source region",
                }
        }) {
            continue;
        }
        let origins = failure
            .affected_span
            .as_ref()
            .map(wit_origins)
            .transpose()?
            .unwrap_or_else(|| vec![TextRange::empty(0)]);
        collector.add(
            "parser.extension-fault",
            &format!(
                "Extension {}/{} failed: {}",
                failure.component_id, failure.subscription_id, failure.error
            ),
            Severity::Error,
            origins,
            Vec::new(),
        )?;
    }
    let mut diagnostics = collector.finish();
    for region in &result.dependency_unavailable {
        let ranges = wit_origins(&region.span)?;
        diagnostics.retain(|diagnostic| {
            !matches!(
                diagnostic.code.as_str(),
                "parser.structure.unclaimed"
                    | "parser.section.unclaimed"
                    | "parser.syntax-incomplete"
            ) || !ranges.iter().any(|range| {
                range.start <= diagnostic.ranges[0].start && diagnostic.ranges[0].end <= range.end
            })
        });
        for range in ranges {
            diagnostics.push(Diagnostic {
                ranges: vec![range],
                stage: DiagnosticStage::DependencyUnavailable,
                rejected: Vec::new(),
                related: Vec::new(),
                data: None,
                severity: Severity::Information,
                code: match region.kind {
                    parser_wasm::host::DependencyUnavailableKind::FunctionNamespace => {
                        "parser.function-namespace-incomplete"
                    }
                    parser_wasm::host::DependencyUnavailableKind::SourceMacro => {
                        "parser.source-macro-unavailable"
                    }
                }
                .into(),
                message: match region.kind {
                    parser_wasm::host::DependencyUnavailableKind::FunctionNamespace => format!(
                        "Function {} remains unresolved because project discovery is incomplete",
                        region.name
                    ),
                    parser_wasm::host::DependencyUnavailableKind::SourceMacro => {
                        format!("Source macro remains unevaluated: {}", region.name)
                    }
                },
            });
        }
    }
    let status = if result.execution_status == parser_wasm::DocumentExecutionStatus::Partial {
        "partial"
    } else {
        "complete"
    };
    for diagnostic in &mut diagnostics {
        if let Some(serde_json::Value::Object(data)) = &mut diagnostic.data {
            data.insert("executionStatus".into(), json!(status));
        } else {
            diagnostic.data = Some(json!({"executionStatus":status}));
        }
    }
    Ok(diagnostics)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failure(
        source: &str,
        range: TextRange,
        reasons: Vec<skript_parser::PatternFailureReason>,
    ) -> skript_parser::FailureTrace {
        skript_parser::FailureTrace::leaf(skript_parser::PatternFailure {
            span: skript_parser::MatchSpan {
                local_range: range,
                mapped: skript_parser::MappedSource::identity(source)
                    .map_range(range)
                    .unwrap(),
            },
            reasons,
        })
    }

    fn summary(collector: &mut Collector<'_>, node: Option<RawNodeId>, range: TextRange) {
        let span = skript_parser::MappedSource::identity(collector.source)
            .map_range(range)
            .unwrap();
        collector
            .unclaimed(
                node,
                "parser.structure.unclaimed",
                "Unresolved child",
                &span,
            )
            .unwrap();
    }

    #[test]
    fn type_mismatch_diagnostic_preserves_the_bad_expression_and_structured_types() {
        let source = "😀 teleport player to player's name\n";

        let start = source.find("player's").unwrap();
        let range = TextRange::new(start, start + "player's name".len());
        let mut collector = Collector::new(source);
        collector
            .trace(&failure(
                source,
                range,
                vec![skript_parser::PatternFailureReason::TypeMismatch {
                    expected: vec!["org.bukkit.Location".into()],
                    actual: vec!["java.lang.String".into()],
                }],
            ))
            .unwrap();
        let diagnostics = collector.finish();
        assert_eq!(diagnostics.len(), 1);
        let diagnostic = &diagnostics[0];
        assert_eq!(diagnostic.code, "parser.type-mismatch");
        assert_eq!(
            diagnostic.message,
            "Expected org.bukkit.Location, found java.lang.String"
        );
        assert_eq!(diagnostic.ranges[0], range);
        assert_eq!(
            diagnostic.data.as_ref().unwrap().clone(),
            json!({"expectedTypes": ["org.bukkit.Location"], "actualTypes": ["java.lang.String"]})
        );
    }

    #[test]
    fn a_specific_child_error_replaces_its_summary_at_equal_or_different_positions() {
        let source = "on load:\n    broken statement\n";

        for cause_range in [TextRange::new(13, 29), TextRange::new(20, 29)] {
            let mut collector = Collector::new(source);
            summary(
                &mut collector,
                Some(RawNodeId::new(1)),
                TextRange::new(13, 29),
            );
            collector
                .body_trace(
                    RawNodeId::new(1),
                    &failure(
                        source,
                        cause_range,
                        vec![skript_parser::PatternFailureReason::TrailingInput],
                    ),
                )
                .unwrap();
            let diagnostics = collector.finish();
            assert_eq!(diagnostics.len(), 1);
            assert_eq!(diagnostics[0].message, "Unexpected trailing input");
            assert_eq!(diagnostics[0].ranges[0], cause_range);
        }
    }

    #[test]
    fn child_ownership_preserves_overlapping_other_nodes_and_cause_free_siblings() {
        let source = "0123456789\nsecond child\n";

        let mut collector = Collector::new(source);
        for node in [Some(RawNodeId::new(1)), Some(RawNodeId::new(2)), None] {
            summary(&mut collector, node, TextRange::new(0, 10));
        }
        summary(
            &mut collector,
            Some(RawNodeId::new(3)),
            TextRange::new(11, 23),
        );
        collector
            .body_trace(
                RawNodeId::new(1),
                &failure(
                    source,
                    TextRange::new(0, 10),
                    vec![skript_parser::PatternFailureReason::TrailingInput],
                ),
            )
            .unwrap();
        // A root/header trace is intentionally not a body cause.
        collector
            .trace(&failure(
                source,
                TextRange::new(11, 23),
                vec![skript_parser::PatternFailureReason::Expression],
            ))
            .unwrap();
        let diagnostics = collector.finish();
        assert_eq!(
            diagnostics.len(),
            4,
            "the equal-position summaries deduplicate only after each owner's cause is checked"
        );
        assert_eq!(
            diagnostics
                .iter()
                .filter(|diagnostic| diagnostic.message == "Unresolved child")
                .count(),
            2
        );
        assert!(
            diagnostics
                .iter()
                .any(|diagnostic| diagnostic.message == "Expected an expression")
        );
    }

    #[test]
    fn generic_or_warning_only_traces_do_not_erase_the_unresolved_error() {
        let source = "broken";

        for severity in [
            None,
            Some(skript_parser::SemanticDiagnosticSeverity::Warning),
        ] {
            let mut collector = Collector::new(source);
            summary(
                &mut collector,
                Some(RawNodeId::new(1)),
                TextRange::new(0, 6),
            );
            let mut trace = failure(source, TextRange::new(0, 6), Vec::new());
            if let Some(severity) = severity {
                trace
                    .semantic_diagnostics
                    .push(skript_parser::SemanticDiagnostic {
                        code: "fixture.warning".into(),
                        message: "Additional context".into(),
                        severity,
                        span: trace.failure.span.mapped.clone(),
                        related: Vec::new(),
                    });
            }
            collector.body_trace(RawNodeId::new(1), &trace).unwrap();
            let diagnostics = collector.finish();
            assert_eq!(diagnostics.len(), 2);
            assert_eq!(diagnostics[0].message, "Unresolved child");
            assert_eq!(diagnostics[0].severity, Severity::Error);
        }
    }

    #[test]
    fn a_semantic_error_equal_to_a_summary_survives_summary_removal() {
        let source = "broken";

        let mut collector = Collector::new(source);
        summary(
            &mut collector,
            Some(RawNodeId::new(1)),
            TextRange::new(0, 6),
        );
        let mut trace = failure(source, TextRange::new(0, 6), Vec::new());
        trace
            .semantic_diagnostics
            .push(skript_parser::SemanticDiagnostic {
                code: "parser.structure.unclaimed".into(),
                message: "Unresolved child".into(),
                severity: skript_parser::SemanticDiagnosticSeverity::Error,
                span: trace.failure.span.mapped.clone(),
                related: Vec::new(),
            });
        collector.body_trace(RawNodeId::new(1), &trace).unwrap();
        let diagnostics = collector.finish();
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].message, "Unresolved child");
        assert_eq!(diagnostics[0].severity, Severity::Error);
    }

    #[test]
    fn a_macro_rejection_without_diagnostics_keeps_its_reason() {
        let mut collector = Collector::new("日本😀");
        collector
            .macro_decision(
                "AST",
                &host::HookDecision::Reject(host::Rejection {
                    reason: "rejected by the extension".into(),
                    diagnostics: Vec::new(),
                }),
            )
            .unwrap();
        assert_eq!(collector.diagnostics.len(), 1);
        let diagnostic = &collector.diagnostics[0];
        assert_eq!(diagnostic.severity, Severity::Error);
        assert_eq!(diagnostic.ranges[0], TextRange::new(0, "日本😀".len()));
        assert!(diagnostic.message.contains("AST"));
        assert!(diagnostic.message.contains("rejected by the extension"));
    }
}
