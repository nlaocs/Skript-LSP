#![cfg(feature = "guest")]
use skript_addon_sdk::{inputs::*, wit::*};

static PAIR: Pattern = Pattern {
    index: 0,
    source: "%objects% <.*> %objects%",
    action: "pair",
    version: "1",
    provider_version: None,
    definition: "pair",
    registration: "pair:0",
    slots: &[
        typed("first", 0),
        Slot::regex("separator", 1, ".*"),
        typed("last", 2),
    ],
};
const fn typed(name: &'static str, index: u64) -> Slot {
    Slot {
        name,
        index,
        kind: Kind::Expression {
            spelling: "objects",
            alternatives: &[("object", true)],
            nullable: false,
            literals: true,
            expressions: true,
            time: 0,
        },
    }
}
fn span() -> MappedSpan {
    MappedSpan {
        virtual_range: TextRange { start: 3, end: 3 },
        origins: vec![],
    }
}
fn raw(capture_index: u64, state: TypeCaptureState) -> EffectCapture {
    EffectCapture::Expression(EffectExpressionCapture {
        capture_index,
        state,
        expression: "objects".into(),
        pattern_span: TextRange { start: 0, end: 9 },
        value: String::new(),
        span: span(),
        alternative_index: None,
        resolution_id: None,
    })
}
fn parsed(capture_index: u64, status: ParseResultStatus) -> ParsedCapture {
    ParsedCapture {
        capture_index,
        parser_id: "host.expression".into(),
        status,
        text: String::new(),
        span: span(),
        expected_types: vec![],
        summary: None,
        attachments: vec![],
        diagnostics: vec![],
    }
}

#[test]
fn sparse_occurrences_are_borrowed_by_original_index() {
    let raw = [
        raw(2, TypeCaptureState::Explicit),
        raw(0, TypeCaptureState::Explicit),
    ];
    let children = [
        parsed(2, ParseResultStatus::Success),
        parsed(0, ParseResultStatus::Partial),
    ];
    let view = Inputs::new(&PAIR, &raw, &children).unwrap();
    let first = view.expression("first").unwrap();
    assert!(std::ptr::eq(first.parsed, &children[1]));
    assert!(std::ptr::eq(
        first.parsed,
        view.expression("first").unwrap().parsed
    ));
    assert_eq!(view.expression("last").unwrap().parsed.capture_index, 2);
    assert!(matches!(
        view.regex("separator"),
        Err(InputError::Missing(1))
    ));
    assert!(matches!(
        Inputs::new(&PAIR, &raw, &children[..1])
            .unwrap()
            .value("first"),
        Err(InputError::Missing(0))
    ));
    assert!(matches!(
        Inputs::new(&PAIR, &raw, &[children[1].clone(), children[1].clone()]),
        Err(InputError::Duplicate(0))
    ));
    assert!(matches!(
        Inputs::new(&PAIR, &[raw[0].clone(), raw[0].clone()], &[]),
        Err(InputError::Duplicate(2))
    ));
    assert!(matches!(view.regex("first"), Err(InputError::WrongKind)));
}

#[test]
fn absence_empty_text_and_incomplete_parsing_are_distinct() {
    let values = [
        raw(0, TypeCaptureState::Omitted),
        raw(2, TypeCaptureState::Null),
        EffectCapture::Regex(EffectRegexCapture {
            capture_index: 1,
            pattern_span: TextRange { start: 10, end: 14 },
            value: String::new(),
            span: span(),
        }),
    ];
    let view = Inputs::new(&PAIR, &values, &[]).unwrap();
    assert!(matches!(view.value("first"), Ok(Value::Omitted(_))));
    assert!(matches!(view.value("last"), Ok(Value::Null(_))));
    let empty = view.optional_regex("separator").unwrap().unwrap();
    let skipped = Inputs::new(&PAIR, &values[..2], &[]).unwrap();
    assert!(skipped.optional_regex("separator").unwrap().is_none());
    assert!(matches!(
        skipped.optional_regex("first"),
        Err(InputError::WrongKind)
    ));
    assert_eq!(empty.text, "");
    assert_eq!(empty.span.virtual_range.start, empty.span.virtual_range.end);
    assert!(empty.parsed.is_none());
    for status in [
        ParseResultStatus::Partial,
        ParseResultStatus::Failed,
        ParseResultStatus::Success,
    ] {
        let children = [parsed(0, status)];
        let values = [raw(0, TypeCaptureState::Explicit)];
        let view = Inputs::new(&PAIR, &values, &children).unwrap();
        assert_eq!(view.expression("first").unwrap().parsed.status, status);
        let values = [raw(0, TypeCaptureState::Default)];
        let view = Inputs::new(&PAIR, &values, &children).unwrap();
        assert!(matches!(view.value("first"), Ok(Value::Default(_))));
    }
}
