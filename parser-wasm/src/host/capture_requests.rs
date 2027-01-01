//! Public parser requests made before the registered expression callback.
use super::*;
use skript_parser::{
    MatchSpan, ParsedCaptureAttachment, ParsedCaptureDiagnostic, ParsedCaptureRelatedSpan,
    ParsedCaptureResult, ParsedCaptureSemanticSummary, ParsedCaptureStatus, ParsedCaptureValue,
};

pub(super) fn external(id: &str) -> bool {
    !matches!(
        id,
        skript_parser::HOST_EXPRESSION_PARSER_ID
            | skript_parser::HOST_CONDITION_PARSER_ID
            | skript_parser::HOST_EFFECT_PARSER_ID
    )
}

pub(super) fn validate_root(result: &ParseResult) -> Result<(), HostError> {
    if result.status == WitParseResultStatus::Success
        && !matches!(result.roots.as_slice(), [id] if result.nodes.iter().any(|node|
            node.node_id==*id && node.status==WitParseResultStatus::Success))
    {
        return Err(HostError::InvalidParseResult {
            parser_id: result.parser_id.clone(),
            message: "a successful capture requires one successful root".into(),
        });
    }
    Ok(())
}

pub(super) fn execute(
    hooks: &mut WasmPatternHooks<'_>,
    binding: &RegisteredCaptureBinding,
    input: &str,
    span: &MatchSpan,
    context: &ExpressionParseContext,
    usage: &mut skript_parser::CaptureRequestUsage,
) -> Result<ParsedCaptureResult, String> {
    let limit = hooks.host.config.max_parse_requests_per_hook;
    usage.requests = usage.requests.saturating_add(1);
    if usage.requests > limit {
        return Err(hooks.host_error(HostError::ParseRequestQuotaExceeded { limit }));
    }
    let limit = hooks.host.config.max_parser_rounds;
    if hooks.host.active_parse_requests.len().saturating_add(1) >= limit {
        return Err(hooks.host_error(HostError::ParserRoundQuotaExceeded { limit }));
    }
    let mut invocation = hooks.context.clone();
    invocation.syntax_context = context.syntax_context;
    let request = ParseRequest {
        parser_id: binding.parser_id.clone(),
        request_id: binding.capture_index as u64 + 1,
        input: input.into(),
        span: mapped_span_to_wit(span.mapped.clone()),
        expected_types: vec![],
        options: binding
            .options
            .iter()
            .map(|(key, value)| WitMetadataEntry {
                key: key.clone(),
                value: value.clone(),
                owner_component_id: None,
            })
            .collect(),
    };
    let checkpoint = hooks
        .transaction
        .savepoint()
        .map_err(|error| hooks.host_error(error))?;
    let outcome = hooks
        .host
        .execute_parse_requests(
            hooks.transaction,
            None,
            &invocation,
            Some(&parse_context_to_wit(context)),
            vec![request],
        )
        .map_err(|error| hooks.host_error(error))
        .and_then(|mut results| {
            let result = results.pop().ok_or("missing public parser response")?;
            usage.nodes = usage.nodes.saturating_add(result.wire.nodes.len());
            let limit = hooks.host.config.max_parse_result_nodes;
            if usage.nodes > limit {
                return Err(hooks.host_error(HostError::ParseResultNodeQuotaExceeded { limit }));
            }
            Ok((project(result.wire, span)?, result.calls))
        });
    // A successful child still belongs to the parent's speculative savepoint.
    // An optional failure may be inspected but cannot commit provider state.
    if !matches!(&outcome, Ok((r,_)) if r.status == ParsedCaptureStatus::Success) {
        hooks
            .transaction
            .rollback_to(&checkpoint)
            .map_err(|error| hooks.host_error(error))?;
    }
    let (child, calls) = outcome?;
    if child.status == ParsedCaptureStatus::Success {
        extend_hook_calls(&mut hooks.calls, calls);
    }
    Ok(child)
}

// A capture can describe a single root. A forest has no single return type.
// Do not manufacture native nodes or implicit typed defaults from public data.
fn project(result: ParseResult, span: &MatchSpan) -> Result<ParsedCaptureResult, String> {
    let root = match result.roots.as_slice() {
        [id] => result.nodes.into_iter().find(|node| node.node_id == *id),
        _ => None,
    };
    let mut diagnostics = result.diagnostics;
    let root = root.and_then(|mut node| {
        diagnostics.append(&mut node.diagnostics);
        (result.status == WitParseResultStatus::Success).then_some(node)
    });
    let mut child = ParsedCaptureResult {
        parser_id: result.parser_id,
        status: match result.status {
            WitParseResultStatus::Success => ParsedCaptureStatus::Success,
            WitParseResultStatus::Partial => ParsedCaptureStatus::Partial,
            WitParseResultStatus::Failed => ParsedCaptureStatus::Failed,
        },
        span: span.clone(),
        value: None,
        summary: None,
        diagnostics: Vec::new(),
        attachments: Vec::new(),
    };
    if let Some(node) = root {
        child.value = Some(ParsedCaptureValue::Raw(node.text));
        child.attachments = node
            .attachments
            .into_iter()
            .map(|a| ParsedCaptureAttachment {
                owner_component_id: a.owner_component_id,
                schema_id: a.schema_id,
                schema_version: a.schema_version,
                encoding: a.encoding,
                bytes: a.bytes,
            })
            .collect();
        if let Some(s) = node.summary {
            child.summary = Some(ParsedCaptureSemanticSummary {
                default_expression: None,
                kind: s.kind,
                definition_id: s.definition_id,
                registration_id: s.registration_id,
                element_class: s.element_class.map(ClassName),
                pattern_index: s
                    .pattern_index
                    .map(usize::try_from)
                    .transpose()
                    .map_err(|e| e.to_string())?,
                return_type: s.return_type.map(ClassName),
                possible_return_types: s.possible_return_types.into_iter().map(ClassName).collect(),
                possible_return_types_state: match s.possible_return_types_state {
                    WitPossibleReturnTypesState::Complete => PossibleReturnTypesState::Complete,
                    WitPossibleReturnTypesState::Partial => PossibleReturnTypesState::Partial,
                    WitPossibleReturnTypesState::Unresolved => PossibleReturnTypesState::Unresolved,
                },
                multiplicity: s.multiplicity.map(multiplicity_from_wit),
                metadata: metadata_entries(s.metadata)?,
                public_data: public_data::from_wit(s.public_data)?,
            });
        }
    }
    let location = |mapped: skript_parser::MappedSpan| MatchSpan {
        local_range: mapped.virtual_range,
        mapped,
    };
    for diagnostic in diagnostics {
        let d = semantic_diagnostic_from_wit(&diagnostic)?;
        child.diagnostics.push(ParsedCaptureDiagnostic {
            message: d.message,
            severity: d.severity,
            metadata: BTreeMap::from([("code".into(), d.code)]),
            span: Some(location(d.span)),
            related: d
                .related
                .into_iter()
                .map(|related| ParsedCaptureRelatedSpan {
                    message: related.message,
                    span: location(related.span),
                })
                .collect(),
        });
    }
    Ok(child)
}

#[test]
fn only_a_single_successful_root_can_supply_a_capture_value() {
    let span = MatchSpan {
        local_range: ParserTextRange::new(0, 1),
        mapped: MappedSource::identity("x")
            .map_range(ParserTextRange::new(0, 1))
            .unwrap(),
    };
    let mut result = ParseResult {
        host_token: 1,
        request_id: 1,
        parser_id: "fixture.parser".into(),
        status: WitParseResultStatus::Success,
        roots: vec![0],
        nodes: vec![ParseResultNode {
            node_id: 0,
            parser_id: "fixture.parser".into(),
            kind: "fixture".into(),
            status: WitParseResultStatus::Partial,
            text: "x".into(),
            span: mapped_span_to_wit(span.mapped.clone()),
            expected_types: vec![],
            summary: Some(WitParseSummary {
                kind: "fixture".into(),
                definition_id: None,
                registration_id: None,
                element_class: None,
                pattern_index: None,
                return_type: Some("java.lang.String".into()),
                possible_return_types: vec![],
                possible_return_types_state: WitPossibleReturnTypesState::Unresolved,
                multiplicity: Some(WitDynamicMultiplicity::Single),
                default_expression: None,
                public_data: vec![],
                metadata: vec![],
            }),
            children: vec![],
            function: None,
            attachments: vec![WitAddonAttachment {
                owner_component_id: "fixture".into(),
                schema_id: "example".into(),
                schema_version: 1,
                encoding: "raw".into(),
                bytes: vec![1],
            }],
            diagnostics: vec![],
            metadata: vec![],
        }],
        diagnostics: vec![],
    };
    assert!(validate_root(&result).is_err());
    for status in [WitParseResultStatus::Partial, WitParseResultStatus::Failed] {
        result.status = status;
        validate_root(&result).unwrap();
        let value = project(result.clone(), &span).unwrap();
        assert!(value.value.is_none() && value.summary.is_none() && value.attachments.is_empty());
    }
    result.status = WitParseResultStatus::Success;
    result.nodes[0].status = WitParseResultStatus::Success;
    validate_root(&result).unwrap();
    let value = project(result.clone(), &span).unwrap();
    assert!(value.value.is_some() && value.summary.is_some() && value.attachments.len() == 1);
    result.roots.push(0);
    assert!(validate_root(&result).is_err());
}
