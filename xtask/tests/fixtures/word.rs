//! Independent public parser used to compare explicit requests and fixed captures.
use sdk::bindings::exports::nlaocs::skript_parser_addon::{
    addon, ast_macro, hooks, semantic_transfer, text_macro, tree_macro,
};
use sdk::bindings::nlaocs::skript_parser_addon::state_store;
use sdk::wit::*;
use std::sync::atomic::{AtomicU64, Ordering};
mod diagnostics;
struct Word;

const RESTART_SAFE: bool = false;
// Only the replay test retains a token. It never participates in resumption.
static SPENT_TOKEN: AtomicU64 = AtomicU64::new(0);

fn invalid(message: &str) -> AddonError {
    AddonError {
        kind: AddonErrorKind::InvalidPayload,
        message: message.into(),
        diagnostics: vec![],
    }
}

impl addon::Guest for Word {
    fn manifest() -> ComponentManifest {
        ComponentManifest {
            component_id: "example.word".into(),
            component_version: env!("CARGO_PKG_VERSION").into(),
            abi: AbiVersion {
                major: sdk::ABI_VERSION.major,
                minor: sdk::ABI_VERSION.minor,
            },
            capabilities: [
                sdk::CAPABILITY_HOOKS,
                sdk::CAPABILITY_ADDITIONAL_PARSE,
                sdk::CAPABILITY_STATE_STORE,
            ]
            .into_iter()
            .chain(RESTART_SAFE.then_some(sdk::CAPABILITY_EPOCH_CANCELLATION_RESTART_SAFE))
            .map(|id| CapabilityRequirement {
                id: id.into(),
                minimum_version: 1,
                required: true,
            })
            .collect(),
            state_namespaces: vec![StateNamespaceDeclaration {
                name: "words".into(),
                visibility: StateNamespaceVisibility::Private,
                schema_id: "example.word.mark".into(),
                schema_version: 1,
                readers: vec![],
                writers: vec![],
            }],
            subscriptions: [("word", "fixture.word"), ("relay", "fixture.relay")]
                .into_iter()
                .map(|(id, parser)| HookSubscription {
                    id: id.into(),
                    phase: HookPhase::Parser,
                    priority: 0,
                    target: HookTarget::Parser(parser.into()),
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
                })
                .collect(),
            catalog_annotations: vec![],
            binding_plan: None,
            registered_syntax_handlers: vec![],
            incremental_body_handler_subscriptions: vec![],
            incremental_body_subscriptions: vec![],
            incremental_header_handlers: vec![],
            incremental_local_subscriptions: vec![],
        }
    }
    fn initialize(_: HostProfile) -> Result<(), CompatibilityError> {
        Ok(())
    }
    fn prepare_source_step(
        _: SourcePreparationContext,
    ) -> Result<SourcePreparationStatus, AddonError> {
        Err(invalid("unexpected preparation"))
    }
}

fn related(message: &str, start: u64, end: u64) -> RelatedSpan {
    let range = TextRange { start, end };
    RelatedSpan {
        message: message.into(),
        span: MappedSpan {
            virtual_range: range.clone(),
            origins: vec![SourceOrigin {
                original_range: range,
                kind: OriginKind::Exact,
                expansion: None,
            }],
        },
    }
}

impl hooks::Guest for Word {
    fn invoke(input: HookInvocation) -> Result<HookOutput, AddonError> {
        let HookPayload::Parser(request) = input.payload else {
            return Err(invalid("expected a parser request"));
        };
        let policy = request
            .options
            .iter()
            .find(|o| o.key == "fixture.policy")
            .ok_or_else(|| invalid("missing policy"))?
            .value
            .as_str();
        let start = if policy == "right" { 10 } else { 6 };
        if input.context.syntax_context != 7
            || !(request.parser_id == "fixture.word"
                || (policy == "indirect" && request.parser_id == "fixture.relay"))
            || !request.expected_types.is_empty()
            || !request.options.iter().any(|o| {
                o.key == "fixture/key" && o.value == "unchanged" && o.owner_component_id.is_none()
            })
            || request.span.virtual_range.start != start
            || request.span.virtual_range.end != start + request.input.len() as u64
            || request.span.origins.len() != 1
            || request.span.origins[0].original_range.start != request.span.virtual_range.start
            || request.span.origins[0].original_range.end != request.span.virtual_range.end
        {
            return Err(invalid("wrong context or request geometry"));
        }
        let mut effects = HookEffects {
            diagnostics: vec![],
            context_updates: vec![],
            parse_requests: vec![],
            parse_results: vec![],
        };
        if policy == "decline" {
            return Ok(HookOutput {
                decision: HookDecision::NotApplicable,
                replacement: None,
                effects,
            });
        }
        let mut result = ParseResult {
            host_token: 0,
            request_id: request.request_id + u64::from(policy == "invalid"),
            parser_id: request.parser_id.clone(),
            status: ParseResultStatus::Failed,
            roots: vec![],
            nodes: vec![],
            diagnostics: vec![],
        };
        if policy == "left" || policy == "both" {
            state_store::put(
                StateScope::Document,
                StateNamespaceVisibility::Private,
                "words",
                if policy == "left" { "left" } else { "accepted" },
                &StateValue {
                    schema_id: "example.word.mark".into(),
                    encoding: StateEncoding::Json,
                    bytes: b"true".to_vec(),
                },
            )
            .map_err(|e| invalid(&e.message))?;
        }
        if matches!(policy, "cycle" | "indirect") {
            if input.parse_results.is_empty() {
                let mut next = request.clone();
                if policy == "indirect" {
                    next.parser_id = if request.parser_id == "fixture.word" {
                        "fixture.relay"
                    } else {
                        "fixture.word"
                    }
                    .into();
                }
                effects.parse_requests.push(next);
                return Ok(HookOutput {
                    decision: HookDecision::ContinueProcessing,
                    replacement: None,
                    effects,
                });
            }
            let [answer] = input.parse_results.as_slice() else {
                return Err(invalid("expected one recursive answer"));
            };
            if answer.status != ParseResultStatus::Failed
                || answer.host_token == 0
                || !matches!(answer.diagnostics.as_slice(), [d] if d.code == "parser.request-cycle")
            {
                return Err(invalid("missing cycle reason"));
            }
            SPENT_TOKEN.store(answer.host_token, Ordering::Relaxed);
            result.diagnostics = answer.diagnostics.clone();
        } else if request.input == "tok7" || (request.input == "yes" && policy == "left") {
            if policy != "left" {
                state_store::put(
                    StateScope::Parse,
                    StateNamespaceVisibility::Private,
                    "words",
                    "visited",
                    &StateValue {
                        schema_id: "example.word.mark".into(),
                        encoding: StateEncoding::Json,
                        bytes: b"true".to_vec(),
                    },
                )
                .map_err(|e| invalid(&e.message))?;
                if RESTART_SAFE && input.context.document_revision == 1 {
                    loop {
                        core::hint::spin_loop();
                    }
                }
            }
            if policy == "trap" {
                panic!("word fault after a staged write");
            }
            if policy == "replay" {
                result.host_token = SPENT_TOKEN.swap(0, Ordering::Relaxed);
                if result.host_token == 0 {
                    return Err(invalid("replay needs a previous recursive request"));
                }
            }
            result.status = ParseResultStatus::Success;
            result.roots.push(0);
            result.nodes.push(ParseResultNode {
                node_id: 0,
                parser_id: request.parser_id.clone(),
                kind: "word".into(),
                status: ParseResultStatus::Success,
                text: request.input.clone(),
                span: request.span.clone(),
                expected_types: vec![],
                children: vec![],
                function: None,
                attachments: vec![],
                diagnostics: vec![],
                metadata: vec![],
                summary: Some(ParseSummary {
                    kind: "word".into(),
                    definition_id: None,
                    registration_id: None,
                    element_class: None,
                    pattern_index: None,
                    return_type: Some("java.lang.String".into()),
                    possible_return_types: vec!["java.lang.String".into()],
                    possible_return_types_state: ExpressionPossibleReturnTypesState::Complete,
                    multiplicity: Some(DynamicMultiplicity::Single),
                    default_expression: None,
                    public_data: vec![ExpressionPublicData {
                        schema_id: "example.word".into(),
                        schema_version: 1,
                        json: r#"{"token":7}"#.into(),
                    }],
                    metadata: vec![],
                }),
            });
            if policy == "right" {
                result.diagnostics.push(Diagnostic {
                    code: "word.right".into(),
                    message: "check right operand".into(),
                    severity: DiagnosticSeverity::Warning,
                    span: request.span.clone(),
                    related: vec![],
                });
            }
            if matches!(policy, "both" | "replay") {
                result.diagnostics.push(Diagnostic {
                    code: "word.notice".into(),
                    message: "check the token".into(),
                    severity: DiagnosticSeverity::Warning,
                    span: request.span.clone(),
                    related: vec![related("last", 9, 10), related("first", 6, 7)],
                });
            }
            let root = &mut result.nodes[0];
            if matches!(policy, "info" | "both" | "replay") {
                root.diagnostics.push(Diagnostic {
                    code: "word.info".into(),
                    message: "token recognized".into(),
                    severity: DiagnosticSeverity::Information,
                    span: request.span.clone(),
                    related: vec![related("digit", 9, 10)],
                });
            }
            if matches!(policy, "hint" | "both" | "replay") {
                root.diagnostics.push(Diagnostic {
                    code: "word.hint".into(),
                    message: "inspect the prefix".into(),
                    severity: DiagnosticSeverity::Hint,
                    span: request.span.clone(),
                    related: vec![related("prefix", 6, 9)],
                });
            }
        } else {
            let (severity, related) = match policy {
                "error" => (DiagnosticSeverity::Error, vec![related("start", 6, 7)]),
                "warning" => (DiagnosticSeverity::Warning, vec![related("last", 8, 9)]),
                _ => (DiagnosticSeverity::Error, vec![]),
            };
            result.diagnostics.push(Diagnostic {
                code: "word.mismatch".into(),
                message: "expected a known word".into(),
                severity,
                span: request.span.clone(),
                related,
            });
        }
        let expected = match policy {
            "error" => Some(r#""word.mismatch" "expected a known word" Error 6..9[Exact 6..9 None] => "start" 6..7[Exact 6..7 None]"#.to_owned()),
            "warning" => Some(r#""word.mismatch" "expected a known word" Warning 6..9[Exact 6..9 None] => "last" 8..9[Exact 8..9 None]"#.to_owned()),
            "info" => Some(r#""word.info" "token recognized" Information 6..10[Exact 6..10 None] => "digit" 9..10[Exact 9..10 None]"#.to_owned()),
            "hint" => Some(r#""word.hint" "inspect the prefix" Hint 6..10[Exact 6..10 None] => "prefix" 6..9[Exact 6..9 None]"#.to_owned()),
            "both" | "replay" => Some(diagnostics::combined()),
            _ => None,
        };
        if let Some(expected) = expected {
            let mut sent = result.diagnostics.clone();
            if let Some(root) = result.nodes.first() {
                sent.extend_from_slice(&root.diagnostics);
            }
            if diagnostics::encode(&sent) != expected {
                return Err(invalid("unexpected provider diagnostics"));
            }
        }
        effects.parse_results.push(result);
        Ok(HookOutput {
            decision: HookDecision::Handled,
            replacement: Some(HookPayload::Parser(request)),
            effects,
        })
    }
}
impl semantic_transfer::Guest for Word {
    fn evaluate(
        _: semantic_transfer::Request,
    ) -> Result<Option<semantic_transfer::Output>, AddonError> {
        Ok(None)
    }
}
impl ast_macro::Guest for Word {
    fn expand(_: AstMacroInput) -> Result<AstMacroOutput, AddonError> {
        Err(invalid("unexpected macro"))
    }
}
impl text_macro::Guest for Word {
    fn expand(_: TextMacroInput) -> Result<TextMacroOutput, AddonError> {
        Err(invalid("unexpected macro"))
    }
}
impl tree_macro::Guest for Word {
    fn expand(_: TreeMacroInput) -> Result<TreeMacroOutput, AddonError> {
        Err(invalid("unexpected macro"))
    }
}
sdk::export!(Word);
