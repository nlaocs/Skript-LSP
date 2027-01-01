//! Independent public parser used to compare explicit requests and fixed captures.
use sdk::bindings::exports::nlaocs::skript_parser_addon::{
    addon, ast_macro, hooks, semantic_transfer, text_macro, tree_macro,
};
use sdk::bindings::nlaocs::skript_parser_addon::state_store;
use sdk::wit::*;
struct Word;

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
            .map(|id| CapabilityRequirement {
                id: id.into(),
                minimum_version: 1,
                required: true,
            })
            .into(),
            state_namespaces: vec![StateNamespaceDeclaration {
                name: "words".into(),
                visibility: StateNamespaceVisibility::Private,
                schema_id: "example.word.mark".into(),
                schema_version: 1,
                readers: vec![],
                writers: vec![],
            }],
            subscriptions: vec![HookSubscription {
                id: "word".into(),
                phase: HookPhase::Parser,
                priority: 0,
                target: HookTarget::Parser("fixture.word".into()),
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
            }],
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

impl hooks::Guest for Word {
    fn invoke(input: HookInvocation) -> Result<HookOutput, AddonError> {
        let HookPayload::Parser(request) = input.payload else {
            return Err(invalid("expected a parser request"));
        };
        if input.context.syntax_context != 7
            || request.parser_id != "fixture.word"
            || !request.expected_types.is_empty()
            || !request.options.iter().any(|o| {
                o.key == "fixture/key" && o.value == "unchanged" && o.owner_component_id.is_none()
            })
            || request.span.virtual_range.start != 6
            || request.span.virtual_range.end != 6 + request.input.len() as u64
            || request.span.origins.len() != 1
            || request.span.origins[0].original_range.start != request.span.virtual_range.start
            || request.span.origins[0].original_range.end != request.span.virtual_range.end
        {
            return Err(invalid("wrong context or request geometry"));
        }
        let policy = request
            .options
            .iter()
            .find(|o| o.key == "fixture.policy")
            .ok_or_else(|| invalid("missing policy"))?
            .value
            .as_str();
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
        if request.input == "tok7" {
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
        } else {
            result.diagnostics.push(Diagnostic {
                code: "word.mismatch".into(),
                message: "expected a known word".into(),
                severity: DiagnosticSeverity::Error,
                span: request.span.clone(),
                related: vec![],
            });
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
