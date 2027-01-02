//! Observe the faulting guest independently of retained parser output.
use super::*;
use std::{env, fs, path::PathBuf};

const PROJECT: &str = "file:///project";
const URI: &str = "file:///project/plain.sk";
const OTHER: &str = "file:///project/other.sk";
const PLAIN: &str = "on load:\n    set {_a} to 7\n    send \"CHECK.plain=%{_a}%\" to console\n";
const GUEST: &str = "example.deadline";

fn start(file: &str) -> ParserHost {
    let source = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../utilities/skript-repl/tests/data/current-multi-addon-2.15.4");
    let mut host = change_control::start(Arc::new(
        ssg::load_for_parsing(source).unwrap().into_catalog(),
    ));
    let dir = PathBuf::from(env::var_os("SKRIPT_GUEST_DIR").unwrap());
    host.load_addon(&fs::read(dir.join(file)).unwrap()).unwrap();
    assert_eq!(host.components[1].manifest.component_id, GUEST);
    host
}

fn check(
    host: &mut ParserHost,
    revision: u64,
    uri: &str,
    text: &str,
    fault: Option<&str>,
) -> DocumentParseResult {
    let probe = Probe::default();
    host.components[1].store.data_mut().catalog_measurement = Some(probe.clone());
    let result = host
        .parse_document(
            DocumentParseRequest::new(PROJECT, uri, revision, text),
            DocumentParserConfig::default(),
        )
        .unwrap();
    let measurements = probe.take_all();
    let calls = measurements.hooks.values().map(|m| m.calls).sum::<u64>();
    let lookups = measurements.imports[Operation::TypeForUserInput as usize].calls;
    let retained = result
        .syntax_calls
        .iter()
        .filter(|c| c.component_id == GUEST && c.subscription_id == "add")
        .count();
    let core = result
        .syntax_calls
        .iter()
        .filter(|c| {
            c.component_id == CORE_LIBRARY_COMPONENT_ID
                && c.subscription_id == "core.effect-semantics"
        })
        .count();
    let entry = &host.components[1];
    let total = entry.store.data().guest_hook_calls;
    let disabled = entry.disabled;
    assert!(entry.store.data().invocation.is_none());
    assert!(entry.store.data().dynamic_syntax_update.is_none());
    assert!(!entry.restart_pending);
    assert!(!host.components[0].disabled);
    let tx = host.begin_parse(PROJECT, uri, revision + 1).unwrap();
    let mut reader = tx.begin_invocation(GUEST).unwrap();
    let marker = reader
        .get(
            StateScope::Document,
            NamespaceVisibility::Private,
            "changes",
            "visited",
        )
        .unwrap()
        .map(|value| value.bytes);
    reader.rollback();
    tx.cancel().unwrap();
    println!(
        "{revision} {uri} guest={calls} total={total} timeout-loop={lookups} disabled={disabled} retained={retained} core={core} writes={} marker={marker:?} faults={:?}",
        result.state.writes, result.fault_regions
    );
    let timed_out = fault == Some("parser.extension-timeout");
    let healthy_add = text != PLAIN && fault.is_none();
    assert_eq!(calls, u64::from(timed_out || healthy_add));
    assert_eq!(lookups > 0, timed_out);
    assert_eq!(retained, usize::from(healthy_add));
    assert_eq!(marker, healthy_add.then(|| b"true".to_vec()));
    assert_eq!(result.state.writes, usize::from(healthy_add));
    if let Some(code) = fault {
        assert!(disabled);
        assert_eq!(total, 1);
        assert_eq!(result.fault_regions.len(), 1);
        let failure = &result.fault_regions[0].fault;
        assert_eq!(failure.code, code);
        assert_eq!(failure.component_id, GUEST);
        assert_eq!(failure.subscription_id, "add");
        assert!(failure.message.contains("timed out during hook"));
        if !timed_out {
            assert!(failure.message.contains("restart") || failure.message.contains("reload"));
        }
    } else {
        assert!(result.fault_regions.is_empty());
        assert!(result.component_failures.is_empty());
        assert_eq!(core, 2 + usize::from(healthy_add));
    }
    result
}

#[test]
#[ignore = "requires the packaged deadline guests"]
fn timeout_disables_only_the_failing_guest() {
    let trigger = format!("{PLAIN}    add 1 to {{_a}}\n");
    let plain = canonical(&check(&mut start("healthy.wasm"), 1, URI, PLAIN, None));
    let add = canonical(&check(&mut start("healthy.wasm"), 3, URI, &trigger, None));
    let mut host = start("fault.wasm");
    assert_eq!(canonical(&check(&mut host, 1, URI, PLAIN, None)), plain);
    check(
        &mut host,
        3,
        URI,
        &trigger,
        Some("parser.extension-timeout"),
    );
    host.release_document(PROJECT, URI, 4).unwrap();
    for (revision, uri) in [(5, URI), (7, OTHER)] {
        assert_eq!(
            canonical(&check(&mut host, revision, uri, PLAIN, None)),
            canonical(&check(
                &mut start("healthy.wasm"),
                revision,
                uri,
                PLAIN,
                None
            ))
        );
        assert!(host.components[1].disabled);
    }
    check(
        &mut host,
        9,
        OTHER,
        &trigger,
        Some("parser.extension-unavailable"),
    );
    drop(host);
    let mut restarted = start("healthy.wasm");
    assert_eq!(
        canonical(&check(&mut restarted, 1, URI, PLAIN, None)),
        plain
    );
    assert_eq!(
        canonical(&check(&mut restarted, 3, URI, &trigger, None)),
        add
    );
}
