use parser_wasm::{
    DocumentParseResult,
    host::{HookDecision, MappedSpan},
};
use skript_parser::{
    FailureTrace, RawNodeId, SectionBodyNode, StructureBody, StructureDiagnosticKind,
    StructureDocumentNode, StructureEntry, StructureEntryValue, TextRange,
};
use std::collections::HashMap;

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
    pub stage: DiagnosticStage,
    pub rejected: Vec<Rejection>,
    pub message: String,
    pub ranges: Vec<TextRange>,
}

pub(crate) fn collect(result: &DocumentParseResult) -> Vec<Diagnostic> {
    use DiagnosticStage::*;
    let failures = failures(result);
    let mut diagnostics = Vec::new();
    for diagnostic in &result.raw_tree.diagnostics {
        diagnostics.push(Diagnostic {
            stage: Raw,
            rejected: vec![],
            message: diagnostic.message.clone(),
            ranges: diagnostic
                .span
                .origins
                .iter()
                .map(|origin| origin.original_range)
                .collect(),
        });
    }
    // StructureDocument already aggregates nested trigger and entry failures.
    for diagnostic in &result.syntax.diagnostics {
        let rejected = diagnostic
            .raw_node_id
            .and_then(|id| failures.get(&id))
            .map(|failure| failure.rejections())
            .unwrap_or_default();
        diagnostics.push(Diagnostic {
            stage: Syntax(diagnostic.kind.clone()),
            rejected,
            message: diagnostic.message.clone(),
            ranges: diagnostic
                .span
                .mapped
                .origins
                .iter()
                .map(|origin| origin.original_range)
                .collect(),
        });
    }
    let mut problem = |stage, message: &str, span: Option<&MappedSpan>| {
        diagnostics.push(Diagnostic {
            stage,
            rejected: vec![],
            message: message.into(),
            ranges: span
                .into_iter()
                .flat_map(|span| &span.origins)
                .filter_map(|origin| {
                    Some(TextRange::new(
                        origin.original_range.start.try_into().ok()?,
                        origin.original_range.end.try_into().ok()?,
                    ))
                })
                .collect(),
        })
    };
    for diagnostic in &result.effects.diagnostics {
        problem(Provider, &diagnostic.message, Some(&diagnostic.span));
    }
    for (stage, decision) in [
        (TextMacro, &result.text_macro_decision),
        (TreeMacro, &result.tree_macro_decision),
        (AstMacro, &result.ast_macro_decision),
    ] {
        if let HookDecision::Reject(rejection) = decision {
            if rejection.diagnostics.is_empty() {
                problem(stage.clone(), &rejection.reason, None);
            }
            for diagnostic in &rejection.diagnostics {
                problem(stage.clone(), &diagnostic.message, Some(&diagnostic.span));
            }
        }
    }
    for failure in &result.component_failures {
        problem(
            ComponentFailure,
            &failure.error.to_string(),
            failure.affected_span.as_ref(),
        );
    }
    for region in &result.fault_regions {
        problem(
            ExtensionFault,
            &region.fault.to_string(),
            Some(&region.span),
        );
    }
    for region in &result.dependency_unavailable {
        problem(
            DependencyUnavailable,
            "Dependency unavailable",
            Some(&region.span),
        );
    }
    diagnostics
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
