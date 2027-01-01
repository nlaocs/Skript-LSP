//! Use the snapshot's actual rows; only availability and author order vary.
use super::{HostError, registration};
use crate::bindings::nlaocs::skript_parser_addon::types as host;
use skript_addon_sdk::{
    Bindings, syntax_handler, wit, wit::RegisteredSyntaxHandlerTarget as Target,
};
use std::{path::Path, sync::LazyLock};
use syntaxes::{AliasRegistry, Catalog, CatalogParts, Syntax};

const KEYS: [&str; 3] = ["change", "random", "vector"];
const CLASSES: [&str; 3] = [".EffChange", ".ExprRandomNumber", ".ExprVectorFromXYZ"];
const ORDERS: [[usize; 3]; 6] = [
    [0, 1, 2],
    [0, 2, 1],
    [1, 0, 2],
    [1, 2, 0],
    [2, 0, 1],
    [2, 1, 0],
];
type Callback = fn() -> &'static str;
const CALLBACKS: [Callback; 3] = [|| "change", || "random", || "vector"];

fn fixture(directory: &str, version: &str, indices: [usize; 3]) -> Catalog {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data/type-parser-versions")
        .join(directory);
    let snapshot = ssg::load(root).unwrap();
    let source = snapshot.catalog();
    let syntaxes = source
        .syntaxes()
        .iter()
        .filter(|syntax| {
            let Some(row) = syntax.common() else {
                return false;
            };
            CLASSES
                .iter()
                .any(|suffix| row.element_class.as_str().ends_with(suffix))
        })
        .cloned()
        .collect();
    let catalog = subset(source, syntaxes);
    assert_eq!(catalog.syntaxes().len(), KEYS.len());
    for (i, index) in indices.into_iter().enumerate() {
        let entry = row(&catalog, i);
        let common = entry.common().unwrap();
        assert_eq!(entry.registration_order(), index);
        assert_eq!(common.addon.name, "Skript");
        assert_eq!(common.addon.version, version);
        assert_eq!(common.patterns.len(), [9, 1, 1][i]);
        println!(
            "{version} {} {} {}",
            KEYS[i],
            entry.definition_id().as_str(),
            entry.registration_id().as_str()
        );
    }
    catalog
}

static CURRENT: LazyLock<Catalog> =
    LazyLock::new(|| fixture("skript-2.15.4", "2.15.4", [137, 209, 215]));

fn subset(source: &Catalog, syntaxes: Vec<Syntax>) -> Catalog {
    Catalog::new(CatalogParts {
        syntaxes,
        converters: vec![],
        comparators: vec![],
        event_values: vec![],
        properties: vec![],
        operators: vec![],
        operations: Default::default(),
        differences: vec![],
        classes: vec![],
        aliases: AliasRegistry {
            aliases: Default::default(),
            targets: vec![],
        },
        plural_rules: source.plural_rules().clone(),
        language: Default::default(),
    })
}

fn row(catalog: &Catalog, index: usize) -> &Syntax {
    catalog
        .syntaxes()
        .iter()
        .find(|s| {
            s.common()
                .unwrap()
                .element_class
                .as_str()
                .ends_with(CLASSES[index])
        })
        .unwrap()
}

fn available(source: &Catalog, mask: u8) -> Catalog {
    let syntaxes = source
        .syntaxes()
        .iter()
        .filter(|s| {
            CLASSES.iter().enumerate().any(|(i, suffix)| {
                mask & (1 << i) != 0 && s.common().unwrap().element_class.as_str().ends_with(suffix)
            })
        })
        .cloned()
        .collect();
    subset(source, syntaxes)
}

fn declaration(index: usize) -> wit::RegisteredSyntaxHandler {
    let kind = if index == 0 {
        wit::SyntaxKind::Effect
    } else {
        wit::SyntaxKind::Expression
    };
    syntax_handler(
        KEYS[index],
        kind,
        Target::ClassSuffix(CLASSES[index].into()),
    )
}

fn draft(order: [usize; 3]) -> Bindings<Callback> {
    let mut bindings = Bindings::new();
    for i in order {
        bindings.bind(declaration(i), CALLBACKS[i]);
    }
    bindings
}

// Wasmtime and wit-bindgen generate distinct Rust types for the same records.
// Translate only fields used by these tests, leaving resolution to the host.
fn host_declaration(h: wit::RegisteredSyntaxHandler) -> host::RegisteredSyntaxHandler {
    use host::RegisteredSyntaxHandlerTarget as T;
    let (kind, phase) = match (h.kind, h.phase) {
        (wit::SyntaxKind::Expression, wit::HookPhase::Expression) => {
            (host::SyntaxKind::Expression, host::HookPhase::Expression)
        }
        (wit::SyntaxKind::Effect, wit::HookPhase::Effect) => {
            (host::SyntaxKind::Effect, host::HookPhase::Effect)
        }
        _ => panic!("unexpected generated subscription"),
    };
    assert!(h.capture_parsers.is_empty());
    host::RegisteredSyntaxHandler {
        handler_id: h.handler_id,
        kind,
        phase,
        targets: h
            .targets
            .into_iter()
            .map(|t| match t {
                Target::Registration(id) => T::Registration(id),
                Target::Definition(id) => T::Definition(id),
                Target::ClassSuffix(suffix) => T::ClassSuffix(suffix),
                Target::DynamicHandler(id) => T::DynamicHandler(id),
                _ => panic!("unexpected target"),
            })
            .collect(),
        pattern_indices: h.pattern_indices,
        pattern_sources: h.pattern_sources,
        required_tags: h.required_tags,
        forbidden_tags: h.forbidden_tags,
        marks: h.marks,
        capture_parsers: vec![],
        context_requirements: h.context_requirements,
    }
}

fn resolve(
    bindings: &Bindings<Callback>,
    catalog: Option<&Catalog>,
) -> Result<registration::RegistrationReport, HostError> {
    let handlers: Vec<_> = bindings
        .declarations()
        .into_iter()
        .map(host_declaration)
        .collect();
    let plan = bindings.plan();
    let rules = plan
        .rules
        .into_iter()
        .map(|r| host::BindingRule {
            handler_id: r.handler_id,
            provider: r.provider,
            provider_version: r.provider_version,
            required: r.required,
            duplicate: r.duplicate,
        })
        .collect();
    registration::resolve(
        &handlers,
        &host::BindingPlan {
            rules,
            groups: plan.groups,
        },
        catalog,
        "example.syntax",
    )
}

fn assert_routes(
    bindings: Bindings<Callback>,
    catalog: &Catalog,
    expected: &[&str],
    reasons: &[(&str, &str)],
) {
    let report = resolve(&bindings, Some(catalog)).unwrap();
    let keys = report
        .active
        .iter()
        .map(|b| b.handler_id.as_str())
        .collect::<Vec<_>>();
    println!("active {keys:?}, excluded {:?}", report.excluded);
    assert_eq!(keys.len(), expected.len());
    assert_eq!(report.excluded.len(), KEYS.len() - expected.len());
    let ready = bindings.finish(&keys);
    for (i, key) in KEYS.into_iter().enumerate() {
        let callback = ready.callback(key);
        if !expected.contains(&key) {
            assert!(callback.is_none(), "inactive callback {key}");
            let expected_reason = reasons
                .iter()
                .find(|(k, _)| *k == key)
                .map_or("missing", |(_, reason)| *reason);
            let reason = &report.excluded[key];
            assert!(reason.contains(expected_reason), "{key}: {reason}");
            continue;
        }
        assert!(!report.excluded.contains_key(key));
        let binding = report
            .active
            .iter()
            .find(|binding| binding.handler_id == key)
            .unwrap();
        let syntax = row(catalog, i);
        assert_eq!(binding.definition_ids, [syntax.definition_id().as_str()]);
        assert_eq!(
            binding.registration_ids,
            [syntax.registration_id().as_str()]
        );
        assert_eq!(callback.expect("missing callback")(), key);
    }
}

#[test]
fn independent_bindings_survive_every_availability_and_declaration_order() {
    let legacy = fixture("skript-2.6.4-mc-1.12.2", "2.6.4", [8, 119, 70]);
    let mut cases = 0;
    for source in [&legacy, &*CURRENT] {
        let version = &row(source, 0).common().unwrap().addon.version;
        for mask in 0..8 {
            let catalog = available(source, mask);
            let expected = KEYS
                .into_iter()
                .enumerate()
                .filter_map(|(i, key)| (mask & (1 << i) != 0).then_some(key))
                .collect::<Vec<_>>();
            for order in ORDERS {
                println!(
                    "Skript {version}, available {expected:?}, declared {:?}",
                    order.map(|i| KEYS[i])
                );
                assert_routes(draft(order), &catalog, &expected, &[]);
                cases += 1;
            }
        }
    }
    assert_eq!(cases, 96);
}

#[test]
fn overlapping_groups_reach_a_fixed_point_before_required_checks() {
    let no_random = available(&CURRENT, 0b101);
    let no_vector = available(&CURRENT, 0b011);
    let mut pair = draft(ORDERS[0]);
    pair.together(&["change", "random"]);
    assert_routes(pair, &no_random, &["vector"], &[("change", "group")]);

    let mut all = draft(ORDERS[0]);
    all.together(&KEYS);
    assert_routes(
        all,
        &no_random,
        &[],
        &[("change", "group"), ("vector", "group")],
    );

    for reverse in [false, true] {
        let mut groups = [["change", "random"], ["random", "vector"]];
        if reverse {
            groups.reverse();
        }
        let mut overlap = draft(ORDERS[0]);
        for group in groups {
            overlap.together(&group);
        }
        assert_routes(
            overlap,
            &no_vector,
            &[],
            &[("change", "group"), ("random", "group")],
        );
    }
    let mut required = draft(ORDERS[0]);
    required.together(&["change", "random"]);
    required.require("change");
    match resolve(&required, Some(&no_random)) {
        Err(HostError::InitializationRejected { message, .. }) => {
            assert!(message.contains("change"), "{message}")
        }
        _ => panic!("missing required group member must reject initialization"),
    }
    assert_routes(required, &CURRENT, &KEYS, &[]);
}

#[test]
fn duplicate_keys_do_not_choose_a_callback_or_hide_unrelated_bindings() {
    let mut repeated = draft(ORDERS[0]);
    repeated.bind(declaration(1), CALLBACKS[1]);
    assert_routes(
        repeated,
        &CURRENT,
        &["change", "vector"],
        &[("random", "duplicate")],
    );

    for reverse in [false, true] {
        let mut callbacks: [Callback; 2] = [CALLBACKS[1], || "other"];
        if reverse {
            callbacks.reverse();
        }
        let mut conflict = Bindings::new();
        conflict.bind(declaration(0), CALLBACKS[0]);
        for callback in callbacks {
            conflict.bind(declaration(1), callback);
        }
        conflict.bind(declaration(2), CALLBACKS[2]);
        conflict.together(&["change", "random"]);
        assert_routes(
            conflict,
            &CURRENT,
            &["vector"],
            &[("change", "group"), ("random", "duplicate")],
        );
    }
}

#[test]
fn ambiguous_class_is_local_to_its_binding_until_scoped_to_a_provider() {
    let mut other = row(&CURRENT, 1).clone();
    let Syntax::Expression(expression) = &mut other else {
        unreachable!()
    };
    let common = &mut expression.common;
    common.element_class = "example.ExprRandomNumber".to_owned().into();
    common.definition_id = "expression:example:random".to_owned().into();
    common.registration_id = "expression:example:random:other:0".to_owned().into();
    common.registration_order = 300;
    common.addon.name = "Example".into();
    common.addon.version = "1.0".into();
    let mut rows = CURRENT.syntaxes().to_vec();
    rows.push(other);
    let mixed = subset(&CURRENT, rows);
    assert_routes(
        draft(ORDERS[0]),
        &mixed,
        &["change", "vector"],
        &[("random", "ambiguous")],
    );

    let mut scoped = draft(ORDERS[0]);
    scoped.provider("random", "Skript", Some("2.15.4"));
    assert_routes(scoped, &mixed, &KEYS, &[]);

    let mut wrong_version = draft(ORDERS[0]);
    wrong_version.provider("random", "Skript", Some("2.6.4"));
    assert_routes(wrong_version, &mixed, &["change", "vector"], &[]);

    let mut foreign = draft(ORDERS[0]);
    foreign.provider("random", "Example", None);
    let report = resolve(&foreign, Some(&mixed)).unwrap();
    let binding = report
        .active
        .iter()
        .find(|b| b.handler_id == "random")
        .unwrap();
    assert_eq!(binding.definition_ids, ["expression:example:random"]);
    assert_eq!(
        binding.registration_ids,
        ["expression:example:random:other:0"]
    );
}

fn random_rule(handler: wit::RegisteredSyntaxHandler) -> Bindings<Callback> {
    let mut bindings = Bindings::new();
    bindings.bind(handler, CALLBACKS[1]);
    bindings
}

#[test]
fn explicit_ids_are_candidates_not_proof_of_a_registration() {
    let random = row(&CURRENT, 1);
    let change = row(&CURRENT, 0);
    let expression = || Target::Registration(random.registration_id().as_str().to_owned());
    let suffix = Target::ClassSuffix(CLASSES[1].into());
    let missing = available(&CURRENT, 0b101);
    for target in [
        expression(),
        Target::Definition(random.definition_id().as_str().to_owned()),
    ] {
        let mut handler = declaration(1);
        handler.targets = vec![target];
        let rule = random_rule(handler);
        let matched = resolve(&rule, Some(&CURRENT)).unwrap();
        assert_eq!(matched.active.len(), 1);
        assert_eq!(
            matched.active[0].registration_ids,
            [random.registration_id().as_str()]
        );
        for (catalog, reason) in [(None, "catalog"), (Some(&missing), "missing")] {
            let report = resolve(&rule, catalog).unwrap();
            assert!(report.active.is_empty());
            assert!(report.excluded["random"].contains(reason));
        }
    }

    let mut handler = declaration(1);
    handler.targets = vec![Target::Registration(
        change.registration_id().as_str().to_owned(),
    )];
    assert!(
        resolve(&random_rule(handler.clone()), Some(&CURRENT))
            .unwrap()
            .active
            .is_empty()
    );

    handler.targets.extend([expression(), suffix]);
    let matched = resolve(&random_rule(handler.clone()), Some(&CURRENT)).unwrap();
    assert_eq!(
        matched.active[0].registration_ids,
        [random.registration_id().as_str()]
    );
    assert_eq!(
        matched.active[0].definition_ids,
        [random.definition_id().as_str()]
    );

    let dynamic = Target::DynamicHandler("runtime".into());
    for targets in [vec![dynamic.clone()], vec![dynamic, expression()]] {
        handler.targets = targets;
        assert!(matches!(
            resolve(&random_rule(handler.clone()), Some(&CURRENT)),
            Err(HostError::InvalidManifest { .. })
        ));
    }
}

#[test]
fn pattern_index_and_source_must_match_the_same_pattern() {
    let change = row(&CURRENT, 0);
    let patterns = &change.common().unwrap().patterns;
    assert_ne!(patterns[0].source, patterns[1].source);
    for (index, source, expected) in [(0, 0, true), (1, 1, true), (0, 1, false), (9, 0, false)] {
        let mut handler = declaration(0);
        handler.pattern_indices = vec![index];
        handler.pattern_sources = vec![patterns[source].source.clone()];
        let mut declarations = Bindings::new();
        declarations.bind(handler, CALLBACKS[0]);
        let report = resolve(&declarations, Some(&CURRENT)).unwrap();
        if expected {
            assert_eq!(report.active.len(), 1);
            assert_eq!(
                report.active[0].registration_ids,
                [change.registration_id().as_str()]
            );
        } else {
            assert!(report.active.is_empty());
            assert!(report.excluded["change"].contains("missing"));
        }
    }
}
