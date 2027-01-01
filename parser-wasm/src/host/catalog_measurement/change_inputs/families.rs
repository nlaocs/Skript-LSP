//! Exercise generated registrations against independent catalog variations.
use super::super::registration_host::{load, with_rows};
use super::*;

const HANDLER: &str = "core.effect.eff-change";

fn fixture() -> (Arc<Catalog>, Syntax) {
    let catalog = change_control::catalog();
    let original = catalog
        .syntaxes()
        .iter()
        .find(|r| {
            syntax_element_class(r)
                .is_some_and(|c| c.as_str() == "ch.njol.skript.effects.EffChange")
        })
        .unwrap()
        .clone();
    (catalog, original)
}

fn routes(host: &ParserHost) -> (Vec<String>, Vec<String>) {
    let report = host.registration_report(CORE_LIBRARY_COMPONENT_ID).unwrap();
    let active = report.active.iter().find(|b| b.handler_id == HANDLER);
    println!(
        "change: {:?}, excluded {:?}",
        active,
        report.excluded.get(HANDLER)
    );
    assert!(
        report
            .active
            .iter()
            .any(|b| b.handler_id != HANDLER && !b.registration_ids.is_empty())
    );
    let entry = &host.components[0].manifest;
    (
        active
            .map(|b| b.registration_ids.clone())
            .unwrap_or_default(),
        entry.subscriptions.iter().map(|s| s.id.clone()).collect(),
    )
}

#[test]
fn generated_family_is_scoped_to_one_provider_and_definition() {
    let (source, original) = fixture();
    let expected = routes(&change_control::start(source.clone()));
    assert_eq!(expected.0, [original.registration_id().as_str()]);
    let mut rows = source.syntaxes().to_vec();
    rows.retain(|r| r.registration_id() != original.registration_id());
    let missing = with_rows(&source, rows);
    assert!(routes(&missing).0.is_empty());
    assert!(
        missing
            .registration_report(CORE_LIBRARY_COMPONENT_ID)
            .unwrap()
            .excluded[HANDLER]
            .contains("missing")
    );
    let mut restored = change_control::start(source.clone());
    assert_eq!(routes(&restored), expected);
    change_control::changes(&mut restored, 1);
    for (provider, other_definition) in [("Example", true), ("Skript", true), ("Skript", false)] {
        for reverse in [false, true] {
            let mut other = original.clone();
            let Syntax::Effect(effect) = &mut other else {
                unreachable!()
            };
            effect.common.addon.name = provider.into();
            effect.common.registration_order = source.effects().count();
            if other_definition {
                effect.common.definition_id = DefinitionId("effect:example:alternate".into());
            }
            effect.common.registration_id =
                RegistrationId("effect:example:alternate:other:0".into());
            let mut rows = source.syntaxes().to_vec();
            let location = if reverse { 0 } else { rows.len() };
            rows.insert(location, other.clone());
            let host = with_rows(&source, rows);
            let actual = routes(&host);
            assert_eq!(actual.1, expected.1);
            if provider != "Skript" {
                assert_eq!(actual.0, expected.0);
            } else if other_definition {
                assert!(actual.0.is_empty());
                assert!(
                    host.registration_report(CORE_LIBRARY_COMPONENT_ID)
                        .unwrap()
                        .excluded[HANDLER]
                        .contains("ambiguous")
                );
            } else {
                let mut ids = vec![
                    original.registration_id().as_str(),
                    other.registration_id().as_str(),
                ];
                if reverse {
                    ids.reverse();
                }
                assert_eq!(actual.0, ids);
            }
        }
    }
}

#[test]
#[ignore = "requires the packaged named input component"]
fn a_changed_shape_or_swapped_pair_cannot_reuse_a_role() {
    let (source, original) = fixture();
    for swap in [false, true] {
        let mut rows = source.syntaxes().to_vec();
        let Syntax::Effect(effect) = rows
            .iter_mut()
            .find(|r| r.registration_id() == original.registration_id())
            .unwrap()
        else {
            unreachable!()
        };
        effect.common.registration_id = RegistrationId("effect:skript:changed:shapes:0".into());
        if swap {
            effect.common.patterns.swap(0, 1);
        } else {
            let pattern = &mut effect.common.patterns[0];
            pattern.source = pattern.source.replace("%~objects%", "%objects%");
            pattern.parsed =
                syntax_pattern_parser::syntax::parse(&pattern.source, source.plural_rules())
                    .unwrap();
        }
        let mut host = with_rows(&source, rows);
        load(&mut host, "named.wasm").unwrap();
        assert_eq!(routes(&host).0, ["effect:skript:changed:shapes:0"]);
        for (index, text) in ["add 5 to {_x}", "increase {_x} by 5", "reset {_x}"]
            .into_iter()
            .enumerate()
        {
            let known = index == 2 || (!swap && index == 1);
            let result = parse(&mut host, &format!("shape-{index}"), 1, text);
            let effect = selected(&result).unwrap();
            assert_eq!(
                effect.matched.registration_id,
                "effect:skript:changed:shapes:0"
            );
            let warned = result
                .effects
                .diagnostics
                .iter()
                .any(|d| d.code == "core.eff-change.unknown-pattern");
            let retained = result
                .syntax_calls
                .iter()
                .filter(|c| c.component_id == "example.named")
                .count();
            println!("{text}, swap={swap}, warning={warned}, retained (incl. setup)={retained}");
            assert_eq!(effect.metadata.contains_key(CHANGE), known);
            assert_eq!(warned, !known);
            assert_eq!(retained, 1 + usize::from(known));
        }
    }
}

#[test]
fn version_constraints_apply_to_each_input_pair() {
    let (source, original) = fixture();
    let host = change_control::start(source);
    let entry = &host.components[0];
    let mut handler = entry
        .manifest
        .registered_syntax_handlers
        .iter()
        .find(|h| h.handler_id == HANDLER)
        .unwrap()
        .clone();
    let [RegisteredSyntaxHandlerTarget::Inputs(family)] = handler.targets.as_mut_slice() else {
        unreachable!()
    };
    let first = family.patterns.iter_mut().find(|p| p.index == 0).unwrap();
    first.provider_version = Some("2.6.4".into());
    for i in [0, 1] {
        let source = &original.common().unwrap().patterns[i].source;
        assert_eq!(
            registration::accepts_pattern(
                entry,
                original.registration_id().as_str(),
                &handler,
                Some(i as u64),
                Some(source)
            ),
            i == 1
        );
    }
    let mut aggregate = entry.manifest.clone();
    // Initialization stamps annotation owners. Restore the declaration before
    // feeding it through manifest validation again.
    for annotation in &mut aggregate.catalog_annotations {
        for entry in &mut annotation.metadata {
            entry.owner_component_id = None;
        }
    }
    let declared = aggregate
        .registered_syntax_handlers
        .iter_mut()
        .find(|h| h.handler_id == HANDLER)
        .unwrap();
    *declared = handler;
    assert!(matches!(
        registration::prepare(
            &mut aggregate,
            host.config.syntax_catalog.as_deref(),
            &host.capabilities
        ),
        Err(HostError::InvalidManifest { message }) if message.contains("dedicated subscription")
    ));
}
