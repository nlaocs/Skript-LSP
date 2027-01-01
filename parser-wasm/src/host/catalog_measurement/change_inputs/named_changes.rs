//! Compare the guest's named inputs with the selected Core interpretation.
use super::*;

const ADDON: &str = "example.named";

fn compare_note(
    effects: &[&Diagnostic],
    role: &str,
    action: &str,
    slot: Slot,
    effect: &EffectCandidate,
) {
    let parsed = &effect
        .parsed_captures
        .iter()
        .find(|c| c.capture_index == slot.0)
        .unwrap()
        .result;
    let summary = parsed.summary.as_ref().unwrap();
    let class = summary.return_type.as_ref().map_or("-", |t| t.as_str());
    let count = match summary.multiplicity {
        Some(Multiplicity::Single) => "single",
        Some(Multiplicity::Multiple) => "multiple",
        Some(Multiplicity::Both) => "both",
        None => "-",
    };
    let note = effects
        .iter()
        .find(|d| d.code == format!("{ADDON}.{role}"))
        .unwrap_or_else(|| panic!("missing {role}: {effects:?}"));
    assert_eq!(
        note.message,
        format!(
            "{action} {} host.expression {} {class} {count} {}",
            slot.0, summary.kind, slot.1
        )
    );
    assert_eq!(
        parser_mapped_span_from_wit(&note.span).unwrap(),
        parsed.span.mapped
    );
}

fn observe(
    host: &mut ParserHost,
    name: &str,
    revision: u64,
    text: &str,
    accepted: bool,
) -> DocumentParseResult {
    let probe = Probe::default();
    let guest = host
        .components
        .iter()
        .position(|e| e.manifest.component_id == ADDON)
        .unwrap();
    host.components[guest].store.data_mut().catalog_measurement = Some(probe.clone());
    let result = parse(host, name, revision, text);
    host.components[guest].store.data_mut().catalog_measurement = None;
    let observations = probe.take_all();
    let physical = observations
        .hooks
        .values()
        .map(|sample| sample.calls)
        .sum::<u64>();
    let retained = result
        .syntax_calls
        .iter()
        .filter(|c| c.component_id == ADDON)
        .map(|c| {
            assert_eq!(c.subscription_id, "change");
            c.origin
        })
        .collect::<Vec<_>>();
    let executed = retained
        .iter()
        .filter(|o| **o == HookCallOrigin::Executed)
        .count();
    println!("guest {text:?}, incl. setup: physical {physical}, retained {retained:?}");
    assert_eq!(retained.len(), 1 + usize::from(accepted));
    assert!(!retained.contains(&HookCallOrigin::Attempted));
    assert!(physical >= executed as u64);
    if revision == 1 && accepted {
        assert!(executed > 0, "the guest must observe a fresh change");
    }
    result
}

fn notes(result: &DocumentParseResult) -> Vec<&Diagnostic> {
    let (setup, target): (Vec<_>, Vec<_>) = result
        .effects
        .diagnostics
        .iter()
        .filter(|d| d.code.starts_with(ADDON))
        .partition(|d| d.span.virtual_range.start < PREFIX.len() as u64);
    assert_eq!(setup.len(), 2);
    target
}

fn compare(host: &mut ParserHost, row: &Syntax, name: &str, revision: u64, case: Case) -> Value {
    let Case(text, _, mode, changed, changer) = case;
    let result = observe(host, name, revision, text, true);
    let expected = check(&result, row, case);
    let effect = selected(&result).unwrap();
    let reported = notes(&result);
    assert_eq!(reported.len(), 1 + usize::from(changer.is_some()), "{text}");
    compare_note(&reported, "changed", mode, changed, effect);
    if let Some(value) = changer {
        compare_note(&reported, "changer", mode, value, effect);
    }
    expected
}

fn run_guest(catalog: Arc<Catalog>, version: &str, file: &str) -> Vec<Value> {
    let row = catalog
        .syntaxes()
        .iter()
        .find(|s| {
            syntax_element_class(s)
                .is_some_and(|c| c.as_str() == "ch.njol.skript.effects.EffChange")
                && syntax_is_owned_by_skript(s)
        })
        .unwrap();
    assert_eq!(row.common().unwrap().addon.version, version);
    let mut host = ParserHost::new(
        CORE,
        HostConfig {
            syntax_catalog: Some(catalog.clone()),
            ..HostConfig::default()
        },
    )
    .unwrap();
    let dir = env::var_os("SKRIPT_GUEST_DIR").unwrap();
    let bytes = std::fs::read(Path::new(&dir).join(file)).unwrap();
    let start = Instant::now();
    host.load_addon(&bytes).unwrap();
    println!(
        "Skript {version}, {file}, guest initialization {:?}",
        start.elapsed()
    );
    let report = host.registration_report(ADDON).unwrap();
    assert!(report.excluded.is_empty(), "{:?}", report.excluded);
    let [binding] = report.active.as_slice() else {
        panic!("expected just the change handler")
    };
    assert_eq!(binding.handler_id, "change");
    assert_eq!(binding.registration_ids, [row.registration_id().as_str()]);

    let mut results = Vec::new();
    for (i, &case) in CASES.iter().enumerate() {
        results.push(compare(&mut host, row, &format!("change-{i}"), 1, case));
    }
    if version == "2.6.4" {
        let result = observe(&mut host, "decrease", 1, DECREASE.0, false);
        assert!(notes(&result).is_empty());
    } else {
        results.push(compare(&mut host, row, "decrease", 1, DECREASE));
    }
    let editing = observe(&mut host, "editing", 1, "increase {_x} by ", false);
    assert!(notes(&editing).is_empty());
    let repaired = compare(&mut host, row, "editing", 2, INCREASE);
    assert_eq!(repaired, results[1]);
    results
}

#[test]
#[ignore = "requires packaged guest components and current and legacy standard snapshots"]
fn packaged_guests_read_the_same_change_occurrences() {
    for (var, version) in [
        ("SKRIPT_CHANGE_CURRENT", "2.15.4"),
        ("SKRIPT_CHANGE_LEGACY", "2.6.4"),
    ] {
        let snapshot = ssg::load_for_parsing(env::var_os(var).expect(var)).unwrap();
        assert_eq!(snapshot.manifest().schema_version, 7);
        let catalog = Arc::new(snapshot.into_catalog());
        let normal = run_guest(catalog.clone(), version, "named.wasm");
        let alias = run_guest(catalog, version, "named-alias.wasm");
        assert_eq!(normal, alias);
    }
}
