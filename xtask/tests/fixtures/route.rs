//! Deploy the same callback with either a suffix or a generated target.
use sdk::inputs::Regex;
use sdk::wit::*;
use sdk::{Addon, Bindings, CapabilityRequirement, syntax_handler};
mod diagnostics;
mod expression {
    use sdk as input_sdk;
    include!("word_inputs.rs");
}
mod short {
    use sdk as input_sdk;
    include!("short_inputs.rs");
}
mod effect {
    use sdk as input_sdk;
    include!("effect_inputs.rs");
}

const ROUTE: &str = "inputs";
struct Route;

fn entry(key: &str, value: &str) -> MetadataEntry {
    MetadataEntry {
        key: key.into(),
        value: value.into(),
        owner_component_id: None,
    }
}

impl Addon for Route {
    const ID: &'static str = "example.route";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    fn capabilities() -> Vec<CapabilityRequirement> {
        [
            sdk::CAPABILITY_EXPRESSION_PARSER,
            sdk::CAPABILITY_EFFECT_PARSER,
            sdk::CAPABILITY_ADDITIONAL_PARSE,
        ]
        .map(|id| CapabilityRequirement::required(id, 1))
        .into()
    }

    fn register(bindings: &mut Bindings) {
        let suffix = |name, kind, class: &str| {
            syntax_handler(
                name,
                kind,
                RegisteredSyntaxHandlerTarget::ClassSuffix(class.into()),
            )
        };
        let mut expression = match ROUTE {
            "suffix" => suffix("word", SyntaxKind::Expression, ".WordExpression"),
            "short" => short::Word::handler("word"),
            _ => expression::Word::handler("word"),
        };
        let policy = match ROUTE {
            "both" | "warning" => ROUTE,
            _ => "word",
        };
        expression.capture_parsers.push(CaptureParserBinding {
            capture_index: 0,
            parser_id: "fixture.word".into(),
            required: policy == "word",
            options: vec![
                entry("fixture/key", "unchanged"),
                entry("fixture.policy", policy),
            ],
        });
        bindings.bind(expression, inspect);
        let effect = if ROUTE == "suffix" {
            suffix("raw", SyntaxKind::Effect, ".WordEffect")
        } else {
            effect::Word::handler("raw")
        };
        bindings.bind(effect, inspect);
    }
}

fn invalid() -> AddonError {
    AddonError {
        kind: AddonErrorKind::InvalidPayload,
        message: "unexpected word capture".into(),
        diagnostics: vec![],
    }
}

fn exact(span: &MappedSpan, start: u64, end: u64) -> bool {
    matches!(span.origins.as_slice(), [origin] if origin.original_range.start == start
        && origin.original_range.end == end && matches!(origin.kind, OriginKind::Exact)
        && origin.expansion.is_none())
        && span.virtual_range.start == start
        && span.virtual_range.end == end
}

fn read(candidate: &RegisteredExpressionPayload) -> Result<Regex<'_>, AddonError> {
    if ROUTE == "short" {
        short::Word::read(candidate)
            .map(|v| v.word)
            .map_err(|_| invalid())
    } else {
        expression::Word::read(candidate)
            .map(|v| v.word)
            .map_err(|_| invalid())
    }
}

fn inspect(mut input: HookInvocation) -> Result<HookOutput, AddonError> {
    if input.context.syntax_context != 7 || !input.parse_results.is_empty() {
        return Err(invalid());
    }
    match &mut input.payload {
        HookPayload::RegisteredExpression(candidate) => {
            let word = read(candidate)?;
            let child = word.parsed.ok_or_else(invalid)?;
            let again = read(candidate)?.parsed.ok_or_else(invalid)?;
            let failed = ROUTE == "warning";
            let text = if failed { "bad" } else { "tok7" };
            let end = 6 + text.len() as u64;
            if !std::ptr::eq(child, again)
                || word.slot.index != 0
                || word.text != text
                || !exact(word.span, 6, end)
                || child.capture_index != 0
                || child.text != text
                || !exact(&child.span, 6, end)
                || child.parser_id != "fixture.word"
                || !child.expected_types.is_empty()
            {
                return Err(invalid());
            }
            let result = if failed {
                if child.status != ParseResultStatus::Failed || child.summary.is_some() {
                    return Err(invalid());
                }
                "bad"
            } else {
                let value = child.summary.as_ref().ok_or_else(invalid)?;
                if child.status != ParseResultStatus::Success
                    || value.return_type.as_deref() != Some("java.lang.String")
                    || !matches!(value.multiplicity, Some(DynamicMultiplicity::Single))
                    || !value.public_data.iter().any(|v| {
                        v.schema_id == "example.word"
                            && v.schema_version == 1
                            && v.json == r#"{"token":7}"#
                    })
                {
                    return Err(invalid());
                }
                "tok7"
            };
            let diagnostics = diagnostics::encode(&child.diagnostics);
            candidate.metadata.push(entry("word", result));
            candidate.metadata.push(entry("diagnostics", &diagnostics));
        }
        HookPayload::Effect(payload) => {
            let candidate = payload.candidate.as_mut().ok_or_else(invalid)?;
            let word = effect::Word::read(candidate).map_err(|_| invalid())?.word;
            if word.slot.index != 0
                || word.text != "tok7"
                || !exact(word.span, 13, 17)
                || word.parsed.is_some()
            {
                return Err(invalid());
            }
            candidate.metadata.push(entry("raw", "tok7"));
        }
        _ => return Err(invalid()),
    }
    Ok(HookOutput {
        decision: HookDecision::ContinueProcessing,
        replacement: Some(input.payload),
        effects: HookEffects {
            diagnostics: vec![],
            context_updates: vec![],
            parse_requests: vec![],
            parse_results: vec![],
        },
    })
}
sdk::export!(Route);
