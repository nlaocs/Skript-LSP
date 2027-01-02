//! A narrow effect hook that stages a document write before missing its deadline.
use sdk::bindings::exports::nlaocs::skript_parser_addon::{
    addon, ast_macro, hooks, semantic_transfer, text_macro, tree_macro,
};
use sdk::bindings::nlaocs::skript_parser_addon::{catalog_data, state_store};
use sdk::wit::*;
use sdk::{Addon, Bindings, CapabilityRequirement, syntax_handler};

const MISS_DEADLINE: bool = true;
const CHECK_OPERAND: bool = false;

struct Change;

fn invalid(message: &str) -> AddonError {
    AddonError {
        kind: AddonErrorKind::InvalidPayload,
        message: message.into(),
        diagnostics: vec![],
    }
}

impl Addon for Change {
    const ID: &'static str = "example.deadline";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    fn capabilities() -> Vec<CapabilityRequirement> {
        vec![
            CapabilityRequirement::required(sdk::CAPABILITY_EFFECT_PARSER, 1),
            CapabilityRequirement::required(sdk::CAPABILITY_STATE_STORE, 1),
            CapabilityRequirement::required(sdk::CAPABILITY_CATALOG_DATA, 7),
        ]
    }

    fn register(bindings: &mut Bindings) {
        let mut handler = syntax_handler(
            "add",
            SyntaxKind::Effect,
            RegisteredSyntaxHandlerTarget::ClassSuffix(".EffChange".into()),
        );
        handler.pattern_indices.push(0);
        bindings.bind(handler, add);
        bindings.require("add");
    }
}

fn add(input: HookInvocation) -> Result<HookOutput, AddonError> {
    if CHECK_OPERAND {
        return sdk::analysis::run(
            input,
            |start| {
                let HookPayload::Effect(effect) = &start.input().payload else {
                    return Err(invalid("missing effect"));
                };
                let Some(EffectCapture::Expression(value)) = effect
                    .candidate
                    .as_ref()
                    .and_then(|candidate| candidate.captures.first())
                else {
                    return Err(invalid("missing operand"));
                };
                Ok(start.query("host.expression", &value.value, value.span.clone(), vec![]))
            },
            &[|resume| {
                if resume.child().status != ParseResultStatus::Success {
                    return Err(invalid("missing child result"));
                }
                observe(resume.input()).map(sdk::analysis::Step::finish)
            }],
        );
    }
    observe(&input)
}

fn observe(input: &HookInvocation) -> Result<HookOutput, AddonError> {
    let HookPayload::Effect(effect) = &input.payload else {
        return Err(invalid("expected an effect"));
    };
    let candidate = effect
        .candidate
        .as_ref()
        .ok_or_else(|| invalid("missing effect"))?;
    if input.context.subscription_id != "add" || candidate.pattern_index != 0 {
        return Err(invalid("unexpected dispatch"));
    }
    state_store::put(
        StateScope::Document,
        StateNamespaceVisibility::Private,
        "changes",
        "visited",
        &StateValue {
            schema_id: "example.change".into(),
            encoding: StateEncoding::Json,
            bytes: b"true".to_vec(),
        },
    )
    .map_err(|e| invalid(&e.message))?;
    if MISS_DEADLINE {
        // Spend the call budget in catalog lookups rather than exhausting guest
        // fuel with a busy loop. Only the selected effect reaches this point.
        loop {
            let _ = catalog_data::type_for_user_input("unregistered fixture input");
        }
    }
    Ok(HookOutput {
        decision: HookDecision::ContinueProcessing,
        replacement: None,
        effects: HookEffects {
            diagnostics: vec![Diagnostic {
                code: "example.add".into(),
                message: "observed add".into(),
                severity: DiagnosticSeverity::Information,
                span: effect.span.clone(),
                related: vec![],
            }],
            context_updates: vec![],
            parse_requests: vec![],
            parse_results: vec![],
        },
    })
}

// Keep the SDK dispatch table while declaring a private state namespace.
struct Guest;

impl addon::Guest for Guest {
    fn manifest() -> ComponentManifest {
        let mut manifest = <Change as addon::Guest>::manifest();
        manifest.state_namespaces.push(StateNamespaceDeclaration {
            name: "changes".into(),
            visibility: StateNamespaceVisibility::Private,
            schema_id: "example.change".into(),
            schema_version: 1,
            readers: vec![],
            writers: vec![],
        });
        manifest
    }

    fn initialize(profile: HostProfile) -> Result<(), CompatibilityError> {
        <Change as addon::Guest>::initialize(profile)
    }

    fn prepare_source_step(
        _: SourcePreparationContext,
    ) -> Result<SourcePreparationStatus, AddonError> {
        Err(invalid("unexpected source preparation"))
    }
}

impl hooks::Guest for Guest {
    fn invoke(input: HookInvocation) -> Result<HookOutput, AddonError> {
        <Change as hooks::Guest>::invoke(input)
    }
}

impl semantic_transfer::Guest for Guest {
    fn evaluate(
        _: semantic_transfer::Request,
    ) -> Result<Option<semantic_transfer::Output>, AddonError> {
        Ok(None)
    }
}

impl ast_macro::Guest for Guest {
    fn expand(_: AstMacroInput) -> Result<AstMacroOutput, AddonError> {
        Err(invalid("unexpected macro"))
    }
}

impl text_macro::Guest for Guest {
    fn expand(_: TextMacroInput) -> Result<TextMacroOutput, AddonError> {
        Err(invalid("unexpected macro"))
    }
}

impl tree_macro::Guest for Guest {
    fn expand(_: TreeMacroInput) -> Result<TreeMacroOutput, AddonError> {
        Err(invalid("unexpected macro"))
    }
}

sdk::export!(Guest);
