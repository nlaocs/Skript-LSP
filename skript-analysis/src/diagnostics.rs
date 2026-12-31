use parser_wasm::{
    DocumentParseResult,
    host::{HookDecision, MappedSpan},
};
use skript_parser::TextRange;

/// A parser problem and its original byte ranges, if available. The full
/// failure traces and provider diagnostics remain available on the parse.
#[derive(Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub message: String,
    pub ranges: Vec<TextRange>,
}

pub(crate) fn collect(result: &DocumentParseResult) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    for diagnostic in &result.raw_tree.diagnostics {
        diagnostics.push(Diagnostic {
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
        diagnostics.push(Diagnostic {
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
    let mut problem = |message: &str, span: Option<&MappedSpan>| {
        diagnostics.push(Diagnostic {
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
        problem(&diagnostic.message, Some(&diagnostic.span));
    }
    for decision in [
        &result.text_macro_decision,
        &result.tree_macro_decision,
        &result.ast_macro_decision,
    ] {
        if let HookDecision::Reject(rejection) = decision {
            if rejection.diagnostics.is_empty() {
                problem(&rejection.reason, None);
            }
            for diagnostic in &rejection.diagnostics {
                problem(&diagnostic.message, Some(&diagnostic.span));
            }
        }
    }
    for failure in &result.component_failures {
        problem(&failure.error.to_string(), failure.affected_span.as_ref());
    }
    for region in &result.fault_regions {
        problem(&region.fault.to_string(), Some(&region.span));
    }
    for region in &result.dependency_unavailable {
        problem("Dependency unavailable", Some(&region.span));
    }
    diagnostics
}
