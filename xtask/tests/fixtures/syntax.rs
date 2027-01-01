//! Standalone guest for exercising registered callbacks over the component boundary.
use sdk::wit::{
    AddonError, AddonErrorKind, CaptureParserBinding, Diagnostic, DiagnosticSeverity, HookDecision,
    HookEffects, HookInvocation, HookOutput, HookPayload, RegisteredSyntaxHandlerTarget,
    SyntaxKind,
};
use sdk::{Addon, Bindings, CapabilityRequirement, HostProfile, syntax_handler};

struct Example;

const VARIANT: &str = "change";

fn report(input: HookInvocation, key: &str) -> Result<HookOutput, AddonError> {
    let invalid = || AddonError {
        kind: AddonErrorKind::InvalidPayload,
        message: format!("unexpected registration for {key}"),
        diagnostics: vec![],
    };
    let (id, span) = match input.payload {
        HookPayload::RegisteredExpression(expression) => {
            (expression.registration_id, expression.span)
        }
        HookPayload::Effect(effect) => (
            effect.candidate.ok_or_else(invalid)?.registration_id,
            effect.span,
        ),
        _ => return Err(invalid()),
    };
    if input.context.subscription_id != key
        || !sdk::bindings::nlaocs::skript_parser_addon::catalog_data::registered_handler_matches(
            key, &id,
        )
        .unwrap_or(false)
    {
        return Err(invalid());
    }
    Ok(HookOutput {
        decision: HookDecision::ContinueProcessing,
        replacement: None,
        effects: HookEffects {
            diagnostics: vec![Diagnostic {
                code: if VARIANT == "witness" {
                    Example::ID.into()
                } else {
                    format!("example.{key}")
                },
                message: id,
                severity: DiagnosticSeverity::Information,
                span,
                related: vec![],
            }],
            context_updates: vec![],
            parse_results: vec![],
            parse_requests: vec![],
        },
    })
}

fn random(input: HookInvocation) -> Result<HookOutput, AddonError> {
    report(input, "random")
}

impl Addon for Example {
    const ID: &'static str = match VARIANT.as_bytes() {
        b"witness" => "example.witness",
        _ => "example.syntax",
    };
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    fn capabilities() -> Vec<CapabilityRequirement> {
        vec![
            CapabilityRequirement::required(sdk::CAPABILITY_EFFECT_PARSER, 1),
            CapabilityRequirement::required(sdk::CAPABILITY_EXPRESSION_PARSER, 1),
            CapabilityRequirement::required(sdk::CAPABILITY_CATALOG_DATA, 7),
            CapabilityRequirement::optional(sdk::CAPABILITY_COMPLETION_CATALOG_PATTERNS, 1),
            CapabilityRequirement::optional(sdk::CAPABILITY_COMPLETION_CANDIDATE_BINDINGS, 1),
        ]
    }

    fn register(bindings: &mut Bindings) {
        use RegisteredSyntaxHandlerTarget::ClassSuffix;
        let change = syntax_handler(
            "change",
            SyntaxKind::Effect,
            ClassSuffix(".EffChange".into()),
        );
        bindings.bind(change, |input| report(input, "change"));
        if VARIANT == "witness" {
            return;
        }

        let expression = |key, suffix: &str| {
            let mut handler =
                syntax_handler(key, SyntaxKind::Expression, ClassSuffix(suffix.into()));
            handler.capture_parsers.push(CaptureParserBinding {
                capture_index: 0,
                parser_id: "host.expression".into(),
                required: false,
                options: vec![],
            });
            handler
        };
        let number = expression("random", ".ExprRandomNumber");
        bindings.bind(number.clone(), random);
        bindings.bind(expression("vector", ".ExprVectorFromXYZ"), |input| {
            report(input, "vector")
        });
        match VARIANT {
            "pair" => bindings.together(&["change", "random"]),
            "all" => bindings.together(&["change", "random", "vector"]),
            "overlap" => {
                bindings.together(&["change", "random"]);
                bindings.together(&["random", "vector"]);
            }
            "required" => {
                bindings.together(&["change", "random"]);
                bindings.require("change");
            }
            "trap" => bindings.provider("random", "Absent", None),
            "duplicate" => bindings.bind(number, random),
            "conflict" => {
                bindings.bind(number, |input| report(input, "alternate"));
                bindings.together(&["change", "random"]);
            }
            _ => {}
        }
    }

    fn initialize(profile: &HostProfile) -> Result<(), String> {
        if matches!(VARIANT, "refuse" | "trap") {
            if VARIANT == "trap" {
                let ids: Vec<_> = profile
                    .registered_handler_bindings
                    .iter()
                    .map(|binding| binding.handler_id.as_str())
                    .collect();
                if ids != ["change", "vector"] {
                    return Err("unexpected active bindings before trap".into());
                }
                core::arch::wasm32::unreachable()
            }
            assert_eq!(profile.registered_handler_bindings.len(), 3);
            return Err("fixture declined registration".into());
        }
        Ok(())
    }
}

sdk::export!(Example);
