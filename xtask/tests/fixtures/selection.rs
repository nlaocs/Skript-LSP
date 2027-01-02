//! Build separate effect and parser components. Only the parser owns the flag.
use sdk::analysis::{self, Step};
use sdk::bindings::exports::nlaocs::skript_parser_addon::{
    addon, ast_macro, hooks, semantic_transfer, text_macro, tree_macro,
};
use sdk::bindings::nlaocs::skript_parser_addon::state_store;
use sdk::wit::*;
use sdk::{Addon, Bindings, CapabilityRequirement, syntax_handler};

const PROVIDER: bool = false;
const PRIVATE: StateNamespaceVisibility = StateNamespaceVisibility::Private;
const PARSER: &str = "example.flag";

fn invalid(message: &str) -> AddonError {
    AddonError {
        kind: AddonErrorKind::InvalidPayload,
        message: message.into(),
        diagnostics: vec![],
    }
}

fn put(scope: StateScope, key: &str, value: u8) -> Result<(), AddonError> {
    state_store::put(
        scope,
        PRIVATE,
        "flags",
        key,
        &StateValue {
            schema_id: "example.bit".into(),
            encoding: StateEncoding::Raw,
            bytes: vec![value],
        },
    )
    .map_err(|e| invalid(&e.message))
}

fn output() -> HookOutput {
    HookOutput {
        decision: HookDecision::Handled,
        replacement: None,
        effects: HookEffects {
            diagnostics: vec![],
            context_updates: vec![],
            parse_requests: vec![],
            parse_results: vec![],
        },
    }
}

fn parse(request: ParseRequest) -> Result<HookOutput, AddonError> {
    let kind = match request.input.as_str() {
        // Both readers ask the same question. Only the parent decides whether
        // to decline. A child write makes the fate of its answer observable.
        "1" | "2" => {
            let value = state_store::get(StateScope::Project, PRIVATE, "flags", "key")
                .map_err(|e| invalid(&e.message))?;
            put(StateScope::Document, "child", 9)?;
            match value {
                None => "absent",
                Some(v) if v.bytes == [1] => "present",
                _ => return Err(invalid("unexpected flag")),
            }
        }
        "3" => {
            put(StateScope::Project, "key", 1)?;
            "updated"
        }
        "4" => {
            put(StateScope::Document, "key", 1)?;
            "local"
        }
        "5" => "unchanged",
        _ => return Err(invalid("unexpected operand")),
    };
    let mut reply = output();
    reply.effects.parse_results.push(ParseResult {
        host_token: 0,
        request_id: request.request_id,
        parser_id: request.parser_id.clone(),
        status: ParseResultStatus::Success,
        roots: vec![0],
        nodes: vec![ParseResultNode {
            node_id: 0,
            parser_id: request.parser_id.clone(),
            kind: kind.into(),
            status: ParseResultStatus::Success,
            text: request.input.clone(),
            span: request.span.clone(),
            expected_types: vec![],
            children: vec![],
            function: None,
            attachments: vec![],
            diagnostics: vec![],
            metadata: vec![],
            summary: None,
        }],
        diagnostics: vec![],
    });
    reply.replacement = Some(HookPayload::Parser(request));
    Ok(reply)
}

fn report(kind: &str, span: MappedSpan) -> HookOutput {
    let mut reply = output();
    reply.decision = HookDecision::ContinueProcessing;
    reply.effects.diagnostics.push(Diagnostic {
        code: format!("selection.{kind}"),
        message: kind.into(),
        severity: DiagnosticSeverity::Information,
        span,
        related: vec![],
    });
    reply
}

fn choose(input: HookInvocation) -> Result<HookOutput, AddonError> {
    analysis::run(
        input,
        |start| {
            let HookPayload::Effect(effect) = &start.input().payload else {
                return Err(invalid("expected effect"));
            };
            let Some(EffectCapture::Expression(value)) =
                effect.candidate.as_ref().and_then(|c| c.captures.first())
            else {
                return Err(invalid("missing operand"));
            };
            Ok(start.query(PARSER, &value.value, value.span.clone(), vec![]))
        },
        &[|resume| {
            let child = resume.child();
            let [node] = child.nodes.as_slice() else {
                return Err(invalid("missing child"));
            };
            if child.status != ParseResultStatus::Success || child.roots != [node.node_id] {
                return Err(invalid("expected successful child"));
            }
            let mut reply = report(&node.kind, node.span.clone());
            match (node.text.as_str(), node.kind.as_str()) {
                ("1", "absent") => {
                    put(StateScope::Document, "declined", 9)?;
                    reply.decision = HookDecision::NotApplicable;
                }
                ("2", "absent") => put(StateScope::Document, "decision", 0)?,
                ("1" | "2", "present") => {
                    put(StateScope::Parse, "selected", 1)?;
                    put(StateScope::Document, "decision", 1)?;
                }
                ("3", "updated") | ("4", "local") | ("5", "unchanged") => {}
                _ => return Err(invalid("unexpected parser decision")),
            }
            Ok(Step::finish(reply))
        }],
    )
}

fn fallback(input: HookInvocation) -> Result<HookOutput, AddonError> {
    let HookPayload::Effect(effect) = input.payload else {
        return Err(invalid("expected fallback effect"));
    };
    let first = effect.candidate.as_ref().and_then(|c| c.captures.first());
    if !matches!(first, Some(EffectCapture::Expression(v)) if v.value == "1")
        || state_store::get(StateScope::Parse, PRIVATE, "flags", "selected")
            .map_err(|e| invalid(&e.message))?
            .is_some()
    {
        let mut skip = output();
        skip.decision = HookDecision::NotApplicable;
        return Ok(skip);
    }
    put(StateScope::Document, "decision", 0)?;
    Ok(report("fallback", effect.span))
}

struct Selection;

impl Addon for Selection {
    const ID: &'static str = if PROVIDER {
        "example.flags"
    } else {
        "example.selection"
    };
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    fn capabilities() -> Vec<CapabilityRequirement> {
        [
            sdk::CAPABILITY_HOOKS,
            sdk::CAPABILITY_ADDITIONAL_PARSE,
            sdk::CAPABILITY_STATE_STORE,
            sdk::CAPABILITY_EFFECT_PARSER,
        ]
        .into_iter()
        .map(|id| CapabilityRequirement::required(id, 1))
        .collect()
    }

    fn register(bindings: &mut Bindings) {
        if PROVIDER {
            return;
        }
        for (name, callback) in [("choose", choose as sdk::Handler), ("fallback", fallback)] {
            let mut handler = syntax_handler(
                name,
                SyntaxKind::Effect,
                RegisteredSyntaxHandlerTarget::ClassSuffix(".EffChange".into()),
            );
            handler.pattern_indices.push(0);
            bindings.bind(handler, callback);
            bindings.require(name);
        }
    }
}

struct Guest;

impl addon::Guest for Guest {
    fn manifest() -> ComponentManifest {
        let mut manifest = <Selection as addon::Guest>::manifest();
        manifest.state_namespaces.push(StateNamespaceDeclaration {
            name: "flags".into(),
            visibility: PRIVATE,
            schema_id: "example.bit".into(),
            schema_version: 1,
            readers: vec![],
            writers: vec![],
        });
        if PROVIDER {
            manifest.binding_plan = None;
            manifest.subscriptions.push(HookSubscription {
                id: "flag".into(),
                target: HookTarget::Parser(PARSER.into()),
                phase: HookPhase::Parser,
                priority: 0,
                mode: HookMode::Override,
                capability_id: sdk::CAPABILITY_ADDITIONAL_PARSE.into(),
                selector: HookSelector {
                    pattern_index: None,
                    pattern_source: None,
                    mark: None,
                    tags: vec![],
                    captures: vec![],
                    return_type: None,
                    multiplicity: None,
                    metadata: vec![],
                },
            });
        }
        manifest
    }

    fn initialize(profile: HostProfile) -> Result<(), CompatibilityError> {
        <Selection as addon::Guest>::initialize(profile)
    }

    fn prepare_source_step(
        _: SourcePreparationContext,
    ) -> Result<SourcePreparationStatus, AddonError> {
        Err(invalid("unexpected source preparation"))
    }
}

impl hooks::Guest for Guest {
    fn invoke(input: HookInvocation) -> Result<HookOutput, AddonError> {
        if PROVIDER {
            let HookPayload::Parser(request) = input.payload else {
                return Err(invalid("expected flag request"));
            };
            parse(request)
        } else {
            <Selection as hooks::Guest>::invoke(input)
        }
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
