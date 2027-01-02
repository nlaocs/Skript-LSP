#![cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]

//! Test Component for dynamic syntax registration and override lifecycles.
//!
//! It intentionally exercises successful updates, invalid registrations, rollback,
//! document prepass behavior, and component unload cleanup through the real WIT ABI.
#![allow(missing_docs)] // `wit_bindgen` generates the exported guest API.

use skript_addon_sdk::bindings::{exports, nlaocs};

use exports::nlaocs::skript_parser_addon::{addon, ast_macro, hooks, text_macro, tree_macro};
use nlaocs::skript_parser_addon::{
    dynamic_syntax_registry,
    types::{
        AbiVersion, AddonError, AddonErrorKind, AstMacroInput, AstMacroOutput,
        CapabilityRequirement, CaptureParserBinding, CompatibilityError, CompatibilityErrorKind,
        ComponentManifest, DynamicSyntaxDefinition, DynamicSyntaxId, DynamicSyntaxOverride,
        DynamicSyntaxOverrideTarget, DynamicSyntaxReference, HookDecision, HookEffects,
        HookInvocation, HookMode, HookOutput, HookPayload, HookPhase, HookSelector,
        HookSubscription, HookTarget, HostProfile, MetadataEntry, RegisteredSyntaxHandler,
        RegisteredSyntaxHandlerTarget, Rejection, SyntaxKind, TextMacroInput, TextMacroOutput,
        TreeMacroInput, TreeMacroOutput,
    },
};
use skript_addon_sdk::{
    ABI_VERSION, AbiVersion as ParserAbiVersion, CAPABILITY_DYNAMIC_SYNTAX,
    CAPABILITY_EFFECT_PARSER, CAPABILITY_HOOKS, Capability as ParserCapability,
    CapabilityRequirement as ParserCapabilityRequirement, validate_compatibility,
};

const COMPONENT_ID: &str = "nlaocs.test.dynamic-syntax";
const PREPASS_SUBSCRIPTION_ID: &str = "dynamic.prepass";
const EFFECT_SUBSCRIPTION_ID: &str = "dynamic.effect";
const SCOPED_EFFECT_HANDLER_ID: &str = "dynamic.scoped-effect";
const DELAY_DEFINITION_ID: &str =
    "effect:skript:751b28432979bd1f00e370ffe6f6c3279e4936b90071eda5ed732d7cda2c0504";

struct DynamicSyntaxAddon;

fn empty_selector() -> HookSelector {
    HookSelector {
        pattern_index: None,
        pattern_source: None,
        mark: None,
        tags: Vec::new(),
        captures: Vec::new(),
        return_type: None,
        multiplicity: None,
        metadata: Vec::new(),
    }
}

impl crate::exports::nlaocs::skript_parser_addon::semantic_transfer::Guest for DynamicSyntaxAddon {
    fn evaluate(
        _: crate::exports::nlaocs::skript_parser_addon::semantic_transfer::Request,
    ) -> Result<
        Option<crate::exports::nlaocs::skript_parser_addon::semantic_transfer::Output>,
        crate::nlaocs::skript_parser_addon::types::AddonError,
    > {
        Ok(None)
    }
}

impl addon::Guest for DynamicSyntaxAddon {
    fn prepare_source_step(
        context: crate::nlaocs::skript_parser_addon::types::SourcePreparationContext,
    ) -> Result<
        crate::nlaocs::skript_parser_addon::types::SourcePreparationStatus,
        crate::nlaocs::skript_parser_addon::types::AddonError,
    > {
        let _ = context;
        Ok(
            crate::nlaocs::skript_parser_addon::types::SourcePreparationStatus::Ready(
                "unused".into(),
            ),
        )
    }

    fn manifest() -> ComponentManifest {
        ComponentManifest {
            incremental_body_handler_subscriptions: Vec::new(),

            incremental_body_subscriptions: Vec::new(),
            incremental_header_handlers: Vec::new(),

            incremental_local_subscriptions: Vec::new(),
            component_id: COMPONENT_ID.to_owned(),
            component_version: env!("CARGO_PKG_VERSION").to_owned(),
            abi: AbiVersion {
                major: ABI_VERSION.major,
                minor: ABI_VERSION.minor,
            },
            capabilities: vec![
                CapabilityRequirement {
                    id: CAPABILITY_HOOKS.to_owned(),
                    minimum_version: 1,
                    required: true,
                },
                CapabilityRequirement {
                    id: CAPABILITY_DYNAMIC_SYNTAX.to_owned(),
                    minimum_version: 1,
                    required: true,
                },
                CapabilityRequirement {
                    id: CAPABILITY_EFFECT_PARSER.to_owned(),
                    minimum_version: 1,
                    required: true,
                },
            ],
            subscriptions: vec![
                HookSubscription {
                    id: PREPASS_SUBSCRIPTION_ID.to_owned(),
                    target: HookTarget::ParseStage,
                    phase: HookPhase::Document,
                    priority: 0,
                    mode: HookMode::Override,
                    capability_id: CAPABILITY_HOOKS.to_owned(),
                    selector: empty_selector(),
                },
                HookSubscription {
                    id: EFFECT_SUBSCRIPTION_ID.to_owned(),
                    target: HookTarget::SyntaxKind(SyntaxKind::Effect),
                    phase: HookPhase::Effect,
                    priority: 0,
                    mode: HookMode::Transform,
                    capability_id: CAPABILITY_EFFECT_PARSER.to_owned(),
                    selector: empty_selector(),
                },
            ],
            binding_plan: None,
            registered_syntax_handlers: vec![RegisteredSyntaxHandler {
                handler_id: SCOPED_EFFECT_HANDLER_ID.to_owned(),
                kind: SyntaxKind::Effect,
                phase: crate::nlaocs::skript_parser_addon::types::HookPhase::Effect,
                targets: vec![RegisteredSyntaxHandlerTarget::DynamicHandler(
                    SCOPED_EFFECT_HANDLER_ID.to_owned(),
                )],
                pattern_indices: Vec::new(),
                pattern_sources: Vec::new(),
                required_tags: Vec::new(),
                forbidden_tags: Vec::new(),
                marks: Vec::new(),
                capture_parsers: vec![CaptureParserBinding {
                    // Nullable `%-string%` is capture 0; `<.+>` remains capture 1.
                    capture_index: 1,
                    parser_id: "host.expression".to_owned(),
                    required: true,
                    options: vec![
                        MetadataEntry {
                            key: "context.value.core.input-source.available".to_owned(),
                            value: "true".to_owned(),
                            owner_component_id: None,
                        },
                        MetadataEntry {
                            key: "context.value.core.input-source.has-indices".to_owned(),
                            value: "true".to_owned(),
                            owner_component_id: None,
                        },
                        MetadataEntry {
                            key: "context.value.core.input-source.value-types".to_owned(),
                            value: "java.lang.Object".to_owned(),
                            owner_component_id: None,
                        },
                    ],
                }],
                context_requirements: Vec::new(),
            }],
            catalog_annotations: Vec::new(),
            state_namespaces: Vec::new(),
        }
    }

    fn initialize(profile: HostProfile) -> Result<(), CompatibilityError> {
        validate_profile(profile)?;
        dynamic_syntax_registry::register(&DynamicSyntaxDefinition {
            local_id: "initial-effect".to_owned(),
            kind: SyntaxKind::Effect,
            patterns: vec!["dummy initialize %string%".to_owned()],
            priority: -20,
            before: Vec::new(),
            after: Vec::new(),
            return_type: None,
            return_multiplicity: None,
            structure_node_type: None,
            structure_body_mode: None,
            entry_validator: None,
            handler: "dynamic.initial-effect".to_owned(),
            metadata: Vec::new(),
        })
        .map_err(dynamic_error)?;
        dynamic_syntax_registry::register(&DynamicSyntaxDefinition {
            local_id: "scoped-effect".to_owned(),
            kind: SyntaxKind::Effect,
            patterns: vec!["dummy scoped [%-string% ]using <.+>".to_owned()],
            priority: -15,
            before: Vec::new(),
            after: Vec::new(),
            return_type: None,
            return_multiplicity: None,
            structure_node_type: None,
            structure_body_mode: None,
            entry_validator: None,
            handler: SCOPED_EFFECT_HANDLER_ID.to_owned(),
            metadata: Vec::new(),
        })
        .map_err(dynamic_error)?;
        dynamic_syntax_registry::register_override(&DynamicSyntaxOverride {
            local_id: "delay-override".to_owned(),
            target: DynamicSyntaxOverrideTarget::DefinitionId(DELAY_DEFINITION_ID.to_owned()),
            priority: -100,
            handler: "dynamic.delay-override".to_owned(),
            metadata: Vec::new(),
        })
        .map_err(dynamic_error)
    }
}

impl hooks::Guest for DynamicSyntaxAddon {
    fn invoke(input: HookInvocation) -> Result<HookOutput, AddonError> {
        if input.context.subscription_id == EFFECT_SUBSCRIPTION_ID {
            if !matches!(input.phase, HookPhase::Effect)
                || !matches!(input.payload, HookPayload::Effect(_))
            {
                return Err(addon_error(
                    AddonErrorKind::UnsupportedHook,
                    "dynamic effect fixture only handles Effect payloads",
                ));
            }
            return Ok(HookOutput {
                decision: HookDecision::ContinueProcessing,
                replacement: None,
                effects: empty_effects(),
            });
        }
        if input.context.subscription_id != PREPASS_SUBSCRIPTION_ID
            || !matches!(input.phase, HookPhase::Document)
        {
            return Err(addon_error(
                AddonErrorKind::UnsupportedHook,
                "dynamic syntax fixture only handles its document prepass subscription",
            ));
        }

        if let HookPayload::Document(document) = &input.payload
            && matches!(document.text.as_str(), "5 keep" | "5 reject" | "5 trap")
        {
            return skript_addon_sdk::analysis::run(input, start_query, &[finish_query]);
        }
        let reject = matches!(
            &input.payload,
            HookPayload::Document(document) if document.text == "reject"
        );
        register_prepass()?;
        Ok(prepass_output(reject))
    }
}

use skript_addon_sdk::analysis::{Resume, Start, Step};
use skript_addon_sdk::wit::{MappedSpan, OriginKind, ParseResultStatus, SourceOrigin, TextRange};

fn start_query(start: Start<'_>) -> Result<Step, AddonError> {
    register_prepass()?;
    let range = TextRange { start: 0, end: 1 };
    let span = MappedSpan {
        virtual_range: range,
        origins: vec![SourceOrigin {
            original_range: range,
            kind: OriginKind::Exact,
            expansion: None,
        }],
    };
    Ok(start.query("host.expression", "5", span, vec![]))
}

fn finish_query(stage: Resume<'_>) -> Result<Step, AddonError> {
    assert_eq!(stage.child().status, ParseResultStatus::Success);
    let HookPayload::Document(document) = &stage.input().payload else {
        unreachable!()
    };
    assert_ne!(document.text, "5 trap");
    Ok(Step::finish(prepass_output(document.text == "5 reject")))
}

fn register_prepass() -> Result<(), AddonError> {
    let _ = dynamic_syntax_registry::remove("prepass-effect");
    dynamic_syntax_registry::register(&DynamicSyntaxDefinition {
        local_id: "prepass-effect".to_owned(),
        kind: SyntaxKind::Effect,
        patterns: vec!["dummy prepass %string%".to_owned()],
        priority: -10,
        before: Vec::new(),
        after: vec![DynamicSyntaxReference::Dynamic(DynamicSyntaxId {
            component_id: None,
            local_id: "initial-effect".to_owned(),
        })],
        return_type: None,
        return_multiplicity: None,
        structure_node_type: None,
        structure_body_mode: None,
        entry_validator: None,
        handler: "dynamic.prepass-effect".to_owned(),
        metadata: Vec::new(),
    })
    .map_err(|error| {
        addon_error(
            AddonErrorKind::Internal,
            format!("dynamic prepass registration failed: {}", error.message),
        )
    })?;

    Ok(())
}

fn prepass_output(reject: bool) -> HookOutput {
    HookOutput {
        decision: if reject {
            HookDecision::Reject(Rejection {
                reason: "fixture requested rollback".to_owned(),
                diagnostics: Vec::new(),
            })
        } else {
            HookDecision::ContinueProcessing
        },
        replacement: None,
        effects: empty_effects(),
    }
}

impl text_macro::Guest for DynamicSyntaxAddon {
    fn expand(_input: TextMacroInput) -> Result<TextMacroOutput, AddonError> {
        Err(unsupported_macro("text"))
    }
}

impl tree_macro::Guest for DynamicSyntaxAddon {
    fn expand(_input: TreeMacroInput) -> Result<TreeMacroOutput, AddonError> {
        Err(unsupported_macro("tree"))
    }
}

impl ast_macro::Guest for DynamicSyntaxAddon {
    fn expand(_input: AstMacroInput) -> Result<AstMacroOutput, AddonError> {
        Err(unsupported_macro("AST"))
    }
}

fn validate_profile(profile: HostProfile) -> Result<(), CompatibilityError> {
    let requirements = [
        ParserCapabilityRequirement::required(CAPABILITY_HOOKS, 1),
        ParserCapabilityRequirement::required(CAPABILITY_DYNAMIC_SYNTAX, 1),
        ParserCapabilityRequirement::required(CAPABILITY_EFFECT_PARSER, 1),
    ];
    let capabilities = profile
        .capabilities
        .into_iter()
        .map(|capability| ParserCapability::new(capability.id, capability.version))
        .collect::<Vec<_>>();
    validate_compatibility(
        ABI_VERSION,
        ParserAbiVersion::new(profile.abi.major, profile.abi.minor),
        &requirements,
        &capabilities,
    )
    .map_err(CompatibilityError::from)
}

fn dynamic_error(
    error: nlaocs::skript_parser_addon::types::DynamicRegistryError,
) -> CompatibilityError {
    CompatibilityError {
        kind: CompatibilityErrorKind::InvalidManifest,
        subject: CAPABILITY_DYNAMIC_SYNTAX.to_owned(),
        message: error.message,
    }
}

fn empty_effects() -> HookEffects {
    HookEffects {
        diagnostics: Vec::new(),
        context_updates: Vec::new(),
        parse_requests: Vec::new(),
        parse_results: Vec::new(),
    }
}

fn unsupported_macro(kind: &str) -> AddonError {
    addon_error(
        AddonErrorKind::UnsupportedCapability,
        format!("dynamic syntax fixture does not register a {kind} macro"),
    )
}

fn addon_error(kind: AddonErrorKind, message: impl Into<String>) -> AddonError {
    AddonError {
        kind,
        message: message.into(),
        diagnostics: Vec::new(),
    }
}

#[cfg(target_arch = "wasm32")]
skript_addon_sdk::export!(DynamicSyntaxAddon);
