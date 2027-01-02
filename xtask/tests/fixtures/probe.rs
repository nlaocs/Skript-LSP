//! Read a capture before deciding whether to accept its parent.
use sdk::analysis::{Resume, Start, Step, run};
use sdk::bindings::exports::nlaocs::skript_parser_addon::{
    addon, ast_macro, hooks, semantic_transfer, text_macro, tree_macro,
};
use sdk::bindings::nlaocs::skript_parser_addon::{catalog_data, state_store};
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
            CapabilityRequirement::required(sdk::CAPABILITY_STATE_STORE, 1),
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
            ("SyncWord", PUBLIC, true, "both"),
            ("Ask", "", false, ""),
            ("DropWord", "", false, ""),
            ("TrapParent", "", false, ""),
            ("Twice", "", false, ""),
            ("CorruptChild", "", false, ""),
            ("TrapChild", "", false, ""),
            ("Look", "", false, ""),
            ("Pair", "", false, ""),
            ("DropPair", "", false, ""),
            ("Cycle", "", false, ""),
            ("Indirect", "", false, ""),
            ("Replay", "", false, ""),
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
            let callback: sdk::Handler = match name {
                "SyncWord" | "Ask" | "DropWord" | "TrapParent" | "Twice" | "CorruptChild"
                | "TrapChild" | "Look" | "Pair" | "DropPair" | "Cycle" | "Indirect" | "Replay" => {
                    analyze
                }
                _ => probe,
            };
            bindings.bind(handler, callback);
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

fn analyze(input: HookInvocation) -> Result<HookOutput, AddonError> {
    run(input, start, &[first_child, second_child])
}

fn candidate(input: &HookInvocation) -> Result<&RegisteredExpressionPayload, AddonError> {
    let HookPayload::RegisteredExpression(candidate) = &input.payload else {
        return Err(invalid("not a registered expression"));
    };
    Ok(candidate)
}

fn word(input: &HookInvocation) -> Result<Regex<'_>, AddonError> {
    let word = Regex::read(candidate(input)?, &WORD).map_err(|_| invalid("missing word"))?;
    if input.context.syntax_context != 7
        || word.span.virtual_range.start != 6
        || word.span.virtual_range.end != 6 + word.text.len() as u64
        || !matches!(word.span.origins.as_slice(), [o] if matches!(o.kind, OriginKind::Exact)
            && o.expansion.is_none() && o.original_range.start == 6
            && o.original_range.end == word.span.virtual_range.end)
    {
        return Err(invalid("word is not an exact capture"));
    }
    Ok(word)
}

fn subspan(span: &MappedSpan, offset: u64, text: &str) -> MappedSpan {
    let mut part = span.clone();
    let start = part.virtual_range.start + offset;
    assert!(start + text.len() as u64 <= part.virtual_range.end);
    part.virtual_range = TextRange {
        start,
        end: start + text.len() as u64,
    };
    part.origins[0].original_range = part.virtual_range.clone();
    part
}

fn response() -> HookOutput {
    HookOutput {
        decision: HookDecision::ContinueProcessing,
        replacement: None,
        effects: HookEffects {
            diagnostics: vec![],
            context_updates: vec![],
            parse_requests: vec![],
            parse_results: vec![],
        },
    }
}

fn reject(reason: &str, diagnostics: Vec<Diagnostic>) -> Step {
    let mut output = response();
    output.decision = HookDecision::Reject(Rejection {
        reason: reason.into(),
        diagnostics,
    });
    Step::finish(output)
}

fn checks_start(key: &str) -> bool {
    matches!(key, "Ask" | "DropWord" | "TrapParent" | "Twice")
}

fn parent_mark(key: &str) -> Result<Option<StateValue>, AddonError> {
    state_store::get(
        StateScope::Parse,
        StateNamespaceVisibility::Private,
        "parents",
        key,
    )
    .map_err(|e| invalid(&e.message))
}

fn mark_parent_once(key: &str) -> Result<(), AddonError> {
    if parent_mark(key)?.is_some() {
        return Err(invalid("duplicate parent write"));
    }
    state_store::put(
        StateScope::Parse,
        StateNamespaceVisibility::Private,
        "parents",
        key,
        &StateValue {
            schema_id: "example.parent.mark".into(),
            encoding: StateEncoding::Json,
            bytes: b"true".to_vec(),
        },
    )
    .map_err(|e| invalid(&e.message))
}

fn check_started() -> Result<(), AddonError> {
    let mark = parent_mark("started")?.ok_or_else(|| invalid("missing parent start"))?;
    if mark.schema_id != "example.parent.mark"
        || mark.encoding != StateEncoding::Json
        || mark.bytes != b"true"
    {
        return Err(invalid("parent start changed"));
    }
    Ok(())
}

fn start(start: Start<'_>) -> Result<Step, AddonError> {
    let input = start.input();
    let capture = word(input)?;
    let key = input.context.subscription_id.as_str();
    if key == "SyncWord" {
        mark_parent_once("started")?;
        check_started()?;
        let parsed = capture
            .parsed
            .ok_or_else(|| invalid("missing fixed child"))?;
        if parsed.capture_index != 0 || parsed.parser_id != PUBLIC || parsed.text != capture.text {
            return Err(invalid("wrong fixed child"));
        }
        let read = || {
            describe(
                PUBLIC,
                parsed.status,
                &parsed.text,
                &parsed.span,
                parsed.summary.as_ref(),
                &parsed.diagnostics,
            )
        };
        let view = read()?;
        if read()? != view || !std::ptr::eq(parsed, word(input)?.parsed.unwrap()) {
            return Err(invalid("fixed child changed"));
        }
        return finish_word(input, view, &parsed.diagnostics, None);
    }
    if capture.parsed.is_some() {
        return Err(invalid("dynamic child already supplied"));
    }
    if checks_start(key) {
        mark_parent_once("started")?;
    }
    let (parser, text, offset, opts) = match key {
        "Look" => {
            let Some(number) = capture
                .text
                .strip_prefix("take(")
                .and_then(|v| v.strip_suffix(')'))
            else {
                return Ok(reject("no child requested", vec![]));
            };
            ("host.expression", number, 5, vec![])
        }
        "Pair" | "DropPair" => {
            let (left, _) = capture
                .text
                .split_once(' ')
                .ok_or_else(|| invalid("expected two operands"))?;
            (PUBLIC, left, 0, options("left"))
        }
        _ => {
            let policy = match key {
                "CorruptChild" => "invalid",
                "TrapChild" => "trap",
                "Cycle" => "cycle",
                "Indirect" => "indirect",
                "Replay" => "replay",
                _ => "both",
            };
            (PUBLIC, capture.text, 0, options(policy))
        }
    };
    let span = subspan(capture.span, offset, text);
    let text = text.to_owned();
    Ok(start.query(parser, &text, span, opts))
}

fn root(result: &ParseResult) -> Result<&ParseResultNode, AddonError> {
    let [id] = result.roots.as_slice() else {
        return Err(invalid("expected a single root"));
    };
    let node = result
        .nodes
        .iter()
        .find(|n| n.node_id == *id)
        .ok_or_else(|| invalid("missing root"))?;
    if result.status != ParseResultStatus::Success
        || node.status != ParseResultStatus::Success
        || result.parser_id != node.parser_id
        || !node.expected_types.is_empty()
        || !matches!(node.span.origins.as_slice(), [o] if o.expansion.is_none())
    {
        return Err(invalid("unexpected child status, parser or origin"));
    }
    Ok(node)
}

fn read(result: &ParseResult) -> Result<(String, Vec<Diagnostic>), AddonError> {
    let node = root(result)?;
    let mut report = result.diagnostics.clone();
    report.extend_from_slice(&node.diagnostics);
    let view = describe(
        &result.parser_id,
        result.status,
        &node.text,
        &node.span,
        node.summary.as_ref(),
        &report,
    )?;
    Ok((view, report))
}

fn first_child(resume: Resume<'_>) -> Result<Step, AddonError> {
    let input = resume.input();
    let result = resume.child();
    let key = input.context.subscription_id.as_str();
    if checks_start(key) {
        check_started()?;
    }
    match key {
        "Cycle" | "Indirect" => {
            if result.status != ParseResultStatus::Failed
                || !matches!(result.diagnostics.as_slice(), [d] if d.code == "parser.request-cycle")
            {
                return Err(invalid("missing cycle"));
            }
            witness(input)?;
            return Ok(reject("parser.request-cycle", result.diagnostics.clone()));
        }
        "Pair" | "DropPair" => {
            let capture = word(input)?;
            let (left, right) = capture.text.split_once(' ').unwrap();
            match left {
                "bad"
                    if result.status == ParseResultStatus::Failed
                        && result.roots.is_empty()
                        && matches!(result.diagnostics.as_slice(), [d] if d.code == "word.mismatch"
                            && d.span.virtual_range.start == 6 && d.span.virtual_range.end == 9) => {
                }
                "yes" if root(result)?.text == left => {}
                _ => return Err(invalid("incorrect left operand")),
            }
            let span = subspan(capture.span, left.len() as u64 + 1, right);
            let text = right.to_owned();
            return Ok(resume.query(PUBLIC, &text, span, options("right")));
        }
        _ => {}
    }
    let (view, diagnostics) = read(result)?;
    if key == "Look" {
        if view != "host.expression 5 11..12 java.lang.Long/single" {
            return Err(invalid("wrong native child"));
        }
        return finish(input, view, vec![], response());
    }
    let (again, repeated) = read(resume.child())?;
    if !std::ptr::eq(result, resume.child())
        || view != again
        || diagnostics::encode(&diagnostics) != diagnostics::encode(&repeated)
    {
        return Err(invalid("child changed on repeated read"));
    }
    if key == "Twice" {
        let node = root(result)?;
        let offset = node
            .text
            .rfind(|c: char| c.is_ascii_digit())
            .ok_or_else(|| invalid("expected a digit"))?;
        let digit = node.text[offset..].to_owned();
        let span = subspan(&node.span, offset as u64, &digit);
        return Ok(resume.query("host.expression", &digit, span, vec![]));
    }
    finish_word(input, view, &diagnostics, None)
}

fn second_child(resume: Resume<'_>) -> Result<Step, AddonError> {
    let input = resume.input();
    let prior = input
        .parse_results
        .first()
        .ok_or_else(|| invalid("missing previous answer"))?;
    let later = resume.child();
    if prior.host_token == later.host_token || prior.request_id == later.request_id {
        return Err(invalid("child identities collided"));
    }
    let (view, diagnostics) = read(later)?;
    if matches!(input.context.subscription_id.as_str(), "Pair" | "DropPair") {
        if view != "fixture.word tok7 10..14 java.lang.String/single"
            || diagnostics::encode(&diagnostics)
                != r#""word.right" "check right operand" Warning 10..14[Exact 10..14 None]"#
        {
            return Err(invalid("unexpected right operand"));
        }
        let mut output = response();
        output.effects.diagnostics = diagnostics;
        if input.context.subscription_id == "DropPair" {
            witness(input)?;
            output.decision = HookDecision::Reject(Rejection {
                reason: "pair rejected after reading both operands".into(),
                diagnostics: vec![],
            });
            return Ok(Step::finish(output));
        }
        let left = if prior.status == ParseResultStatus::Success {
            "Success"
        } else {
            "Failed"
        };
        return finish(input, left.into(), vec![], output);
    }
    if view != "host.expression 7 9..10 java.lang.Long/single" {
        return Err(invalid("unexpected second child"));
    }
    check_started()?;
    let (first, report) = read(prior)?;
    finish_word(input, first, &report, Some(view))
}

// This import is counted even when the parent and all its writes disappear.
fn witness(input: &HookInvocation) -> Result<(), AddonError> {
    let id = &candidate(input)?.registration_id;
    if !catalog_data::registered_handler_matches(&input.context.subscription_id, id)
        .unwrap_or(false)
    {
        return Err(invalid("no matching registration"));
    }
    Ok(())
}

fn finish_word(
    input: &HookInvocation,
    view: String,
    diagnostics: &[Diagnostic],
    digit: Option<String>,
) -> Result<Step, AddonError> {
    if view != "fixture.word tok7 6..10 java.lang.String/single"
        || diagnostics::encode(diagnostics) != diagnostics::combined()
    {
        return Err(invalid("expected a typed word and all its diagnostics"));
    }
    witness(input)?;
    mark_parent_once("visited")?;
    state_store::put(
        StateScope::Document,
        StateNamespaceVisibility::Private,
        "parents",
        "accepted",
        &StateValue {
            schema_id: "example.parent.mark".into(),
            encoding: StateEncoding::Json,
            bytes: b"true".to_vec(),
        },
    )
    .map_err(|e| invalid(&e.message))?;
    let mut output = response();
    output.effects.diagnostics.push(Diagnostic {
        code: "probe.accepted".into(),
        message: "accepted word".into(),
        severity: DiagnosticSeverity::Information,
        span: word(input)?.span.clone(),
        related: vec![],
    });
    match input.context.subscription_id.as_str() {
        "TrapParent" => panic!("parent fault after observing the word"),
        "DropWord" => {
            output.decision = HookDecision::Reject(Rejection {
                reason: "word rejected after reading all diagnostics".into(),
                diagnostics: vec![],
            });
            Ok(Step::finish(output))
        }
        _ => {
            let mut entries = vec![entry("diagnostics", diagnostics::encode(diagnostics))];
            if let Some(value) = digit {
                entries.push(entry("digit", value));
            }
            finish(input, view, entries, output)
        }
    }
}

fn entry(key: &str, value: String) -> MetadataEntry {
    MetadataEntry {
        key: key.into(),
        value,
        owner_component_id: None,
    }
}

fn finish(
    input: &HookInvocation,
    view: String,
    extra: Vec<MetadataEntry>,
    mut output: HookOutput,
) -> Result<Step, AddonError> {
    let mut payload = candidate(input)?.clone();
    payload.metadata.extend(extra);
    payload.metadata.push(entry("child", view));
    output.replacement = Some(HookPayload::RegisteredExpression(payload));
    Ok(Step::finish(output))
}

// Keep the SDK dispatch table while declaring a private state namespace.
struct Guest;

impl addon::Guest for Guest {
    fn manifest() -> ComponentManifest {
        let mut manifest = <Probe as addon::Guest>::manifest();
        manifest.state_namespaces.push(StateNamespaceDeclaration {
            name: "parents".into(),
            visibility: StateNamespaceVisibility::Private,
            schema_id: "example.parent.mark".into(),
            schema_version: 1,
            readers: vec![],
            writers: vec![],
        });
        manifest
    }

    fn initialize(profile: HostProfile) -> Result<(), CompatibilityError> {
        <Probe as addon::Guest>::initialize(profile)
    }

    fn prepare_source_step(
        _: SourcePreparationContext,
    ) -> Result<SourcePreparationStatus, AddonError> {
        Err(invalid("unexpected source preparation"))
    }
}

impl hooks::Guest for Guest {
    fn invoke(input: HookInvocation) -> Result<HookOutput, AddonError> {
        <Probe as hooks::Guest>::invoke(input)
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
