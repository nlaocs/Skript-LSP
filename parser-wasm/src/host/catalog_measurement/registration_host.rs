//! Exercise the packaged SDK over real component calls. Record every guest
//! entry separately from the syntax calls and diagnostics retained on success.
use super::*;
use std::{env, fs, path::PathBuf};
use syntaxes::CatalogParts;

const ADDON: &str = "example.syntax";
const WITNESS: &str = "example.witness";
const KEYS: [&str; 3] = ["change", "random", "vector"];
static ORIGINAL: LazyLock<Arc<Catalog>> = LazyLock::new(change_control::catalog);

fn row(key: &str) -> &'static Syntax {
    let name = match key {
        "change" => "ch.njol.skript.effects.EffChange",
        "random" => "ch.njol.skript.expressions.ExprRandomNumber",
        "vector" => "ch.njol.skript.expressions.ExprVectorFromXYZ",
        _ => unreachable!(),
    };
    ORIGINAL
        .syntaxes()
        .iter()
        .find(|s| syntax_element_class(s).is_some_and(|class| class.as_str() == name))
        .unwrap()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Environment {
    Complete,
    WithoutRandom,
    WithoutVector,
    AmbiguousRandom,
}

fn fresh(environment: Environment) -> ParserHost {
    let source = &*ORIGINAL;
    let mut syntaxes = source.syntaxes().to_vec();
    match environment {
        Environment::Complete => return change_control::start(source.clone()),
        Environment::WithoutRandom | Environment::WithoutVector => {
            let missing = row(if environment == Environment::WithoutRandom {
                "random"
            } else {
                "vector"
            });
            syntaxes.retain(|s| s.registration_id() != missing.registration_id());
            assert_eq!(syntaxes.len() + 1, source.syntaxes().len());
        }
        Environment::AmbiguousRandom => {
            let Syntax::Expression(mut foreign) = row("random").clone() else {
                unreachable!()
            };
            let common = &mut foreign.common;
            common.addon.name = "Example".into();
            common.element_class = ClassName("example.alternate.ExprRandomNumber".into());
            common.registration_order = source.expressions().count();
            common.definition_id = DefinitionId("expression:example:alternate".into());
            common.registration_id =
                RegistrationId("expression:example:alternate:numbers:0".into());
            syntaxes.push(Syntax::Expression(foreign));
        }
    }
    with_rows(source, syntaxes)
}

pub(super) fn with_rows(source: &Catalog, syntaxes: Vec<Syntax>) -> ParserHost {
    // Only the semantic catalog changes. Keep the original source available
    // for Core's language and type lookups, without modifying snapshot files.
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
    change_control::start(Arc::new(catalog))
}

pub(super) fn load(host: &mut ParserHost, file: &str) -> Result<ComponentInfo, HostError> {
    let directory = PathBuf::from(env::var_os("SKRIPT_GUEST_DIR").unwrap());
    let bytes = fs::read(directory.join(file)).unwrap_or_else(|err| panic!("{file}: {err}"));
    let previous = host.completion_type_certificate();
    assert!(previous.is_current());
    let start = Instant::now();
    let result = host.load_addon(&bytes);
    println!("{file} load {:?}, {result:?}", start.elapsed());
    assert!(!previous.is_current(), "{file}");
    assert!(host.completion_type_certificate().is_current());
    result
}

fn capture_routes(host: &ParserHost, key: &str) -> Vec<(usize, String)> {
    let syntax = row(key);
    host.completion_advisory_capture_parser_ids(
        CatalogSyntaxKind::Expression,
        syntax.definition_id().as_str(),
        syntax.registration_id().as_str(),
    )
    .unwrap()
}

fn check_routes(host: &ParserHost, expected: &[&str]) {
    let report = host.registration_report(ADDON).unwrap();
    println!("expected {expected:?}, exclusions {:?}", report.excluded);
    assert_eq!(report.active.len(), expected.len());
    assert_eq!(report.excluded.len(), KEYS.len() - expected.len());
    let index = host
        .components
        .iter()
        .position(|e| e.manifest.component_id == ADDON)
        .unwrap();
    let entry = &host.components[index];
    assert_eq!(
        entry.manifest.registered_syntax_handlers.len(),
        expected.len()
    );
    for key in KEYS {
        let syntax = row(key);
        let definition = syntax.definition_id().as_str();
        let registration = syntax.registration_id().as_str();
        let enabled = expected.contains(&key);
        let subscription_count = host
            .registry
            .subscriptions
            .iter()
            .filter(|s| s.component_index == index && s.subscription.id == key)
            .count();
        assert_eq!(subscription_count, usize::from(enabled), "{key}");
        let binding = report.active.iter().find(|b| b.handler_id == key);
        assert_eq!(binding.is_some(), enabled, "{key}");
        assert_eq!(report.excluded.contains_key(key), !enabled);
        if let Some(binding) = binding {
            assert_eq!(binding.definition_ids, [definition]);
            assert_eq!(binding.registration_ids, [registration]);
        }
        let targets = entry
            .manifest
            .registered_syntax_handlers
            .iter()
            .filter(|handler| {
                registered_handler_target_matches(entry, handler, definition, registration, None)
            })
            .map(|handler| handler.handler_id.as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            targets,
            enabled.then_some(key).into_iter().collect::<Vec<_>>()
        );
        if key != "change" {
            let suggestions = capture_routes(host, key);
            let closed = host
                .completion_capture_parser_ids(
                    CatalogSyntaxKind::Expression,
                    definition,
                    registration,
                )
                .expect("closed catalog");
            assert_eq!(closed, suggestions);
            let routes = host
                .completion_expression_capture_bindings(definition, registration)
                .expect("consistent expression routes");
            assert_eq!(
                routes
                    .iter()
                    .any(|b| b.capture_index == 0 && b.parser_id == "host.expression"),
                enabled
            );
            let expected_route = (0, "host.expression".to_owned());
            assert_eq!(
                suggestions.contains(&expected_route),
                enabled,
                "{key}: {suggestions:?}"
            );
        }
    }
}

fn responses(calls: &[HookCall], effects: &HookEffects, owner: &str, key: &str, count: usize) {
    let retained: Vec<_> = calls.iter().filter(|c| c.component_id == owner).collect();
    assert_eq!(retained.len(), count, "{key}: {retained:?}");
    assert!(
        retained
            .iter()
            .all(|c| c.subscription_id == key && c.origin == HookCallOrigin::Executed)
    );
    let code = if owner == WITNESS {
        WITNESS.into()
    } else {
        format!("example.{key}")
    };
    let spans: BTreeSet<_> = effects
        .diagnostics
        .iter()
        .filter(|d| d.code == code)
        .map(|d| (d.span.virtual_range.start, d.span.virtual_range.end))
        .collect();
    assert_eq!(spans.len(), count, "{code}: {:?}", effects.diagnostics);
    assert_eq!(
        effects
            .diagnostics
            .iter()
            .filter(|d| d.code == code)
            .count(),
        count
    );
}

fn entries(probe: &Probe, key: &str, retained: usize) {
    let observations = probe.take_all();
    let physical: u64 = observations.hooks.values().map(|m| m.calls).sum();
    assert!(
        observations
            .hooks
            .keys()
            .all(|s| s.split('/').next() == Some(key)),
        "{:?}",
        observations.hooks.keys()
    );
    assert!(physical >= retained as u64);
    assert_eq!(physical == 0, retained == 0);
    println!("{key} physical {physical}, retained {retained}");
}

fn exercise(host: &mut ParserHost, expected: &[&str], revision: u64) {
    check_routes(host, expected);
    let probe = Probe::default();
    let index = host
        .components
        .iter()
        .position(|entry| entry.manifest.component_id == ADDON)
        .unwrap();
    host.components[index].store.data_mut().catalog_measurement = Some(probe.clone());
    let changes = change_control::changes(host, revision);
    let count = if expected.contains(&"change") { 2 } else { 0 };
    responses(
        &changes.syntax_calls,
        &changes.effects,
        ADDON,
        "change",
        count,
    );
    entries(&probe, "change", count);
    if host
        .components
        .iter()
        .any(|entry| entry.manifest.component_id == WITNESS)
    {
        responses(
            &changes.syntax_calls,
            &changes.effects,
            WITNESS,
            "change",
            2,
        );
    }
    for (key, text, class) in [
        (
            "random",
            "1 random integer between 1 and 2",
            "java.lang.Number",
        ),
        ("vector", "vector 0, 1, 0", "org.bukkit.util.Vector"),
    ] {
        let document_id = format!("file:///workspace/{key}.sk");
        let tx = host
            .begin_parse("file:///workspace", &document_id, revision)
            .unwrap();
        let result = host
            .parse_expression_in_parse(
                &tx,
                InvocationContext {
                    invocation_id: revision,
                    subscription_id: String::new(),
                    document_id,
                    document_revision: revision,
                    expansion: None,
                    syntax_context: 0,
                },
                ExpressionParseRequest {
                    source: &MappedSource::identity(text),
                    range: ParserTextRange::new(0, text.len()),
                    expected_types: vec![skript_parser::ExpressionExpectedType {
                        class_name: ClassName(class.into()),
                        plural: false,
                    }],
                    context: ExpressionParseContext::default(),
                },
                ExpressionParserConfig::default(),
            )
            .unwrap();
        tx.cancel().unwrap();
        assert!(result.failures.is_empty(), "{:?}", result.failures);
        let registration = row(key).registration_id();
        let available = !host
            .config
            .syntax_catalog
            .as_ref()
            .unwrap()
            .syntax_by_registration_id(registration.as_str())
            .is_empty();
        let selected = result
            .matches
            .selected
            .as_ref()
            .map(|candidate| &candidate.node.kind);
        assert_eq!(
            matches!(selected, Some(ExpressionNodeKind::Registered {registration_id, pattern_index:0, ..}) if registration_id == registration.as_str()),
            available,
            "{text}: {selected:?}, {:?}",
            result.matches.failure
        );
        let count = usize::from(expected.contains(&key));
        responses(&result.calls, &result.effects, ADDON, key, count);
        entries(&probe, key, count);
    }
    host.components[index].store.data_mut().catalog_measurement = None;
    assert!(host.components().iter().all(|entry| !entry.disabled));
}

fn reject(host: &mut ParserHost, file: &str) -> HostError {
    let components = host.components();
    let subscriptions = host.registry.subscriptions.len();
    let routes = ["random", "vector"].map(|key| capture_routes(host, key));
    let reports = host.source_preparation_reports().len();
    let revisions = |host: &ParserHost, version| {
        let transaction = host
            .begin_parse("file:///workspace", "file:///workspace/check.sk", version)
            .unwrap();
        let registry = host
            .dynamic_syntax_snapshot(&transaction)
            .unwrap()
            .registry_revision;
        let state = transaction.state_revision().unwrap();
        transaction.cancel().unwrap();
        (registry, state)
    };
    let before = revisions(host, 1);
    let error = load(host, file).expect_err(file);
    assert_eq!(host.components(), components);
    assert_eq!(host.registry.subscriptions.len(), subscriptions);
    assert_eq!(
        ["random", "vector"].map(|key| capture_routes(host, key)),
        routes
    );
    assert_eq!(host.source_preparation_reports().len(), reports);
    assert_eq!(revisions(host, 2), before);
    error
}

#[test]
#[ignore = "requires packaged SDK guests in SKRIPT_GUEST_DIR"]
fn switching_catalogs_replaces_callbacks_and_exclusions_together() {
    use Environment::*;
    let build = |environment| {
        let mut host = fresh(environment);
        load(&mut host, "change.wasm").unwrap();
        host
    };
    let mut live = build(Complete);
    exercise(&mut live, &KEYS, 1);
    // A hand-written manifest must not use a second, contradictory selector
    // on the subscription, or advertise the same handler twice.
    let manifest = &live
        .components
        .iter()
        .find(|entry| entry.manifest.component_id == ADDON)
        .unwrap()
        .manifest;
    let validate = |mut draft| {
        registration::prepare(
            &mut draft,
            live.config.syntax_catalog.as_deref(),
            &live.capabilities,
        )
    };
    let mut draft = manifest.clone();
    draft.registered_syntax_handlers[0].pattern_indices = vec![0];
    assert_eq!(validate(draft.clone()).unwrap().active.len(), 3);
    draft.subscriptions[0].selector.pattern_index = Some(1);
    assert!(
        matches!(validate(draft), Err(HostError::InvalidManifest { message }) if message.contains("dedicated subscription"))
    );
    let mut duplicate = manifest.clone();
    duplicate
        .registered_syntax_handlers
        .push(manifest.registered_syntax_handlers[0].clone());
    assert!(matches!(
        validate(duplicate),
        Err(HostError::InvalidManifest { .. })
    ));
    let baseline = live.components();
    assert!(
        matches!(reject(&mut live, "change.wasm"), HostError::DuplicateComponent { component_id } if component_id == ADDON)
    );
    exercise(&mut live, &KEYS, 2);

    let mut pending = fresh(WithoutRandom);
    assert!(
        matches!(reject(&mut pending, "required.wasm"), HostError::InitializationRejected {message, ..} if message.contains("change"))
    );
    assert!(pending.registration_report(ADDON).is_none());
    exercise(&mut live, &KEYS, 3);
    load(&mut pending, "change.wasm").unwrap();
    live = pending;
    exercise(&mut live, &["change", "vector"], 1);
    assert!(live.registration_report(ADDON).unwrap().excluded["random"].contains("missing"));
    live = build(Complete);
    assert_eq!(live.components(), baseline);
    exercise(&mut live, &KEYS, 1);
}

#[test]
#[ignore = "requires packaged SDK guests in SKRIPT_GUEST_DIR"]
fn a_decline_or_trap_keeps_the_previous_addon_and_allows_the_same_id() {
    let start = || {
        let mut host = fresh(Environment::Complete);
        load(&mut host, "witness.wasm").unwrap();
        host
    };
    let mut baseline = start();
    load(&mut baseline, "change.wasm").unwrap();
    exercise(&mut baseline, &KEYS, 1);
    for file in ["refuse.wasm", "trap.wasm"] {
        let mut host = start();
        match (file, reject(&mut host, file)) {
            (
                "refuse.wasm",
                HostError::InitializationRejected {
                    component_id,
                    message,
                },
            ) => {
                assert_eq!(component_id, ADDON);
                assert_eq!(message, "fixture declined registration");
            }
            (
                "trap.wasm",
                HostError::Trap {
                    component_id,
                    operation: "initialize",
                    ..
                },
            ) => assert_eq!(component_id, ADDON),
            (_, error) => panic!("unexpected failure for {file}: {error}"),
        }
        assert!(host.registration_report(ADDON).is_none());
        let changes = change_control::changes(&mut host, 1);
        responses(
            &changes.syntax_calls,
            &changes.effects,
            WITNESS,
            "change",
            2,
        );
        responses(&changes.syntax_calls, &changes.effects, ADDON, "change", 0);
        load(&mut host, "change.wasm").unwrap();
        assert_eq!(host.components(), baseline.components());
        exercise(&mut host, &KEYS, 2);
    }
}

#[test]
#[ignore = "requires packaged SDK guests in SKRIPT_GUEST_DIR"]
fn groups_and_conflicts_control_real_dispatch() {
    use Environment::*;
    for (file, environment, active, reason) in [
        ("pair.wasm", WithoutRandom, &["vector"][..], "missing"),
        ("all.wasm", WithoutRandom, &[], "missing"),
        ("overlap.wasm", WithoutVector, &[], "group"),
        (
            "duplicate.wasm",
            Complete,
            &["change", "vector"],
            "duplicate",
        ),
        (
            "change.wasm",
            AmbiguousRandom,
            &["change", "vector"],
            "ambiguous",
        ),
        ("required.wasm", Complete, &KEYS, ""),
        ("conflict.wasm", Complete, &["vector"], "duplicate"),
    ] {
        let mut host = fresh(environment);
        load(&mut host, file).unwrap();
        exercise(&mut host, active, 1);
        if !reason.is_empty() {
            assert!(host.registration_report(ADDON).unwrap().excluded["random"].contains(reason));
        }
    }
}
