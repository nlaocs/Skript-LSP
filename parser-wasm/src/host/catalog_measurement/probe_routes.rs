//! Compare child parser entry and adoption on matching input spans.
use super::*;
use std::{env, fs, path::PathBuf};
use syntaxes::{CatalogParts, Pattern};

const CASES: [&str; 12] = [
    "Native",
    "Required",
    "Optional",
    "AbsentRequired",
    "AbsentOptional",
    "Decline",
    "Unclaimed",
    "Corrupt",
    "Explicit",
    "ExplicitAbsent",
    "Dynamic",
    "Fallback",
];
fn registration(key: &str) -> String {
    format!("expression:example:{key}:word:0")
}

fn fixture() -> ParserHost {
    let source = change_control::catalog();
    let mut syntaxes = source.syntaxes().to_vec();
    let template = source
        .expressions()
        .find(|row| {
            row.common
                .element_class
                .as_str()
                .ends_with(".ExprRandomNumber")
        })
        .unwrap();
    for (i, name) in CASES.into_iter().enumerate() {
        let mut row = template.clone();
        let c = &mut row.common;
        c.addon.name = "Example".into();
        c.element_class = ClassName(format!("example.probe.{name}"));
        c.registration_order = source.expressions().count() + i;
        c.definition_id = DefinitionId(format!("expression:example:{name}"));
        c.registration_id = RegistrationId(registration(name));
        c.patterns = vec![Pattern {
            source: "probe <.+>".into(),
            parsed: syntax_pattern_parser::syntax::parse("probe <.+>", source.plural_rules())
                .unwrap(),
        }];
        let ty = ClassName("java.lang.Number".into());
        row.return_type = Some(ty.clone());
        row.return_type_state = ReturnTypeState::Static;
        row.possible_return_types = vec![ty];
        row.possible_return_types_state = PossibleReturnTypesState::Complete;
        row.return_type_multiplicity = Some(Multiplicity::Single);
        row.return_type_multiplicity_state = ResolutionState::Resolved;
        row.return_type_multiplicity_source = None;
        syntaxes.push(Syntax::Expression(row));
    }
    let catalog = Catalog::new(CatalogParts {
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
    })
    .with_unchecked_source(source.source().unwrap().clone());
    let mut host = change_control::start(Arc::new(catalog));
    let dir = PathBuf::from(env::var_os("SKRIPT_GUEST_DIR").unwrap());
    for file in ["word.wasm", "probe.wasm"] {
        host.load_addon(&fs::read(dir.join(file)).unwrap()).unwrap();
    }
    let report = host.registration_report("example.probe").unwrap();
    assert_eq!(report.active.len(), CASES.len(), "{:?}", report.excluded);
    host
}

struct Trial {
    result: Result<WasmExpressionParseResult, HostError>,
    words: u64,
    parents: BTreeMap<String, u64>,
    observed: u64,
    visited: bool,
    core: BTreeMap<String, u64>,
}

fn run(host: &mut ParserHost, revision: u64, key: &str, text: &str, fallback: bool) -> Trial {
    let [core, words, parents] = std::array::from_fn(|index| {
        let probe = Probe::default();
        host.components[index].store.data_mut().catalog_measurement = Some(probe.clone());
        probe
    });
    let document_id = "file:///workspace/probe.sk".to_owned();
    let tx = host
        .begin_parse("file:///workspace", &document_id, revision)
        .unwrap();
    let (range, root_registrations) = if key == "Direct" {
        let offset = text.find('5').unwrap();
        (ParserTextRange::new(offset, offset + 1), None)
    } else {
        let mut ids = BTreeSet::from([registration(key)]);
        if fallback {
            ids.insert(registration("Fallback"));
        }
        (ParserTextRange::new(0, text.len()), Some(ids))
    };
    let result = host.parse_expression_in_parse(
        &tx,
        InvocationContext {
            invocation_id: revision,
            subscription_id: String::new(),
            document_id,
            document_revision: revision,
            expansion: None,
            syntax_context: 7,
        },
        ExpressionParseRequest {
            source: &MappedSource::identity(text),
            range,
            expected_types: vec![],
            context: ExpressionParseContext {
                syntax_context: 7,
                ..Default::default()
            },
        },
        ExpressionParserConfig {
            root_registrations,
            ..Default::default()
        },
    );
    let mut state = tx.begin_invocation("example.word").unwrap();
    let visited = state
        .get(
            StateScope::Parse,
            NamespaceVisibility::Private,
            "words",
            "visited",
        )
        .unwrap()
        .is_some();
    state.rollback();
    tx.cancel().unwrap();
    let words = words
        .take_all()
        .hooks
        .values()
        .map(|s| s.calls)
        .sum::<u64>();
    let p = parents.take_all();
    let observed = p.imports[Operation::RegisteredHandlerMatches as usize].calls;
    let tally = |m: Measurement| {
        m.hooks
            .into_iter()
            .map(|(id, s)| (id, s.calls))
            .collect::<BTreeMap<_, _>>()
    };
    let parents = tally(p);
    let core = tally(core.take_all());
    print!(
        "{revision}: {key} {text:?} fallback={fallback} provider={words} parent={parents:?} observed={observed} visited={visited} core={core:?}"
    );
    match &result {
        Err(e) => println!(" fault={e:?}"),
        Ok(r) => {
            let retained = r
                .calls
                .iter()
                .filter(|c| c.component_id.starts_with("example."))
                .map(|c| (&c.component_id, &c.subscription_id))
                .collect::<Vec<_>>();
            let selected = r.matches.selected.as_ref().map(|c| {
                (
                    &c.node.kind,
                    &c.node.metadata,
                    c.node.children.len(),
                    &c.node.return_type,
                    &c.node.multiplicity,
                    &c.node.span.mapped,
                )
            });
            println!(
                " selected={selected:?} retained={retained:?} requests={} results={} diagnostics={:?} faults={:?} failure={:?}",
                r.effects.parse_requests.len(),
                r.effects.parse_results.len(),
                r.effects.diagnostics,
                r.failures,
                r.matches.failure.as_ref().map(|e| &e.kind)
            );
        }
    }
    Trial {
        result,
        words,
        parents,
        observed,
        visited,
        core,
    }
}

#[test]
#[ignore = "requires the word and probe SDK components"]
fn compare_parser_routes() {
    let mut host = fixture();
    let mut trials = Vec::new();
    for (index, (key, text, fallback)) in [
        ("Direct", "probe 5", false),
        ("Native", "probe 5", false),
        ("Explicit", "probe tok7", false),
        ("Required", "probe tok7", false),
        ("Optional", "probe tok7", false),
        ("Explicit", "probe bad", false),
        ("Required", "probe bad", false),
        ("Required", "probe bad", true),
        ("Optional", "probe bad", false),
        ("AbsentRequired", "probe tok7", false),
        ("AbsentOptional", "probe tok7", false),
        ("ExplicitAbsent", "probe tok7", false),
        ("Unclaimed", "probe tok7", false),
        ("Fallback", "probe tok7", false),
        ("Decline", "probe tok7", true),
        ("Decline", "probe tok7", true),
        ("Direct", "probe take(5)", false),
        ("Dynamic", "probe take(5)", false),
        ("Dynamic", "probe skip(5)", false),
        ("Corrupt", "probe tok7", false),
    ]
    .into_iter()
    .enumerate()
    {
        trials.push(run(&mut host, index as u64 + 1, key, text, fallback));
    }
    let explicit = &trials[2];
    assert!(explicit.result.as_ref().unwrap().matches.selected.is_some());
    assert!(explicit.words > 0 && !explicit.parents.is_empty());
    assert_eq!(explicit.observed, 0);
    assert!(explicit.visited);
    assert!(!trials[0].core.is_empty());
}
