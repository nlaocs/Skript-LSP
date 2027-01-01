//! Read a capture before deciding whether to accept its parent.
use sdk::bindings::nlaocs::skript_parser_addon::catalog_data;
use sdk::inputs::{Regex, Slot};
use sdk::wit::*;
const WORD: Slot = Slot::regex("word", 0, ".+");
use sdk::{Addon, Bindings, CapabilityRequirement, syntax_handler};
mod diagnostics;

struct Probe;
const PUBLIC: &str = "fixture.word";
const MISSING: &str = "fixture.absent";

fn options(policy: &str) -> Vec<MetadataEntry> {
    vec![
        MetadataEntry {
            key: "fixture/key".into(),
            value: "unchanged".into(),
            owner_component_id: None,
        },
        MetadataEntry {
            key: "fixture.policy".into(),
            value: policy.into(),
            owner_component_id: None,
        },
    ]
}

impl Addon for Probe {
    const ID: &'static str = "example.probe";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");
    fn capabilities() -> Vec<CapabilityRequirement> {
        vec![
            CapabilityRequirement::required(sdk::CAPABILITY_EXPRESSION_PARSER, 1),
            CapabilityRequirement::required(sdk::CAPABILITY_ADDITIONAL_PARSE, 1),
            CapabilityRequirement::required(sdk::CAPABILITY_CATALOG_DATA, 7),
        ]
    }
    fn register(bindings: &mut Bindings) {
        for (name, parser, required, policy) in [
            ("Native", "host.expression", true, ""),
            ("Required", PUBLIC, true, "word"),
            ("Optional", PUBLIC, false, "word"),
            ("AbsentRequired", MISSING, true, "word"),
            ("AbsentOptional", MISSING, false, "word"),
            ("Decline", PUBLIC, true, "word"),
            ("Unclaimed", PUBLIC, true, "decline"),
            ("Corrupt", PUBLIC, false, "invalid"),
            ("Explicit", "", false, ""),
            ("ExplicitAbsent", "", false, ""),
            ("Dynamic", "", false, ""),
            ("ExplicitError", "", false, ""),
            ("ExplicitWarning", "", false, ""),
            ("ExplicitInfo", "", false, ""),
            ("ExplicitHint", "", false, ""),
            ("ExplicitBoth", "", false, ""),
            ("OptionalError", PUBLIC, false, "error"),
            ("OptionalWarning", PUBLIC, false, "warning"),
            ("OptionalInfo", PUBLIC, false, "info"),
            ("OptionalHint", PUBLIC, false, "hint"),
            ("OptionalBoth", PUBLIC, false, "both"),
            ("DeclineBoth", PUBLIC, true, "both"),
            ("Fallback", "", false, ""),
        ] {
            let mut handler = syntax_handler(
                name,
                SyntaxKind::Expression,
                RegisteredSyntaxHandlerTarget::ClassSuffix(format!(".{name}")),
            );
            if !parser.is_empty() {
                handler.capture_parsers.push(CaptureParserBinding {
                    capture_index: WORD.index,
                    parser_id: parser.into(),
                    required,
                    options: if policy.is_empty() {
                        vec![]
                    } else {
                        options(policy)
                    },
                });
            }
            bindings.bind(handler, probe);
        }
    }
}

fn invalid(message: &str) -> AddonError {
    AddonError {
        kind: AddonErrorKind::InvalidPayload,
        message: message.into(),
        diagnostics: vec![],
    }
}

fn describe(
    parser: &str,
    status: ParseResultStatus,
    text: &str,
    span: &MappedSpan,
    summary: Option<&ParseSummary>,
    diagnostics: &[Diagnostic],
) -> Result<String, AddonError> {
    let range = &span.virtual_range;
    let [origin] = span.origins.as_slice() else {
        return Err(invalid("expected one source range"));
    };
    if origin.original_range.start != range.start
        || origin.original_range.end != range.end
        || !matches!(origin.kind, OriginKind::Exact)
        || origin.expansion.is_some()
        || range.end != range.start + text.len() as u64
    {
        return Err(invalid("child lost its source mapping"));
    }
    let value = match status {
        ParseResultStatus::Success => {
            let child = summary.ok_or_else(|| invalid("missing summary"))?;
            if parser == PUBLIC
                && !child
                    .public_data
                    .iter()
                    .any(|row| row.schema_id == "example.word" && row.json == r#"{"token":7}"#)
            {
                return Err(invalid("missing parser value"));
            }
            let ty = child.return_type.as_deref().unwrap_or("unknown");
            let cardinality = match child.multiplicity {
                Some(DynamicMultiplicity::Single) => "single",
                Some(DynamicMultiplicity::Multiple) => "multiple",
                Some(DynamicMultiplicity::Both) => "both",
                None => "unknown",
            };
            format!("{ty}/{cardinality}")
        }
        ParseResultStatus::Failed => {
            let reason = diagnostics
                .first()
                .ok_or_else(|| invalid("missing reason"))?;
            if reason.span.virtual_range.start != range.start
                || reason.span.virtual_range.end != range.end
            {
                return Err(invalid("unrelated diagnostic"));
            }
            format!("{}:{}", reason.code, reason.message)
        }
        ParseResultStatus::Partial => return Err(invalid("partial input")),
    };
    Ok(format!(
        "{parser} {text} {}..{} {value}",
        range.start, range.end
    ))
}

fn probe(input: HookInvocation) -> Result<HookOutput, AddonError> {
    let key = input.context.subscription_id.as_str();
    let HookPayload::RegisteredExpression(mut p) = input.payload else {
        return Err(invalid("expected registered expression"));
    };
    let mut output = HookOutput {
        decision: HookDecision::ContinueProcessing,
        replacement: None,
        effects: HookEffects {
            diagnostics: vec![],
            context_updates: vec![],
            parse_requests: vec![],
            parse_results: vec![],
        },
    };
    let read_word = || Regex::read(&p, &WORD).map_err(|_| invalid("missing word"));
    let word = read_word()?;
    let raw = word.text;
    let explicit = key.starts_with("Explicit") || key == "Dynamic";
    if (key == "Fallback" || explicit) && word.parsed.is_some() {
        return Err(invalid("unexpected fixed result"));
    }
    let mut report = Vec::new();
    let view = if key == "Fallback" {
        "fallback".into()
    } else if explicit {
        let (parser, text, offset) = match key {
            "Dynamic" => {
                let Some(text) = raw
                    .strip_prefix("take(")
                    .and_then(|value| value.strip_suffix(')'))
                else {
                    output.decision = HookDecision::Reject(Rejection {
                        reason: "no child requested".into(),
                        diagnostics: vec![],
                    });
                    return Ok(output);
                };
                ("host.expression", text, "take(".len() as u64)
            }
            "ExplicitAbsent" => (MISSING, raw, 0),
            _ => (PUBLIC, raw, 0),
        };
        let mut span = word.span.clone();
        span.virtual_range.start += offset;
        span.virtual_range.end = span.virtual_range.start + text.len() as u64;
        let [origin] = span.origins.as_mut_slice() else {
            return Err(invalid("expected exact source"));
        };
        if !matches!(origin.kind, OriginKind::Exact) {
            return Err(invalid("not an exact word"));
        }
        origin.original_range.start += offset;
        origin.original_range.end = origin.original_range.start + text.len() as u64;
        if input.parse_results.is_empty() {
            output.effects.parse_requests.push(ParseRequest {
                request_id: 1,
                parser_id: parser.into(),
                input: text.into(),
                span,
                expected_types: vec![],
                options: match key {
                    "Dynamic" => vec![],
                    "ExplicitError" => options("error"),
                    "ExplicitWarning" => options("warning"),
                    "ExplicitInfo" => options("info"),
                    "ExplicitHint" => options("hint"),
                    "ExplicitBoth" => options("both"),
                    _ => options("word"),
                },
            });
            return Ok(output);
        }
        let [result] = input.parse_results.as_slice() else {
            return Err(invalid("wrong response count"));
        };
        if result.parser_id != parser || result.request_id != 1 {
            return Err(invalid("mismatched response"));
        }
        let root = result
            .roots
            .first()
            .and_then(|id| result.nodes.iter().find(|n| n.node_id == *id));
        report.extend_from_slice(&result.diagnostics);
        if let Some(root) = root {
            report.extend_from_slice(&root.diagnostics);
        }
        describe(
            parser,
            result.status,
            text,
            root.map(|n| &n.span).unwrap_or(&span),
            root.and_then(|n| n.summary.as_ref()),
            &report,
        )?
    } else {
        let c = word.parsed.ok_or_else(|| invalid("missing parsed word"))?;
        if c.parser_id != "host.expression" && !c.expected_types.is_empty() {
            return Err(invalid("inferred a request type from the response"));
        }
        if c.capture_index != WORD.index
            || c.text != raw
            || c.span.virtual_range.start != word.span.virtual_range.start
            || c.span.virtual_range.end != word.span.virtual_range.end
            || !input.parse_results.is_empty()
        {
            return Err(invalid("wrong child"));
        }
        let read = || {
            describe(
                &c.parser_id,
                c.status,
                &c.text,
                &c.span,
                c.summary.as_ref(),
                &c.diagnostics,
            )
        };
        let first = read()?;
        let second = read_word()?
            .parsed
            .ok_or_else(|| invalid("word disappeared"))?;
        if !std::ptr::eq(c, second) || first != read()? {
            return Err(invalid("inconsistent repeated reads"));
        }
        report.extend_from_slice(&c.diagnostics);
        if matches!(key, "Decline" | "DeclineBoth") {
            if !matches!(c.status, ParseResultStatus::Success) || c.parser_id != PUBLIC {
                return Err(invalid("decline requires successful child"));
            }
            // The observer runs only after reading the expected diagnostics.
            // Reject either way, so rollback can be checked independently.
            if (key == "Decline" || diagnostics::encode(&report) == diagnostics::combined())
                && !catalog_data::registered_handler_matches(key, &p.registration_id)
                    .unwrap_or(false)
            {
                return Err(invalid("missing route"));
            }
            output.effects.diagnostics.extend(report);
            output.effects.diagnostics.push(Diagnostic {
                code: "probe.discarded".into(),
                message: first,
                severity: DiagnosticSeverity::Information,
                span: c.span.clone(),
                related: vec![],
            });
            output.decision = HookDecision::Reject(Rejection {
                reason: "word rejected by parent".into(),
                diagnostics: vec![],
            });
            return Ok(output);
        }
        first
    };
    if !report.is_empty() {
        p.metadata.push(MetadataEntry {
            key: "diagnostics".into(),
            value: diagnostics::encode(&report),
            owner_component_id: None,
        });
    }
    p.metadata.push(MetadataEntry {
        key: "child".into(),
        value: view,
        owner_component_id: None,
    });
    output.replacement = Some(HookPayload::RegisteredExpression(p));
    Ok(output)
}
sdk::export!(Probe);
