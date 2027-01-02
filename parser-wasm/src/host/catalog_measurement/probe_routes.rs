//! Compare child parser entry and adoption on matching input spans.
use super::*;
use std::{env, fs, path::PathBuf};
#[path = "../../../tests/support/probe.rs"]
mod probe;
use probe::{CASES, registration};

mod child_queries;
mod recovery;

fn fixture() -> ParserHost {
    fixture_with_provider("word.wasm")
}

fn fixture_with_provider(provider: &str) -> ParserHost {
    let source = change_control::catalog();
    let catalog = probe::catalog(&source);
    let mut host = change_control::start(Arc::new(catalog));
    let dir = PathBuf::from(env::var_os("SKRIPT_GUEST_DIR").unwrap());
    for file in [provider, "probe.wasm"] {
        host.load_addon(&fs::read(dir.join(file)).unwrap()).unwrap();
    }
    let report = host.registration_report("example.probe").unwrap();
    assert_eq!(report.active.len(), CASES.len(), "{:?}", report.excluded);
    host
}

struct Trial {
    result: Result<WasmExpressionParseResult, HostError>,
    words: u64,
    tokens: u64,
    parents: BTreeMap<String, u64>,
    observed: u64,
    visited: bool,
    marks: [bool; 2],
    changes: StateReadWriteSet,
    core: BTreeMap<String, u64>,
}

fn run(host: &mut ParserHost, revision: u64, key: &str, text: &str, fallback: bool) -> Trial {
    attempt(host, revision, revision, key, text, fallback, false)
}

fn attempt(
    host: &mut ParserHost,
    revision: u64,
    invocation_id: u64,
    key: &str,
    text: &str,
    fallback: bool,
    publish: bool,
) -> Trial {
    let [core, words, parents] = std::array::from_fn(|index| {
        let probe = Probe::default();
        host.components[index].store.data_mut().catalog_measurement = Some(probe.clone());
        probe
    });
    let document_id = "file:///workspace/probe.sk".to_owned();
    let tx = host
        .begin_parse("file:///workspace", &document_id, revision)
        .unwrap();
    if key == "DropWord" {
        tx.enable_read_observations().unwrap();
        host.body_observing = true;
    }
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
    let issued = host.next_parse_result_token;
    let started = std::time::Instant::now();
    let result = host.parse_expression_in_parse(
        &tx,
        InvocationContext {
            invocation_id,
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
    let elapsed = started.elapsed();
    if key == "DropWord" {
        host.body_observing = false;
        let observations = tx.observed_reads_from("example.probe");
        eprintln!("declined parent read observations={observations}");
        assert_eq!(observations, 3);
    }
    let changes = tx.read_write_set().unwrap();
    eprintln!(
        "overlay reads={} writes={:?}",
        changes.reads.len(),
        changes.writes
    );
    let tokens = host.next_parse_result_token - issued;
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
    let mut state = tx.begin_invocation("example.probe").unwrap();
    let marks = ["started", "visited"].map(|key| {
        state
            .get(
                StateScope::Parse,
                NamespaceVisibility::Private,
                "parents",
                key,
            )
            .unwrap()
            .is_some()
    });
    state.rollback();
    eprintln!("parent marks={marks:?}");
    if publish {
        let outside = || {
            let other = host
                .state_store
                .begin_parse("file:///workspace", "file:///workspace/probe.sk", revision)
                .unwrap();
            let values = [("example.probe", "parents"), ("example.word", "words")].map(
                |(owner, namespace)| {
                    let mut reader = other.begin_invocation(owner).unwrap();
                    let value = reader
                        .get(
                            StateScope::Document,
                            NamespaceVisibility::Private,
                            namespace,
                            "accepted",
                        )
                        .unwrap();
                    reader.rollback();
                    value.is_some()
                },
            );
            other.cancel().unwrap();
            values
        };
        assert_eq!(outside(), [false, false]);
        let committed = tx.commit().unwrap();
        assert_eq!(committed.writes, 2);
        assert_eq!(outside(), [true, true]);
    } else {
        tx.cancel().unwrap();
    }
    let provider = words.take_all();
    let words = provider.hooks.values().map(|s| s.calls).sum::<u64>();
    let p = parents.take_all();
    let observed = p.imports[Operation::RegisteredHandlerMatches as usize].calls;
    let tally = |m: Measurement| {
        m.hooks
            .into_iter()
            .map(|(id, s)| (id, s.calls))
            .collect::<BTreeMap<_, _>>()
    };
    for (role, data) in [("parent", &p), ("provider", &provider)] {
        let mut bytes = 0;
        let mut fuel = 0;
        let mut ns = 0;
        for hook in data.hooks.values() {
            bytes += hook.input_string_bytes;
            fuel += hook.fuel_consumed;
            ns += hook.wall_ns;
        }
        eprintln!("{key} {role} input={bytes} fuel={fuel} ns={ns} total={elapsed:?}");
    }
    let parents = tally(p);
    let core = tally(core.take_all());
    print!(
        "{revision}: {key} {text:?} fallback={fallback} tokens={tokens} provider={words} parent={parents:?} observed={observed} visited={visited} core={core:?}"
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
                    c.node.metadata.get("example.probe/child"),
                    c.node.parsed_capture_refs().count(),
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
        tokens,
        parents,
        observed,
        visited,
        marks,
        changes,
        core,
    }
}

impl Trial {
    fn entries(&self, key: &str) -> u64 {
        self.parents
            .iter()
            .filter(|(name, _)| name.split('/').next() == Some(key))
            .map(|(_, calls)| calls)
            .sum()
    }

    fn native_child_entries(&self) -> BTreeMap<&str, u64> {
        self.core
            .iter()
            .filter(|(key, _)| !key.starts_with("core.registered-expression-semantics/"))
            .map(|(key, calls)| (key.as_str(), *calls))
            .collect()
    }

    fn parsed(&self) -> &WasmExpressionParseResult {
        let r = self.result.as_ref().unwrap();
        assert!(r.failures.is_empty(), "{:?}", r.failures);
        assert!(r.effects.parse_requests.is_empty());
        assert!(r.effects.parse_results.is_empty());
        assert!(r.effects.context_updates.is_empty());
        r
    }

    fn accepted(&self, key: &str) -> &ExpressionNode {
        let r = self.parsed();
        let node = &r.matches.selected.as_ref().unwrap().node;
        if key != "Direct" {
            let ExpressionNodeKind::Registered {
                registration_id,
                pattern_index,
                ..
            } = &node.kind
            else {
                panic!("expected registered expression {key}");
            };
            assert_eq!(registration_id, &registration(key));
            assert_eq!(*pattern_index, 0);
            assert!(self.entries(key) > 0);
            let mut admitted = r.calls.iter().filter(|c| c.component_id == "example.probe");
            assert!(
                admitted.next().is_some_and(
                    |c| c.subscription_id == key && c.origin == HookCallOrigin::Executed
                )
            );
            assert!(
                admitted.all(|c| c.subscription_id == key && c.origin == HookCallOrigin::Executed)
            );
        }
        node
    }

    fn rejected(&self) {
        let r = self.parsed();
        assert!(r.matches.selected.is_none() && r.matches.alternatives.is_empty());
        assert!(r.calls.is_empty());
        assert!(!self.visited);
    }

    fn fallback(&self) -> ExpressionNode {
        let mut node = self.accepted("Fallback").clone();
        assert!(!self.visited);
        assert_eq!(node.metadata["example.probe/child"], "fallback");
        assert!(node.children.is_empty() && node.public_data.is_empty());
        assert_eq!(node.parsed_capture_refs().count(), 0);
        let r = self.parsed();
        assert!(r.matches.alternatives.is_empty());
        assert!(
            r.effects.diagnostics.is_empty(),
            "{:?}",
            r.effects.diagnostics
        );
        assert!(r.calls.iter().all(|c| c.component_id != "example.word"));
        // Deferred state has allocation identity, checked separately via the transaction.
        node.effects = None;
        node
    }
}

fn native(control: &Trial, trial: &Trial, key: &str, offset: usize) {
    let direct = control.accepted("Direct");
    let node = trial.accepted(key);
    let range = ParserTextRange::new(offset, offset + 1);
    assert_eq!(direct.span.mapped.virtual_range, range);
    let [origin] = direct.span.mapped.origins.as_slice() else {
        panic!("expected exact origin")
    };
    assert_eq!(origin.original_range, range);
    assert!(matches!(origin.kind, ParserOriginKind::Exact));
    let ty = direct.return_type.as_ref().unwrap().as_str();
    assert_eq!(direct.multiplicity, Some(Multiplicity::Single));
    assert_eq!(
        node.metadata["example.probe/child"],
        format!("host.expression 5 {offset}..{} {ty}/single", offset + 1)
    );
    assert_eq!(trial.words, 0);
    assert!(!trial.visited);
    // Compare actual child calls with one direct parse. The outer syntax has
    // its own semantic hook, independent of the two SDK reads of the child.
    let direct_entries = control.native_child_entries();
    assert!(!direct_entries.is_empty());
    assert_eq!(trial.native_child_entries(), direct_entries);
    if key == "Native" {
        let child = node.parsed_capture_refs().next().unwrap();
        assert_eq!(child.span().mapped, direct.span.mapped);
        assert_eq!(child.capture_index(), 0);
        assert_eq!(child.binding_parser_id(), "host.expression");
        assert_eq!(child.summary().unwrap().return_type, direct.return_type);
        assert_eq!(child.summary().unwrap().multiplicity, direct.multiplicity);
        assert_eq!(trial.tokens, 0);
    } else {
        assert!(trial.tokens > 0);
        assert_eq!(trial.entries(key), 2 * trial.tokens);
        assert_eq!(node.parsed_capture_refs().count(), 0);
    }
}

fn compare_word(
    control: &Trial,
    declared: &Trial,
    key: &str,
    value: &str,
    ok: bool,
    registered: bool,
) {
    let explicit = if registered {
        "Explicit"
    } else {
        "ExplicitAbsent"
    };
    let reference = control.accepted(explicit);
    assert!(control.tokens > 0);
    assert_eq!(control.entries(explicit), 2 * control.tokens);
    assert_eq!(reference.parsed_capture_refs().count(), 0);
    assert_eq!(reference.metadata["example.probe/child"], value);
    let node = declared.accepted(key);
    assert_eq!(node.metadata["example.probe/child"], value);
    assert_eq!(node.parsed_capture_refs().count(), 1);
    let capture = node.parsed_capture_refs().next().unwrap();
    assert_eq!(capture.capture_index(), 0);
    assert_eq!(
        capture.binding_parser_id(),
        if registered {
            "fixture.word"
        } else {
            "fixture.absent"
        }
    );
    assert_eq!(capture.summary().is_some(), ok);
    for trial in [control, declared] {
        assert!(trial.native_child_entries().is_empty());
        assert_eq!(trial.words > 0, registered);
        assert_eq!(trial.visited, ok);
    }
}

#[test]
#[ignore = "requires the word and probe SDK components"]
fn compare_parser_routes() {
    let mut host = fixture();
    let mut revision = 0;
    let mut run_case = |key: &str, text: &str, fallback: bool| {
        revision += 1;
        run(&mut host, revision, key, text, fallback)
    };
    let direct = run_case("Direct", "probe 5", false);
    let fixed = run_case("Native", "probe 5", false);
    let explicit = run_case("Explicit", "probe tok7", false);
    let required = run_case("Required", "probe tok7", false);
    let optional = run_case("Optional", "probe tok7", false);
    let explicit_bad = run_case("Explicit", "probe bad", false);
    let bad = run_case("Required", "probe bad", false);
    let recovered = run_case("Required", "probe bad", true);
    let allowed_bad = run_case("Optional", "probe bad", false);
    let missing = run_case("AbsentRequired", "probe tok7", false);
    let allowed_missing = run_case("AbsentOptional", "probe tok7", false);
    let explicit_missing = run_case("ExplicitAbsent", "probe tok7", false);
    let ignored = run_case("Unclaimed", "probe tok7", false);
    let clean = run_case("Fallback", "probe tok7", false);
    let declined = run_case("Decline", "probe tok7", true);
    let retry = run_case("Decline", "probe tok7", true);
    let inner = run_case("Direct", "probe take(5)", false);
    let dynamic = run_case("Dynamic", "probe take(5)", false);
    let skipped = run_case("Dynamic", "probe skip(5)", false);
    let corrupt = run_case("Corrupt", "probe tok7", false);

    native(&direct, &fixed, "Native", 6);
    native(&inner, &dynamic, "Dynamic", 11);
    let value = "fixture.word tok7 6..10 java.lang.String/single";
    compare_word(&explicit, &required, "Required", value, true, true);
    compare_word(&explicit, &optional, "Optional", value, true, true);
    compare_word(
        &explicit_bad,
        &allowed_bad,
        "Optional",
        "fixture.word bad 6..9 word.mismatch:expected a known word",
        false,
        true,
    );
    compare_word(
        &explicit_missing,
        &allowed_missing,
        "AbsentOptional",
        "fixture.absent tok7 6..10 parser.unhandled:no registered parser handled the request",
        false,
        false,
    );
    for trial in [&bad, &missing, &ignored] {
        trial.rejected();
        assert!(trial.parents.is_empty());
        assert!(trial.native_child_entries().is_empty());
    }
    assert!(bad.words > 0 && ignored.words > 0);
    assert_eq!(missing.words, 0);
    assert!(recovered.words > 0);
    assert_eq!(recovered.entries("Required"), 0);
    recovered.fallback();

    assert_eq!(clean.words, 0);
    assert_eq!(clean.observed, 0);
    let baseline = clean.fallback();
    let fresh = run(&mut fixture(), 1, "Decline", "probe tok7", true);
    for trial in [&declined, &retry, &fresh] {
        assert!(trial.words > 0 && trial.observed > 0);
        assert_eq!(trial.observed, trial.entries("Decline"));
        assert_eq!(trial.fallback(), baseline);
        assert_eq!(trial.parsed().calls, clean.parsed().calls);
    }

    skipped.rejected();
    assert!(skipped.entries("Dynamic") > 0);
    assert!(skipped.native_child_entries().is_empty());
    assert_eq!((skipped.words, skipped.tokens), (0, 0));
    assert!(skipped.parsed().effects.diagnostics.is_empty());

    assert!(corrupt.words > 0 && !corrupt.visited);
    assert!(corrupt.parents.is_empty());
    let error = corrupt.result.as_ref().unwrap_err();
    let fault = skript_parser::extension_fault(error).expect("a bad parser response must fault");
    assert_eq!(fault.component_id, "example.word");
    assert_eq!(fault.code, "parser.extension-invalid-output");
    assert!(
        fault
            .message
            .contains("request ID or parser ID does not match")
    );
}

pub(super) fn expected_diagnostics(policy: &str) -> String {
    const INFO: &str = r#""word.info" "token recognized" Information 6..10[Exact 6..10 None] => "digit" 9..10[Exact 9..10 None]"#;
    const HINT: &str = r#""word.hint" "inspect the prefix" Hint 6..10[Exact 6..10 None] => "prefix" 6..9[Exact 6..9 None]"#;
    const NOTICE: &str = r#""word.notice" "check the token" Warning 6..10[Exact 6..10 None] => "last" 9..10[Exact 9..10 None] => "first" 6..7[Exact 6..7 None]"#;
    match policy {
        "error" => r#""word.mismatch" "expected a known word" Error 6..9[Exact 6..9 None] => "start" 6..7[Exact 6..7 None]"#.into(),
        "warning" => r#""word.mismatch" "expected a known word" Warning 6..9[Exact 6..9 None] => "last" 8..9[Exact 8..9 None]"#.into(),
        "info" => INFO.into(),
        "hint" => HINT.into(),
        "both" => [NOTICE, INFO, HINT].join(" | "),
        _ => panic!("unexpected diagnostic policy {policy}"),
    }
}

#[test]
#[ignore = "requires the word and probe SDK components"]
fn parents_receive_ordered_parser_diagnostics_without_leaking_declined_work() {
    let mut host = fixture();
    let mut revision = 0;
    let mut attempt = |key: &str, text: &str, fallback: bool| {
        revision += 1;
        run(&mut host, revision, key, text, fallback)
    };
    let mut mismatches = Vec::new();
    for (name, policy, success) in [
        ("Error", "error", false),
        ("Warning", "warning", false),
        ("Info", "info", true),
        ("Hint", "hint", true),
        ("Both", "both", true),
    ] {
        let text = if success { "probe tok7" } else { "probe bad" };
        let expected = expected_diagnostics(policy);
        let value = if success {
            "fixture.word tok7 6..10 java.lang.String/single"
        } else {
            "fixture.word bad 6..9 word.mismatch:expected a known word"
        };
        // Both parents report their actual input, independently of whether
        // the diagnostics appear on the accepted expression.
        for (mode, calls, children) in [("Explicit", 2, 0), ("Optional", 1, 1)] {
            let key = format!("{mode}{name}");
            let trial = attempt(&key, text, false);
            let node = trial.accepted(&key);
            assert_eq!(
                (trial.tokens, trial.words, trial.entries(&key)),
                (1, 1, calls)
            );
            assert_eq!(trial.visited, success);
            assert_eq!(node.parsed_capture_refs().count(), children);
            assert_eq!(node.metadata["example.probe/child"], value);
            let read = node.metadata.get("example.probe/diagnostics");
            println!("{key} diagnostics={read:?}");
            if read != Some(&expected) {
                mismatches.push(key);
            }
        }
    }
    let text = "probe tok7";
    let clean = attempt("Fallback", text, false);
    let baseline = clean.fallback();
    let declined = attempt("DeclineBoth", text, true);
    let retry = attempt("DeclineBoth", text, true);
    let fresh = run(&mut fixture(), 1, "DeclineBoth", text, true);
    for trial in [&declined, &retry, &fresh] {
        assert_eq!(
            (trial.words, trial.tokens, trial.entries("DeclineBoth")),
            (1, 1, 1)
        );
        assert_eq!(trial.fallback(), baseline);
        assert_eq!(trial.parsed().calls, clean.parsed().calls);
        if trial.observed != 1 {
            mismatches.push("DeclineBoth".to_owned());
        }
    }
    assert!(
        mismatches.is_empty(),
        "lost diagnostic fields: {mismatches:?}"
    );
}
