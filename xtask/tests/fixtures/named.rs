// The generator supplies the input type. The callback chooses what to do with it.
use sdk as input_sdk;
use sdk::inputs::Expression;
use sdk::wit::{
    AddonError, AddonErrorKind, Diagnostic, DiagnosticSeverity, DynamicMultiplicity, HookDecision,
    HookEffects, HookInvocation, HookOutput, HookPayload, ParseResultStatus, Rejection,
};
use sdk::{Addon, Bindings, CapabilityRequirement};

include!("change.rs");

struct Example;

impl Addon for Example {
    const ID: &'static str = "example.named";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    fn capabilities() -> Vec<CapabilityRequirement> {
        vec![CapabilityRequirement::required(
            sdk::CAPABILITY_EFFECT_PARSER,
            1,
        )]
    }

    fn register(bindings: &mut Bindings) {
        bindings.bind(Change::handler("change"), report);
    }
}

fn report(input: HookInvocation) -> Result<HookOutput, AddonError> {
    let invalid = || AddonError {
        kind: AddonErrorKind::InvalidPayload,
        message: "expected a change candidate".into(),
        diagnostics: vec![],
    };
    let HookPayload::Effect(effect) = input.payload else {
        return Err(invalid());
    };
    let candidate = effect.candidate.as_ref().ok_or_else(invalid)?;
    let diagnostics = Change::read(candidate).ok().and_then(|change| {
        let mut notes = vec![note(change.action, "changed", change.changed)?];
        if let Some(value) = change.changer {
            notes.push(note(change.action, "changer", value)?);
        }
        Some(notes)
    });
    Ok(HookOutput {
        decision: if diagnostics.is_some() {
            HookDecision::ContinueProcessing
        } else {
            HookDecision::Reject(Rejection {
                reason: "expected complete change expressions".into(),
                diagnostics: vec![],
            })
        },
        replacement: None,
        effects: HookEffects {
            diagnostics: diagnostics.unwrap_or_default(),
            context_updates: vec![],
            parse_requests: vec![],
            parse_results: vec![],
        },
    })
}

fn note(action: &str, role: &str, expression: Expression<'_>) -> Option<Diagnostic> {
    let parsed = expression.parsed;
    if parsed.status != ParseResultStatus::Success {
        return None;
    }
    let summary = parsed.summary.as_ref()?;
    let class = summary.return_type.as_deref().unwrap_or("-");
    let count = match summary.multiplicity {
        Some(DynamicMultiplicity::Single) => "single",
        Some(DynamicMultiplicity::Multiple) => "multiple",
        Some(DynamicMultiplicity::Both) => "both",
        None => "-",
    };
    Some(Diagnostic {
        code: format!("example.named.{role}"),
        message: format!(
            "{action} {} {} {} {class} {count} {}",
            parsed.capture_index, parsed.parser_id, summary.kind, parsed.text
        ),
        span: parsed.span.clone(),
        severity: DiagnosticSeverity::Information,
        related: vec![],
    })
}

sdk::export!(Example);
