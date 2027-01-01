//! Declaration checks must agree with dispatch and editor lookups.
use super::*;
use crate::bindings::nlaocs::skript_parser_addon::types::{
    CaptureParserBinding, RegisteredSyntaxHandler,
};
use std::path::Path;
use syntaxes::{CatalogParts, ClassName, CommonSyntax, Pattern};

const RANDOM: &str = "core.expression.expr-random-number";
const EXPRESSION: &str = "host.expression";
const CONDITION: &str = "host.condition";
const CORE: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../artifacts/core-library.wasm"
));

static CATALOG: LazyLock<Catalog> = LazyLock::new(|| {
    ssg::load(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/type-parser-versions/skript-2.15.4"),
    )
    .unwrap()
    .into_catalog()
});

fn random() -> &'static Syntax {
    CATALOG
        .syntaxes()
        .iter()
        .find(|syntax| {
            matches!(syntax, Syntax::Expression(expr) if expr.common.element_class.as_str()
            == "ch.njol.skript.expressions.ExprRandomNumber")
        })
        .unwrap()
}

fn variant(edit: impl FnOnce(&mut CommonSyntax)) -> Syntax {
    let mut syntax = random().clone();
    let Syntax::Expression(expr) = &mut syntax else {
        unreachable!()
    };
    expr.common.registration_order = CATALOG
        .syntaxes()
        .iter()
        .filter(|s| matches!(s, Syntax::Expression(_)))
        .count();
    edit(&mut expr.common);
    syntax
}

fn catalog(rows: Vec<Syntax>) -> Arc<Catalog> {
    let source = &*CATALOG;
    let mut syntaxes = source.syntaxes().to_vec();
    let id = random().registration_id();
    if !rows.iter().any(|s| s.registration_id() == id) {
        syntaxes.retain(|s| s.registration_id() != id);
    }
    syntaxes.extend(rows.into_iter().filter(|s| s.registration_id() != id));
    Arc::new(Catalog::new(CatalogParts {
        syntaxes,
        converters: source.converters().to_vec(),
        comparators: source.comparators().to_vec(),
        event_values: source.event_values().to_vec(),
        properties: source.properties().to_vec(),
        operators: source.operators().to_vec(),
        operations: source.operations().clone(),
        differences: source.differences().to_vec(),
        classes: source.classes().to_vec(),
        aliases: source.aliases().clone(),
        plural_rules: source.plural_rules().clone(),
        language: source
            .language_entries()
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect(),
    }))
}

fn start(catalog: Arc<Catalog>) -> ParserHost {
    let start = std::time::Instant::now();
    let result = ParserHost::new(
        CORE,
        HostConfig {
            syntax_catalog: Some(catalog),
            runtime_profile: RuntimeProfile {
                skript_version: Some("2.15.4".into()),
                ..Default::default()
            },
            ..Default::default()
        },
    );
    eprintln!("Core initialization {:?}", start.elapsed());
    result.expect("CoreLibrary must initialize")
}

fn other_definition(provider: &str) -> Syntax {
    variant(|row| {
        row.addon.name = provider.into();
        row.element_class = ClassName("example.alternate.ExprRandomNumber".into());
        row.definition_id =
            format!("expression:{}:alternate", provider.to_ascii_lowercase()).into();
        row.registration_id = format!("{}:numbers:0", row.definition_id.as_str()).into();
    })
}

#[test]
fn suffix_validation_counts_distinct_definitions_within_the_owner_scope() {
    let host = start(Arc::new(CATALOG.clone()));
    let base = random();
    let mut manifest = host.components[0].manifest.clone();
    manifest
        .registered_syntax_handlers
        .retain(|handler| handler.handler_id == RANDOM);
    assert_eq!(manifest.registered_syntax_handlers.len(), 1);
    let repeated = variant(|row| {
        row.registration_id = format!(
            "{}:1",
            base.registration_id().as_str().strip_suffix(":0").unwrap()
        )
        .into();
    });
    for (owner, rows, count) in [
        (CORE_LIBRARY_COMPONENT_ID, vec![], (0, 0)),
        (CORE_LIBRARY_COMPONENT_ID, vec![base.clone()], (1, 1)),
        (
            CORE_LIBRARY_COMPONENT_ID,
            vec![base.clone(), repeated],
            (1, 2),
        ),
        (
            CORE_LIBRARY_COMPONENT_ID,
            vec![base.clone(), other_definition("Skript")],
            (2, 2),
        ),
        (
            "example.unscoped",
            vec![base.clone(), other_definition("Example")],
            (2, 2),
        ),
    ] {
        manifest.component_id = owner.into();
        let expected: Vec<_> = rows
            .iter()
            .map(|s| s.registration_id().as_str().to_owned())
            .collect();
        let catalog = catalog(rows);
        let validation = validate_manifest_catalog_bindings(&manifest, &catalog);
        let (definitions, registrations) = resolve_registered_handler_target(
            &manifest.registered_syntax_handlers[0],
            Some(&catalog),
            owner == CORE_LIBRARY_COMPONENT_ID,
        );
        eprintln!(
            "{owner} definitions={definitions:?} registrations={registrations:?} validation={validation:?}"
        );
        assert_eq!((definitions.len(), registrations.len()), count);
        if count.0 > 1 {
            let err = validation.unwrap_err();
            assert!(matches!(err, HostError::InvalidManifest { .. }));
            assert!(err.to_string().contains(".ExprRandomNumber"));
        } else {
            validation.unwrap();
            assert_eq!(registrations, expected);
            let host = start(catalog);
            let core = &host.components[0];
            let handler = core
                .manifest
                .registered_syntax_handlers
                .iter()
                .find(|h| h.handler_id == RANDOM)
                .unwrap();
            let matches: Vec<_> = host
                .config
                .syntax_catalog
                .as_ref()
                .unwrap()
                .syntaxes()
                .iter()
                .filter(|s| {
                    registered_handler_target_matches(
                        core,
                        handler,
                        s.definition_id().as_str(),
                        s.registration_id().as_str(),
                        None,
                    )
                })
                .map(|s| s.registration_id().as_str())
                .collect();
            assert_eq!(matches, expected);
            assert!(
                core.registered_handler_bindings
                    .iter()
                    .any(|binding| !binding.registration_ids.is_empty())
            );
        }
    }
}

#[test]
fn foreign_suffix_does_not_block_or_receive_the_core_random_handler() {
    let foreign = other_definition("Example");
    let catalog = catalog(vec![random().clone(), foreign.clone()]);
    let control = start(Arc::new(CATALOG.clone()));
    let manifest = &control.components[0].manifest;
    let declaration = manifest
        .registered_syntax_handlers
        .iter()
        .find(|h| h.handler_id == RANDOM)
        .unwrap();
    let validation = validate_manifest_catalog_bindings(manifest, &catalog);
    let resolved = resolve_registered_handler_target(declaration, Some(&catalog), true);
    eprintln!("core random validation={validation:?} resolved={resolved:?}");
    assert_eq!(resolved.0, [random().definition_id().as_str()]);
    assert_eq!(resolved.1, [random().registration_id().as_str()]);
    let mut host = start(catalog);
    validation.unwrap();
    let component = &host.components[0];
    let binding = component
        .registered_handler_bindings
        .iter()
        .find(|b| b.handler_id == RANDOM)
        .unwrap();
    assert_eq!(binding.definition_ids, [random().definition_id().as_str()]);
    assert_eq!(
        binding.registration_ids,
        [random().registration_id().as_str()]
    );
    let handler = component
        .manifest
        .registered_syntax_handlers
        .iter()
        .find(|h| h.handler_id == RANDOM)
        .unwrap();
    assert!(!registered_handler_target_matches(
        component,
        handler,
        foreign.definition_id().as_str(),
        foreign.registration_id().as_str(),
        None
    ));
    let document = "file:///workspace/random.sk";
    let tx = host.begin_parse("file:///workspace", document, 1).unwrap();
    let text = "1 random integer between 1 and 2";
    let source = MappedSource::identity(text);
    let result = host
        .parse_expression_in_parse(
            &tx,
            InvocationContext {
                invocation_id: 1,
                subscription_id: String::new(),
                document_id: document.into(),
                document_revision: 1,
                expansion: None,
                syntax_context: 7,
            },
            skript_parser::ExpressionParseRequest {
                source: &source,
                range: skript_parser::TextRange::new(0, text.len()),
                expected_types: vec![skript_parser::ExpressionExpectedType {
                    class_name: ClassName("java.lang.Object".into()),
                    plural: true,
                }],
                context: skript_parser::ExpressionParseContext {
                    syntax_context: 7,
                    ..Default::default()
                },
            },
            skript_parser::ExpressionParserConfig::default(),
        )
        .unwrap();
    assert!(result.failures.is_empty());
    let node = result.matches.selected.unwrap().node;
    assert!(
        matches!(node.kind, skript_parser::ExpressionNodeKind::Registered { ref registration_id, pattern_index: 0,.. } if registration_id == random().registration_id().as_str())
    );
    assert_eq!(
        node.return_type.as_ref().map(ClassName::as_str),
        Some("java.lang.Long")
    );
    assert_eq!(
        node.metadata
            .get("nlaocs.core-library/semantic-mode")
            .map(String::as_str),
        Some("random-number")
    );
    tx.cancel().unwrap();
}

fn capture_row() -> Syntax {
    variant(|row| {
        row.element_class = ClassName("example.ExprPair".into());
        row.definition_id = String::from("expression:skript:pair").into();
        row.registration_id = String::from("expression:skript:pair:fixture:0").into();
        row.patterns = [
            "pair %objects% with %objects%",
            "other %objects% and %objects%",
        ]
        .map(|source| Pattern {
            source: source.into(),
            parsed: syntax_pattern_parser::syntax::parse(source, CATALOG.plural_rules()).unwrap(),
        })
        .to_vec();
    })
}

fn handler(id: &str, patterns: &[u64], routes: &[(u64, &str)]) -> RegisteredSyntaxHandler {
    RegisteredSyntaxHandler {
        handler_id: id.to_owned(),
        kind: SyntaxKind::Expression,
        phase: HookPhase::Expression,
        targets: vec![RegisteredSyntaxHandlerTarget::ClassSuffix(
            ".ExprPair".into(),
        )],
        pattern_indices: patterns.to_vec(),
        pattern_sources: vec![],
        required_tags: vec![],
        forbidden_tags: vec![],
        marks: vec![],
        capture_parsers: routes
            .iter()
            .map(|&(capture_index, parser_id)| CaptureParserBinding {
                capture_index,
                parser_id: parser_id.into(),
                required: true,
                options: vec![],
            })
            .collect(),
        context_requirements: vec![],
    }
}

fn routes(bindings: Vec<RegisteredCaptureBinding>) -> Vec<(usize, String)> {
    bindings
        .into_iter()
        .map(|b| (b.capture_index, b.parser_id))
        .collect()
}

fn check_capture_routes(
    handlers: Vec<RegisteredSyntaxHandler>,
    expected: [Vec<(usize, &str)>; 2],
    duplicate: Option<&str>,
) {
    let row = capture_row();
    let catalog = catalog(vec![random().clone(), row.clone()]);
    let mut host = start(Arc::clone(&catalog));
    let mut manifest = host.components[0].manifest.clone();
    manifest.registered_syntax_handlers.extend(handlers);
    let validation = validate_manifest(&manifest, &host.capabilities);
    eprintln!("capture validation={validation:?}");
    if let Err(error) = validation {
        let duplicate = duplicate.expect("valid capture routes");
        let HostError::InvalidManifest { message } = error else {
            panic!("wrong rejection stage")
        };
        for detail in ["h0", "capture 0", EXPRESSION, duplicate] {
            assert!(message.contains(detail), "{message}");
        }
        return;
    }
    validate_manifest_catalog_bindings(&manifest, &catalog).unwrap();
    let component = &mut host.components[0];
    component.registered_handler_bindings =
        resolve_registered_handler_bindings(&manifest, Some(&catalog));
    component.manifest = manifest;
    assert!(host.completion_candidate_bindings_are_closed());
    let Syntax::Expression(expr) = &row else {
        unreachable!()
    };
    let definition_id = row.definition_id().as_str();
    let registration_id = row.registration_id().as_str();
    let lookups = [0, 1].map(|index| {
        registered_capture_bindings(
            &host.components,
            RegisteredSyntaxIdentity {
                kind: CatalogSyntaxKind::Expression,
                definition_id,
                registration_id,
                pattern_index: Some(index),
                pattern_source: Some(&expr.common.patterns[index].source),
                tags: None,
                mark: Some(0),
                dynamic_handler: None,
            },
            Some(&catalog),
        )
        .map(routes)
    });
    let completion = host
        .completion_expression_capture_bindings(definition_id, registration_id)
        .map(routes);
    eprintln!("lookups={lookups:?} completion={completion:?}");
    assert!(duplicate.is_none(), "an invalid capture was admitted");
    let expected = expected.map(|pairs| {
        pairs
            .into_iter()
            .map(|(i, id)| (i, id.to_owned()))
            .collect::<Vec<_>>()
    });
    assert_eq!(lookups.map(Result::unwrap), expected);
    assert_eq!(
        completion,
        (expected[0] == expected[1]).then(|| expected[0].clone())
    );
}

#[test]
fn one_capture_is_visible_to_lookup_and_completion() {
    let route = vec![(0, EXPRESSION)];
    check_capture_routes(
        vec![handler("h0", &[], &[(0, EXPRESSION)])],
        [route.clone(), route],
        None,
    );
}

#[test]
fn repeated_capture_is_invalid_even_for_identical_parsers() {
    check_capture_routes(
        vec![handler("h0", &[], &[(0, EXPRESSION), (0, EXPRESSION)])],
        [vec![], vec![]],
        Some(EXPRESSION),
    );
}

#[test]
fn a_handler_cannot_assign_two_parsers_to_one_capture() {
    check_capture_routes(
        vec![handler("h0", &[], &[(0, EXPRESSION), (0, CONDITION)])],
        [vec![], vec![]],
        Some(CONDITION),
    );
}

#[test]
fn pattern_specific_routes_do_not_justify_a_single_completion_parser() {
    check_capture_routes(
        vec![
            handler("h0", &[0], &[(0, EXPRESSION)]),
            handler("h1", &[1], &[(0, CONDITION)]),
        ],
        [vec![(0, EXPRESSION)], vec![(0, CONDITION)]],
        None,
    );
}

#[test]
fn distinct_capture_indices_keep_independent_parsers() {
    let route = vec![(0, EXPRESSION), (1, CONDITION)];
    check_capture_routes(
        vec![handler("h0", &[], &[(0, EXPRESSION), (1, CONDITION)])],
        [route.clone(), route],
        None,
    );
}
