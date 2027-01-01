//! The selected effect, its parsed children and Core's change metadata must
//! agree on the same source occurrences. Expected offsets are in the statement.
use super::*;
mod families;
mod named_changes;
use serde_json::{Value, json};
use skript_parser::{
    EffectCandidate, ParsedCaptureStatus, ParsedCaptureValue, PatternCapture, SectionBodyNode,
    SourceOrigin, StructureBody, StructureDocumentNode, TextRange, TypeCaptureState,
};
use std::{env, path::Path};

const CORE: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../artifacts/core-library.wasm"
));
const CHANGE: &str = "nlaocs.core-library/skript.semantic.variable-change";
const PREFIX: &str = "on load:\r\n    # \u{1f340}\r\n    set {_x} to 1\r\n    ";

#[derive(Clone, Copy)]
struct Slot(usize, &'static str, usize);
#[derive(Clone, Copy)]
struct Case(&'static str, usize, &'static str, Slot, Option<Slot>);

const INCREASE: Case = Case(
    "increase {_x} by 5",
    1,
    "add",
    Slot(0, "{_x}", 9),
    Some(Slot(1, "5", 17)),
);
const DECREASE: Case = Case(
    "decrease {_x} by 5",
    6,
    "remove",
    Slot(0, "{_x}", 9),
    Some(Slot(1, "5", 17)),
);
const CASES: &[Case] = &[
    Case(
        "add 5 to {_x}",
        0,
        "add",
        Slot(1, "{_x}", 9),
        Some(Slot(0, "5", 4)),
    ),
    INCREASE,
    Case(
        "give {_x} 5",
        2,
        "add",
        Slot(0, "{_x}", 5),
        Some(Slot(1, "5", 10)),
    ),
    Case(
        "set {_x} to 5",
        3,
        "set",
        Slot(0, "{_x}", 4),
        Some(Slot(1, "5", 12)),
    ),
    Case(
        "remove all 5 from {_xs::*}",
        4,
        "remove-all",
        Slot(1, "{_xs::*}", 18),
        Some(Slot(0, "5", 11)),
    ),
    Case(
        "subtract 5 from {_x}",
        5,
        "remove",
        Slot(1, "{_x}", 16),
        Some(Slot(0, "5", 9)),
    ),
    Case(
        "reduce {_x} by 5",
        6,
        "remove",
        Slot(0, "{_x}", 7),
        Some(Slot(1, "5", 15)),
    ),
    Case("delete {_x}", 7, "delete", Slot(0, "{_x}", 7), None),
    Case("reset {_x}", 8, "reset", Slot(0, "{_x}", 6), None),
    Case(
        "add {_x} to {_x}",
        0,
        "add",
        Slot(1, "{_x}", 12),
        Some(Slot(0, "{_x}", 4)),
    ),
    Case(
        "increase {_x} by {_x}",
        1,
        "add",
        Slot(0, "{_x}", 9),
        Some(Slot(1, "{_x}", 17)),
    ),
    Case(
        "set {_x} to \"\"",
        3,
        "set",
        Slot(0, "{_x}", 4),
        Some(Slot(1, "\"\"", 12)),
    ),
];

fn occurrence(effect: &EffectCandidate, source: &str, Slot(index, text, start): Slot) -> Value {
    let mut captures = effect
        .parsed_captures
        .iter()
        .filter(|c| c.capture_index == index);
    let parsed = &captures.next().expect("missing child").result;
    assert!(captures.next().is_none());
    assert_eq!(parsed.status, ParsedCaptureStatus::Success);
    assert_eq!(parsed.parser_id, "host.expression");
    let Some(ParsedCaptureValue::Expression(expression)) = &parsed.value else {
        panic!("expected an expression at {index}");
    };
    let summary = parsed.summary.as_ref().unwrap();
    assert_eq!(summary.return_type, expression.return_type);
    assert_eq!(summary.multiplicity, expression.multiplicity);
    assert!(summary.default_expression.is_none());
    let raw = effect
        .matched
        .matched
        .captures
        .iter()
        .find(|c| c.capture_index() == index)
        .unwrap();
    let PatternCapture::TypeExpression {
        state: TypeCaptureState::Explicit,
        span,
        value,
        ..
    } = raw
    else {
        panic!("expected an explicit typed capture");
    };
    assert_eq!(value, text);
    assert_eq!(span.mapped, parsed.span.mapped);
    assert_eq!(expression.span.mapped, parsed.span.mapped);
    let range = TextRange::new(PREFIX.len() + start, PREFIX.len() + start + text.len());
    assert_eq!(span.mapped.virtual_range, range);
    assert_eq!(span.mapped.origins, [SourceOrigin::exact(range, None)]);
    assert_eq!(range.slice(source), Some(text));
    let line_start = source[..range.start].rfind('\n').unwrap() + 1;
    assert_eq!(source[..line_start].matches('\n').count(), 3);
    let columns = [range.start, range.end].map(|i| source[line_start..i].encode_utf16().count());
    assert_eq!(columns, [4 + start, 4 + start + text.len()]);
    json!({
        "index": index, "text": text, "bytes": [range.start, range.end], "utf16": columns,
        "kind": summary.kind,"type":summary.return_type.as_ref().map(|t|t.as_str()),
        "multiplicity":format!("{:?}",summary.multiplicity)
    })
}

fn parse(host: &mut ParserHost, name: &str, version: u64, text: &str) -> DocumentParseResult {
    let probe = Probe::default();
    host.components[0].store.data_mut().catalog_measurement = Some(probe.clone());
    let result = host
        .parse_document(
            DocumentParseRequest::new(
                "file:///workspace",
                format!("file:///workspace/{name}.sk"),
                version,
                format!("{PREFIX}{text}\r\n"),
            ),
            DocumentParserConfig::default(),
        )
        .unwrap();
    host.components[0].store.data_mut().catalog_measurement = None;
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
    let key = "core.effect-semantics";
    let physical = probe
        .take_all()
        .hooks
        .get(key)
        .map_or(0, |sample| sample.calls);
    let retained = result
        .syntax_calls
        .iter()
        .filter(|c| c.component_id == CORE_LIBRARY_COMPONENT_ID && c.subscription_id == key)
        .map(|c| c.origin)
        .collect::<Vec<_>>();
    println!(
        "{name} v{version} {text:?}, incl. setup: physical {physical} retained {retained:?}, syntax diagnostics {}",
        result.syntax.diagnostics.len()
    );
    assert!(
        physical
            >= retained
                .iter()
                .filter(|o| **o == HookCallOrigin::Executed)
                .count() as u64
    );
    assert!(!retained.contains(&HookCallOrigin::Attempted));
    result
}

fn selected(result: &DocumentParseResult) -> Option<&EffectCandidate> {
    let body = result
        .syntax
        .roots
        .iter()
        .find_map(|item| {
            let StructureDocumentNode::Structure(root) = item else {
                return None;
            };
            let StructureBody::Trigger(body) = &root.selected.as_ref()?.body else {
                return None;
            };
            Some(body)
        })
        .expect("the event must be available");
    let mut selected = body.iter().filter_map(|item| {
        let SectionBodyNode::Effect(effect) = item else {
            return None;
        };
        effect.selected.as_ref()
    });
    let setup = selected
        .next()
        .expect("the initial assignment must be selected");
    assert!(setup.matched.matched.span.mapped.virtual_range.end <= PREFIX.len());
    assert_eq!(
        serde_json::from_str::<Value>(&setup.metadata[CHANGE]).unwrap()["mode"],
        "set"
    );
    let target = selected.next();
    assert!(selected.next().is_none());
    target
}

fn check(
    result: &DocumentParseResult,
    row: &Syntax,
    Case(input, pattern, mode, target, value): Case,
) -> Value {
    let effect = selected(result).unwrap_or_else(|| panic!("unselected {input}"));
    let matched = &effect.matched;
    assert_eq!(matched.registration_id, row.registration_id().as_str());
    assert_eq!(matched.definition_id, row.definition_id().as_str());
    assert_eq!(matched.pattern_index, pattern);
    assert_eq!(
        matched.pattern,
        row.common().unwrap().patterns[pattern].source
    );
    let semantic: Value = serde_json::from_str(&effect.metadata[CHANGE]).unwrap();
    assert_eq!(semantic["mode"], mode);
    assert_eq!(semantic["targetCapture"], target.0);
    assert_eq!(
        semantic.get("valueCapture"),
        Some(&json!(value.map(|v| v.0)))
    );
    assert_eq!(
        effect.parsed_captures.len(),
        1 + usize::from(value.is_some())
    );
    let source = result.source.original();
    let changed = occurrence(effect, source, target);
    let changer = value.map(|v| occurrence(effect, source, v));
    if let Some((a, b, c, d)) = match input {
        "add {_x} to {_x}" => Some(([57, 61], [16, 20], [49, 53], [8, 12])),
        "increase {_x} by {_x}" => Some(([54, 58], [13, 17], [62, 66], [21, 25])),
        _ => None,
    } {
        assert_eq!(changed["bytes"], json!(a));
        assert_eq!(changed["utf16"], json!(b));
        let v = changer.as_ref().unwrap();
        assert_eq!(v["bytes"], json!(c));
        assert_eq!(v["utf16"], json!(d));
    }
    let observed = json!({"pattern":pattern,"mode":mode,"changed":changed,"changer":changer});
    println!("selected {input:?}: {observed}");
    observed
}

fn exercise(snapshot: ssg::Snapshot, version: &str, schema: u32) {
    assert_eq!(snapshot.manifest().schema_version, schema);
    let catalog = Arc::new(snapshot.into_catalog());
    let row = catalog
        .syntaxes()
        .iter()
        .find(|s| {
            syntax_element_class(s)
                .is_some_and(|c| c.as_str() == "ch.njol.skript.effects.EffChange")
                && syntax_is_owned_by_skript(s)
        })
        .unwrap();
    let common = row.common().unwrap();
    assert_eq!(common.addon.version, version);
    assert_eq!(common.patterns.len(), 9);
    let start = Instant::now();
    let mut host = ParserHost::new(
        CORE,
        HostConfig {
            syntax_catalog: Some(catalog.clone()),
            ..HostConfig::default()
        },
    )
    .unwrap();
    println!(
        "Skript {version} schema {schema}, Core {:?}, {} {:?}",
        start.elapsed(),
        row.registration_id().as_str(),
        common
            .patterns
            .iter()
            .map(|p| p.source.as_str())
            .collect::<Vec<_>>()
    );
    assert_eq!(
        host.config.runtime_profile.skript_version.as_deref(),
        Some(version)
    );
    let mut fresh = None;
    for (index, &case) in CASES.iter().enumerate() {
        let result = parse(&mut host, &format!("change-{index}"), 1, case.0);
        let observed = check(&result, row, case);
        if case.0 == INCREASE.0 {
            fresh = Some(observed);
        }
    }
    let result = parse(&mut host, "decrease", 1, DECREASE.0);
    if version == "2.6.4" {
        assert!(
            !selected(&result).is_some_and(|effect| effect.matched.registration_id
                == row.registration_id().as_str()
                && effect.matched.pattern_index == 6)
        );
    } else {
        check(&result, row, DECREASE);
    }
    let incomplete = parse(&mut host, "editing", 1, "increase {_x} by ");
    assert!(!selected(&incomplete).is_some_and(|effect| effect.metadata.contains_key(CHANGE)));
    let repaired = parse(&mut host, "editing", 2, INCREASE.0);
    assert_eq!(check(&repaired, row, INCREASE), fresh.unwrap());
    if schema == 5 {
        check_bounds(&mut host, version);
    }
}

fn check_bounds(host: &mut ParserHost, version: &str) {
    let text = "random integer from 2 to 7";
    let document_id = "file:///workspace/bounds.sk";
    let tx = host
        .begin_parse("file:///workspace", document_id, 1)
        .unwrap();
    let result = host
        .parse_expression_in_parse(
            &tx,
            InvocationContext {
                invocation_id: 1,
                subscription_id: String::new(),
                document_id: document_id.into(),
                document_revision: 1,
                expansion: None,
                syntax_context: 0,
            },
            ExpressionParseRequest {
                source: &MappedSource::identity(text),
                range: TextRange::new(0, text.len()),
                expected_types: vec![skript_parser::ExpressionExpectedType {
                    class_name: ClassName("java.lang.Number".into()),
                    plural: false,
                }],
                context: ExpressionParseContext::default(),
            },
            ExpressionParserConfig::default(),
        )
        .unwrap();
    tx.cancel().unwrap();
    assert!(result.failures.is_empty());
    let node = result.matches.selected.unwrap().node;
    assert!(matches!(
        &node.kind,
        ExpressionNodeKind::Registered { element_class, pattern_index: 0, .. }
            if element_class.as_str() == "ch.njol.skript.expressions.ExprRandomNumber"
    ));
    let offset = usize::from(version == "2.15.4");
    if offset == 1 {
        assert!(node.tags.iter().any(|tag| tag.value == "integer"));
        assert!(matches!(
            &node.captures[0],
            PatternCapture::TypeExpression {
                state: TypeCaptureState::Null,
                ..
            }
        ));
    } else {
        assert_eq!(node.mark, 1);
    }
    let bounds = node
        .parsed_capture_refs()
        .map(|child| (child.capture_index(), child.span().mapped.virtual_range))
        .collect::<Vec<_>>();
    println!("{version} {text:?} {bounds:?}");
    assert_eq!(
        bounds,
        [
            (offset, TextRange::new(20, 21)),
            (offset + 1, TextRange::new(25, 26))
        ]
    );
}

#[test]
fn change_roles_follow_the_matched_occurrence() {
    for (name, version) in [
        ("skript-2.15.4", "2.15.4"),
        ("skript-2.6.4-mc-1.12.2", "2.6.4"),
    ] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data/type-parser-versions")
            .join(name);
        exercise(ssg::load(path).unwrap(), version, 5);
    }
}

#[test]
#[ignore = "requires current and legacy standard snapshots"]
fn captured_change_roles_follow_the_matched_occurrence() {
    for (var, version) in [
        ("SKRIPT_CHANGE_CURRENT", "2.15.4"),
        ("SKRIPT_CHANGE_LEGACY", "2.6.4"),
    ] {
        let path = env::var_os(var).expect(var);
        exercise(ssg::load_for_parsing(path).unwrap(), version, 7);
    }
}
