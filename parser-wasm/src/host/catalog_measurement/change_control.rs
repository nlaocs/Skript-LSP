//! Compare physical calls with retained syntax calls and the selected effects.

use super::*;
use skript_parser::{SectionBodyNode, StructureBody, StructureDocumentNode};
use std::path::Path;

const CORE: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../artifacts/core-library.wasm"
));

pub(super) fn catalog() -> Arc<Catalog> {
    let dir =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/type-parser-versions/skript-2.15.4");
    Arc::new(ssg::load(dir).unwrap().catalog().clone())
}

pub(super) fn start(catalog: Arc<Catalog>) -> ParserHost {
    let start = Instant::now();
    let host = ParserHost::new(
        CORE,
        HostConfig {
            syntax_catalog: Some(catalog),
            ..HostConfig::default()
        },
    )
    .unwrap();
    println!("Core initialization {:?}", start.elapsed());
    assert_eq!(
        host.config.runtime_profile.skript_version.as_deref(),
        Some("2.15.4")
    );
    host
}

pub(super) fn changes(host: &mut ParserHost, revision: u64) -> DocumentParseResult {
    let probe = Probe::default();
    host.components[0].store.data_mut().catalog_measurement = Some(probe.clone());
    let input = "on load:\n    set {_x} to 1\n    add 5 to {_x}\n";
    let result = host
        .parse_document(
            DocumentParseRequest::new(
                "file:///workspace",
                "file:///workspace/change.sk",
                revision,
                input.to_owned(),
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
    let [StructureDocumentNode::Structure(root)] = result.syntax.roots.as_slice() else {
        panic!("expected a single trigger");
    };
    let StructureBody::Trigger(body) = &root.selected.as_ref().unwrap().body else {
        panic!("expected a trigger body");
    };
    let registration = host
        .config
        .syntax_catalog
        .as_ref()
        .unwrap()
        .syntaxes()
        .iter()
        .find(|row| {
            syntax_element_class(row)
                .is_some_and(|c| c.as_str() == "ch.njol.skript.effects.EffChange")
        })
        .unwrap()
        .registration_id()
        .as_str();
    let patterns = body
        .iter()
        .filter_map(|node| match node {
            SectionBodyNode::Effect(effect) => {
                let effect = effect.selected.as_ref().unwrap();
                let matched = &effect.matched;
                let change: serde_json::Value = serde_json::from_str(
                    &effect.metadata["nlaocs.core-library/skript.semantic.variable-change"],
                )
                .unwrap();
                let (mode, target, value) = match matched.pattern_index {
                    3 => ("set", 0, 1),
                    0 => ("add", 1, 0),
                    _ => panic!("unexpected change pattern"),
                };
                assert_eq!(change["mode"], mode);
                assert_eq!(change["targetCapture"], target);
                assert_eq!(change["valueCapture"], value);
                assert_eq!(matched.registration_id, registration);
                Some(matched.pattern_index)
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(patterns, [3, 0]);
    let origins = result
        .syntax_calls
        .iter()
        .filter(|call| {
            call.component_id == CORE_LIBRARY_COMPONENT_ID
                && call.subscription_id == "core.effect-semantics"
        })
        .map(|call| call.origin)
        .collect::<Vec<_>>();
    // An unchanged document can reuse Core output after a rejected load.
    // Replayed effects count towards the result but do not enter Wasm.
    let executed = origins
        .iter()
        .filter(|origin| matches!(origin, HookCallOrigin::Executed))
        .count();
    let physical = probe
        .take_all()
        .hooks
        .get("core.effect-semantics")
        .map_or(0, |sample| sample.calls);
    println!(
        "Core effect hook entries {physical}, retained {origins:?}, selected patterns {patterns:?}"
    );
    assert_eq!(origins.len(), patterns.len());
    assert!(!origins.contains(&HookCallOrigin::Attempted));
    assert_eq!(physical, executed as u64);
    if revision == 1 {
        assert_eq!(executed, patterns.len());
    }
    result
}

#[test]
fn change_keeps_the_set_and_add_patterns() {
    let mut host = start(catalog());
    changes(&mut host, 1);
}
