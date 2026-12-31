use super::positions::LineIndex;
use lsp_types::{
    Diagnostic, DiagnosticRelatedInformation, DiagnosticSeverity, Location, NumberOrString, Range,
    Uri,
};
use skript_analysis::{Diagnostic as Problem, Severity};

pub(super) fn fatal(code: &str, message: String) -> Diagnostic {
    Diagnostic {
        range: Range::default(),
        severity: Some(DiagnosticSeverity::ERROR),
        code: Some(NumberOrString::String(code.into())),
        source: Some("skript-lsp".into()),
        message,
        ..Diagnostic::default()
    }
}

pub(super) fn project(
    uri: &Uri,
    source: &str,
    problems: &[Problem],
) -> Result<Vec<Diagnostic>, String> {
    let lines = LineIndex::new(source);
    problems
        .iter()
        .map(|d| {
            let related = d
                .related
                .iter()
                .map(|(message, span)| {
                    Ok(DiagnosticRelatedInformation {
                        message: message.clone(),
                        location: Location::new(uri.clone(), lines.range(source, *span)?),
                    })
                })
                .collect::<Result<Vec<_>, String>>()?;
            Ok(Diagnostic {
                range: lines.range(source, *d.ranges.first().ok_or("missing source range")?)?,
                severity: Some(match d.severity {
                    Severity::Error => DiagnosticSeverity::ERROR,
                    Severity::Warning => DiagnosticSeverity::WARNING,
                    Severity::Information => DiagnosticSeverity::INFORMATION,
                    Severity::Hint => DiagnosticSeverity::HINT,
                }),
                code: Some(NumberOrString::String(d.code.clone())),
                source: Some("skript-lsp".into()),
                message: d.message.clone(),
                data: d.data.clone(),
                related_information: (!related.is_empty()).then_some(related),
                ..Diagnostic::default()
            })
        })
        .collect()
}
#[cfg(test)]
pub(super) fn from_result(
    uri: &Uri,
    result: &parser_wasm::DocumentParseResult,
) -> Result<Vec<Diagnostic>, String> {
    project(
        uri,
        result.source.original(),
        &skript_analysis::diagnostics::collect(result)?,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use lsp_types::Position;
    use serde_json::json;
    use skript_parser::TextRange;
    #[test]
    fn from_result_keeps_native_type_evidence_with_execution_status() {
        // Teleport's bypassed direction capture needs its authentic initializer.
        // The old schema3 corpus has no DefaultExpression descriptors.
        let catalog = crate::lsp::test_support::runtime_catalog();
        let mut host = crate::new_parser_host(parser_wasm::HostConfig {
            syntax_catalog: Some(catalog),
            runtime_profile: parser_wasm::RuntimeProfile {
                skript_version: Some("2.15.4".into()),
                ..Default::default()
            },
            ..Default::default()
        })
        .unwrap();
        let source: std::sync::Arc<str> =
            std::sync::Arc::from("on join:\n    teleport player to player's name\n");
        let result = host
            .parse_document(
                parser_wasm::DocumentParseRequest::new(
                    "file:///project",
                    "native-type-diagnostic",
                    1,
                    std::sync::Arc::clone(&source),
                ),
                Default::default(),
            )
            .unwrap();
        assert_eq!(
            result.execution_status,
            parser_wasm::DocumentExecutionStatus::Complete,
            "component failures: {:?}",
            result.component_failures
        );
        assert!(
            result.component_failures.is_empty(),
            "{:?}",
            result.component_failures
        );
        assert!(
            result.fault_regions.is_empty(),
            "{:?}",
            result.fault_regions
        );
        let uri = "file:///project/native-type.sk".parse().unwrap();
        let diagnostics = from_result(&uri, &result).unwrap();
        let diagnostic = diagnostics
            .iter()
            .find(|diagnostic| {
                diagnostic.code == Some(NumberOrString::String("parser.type-mismatch".into()))
            })
            .unwrap_or_else(|| {
                panic!(
                    "real native typed mismatch missing: {diagnostics:#?}; native syntax: {:#?}",
                    result.syntax
                )
            });
        assert_eq!(diagnostics.len(), 1, "{diagnostics:#?}");
        assert_eq!(diagnostic.severity, Some(DiagnosticSeverity::ERROR));
        let start = source.find("player's name").unwrap();
        assert_eq!(
            diagnostic.range,
            LineIndex::new(&source)
                .range(
                    &source,
                    TextRange::new(start, start + "player's name".len())
                )
                .unwrap()
        );
        let wire = serde_json::to_value(diagnostic).unwrap();
        assert_eq!(
            wire["data"]["expectedTypes"],
            json!(["org.bukkit.Location"]),
            "wrong containing typed slot: {diagnostics:#?}; native syntax: {:#?}",
            result.syntax
        );
        // Actual PlayerClassInfo2.15.4 NAME uses Player::name, Component.class;
        // the synthetic native matcher fixtures intentionally resolve String.
        assert_eq!(
            wire["data"]["actualTypes"],
            json!(["net.kyori.adventure.text.Component"])
        );
        assert_eq!(wire["data"]["executionStatus"], json!("complete"));
    }

    #[test]
    fn real_type_diagnostics_distinguish_returns_parameters_unknown_and_incomplete_input() {
        let catalog = crate::lsp::test_support::runtime_catalog();
        let mut host = crate::new_parser_host(parser_wasm::HostConfig {
            syntax_catalog: Some(std::sync::Arc::clone(&catalog)),
            runtime_profile: parser_wasm::RuntimeProfile {
                skript_version: Some("2.15.4".into()),
                ..Default::default()
            },
            ..Default::default()
        })
        .unwrap();
        let header = "function label() :: text:\r\n    return \"hello\"\r\nfunction numeric() :: number:\r\n    return 1\r\nfunction needs_number(amount: number) :: text:\r\n    return \"hello\"\r\non join:\r\n    ";
        let cases = [
            ("teleport player to location of player", None),
            (
                "teleport player to player's name",
                Some((
                    "player's name",
                    "org.bukkit.Location",
                    "net.kyori.adventure.text.Component",
                )),
            ),
            (
                "teleport player to \"here\"",
                Some(("\"here\"", "org.bukkit.Location", "java.lang.String")),
            ),
            (
                "teleport player to label()",
                Some(("label()", "org.bukkit.Location", "java.lang.String")),
            ),
            (
                "teleport player to (label())",
                Some(("label()", "org.bukkit.Location", "java.lang.String")),
            ),
            (
                "teleport label() to location of player",
                Some(("label()", "org.bukkit.entity.Entity", "java.lang.String")),
            ),
            (
                "set {_target} to \"here\"\r\n    teleport player to {_target}",
                Some(("{_target}", "org.bukkit.Location", "java.lang.String")),
            ),
            (
                "send needs_number(player)",
                Some(("player", "java.lang.Number", "org.bukkit.entity.Player")),
            ),
            (
                "send \"\u{1f98a}\" to numeric()",
                Some((
                    "numeric()",
                    "net.kyori.adventure.audience.Audience",
                    "java.lang.Number",
                )),
            ),
            (
                "teleport player to \"value %player%\"",
                Some((
                    "\"value %player%\"",
                    "org.bukkit.Location",
                    "java.lang.String",
                )),
            ),
            (
                "teleport player to \"value %not_a_valid_expression%\"",
                None,
            ),
            ("send \"message\" to label()", None),
            ("teleport player to {_unknown}", None),
            ("teleport player to", None),
            ("teleport player to label(", None),
        ];
        let uri = "file:///project/typed-diagnostics.sk".parse().unwrap();
        for (index, (body, expected)) in cases.into_iter().enumerate() {
            let source: std::sync::Arc<str> = format!("{header}{body}\r\n").into();
            let result = host
                .parse_document(
                    parser_wasm::DocumentParseRequest::new(
                        "file:///project",
                        "real-typed-diagnostics",
                        index as u64 + 1,
                        std::sync::Arc::clone(&source),
                    ),
                    Default::default(),
                )
                .unwrap();
            assert_eq!(
                result.execution_status,
                parser_wasm::DocumentExecutionStatus::Complete,
                "{body}"
            );
            assert!(
                result.component_failures.is_empty(),
                "{body}: {:?}",
                result.component_failures
            );
            assert!(
                result.fault_regions.is_empty(),
                "{body}: {:?}",
                result.fault_regions
            );
            let mut diagnostics = from_result(&uri, &result).unwrap();
            let semantic = super::super::semantic::Document::from_result(
                &result,
                std::sync::Arc::clone(&source),
                uri.clone(),
                std::sync::Arc::clone(&catalog),
            )
            .unwrap();
            diagnostics.extend(semantic.diagnostics(&result).unwrap());
            let typed=diagnostics.iter().filter(|diagnostic|matches!(&diagnostic.code,
                Some(NumberOrString::String(code)) if code=="parser.type-mismatch" || code=="semantic.variable-type-mismatch")).collect::<Vec<_>>();
            if let Some((bad, expected, actual)) = expected {
                assert_eq!(typed.len(), 1, "{body}: {diagnostics:#?}");
                let diagnostic = typed[0];
                let start = header.len() + body.rfind(bad).unwrap();
                assert_eq!(
                    diagnostic.range,
                    LineIndex::new(&source)
                        .range(&source, TextRange::new(start, start + bad.len()))
                        .unwrap(),
                    "{body}"
                );
                let data = diagnostic.data.as_ref().unwrap();
                assert_eq!(
                    data["expectedTypes"],
                    json!([expected]),
                    "{body}: {diagnostics:#?}"
                );
                assert_eq!(
                    data["actualTypes"],
                    json!([actual]),
                    "{body}: {diagnostics:#?}"
                );
            } else {
                assert!(typed.is_empty(), "{body}: {diagnostics:#?}");
                if !body.contains("not_a_valid_expression")
                    && !body.ends_with(" to")
                    && !body.ends_with("label(")
                {
                    assert!(diagnostics.is_empty(), "{body}: {diagnostics:#?}");
                }
            }
        }
        // A rejected intrinsic must not widen a restricted parse mode, replace
        // a compatible union, or retain nested parse receipts/context effects.
        use skript_parser::{
            ExpressionExpectedType, ExpressionParseRequest, ExpressionParserConfig,
            ExpressionRootMode as Mode, MappedSource,
        };
        let document = "file:///project/diagnostic-mode.sk";
        let transaction = host.begin_parse("file:///project", document, 900).unwrap();
        let modes = [
            (
                "\"here\"",
                vec!["org.bukkit.Location"],
                Mode::All,
                true,
                false,
            ),
            (
                "\"here\"",
                vec!["org.bukkit.Location"],
                Mode::ExpressionsOnly,
                false,
                false,
            ),
            (
                "\"here\"",
                vec!["org.bukkit.Location"],
                Mode::LiteralsOnly,
                false,
                false,
            ),
            ("\"here\"", vec!["java.lang.Object"], Mode::All, false, true),
            (
                "\"here\"",
                vec!["org.bukkit.Location", "java.lang.String"],
                Mode::All,
                false,
                true,
            ),
            (
                "\"here\"",
                vec!["fixture.UnknownType"],
                Mode::All,
                false,
                false,
            ),
            (
                "\"value %player%\"",
                vec!["org.bukkit.Location"],
                Mode::All,
                true,
                false,
            ),
            (
                "\"value %not_a_valid_expression%\"",
                vec!["org.bukkit.Location"],
                Mode::All,
                false,
                false,
            ),
        ];
        for (index, (text, expected, mode, mismatch, accepted)) in modes.into_iter().enumerate() {
            let root_expected = expected
                .iter()
                .map(|class| (*class).to_owned())
                .collect::<Vec<_>>();
            let source = MappedSource::identity(text);
            let result = host
                .parse_expression_in_parse(
                    &transaction,
                    parser_wasm::host::InvocationContext {
                        invocation_id: index as u64 + 1,
                        subscription_id: String::new(),
                        document_id: document.into(),
                        document_revision: 900,
                        expansion: None,
                        syntax_context: 0,
                    },
                    ExpressionParseRequest {
                        source: &source,
                        range: TextRange::new(0, text.len()),
                        expected_types: expected
                            .into_iter()
                            .map(|class| ExpressionExpectedType {
                                class_name: syntaxes::ClassName(class.into()),
                                plural: false,
                            })
                            .collect(),
                        context: skript_parser::ExpressionParseContext {
                            event_classes: vec![syntaxes::ClassName(
                                "org.bukkit.event.player.PlayerJoinEvent".into(),
                            )],
                            ..Default::default()
                        },
                    },
                    ExpressionParserConfig {
                        root_mode: mode,
                        ..Default::default()
                    },
                )
                .unwrap();
            assert!(result.failures.is_empty(), "{text}: {:?}", result.failures);
            assert_eq!(
                result.matches.selected.is_some(),
                accepted,
                "{text} {mode:?}: {result:#?}"
            );
            let found = result
                .matches
                .failure
                .as_ref()
                .and_then(|failure| failure.trace.as_ref())
                .is_some_and(|trace| {
                    let mut current=trace;
                    loop {
                        if current.frame.as_ref().is_some_and(|frame|frame.role!=skript_parser::FailureFrameRole::SemanticCandidate){return false;}
                        let Some(cause)=current.cause.as_deref()else{break;};current=cause;
                    }
                    trace.root_cause().failure.reasons.iter().any(|reason| {
                        matches!(
                            reason,
                            skript_parser::PatternFailureReason::TypeMismatch {expected,actual}
                                if expected==&root_expected && actual==&vec!["java.lang.String".to_owned()]
                        )
                    })
                });
            assert_eq!(found, mismatch, "{text} {mode:?}: {result:#?}");
            if !accepted {
                assert!(result.effects.parse_results.is_empty(), "{text}");
                assert!(result.effects.parse_requests.is_empty(), "{text}");
                assert!(result.effects.context_updates.is_empty(), "{text}");
            }
        }
        transaction.cancel().unwrap();
    }

    #[test]
    fn original_positions_cover_utf16_crlf_empty_lines_and_eof() {
        let source = "日本😀x\r\n\r\n終";
        let index = LineIndex::new(source);
        assert_eq!(
            index.position(source, "日本😀".len()).unwrap(),
            Position::new(0, 4)
        );
        assert_eq!(
            index.position(source, "日本😀x".len()).unwrap(),
            Position::new(0, 5)
        );
        assert!(index.position(source, "日本😀x\r".len()).is_err());
        assert_eq!(
            index.position(source, "日本😀x\r\n".len()).unwrap(),
            Position::new(1, 0)
        );
        assert_eq!(
            index.position(source, source.len()).unwrap(),
            Position::new(2, 1)
        );
        assert!(index.position(source, 1).is_err());
        assert!(index.position(source, source.len() + 1).is_err());
        assert_eq!(
            LineIndex::new("").position("", 0).unwrap(),
            Position::new(0, 0)
        );
    }
    #[test]
    fn macro_origins_use_original_ranges_and_preserve_other_locations() {
        let uri = "file:///project/example.sk".parse().unwrap();
        let diagnostics = project(
            &uri,
            "日本😀\n定義",
            &[Problem {
                stage: skript_analysis::DiagnosticStage::AstMacro,
                code: "expanded".into(),
                severity: Severity::Error,
                message: "expanded failure".into(),
                ranges: vec![TextRange::new(6, 10)],
                related: vec![("Also originates here".into(), TextRange::new(11, 17))],
                data: None,
                rejected: vec![],
            }],
        )
        .unwrap();
        let diagnostic = &diagnostics[0];
        assert_eq!(
            diagnostic.range,
            Range::new(Position::new(0, 2), Position::new(0, 4))
        );
        assert_eq!(
            diagnostic.related_information.as_ref().unwrap()[0]
                .location
                .range,
            Range::new(Position::new(1, 0), Position::new(1, 2))
        );
    }
}
