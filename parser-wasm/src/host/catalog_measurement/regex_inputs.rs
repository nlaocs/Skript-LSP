//! Exercise static registrations with just one owner of each regex.
use super::*;
use skript_parser::{RawTreeOptions, parse_raw_tree};
use std::{env, fs, path::PathBuf};
use syntaxes::{CatalogParts, Pattern};

const EXPR: &str = "example:Expression:0";
const OTHER: &str = "other:Expression:0";
const EFFECT: &str = "example:Effect:0";
const PARENT: &str = "example.route";
const STANDARD: &[&str] = &["probe <.+>", "check <.+>", "other <.+>"];

fn fixture(route: &str, patterns: &[&str], version: &str) -> ParserHost {
    let source = change_control::catalog();
    let mut rows = source.syntaxes().to_vec();
    let configure = |c: &mut syntaxes::CommonSyntax, class: &str, id: &str, sources: &[&str]| {
        c.element_class = ClassName(format!("example.route.{class}"));
        c.definition_id = DefinitionId(id.strip_suffix(":0").unwrap().into());
        c.registration_id = RegistrationId(id.into());
        c.addon.name = if id == OTHER { "Other" } else { "Example" }.into();
        c.addon.version = if id == EFFECT { "1.0" } else { version }.into();
        c.patterns = sources
            .iter()
            .map(|s| Pattern {
                source: (*s).into(),
                parsed: syntax_pattern_parser::syntax::parse(s, source.plural_rules()).unwrap(),
            })
            .collect();
    };
    let mut expr = source
        .expressions()
        .find(|e| {
            e.common
                .element_class
                .as_str()
                .ends_with(".ExprRandomNumber")
        })
        .unwrap()
        .clone();
    expr.return_type = Some(ClassName("java.lang.Number".into()));
    expr.return_type_state = ReturnTypeState::Static;
    expr.possible_return_types = vec![expr.return_type.clone().unwrap()];
    expr.possible_return_types_state = PossibleReturnTypesState::Complete;
    expr.return_type_multiplicity = Some(Multiplicity::Single);
    expr.return_type_multiplicity_state = ResolutionState::Resolved;
    expr.return_type_multiplicity_source = None;
    for (i, id) in [OTHER, EXPR].into_iter().enumerate() {
        if id == OTHER && route == "suffix" {
            continue;
        }
        configure(&mut expr.common, "WordExpression", id, patterns);
        expr.common.registration_order = source.expressions().count() + i;
        rows.push(Syntax::Expression(expr.clone()));
    }
    let mut effect = source
        .effects()
        .find(|e| e.common.element_class.as_str().ends_with(".EffChange"))
        .unwrap()
        .clone();
    configure(
        &mut effect.common,
        "WordEffect",
        EFFECT,
        &["probe effect <.+>"],
    );
    effect.common.registration_order = source.effects().count();
    rows.push(Syntax::Effect(effect));
    let catalog = Catalog::new(CatalogParts {
        syntaxes: rows,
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
    })
    .with_unchecked_source(source.source().unwrap().clone());
    let mut host = change_control::start(Arc::new(catalog));
    let dir = PathBuf::from(env::var_os("SKRIPT_GUEST_DIR").unwrap());
    for file in ["word.wasm".to_owned(), format!("route-{route}.wasm")] {
        host.load_addon(&fs::read(dir.join(file)).unwrap()).unwrap();
    }
    let report = host.registration_report(PARENT).unwrap();
    assert_eq!(report.active.len(), 2, "{:?}", report.excluded);
    for (key, id) in [("word", EXPR), ("raw", EFFECT)] {
        let binding = report.active.iter().find(|b| b.handler_id == key).unwrap();
        assert_eq!(binding.registration_ids, [id]);
        let owners = host
            .components
            .iter()
            .flat_map(|entry| &entry.registered_handler_bindings)
            .filter(|b| b.registration_ids.iter().any(|r| r == id))
            .count();
        assert_eq!(owners, 1);
    }
    host
}

fn check(
    host: &mut ParserHost,
    revision: u64,
    id: &str,
    index: usize,
    text: &str,
    expected: bool,
    policy: &str,
) -> bool {
    let is_effect = id == EFFECT;
    let kind = if is_effect {
        MatchSyntaxKind::Effect
    } else {
        MatchSyntaxKind::Expression
    };
    let document = "file:///workspace/word.sk";
    let tx = host
        .begin_parse("file:///workspace", document, revision)
        .unwrap();
    let context = InvocationContext {
        invocation_id: revision,
        subscription_id: String::new(),
        document_id: document.into(),
        document_revision: revision,
        expansion: None,
        syntax_context: 7,
    };
    let syntax =
        registered_syntax_identity(host.config.syntax_catalog.as_ref().unwrap(), kind, id).unwrap();
    let registrations = host
        .registration_report(PARENT)
        .unwrap()
        .active
        .iter()
        .filter(|b| b.registration_ids.iter().any(|r| r == id))
        .count();
    assert!(!host.registry.has_active_matching_handler_for_registration(
        &host.components,
        wit_syntax_kind(kind),
        Some(syntax.definition_id),
        id,
        index
    ));
    let gate = WasmPatternHooks {
        matching_hooks_registered: host.registry.has_matching_hooks(),
        host,
        transaction: &tx,
        dynamic_snapshot: None,
        context: context.clone(),
        input: text.into(),
        frames: Vec::new(),
        scope_frames: Vec::new(),
        branch_states: Vec::new(),
        last_candidate: None,
        pending_fault: None,
        pending_cancellation: None,
        pending_unavailable: None,
        effects: Arc::new(empty_effects()),
        calls: HookCallLog::default(),
        failures: Vec::new(),
    }
    .allows_regex_pattern(kind, id, index)
    .unwrap();
    let [words, parents] = std::array::from_fn(|i| {
        let probe = Probe::default();
        host.components[i + 1].store.data_mut().catalog_measurement = Some(probe.clone());
        probe
    });
    let issued = host.next_parse_result_token;
    let source = MappedSource::identity(text);
    let parse_context = ExpressionParseContext {
        syntax_context: 7,
        ..Default::default()
    };
    let (adopted, calls) = if is_effect {
        let tree = parse_raw_tree(&source, RawTreeOptions::for_skript_version(2, 15));
        let mut node = tree.get(tree.roots[0]).unwrap().clone();
        node.syntax_context = skript_parser::SyntaxContextId::new(7);
        let result = host
            .parse_effect_in_parse(
                &tx,
                context,
                EffectParseRequest {
                    source: &source,
                    node: &node,
                    context: parse_context,
                },
                EffectParserConfig::default(),
            )
            .unwrap();
        assert!(result.failures.is_empty(), "{:?}", result.failures);
        (
            result.matches.selected.map(|effect| {
                assert_eq!(effect.matched.registration_id, id);
                assert_eq!(effect.matched.pattern_index, index);
                effect.metadata
            }),
            result.calls,
        )
    } else {
        let result = host
            .parse_expression_in_parse(
                &tx,
                context,
                ExpressionParseRequest {
                    source: &source,
                    range: ParserTextRange::new(0, text.len()),
                    expected_types: vec![],
                    context: parse_context,
                },
                ExpressionParserConfig {
                    root_registrations: Some(BTreeSet::from([id.to_owned()])),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(result.failures.is_empty(), "{:?}", result.failures);
        (result.matches.selected.map(|expr| {
            assert!(matches!(&expr.node.kind, ExpressionNodeKind::Registered { registration_id, pattern_index, .. }
                if registration_id == id && *pattern_index == index));
            assert_eq!(expr.node.parsed_capture_refs().count(), 1);
            expr.node.metadata
        }), result.calls)
    };
    tx.cancel().unwrap();
    let count = |probe: Probe| {
        probe
            .take_all()
            .hooks
            .values()
            .map(|h| h.calls)
            .sum::<u64>()
    };
    let physical = (count(words), count(parents));
    let retained = calls.iter().filter(|c| c.component_id == PARENT).count();
    let tokens = host.next_parse_result_token - issued;
    let key = if is_effect {
        "example.route/raw"
    } else {
        "example.route/word"
    };
    let raw = adopted.as_ref().and_then(|m| m.get(key));
    let diagnostics = adopted
        .as_ref()
        .and_then(|m| m.get("example.route/diagnostics"));
    println!(
        "{policy} {id}#{index} {text:?} registrations={registrations} gate={gate} provider/parent={physical:?} tokens={tokens} selected={} retained={retained} raw={raw:?} diagnostics={diagnostics:?}",
        adopted.is_some()
    );
    let child = u64::from(expected && !is_effect);
    gate == expected
        && registrations == usize::from(id != OTHER)
        && physical == (child, u64::from(expected))
        && tokens == child
        && adopted.is_some() == expected
        && retained == usize::from(expected)
        && raw.map(String::as_str) == expected.then(|| text.split_whitespace().last().unwrap())
        && (!matches!(policy, "warning" | "both")
            || diagnostics == Some(&probe_routes::expected_diagnostics(policy)))
}

#[test]
#[ignore = "requires the packaged word and route components"]
fn static_regex_uses_only_its_own_registered_pattern() {
    let mut ok = true;
    for route in ["suffix", "inputs"] {
        let mut host = fixture(route, STANDARD, "1.0");
        ok &= check(&mut host, 1, EXPR, 0, "probe tok7", true, route);
        ok &= check(&mut host, 2, EFFECT, 0, "probe effect tok7", true, route);
        if route == "inputs" {
            ok &= check(&mut host, 3, OTHER, 0, "probe tok7", false, "foreign");
            ok &= check(&mut host, 4, EXPR, 0, "probe tok7", true, "restored");
        }
    }
    let mut swapped = fixture("inputs", &["check <.+>", "probe <.+>", "other <.+>"], "1.0");
    ok &= check(&mut swapped, 1, EXPR, 1, "probe tok7", false, "swapped");
    ok &= check(&mut swapped, 2, EXPR, 0, "check tok7", false, "swapped");
    ok &= check(&mut swapped, 3, EXPR, 2, "other tok7", true, "swapped");
    let mut changed = fixture("short", &["probe <.*>", "other <.+>"], "1.0");
    ok &= check(&mut changed, 1, EXPR, 0, "probe tok7", false, "changed");
    ok &= check(&mut changed, 2, EXPR, 1, "other tok7", true, "changed");
    let mut mismatch = fixture("inputs", STANDARD, "2.0");
    ok &= check(&mut mismatch, 1, EXPR, 0, "probe tok7", false, "version");
    ok &= check(&mut mismatch, 2, EXPR, 2, "other tok7", true, "version");
    ok &= check(
        &mut fixture("inputs", STANDARD, "1.0"),
        1,
        EXPR,
        0,
        "probe tok7",
        true,
        "version restored",
    );
    assert!(ok);
}

#[test]
#[ignore = "requires the packaged word and route components"]
fn generated_callback_reads_the_public_parser_diagnostics() {
    let mut ok = true;
    for (policy, text) in [("warning", "probe bad"), ("both", "probe tok7")] {
        ok &= check(
            &mut fixture(policy, STANDARD, "1.0"),
            1,
            EXPR,
            0,
            text,
            true,
            policy,
        );
    }
    assert!(ok);
}
