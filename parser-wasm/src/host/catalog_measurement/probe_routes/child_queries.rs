//! Observe physical calls separately from the effects adopted by a parent.
use super::*;
use crate::host::continuation::tests::{Plan, Trace, trace};

const INPUT: &str = "probe tok7";

fn drive(host: &mut ParserHost, revision: u64, key: &str, plan: Plan) -> (Trial, Trace) {
    trace(plan, || run(host, revision, key, INPUT, false))
}

fn adopted(trial: &Trial, key: &str, rounds: u64) {
    let node = trial.accepted(key);
    assert_eq!(
        node.metadata["example.probe/child"],
        "fixture.word tok7 6..10 java.lang.String/single"
    );
    assert_eq!(
        node.metadata["example.probe/diagnostics"],
        expected_diagnostics("both")
    );
    assert_eq!(trial.marks, [true, true]);
    assert!(trial.visited);
    assert_eq!(trial.changes.writes.len(), 5);
    assert_eq!(
        (trial.words, trial.observed, trial.entries(key)),
        (1, 1, rounds + 1)
    );
    let result = trial.parsed();
    assert_eq!(
        result
            .effects
            .diagnostics
            .iter()
            .filter(|d| d.code == "probe.accepted")
            .count(),
        1
    );
}

fn clean(trial: &Trial) {
    assert_eq!(trial.marks, [false; 2]);
    assert!(!trial.visited);
    assert!(trial.changes.writes.is_empty(), "{:?}", trial.changes);
}

#[test]
#[ignore = "requires independently packaged guests"]
fn staged_children() {
    let mut host = fixture();
    for (i, key) in ["SyncWord", "Ask", "Twice"].into_iter().enumerate() {
        let plan = Plan {
            repeat_previous: true,
            ..Default::default()
        };
        let (trial, t) = drive(&mut host, 1 + i as u64, key, plan);
        adopted(&trial, key, i as u64);
        assert_eq!(
            (t.issued, t.received, t.refused),
            (i, i, i.saturating_sub(1))
        );
        if key == "Twice" {
            assert_eq!(
                trial.accepted(key).metadata["example.probe/digit"],
                "host.expression 7 9..10 java.lang.Long/single"
            );
        }
    }
    let text = "probe take(5)";
    let direct = run(&mut host, 4, "Direct", text, false);
    let (look, t) = trace(Plan::default(), || run(&mut host, 5, "Look", text, false));
    native(&direct, &look, "Look", 11);
    assert_eq!((t.issued, t.received), (1, 1));
    let (skip, t) = trace(Plan::default(), || {
        run(&mut host, 6, "Look", "probe skip(5)", false)
    });
    skip.rejected();
    clean(&skip);
    assert_eq!((t.issued, t.received, skip.tokens), (0, 0, 0));
}

#[test]
#[ignore = "requires independently packaged guests"]
fn unresolved_left_does_not_hide_right_warning() {
    let mut host = fixture();
    for (i, (input, status)) in [("probe bad tok7", "Failed"), ("probe yes tok7", "Success")]
        .into_iter()
        .enumerate()
    {
        let (trial, t) = trace(Plan::default(), || {
            run(&mut host, 1 + i as u64, "Pair", input, false)
        });
        assert_eq!((t.issued, t.received, trial.words), (2, 2, 2));
        assert_eq!(
            trial.accepted("Pair").metadata["example.probe/child"],
            status
        );
        assert_eq!(
            trial.changes.writes.iter().any(|key| key.key == "left"),
            status == "Success"
        );
        let [d] = trial.parsed().effects.diagnostics.as_slice() else {
            panic!("expected one warning")
        };
        assert_eq!(d.code, "word.right");
        assert_eq!(d.severity, DiagnosticSeverity::Warning);
        assert_eq!(
            (d.span.virtual_range.start, d.span.virtual_range.end),
            (10, 14)
        );
    }
    let dropped = run(&mut host, 3, "DropPair", "probe bad tok7", true);
    assert_eq!((dropped.words, dropped.observed), (2, 1));
    dropped.fallback();
    clean(&dropped);
}

#[test]
#[ignore = "requires independently packaged guests"]
fn live_waiters_survive_crossed_replies() {
    let mut host = fixture();
    let baseline = run(&mut host, 1, "Fallback", INPUT, false).fallback();
    let (declined, old_parent) = trace(Plan::default(), || {
        run(&mut host, 2, "DropWord", INPUT, true)
    });
    assert_eq!(declined.fallback(), baseline);
    assert_eq!(
        (
            declined.entries("DropWord"),
            declined.words,
            declined.observed
        ),
        (2, 1, 1)
    );
    clean(&declined);
    let (old_call, earlier) = trace(Plan::default(), || {
        attempt(&mut host, 2, 3, "Ask", INPUT, false, false)
    });
    adopted(&old_call, "Ask", 1);
    let (nested, other_guest) = drive(&mut host, 2, "Cycle", Plan::default());
    nested.rejected();
    assert_eq!(nested.observed, 1);
    assert!(other_guest.received > 1);
    let plan = Plan {
        old: vec![
            other_guest.replies[0].clone(),
            old_parent.replies[0].clone(),
            earlier.replies[0].clone(),
        ],
        change_request: true,
        ..Default::default()
    };
    let (correct, t) = drive(&mut host, 2, "Ask", plan);
    assert_eq!(
        (t.issued, t.refused, t.received, t.duplicates),
        (1, 7, 1, 1)
    );
    adopted(&correct, "Ask", 1);
}

#[test]
#[ignore = "requires independently packaged guests"]
fn independent_hosts_exchange_answers_before_resuming() {
    use std::sync::mpsc::channel;
    for cancel in [false, true] {
        let (send_a, recv_a) = channel();
        let (send_b, recv_b) = channel();
        let (done, wait) = channel();
        let a = std::thread::Builder::new()
            .stack_size(8 << 20)
            .spawn(move || {
                let mut host = fixture();
                host.native_cancellation = Some(DocumentCancellationToken::new());
                let plan = Plan {
                    exchange: Some((send_a, recv_b)),
                    cancel_after: cancel,
                    ..Default::default()
                };
                let (trial, t) = drive(&mut host, 1, "Ask", plan);
                assert_eq!(t.refused, 1);
                if cancel {
                    cancelled(&trial);
                    assert_eq!(t.received, 0);
                } else {
                    adopted(&trial, "Ask", 1);
                    assert_eq!(t.received, 1);
                }
                done.send(()).unwrap();
            })
            .unwrap();
        let mut host = fixture();
        let plan = Plan {
            exchange: Some((send_b, recv_a)),
            wait: Some(wait),
            ..Default::default()
        };
        let (trial, t) = drive(&mut host, 1, "Ask", plan);
        a.join().unwrap();
        adopted(&trial, "Ask", 1);
        assert_eq!((t.refused, t.received), (1, 1));
    }
}

#[test]
#[ignore = "requires independently packaged guests"]
fn cycles_end_and_spent_tokens_cannot_be_reissued() {
    let mut host = fixture();
    for (i, key) in ["Cycle", "Indirect"].into_iter().enumerate() {
        let (trial, t) = drive(&mut host, 1 + i as u64, key, Plan::default());
        trial.rejected();
        assert_eq!(trial.observed, 1);
        assert!(t.received >= 2 && t.received <= 5);
        clean(&trial);
    }
    let (bad, t) = drive(&mut host, 3, "Replay", Plan::default());
    clean(&bad);
    let fault = skript_parser::extension_fault(bad.result.as_ref().unwrap_err()).unwrap();
    assert!(fault.message.contains("only the host"), "{fault:?}");
    assert_eq!((t.issued, t.received), (1, 0));
    adopted(&run(&mut host, 4, "Ask", INPUT, false), "Ask", 1);
}

fn cancelled(trial: &Trial) {
    let error = trial.result.as_ref().unwrap_err();
    assert!(
        skript_parser::parse_cancellation(error).is_some(),
        "{error:?}"
    );
    clean(trial);
}

#[test]
#[ignore = "requires independently packaged guests"]
fn cancellation_at_each_child_boundary_rolls_back_the_parent() {
    let mut host = fixture();
    for stage in 0..4 {
        let token = DocumentCancellationToken::new();
        host.native_cancellation = Some(token.clone());
        if stage == 1 || stage == 3 {
            let component = if stage == 1 { 1 } else { 2 };
            host.components[component]
                .store
                .data_mut()
                .cancel_token_after_state_put = Some(("visited".into(), token.clone()));
        }
        let plan = Plan {
            cancel_before: stage == 0,
            cancel_after: stage == 2,
            ..Default::default()
        };
        let (trial, t) = drive(&mut host, 1 + stage * 2, "Ask", plan);
        assert!(token.is_cancelled());
        cancelled(&trial);
        assert_eq!(trial.words, u64::from(stage != 0));
        assert_eq!(trial.entries("Ask"), 1 + u64::from(stage == 3));
        assert_eq!(t.received, usize::from(stage == 3));
        host.native_cancellation = Some(DocumentCancellationToken::new());
        let (retry, next) = drive(
            &mut host,
            2 + stage * 2,
            "Ask",
            Plan {
                old: t.replies,
                ..Default::default()
            },
        );
        adopted(&retry, "Ask", 1);
        assert_eq!(next.received, 1);
    }
}

#[test]
#[ignore = "requires independently packaged guests"]
fn child_and_parent_faults_release_their_waiters() {
    for key in ["CorruptChild", "TrapChild", "TrapParent"] {
        let mut host = fixture();
        let (trial, t) = drive(&mut host, 1, key, Plan::default());
        clean(&trial);
        let error = trial.result.as_ref().unwrap_err();
        let fault = skript_parser::extension_fault(error).unwrap();
        let parent = key == "TrapParent";
        assert_eq!(
            fault.component_id,
            if parent {
                "example.probe"
            } else {
                "example.word"
            }
        );
        assert_eq!(
            (trial.words, trial.observed, t.received),
            (1, u64::from(parent), usize::from(parent))
        );
        if key == "CorruptChild" {
            assert_eq!(fault.code, "parser.extension-invalid-output");
            assert!(fault.message.contains("request ID"));
        }
    }
}

#[test]
#[ignore = "requires independently packaged guests"]
fn waiting_never_refills_call_or_round_budgets() {
    let mut host = fixture();
    host.config.max_parser_rounds = 3;
    adopted(&run(&mut host, 1, "Twice", INPUT, false), "Twice", 2);
    for i in 0..2 {
        host.config.max_parser_rounds = if i == 0 { 2 } else { 3 };
        if i == 1 {
            // The independent Core callback also consumes one slot.
            host.config.max_calls_per_dispatch = 3;
        }
        let (trial, t) = drive(&mut host, i + 2, "Twice", Plan::default());
        clean(&trial);
        let error = trial.result.as_ref().unwrap_err();
        let code = if i == 0 { "round" } else { "call" };
        assert!(
            format!("{error:?}").to_lowercase().contains(code),
            "{error:?}"
        );
        assert_eq!(trial.entries("Twice"), 2);
        assert_eq!(t.received, 1 + i as usize);
    }
}

#[test]
#[ignore = "requires independently packaged guests"]
fn committed_marks_are_private_until_the_transaction_is_accepted() {
    for key in ["SyncWord", "Ask"] {
        let trial = attempt(&mut fixture(), 1, 1, key, INPUT, false, true);
        adopted(&trial, key, u64::from(key == "Ask"));
    }
}

#[test]
#[ignore = "requires independently packaged guests"]
fn nested_queries_share_the_depth_limit() {
    let mut host = fixture();
    host.config.max_parser_rounds = 2;
    let (trial, t) = drive(&mut host, 1, "Indirect", Plan::default());
    clean(&trial);
    let error = trial.result.as_ref().unwrap_err();
    assert!(format!("{error:?}").contains("round"), "{error:?}");
    assert_eq!(t.received, 0);
    host.config.max_parser_rounds = 5;
    adopted(&run(&mut host, 2, "Ask", INPUT, false), "Ask", 1);
}
