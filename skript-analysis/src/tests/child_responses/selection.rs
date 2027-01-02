//! Interleave publication without editing, cancelling or rebuilding the host.
use super::*;
use parser_wasm::state::{NamespaceVisibility, StateError, StateScope};
use std::cell::Cell;

const PARENT: &str = "example.selection";
const CHILD: &str = "example.flags";

fn source(operand: u8) -> String {
    format!(
        "on load:\n    set {{_v}} to 1\n    send \"seen=%{{_v}}%\" to console\non load:\n    add {operand} to {{_a}}\n"
    )
}

fn open(reader: u8, writer: u8) -> Session {
    let mut s = Session::new(
        "file:///project",
        &core(),
        snapshot(),
        &[&guest("flags.wasm"), &guest("selection.wasm")],
        vec![],
    )
    .unwrap();
    s.open(ID, 1, source(reader)).unwrap();
    s.open(OTHER, 1, source(writer)).unwrap();
    s
}

fn read(s: &Session, id: &str, guest: &str, scope: StateScope, key: &str) -> Option<u8> {
    let revision = s.documents[id].host_revision.unwrap_or(s.native_revision);
    let tx = s.host.begin_parse(&s.project, id, revision).unwrap();
    let mut call = tx.begin_invocation(guest).unwrap();
    let value = call
        .get(scope, NamespaceVisibility::Private, "flags", key)
        .unwrap();
    call.rollback();
    tx.cancel().unwrap();
    value.map(|v| v.bytes[0])
}

fn decision(s: &Session) -> Option<u8> {
    assert_eq!(read(s, ID, PARENT, StateScope::Document, "declined"), None);
    read(s, ID, PARENT, StateScope::Document, "decision")
}

fn check_writer(s: &Session, writer: u8) {
    for id in [ID, OTHER] {
        assert_eq!(
            read(s, id, CHILD, StateScope::Project, "key"),
            (writer == 3).then_some(1)
        );
        assert_eq!(
            read(s, id, CHILD, StateScope::Document, "key"),
            (id == OTHER && writer == 4).then_some(1)
        );
    }
}

// Count the two declaration scans, the other document's body and the target
// separately from the single result we will attempt to publish.
fn count_queries(count: Rc<Cell<usize>>) {
    parser_wasm::host::before_child_response(move |component| {
        if component == PARENT {
            count.set(count.get() + 1);
        }
        if count.get() < 4 {
            count_queries(count);
        }
    });
}

fn compute(s: &mut Session, id: &str, kind: &str) -> Pending {
    let count = Rc::new(Cell::new(0));
    count_queries(count.clone());
    let pending = s.compute(id).unwrap();
    let a = &pending.0;
    assert!(a.accepted(), "{:?}", a.diagnostics());
    assert!(a.parsed().component_failures.is_empty());
    assert!(a.parsed().fault_regions.is_empty());
    assert_eq!(count.get(), 4);
    assert_eq!(a.diagnostics().len(), 1, "{:?}", a.diagnostics());
    assert_eq!(a.diagnostics()[0].code, format!("selection.{kind}"));
    let keys = &a.parsed().state.read_write_set;
    let reads = keys
        .reads
        .iter()
        .filter(|r| r.owner.as_deref() == Some(CHILD))
        .count();
    let writes = keys
        .writes
        .iter()
        .filter(|r| r.namespace == "flags" && r.scope != StateScope::Parse)
        .count();
    let selected = matches!(kind, "absent" | "present");
    assert_eq!(reads, usize::from(selected));
    assert_eq!(
        keys.namespace_revisions
            .keys()
            .any(|key| key.scope == StateScope::Project && key.owner.as_deref() == Some(CHILD)),
        selected || kind == "updated"
    );
    assert_eq!(
        writes,
        match kind {
            "unchanged" => 0,
            "absent" | "present" => 2,
            _ => 1,
        }
    );
    let calls: Vec<_> = a
        .syntax_calls()
        .iter()
        .filter(|c| c.component_id == PARENT)
        .map(|c| c.subscription_id.as_str())
        .collect();
    eprintln!(
        "{id} {kind} queries={} calls={calls:?} reads={reads} writes={writes}",
        count.get()
    );
    assert_eq!(calls.iter().filter(|c| **c == "choose").count(), 2);
    assert!(calls.contains(&"fallback"));
    pending
}

fn publish(s: &mut Session, p: Pending) -> Arc<Analysis> {
    let a = s.try_publish(p).unwrap().unwrap();
    assert!(s.is_current(&a));
    a
}

fn writer_result(writer: u8) -> &'static str {
    match writer {
        3 => "updated",
        4 => "local",
        5 => "unchanged",
        _ => unreachable!(),
    }
}

fn fresh(reader: u8, writer: u8) -> (Session, Arc<Analysis>) {
    let mut fresh = open(reader, writer);
    let b = compute(&mut fresh, OTHER, writer_result(writer));
    publish(&mut fresh, b);
    check_writer(&fresh, writer);
    let a = compute(
        &mut fresh,
        ID,
        if writer == 3 { "present" } else { "fallback" },
    );
    let answer = publish(&mut fresh, a);
    (fresh, answer)
}

fn compare_fresh(s: &Session, a: &Analysis, reader: u8, writer: u8) {
    let (fresh, b) = fresh(reader, writer);
    assert_eq!(a.source(), b.source());
    assert_eq!(a.version(), b.version());
    assert_eq!(a.diagnostics(), b.diagnostics());
    let left = &a.parsed().state;
    let right = &b.parsed().state;
    assert_eq!(left.writes, right.writes);
    assert_eq!(left.read_write_set.reads, right.read_write_set.reads);
    assert_eq!(left.read_write_set.writes, right.read_write_set.writes);
    let view = |a: &Analysis| {
        let nodes = a
            .parsed()
            .ast
            .nodes
            .iter()
            .map(|n| (&n.kind, &n.span))
            .collect::<Vec<_>>();
        let calls = a
            .syntax_calls()
            .iter()
            .map(|c| (&c.component_id, &c.subscription_id))
            .collect::<Vec<_>>();
        format!("{nodes:?} {calls:?}")
    };
    assert_eq!(view(a), view(&b));
    assert_eq!(
        a.parsed().dynamic_syntax.definitions,
        b.parsed().dynamic_syntax.definitions
    );
    assert_eq!(
        a.parsed().dynamic_syntax.overrides,
        b.parsed().dynamic_syntax.overrides
    );
    for (at, _) in a.source().char_indices() {
        assert_eq!(a.references_at(at, true), b.references_at(at, true));
        assert_eq!(a.definitions_at(at), b.definitions_at(at));
    }
    assert_eq!(decision(s), decision(&fresh));
    check_writer(s, writer);
    assert_eq!(
        read(s, ID, CHILD, StateScope::Document, "child"),
        read(&fresh, ID, CHILD, StateScope::Document, "child")
    );
}

fn race(reader: u8, writer: u8, reverse: bool) {
    let mut s = open(reader, writer);
    let a = compute(&mut s, ID, if reader == 1 { "fallback" } else { "absent" });
    let b = compute(&mut s, OTHER, writer_result(writer));
    check_writer(&s, 5);
    assert_eq!(decision(&s), None);
    assert_eq!(read(&s, ID, CHILD, StateScope::Document, "child"), None);
    assert!(s.current(ID).is_none() && s.current(OTHER).is_none());
    if reverse {
        let a = publish(&mut s, a);
        check_writer(&s, 5);
        publish(&mut s, b);
        assert!(s.is_current(&a));
    } else {
        let published_b = publish(&mut s, b);
        check_writer(&s, writer);
        assert_eq!(decision(&s), None);
        assert!(s.accepts(&a.0));
        if writer == 3 {
            let result = s.try_publish(a);
            let conflict = matches!(&result,
                Err(Error::Host(HostError::StateStore(StateError::TransactionConflict { namespace }))) if namespace == "flags");
            eprintln!(
                "reader={reader} conflict={conflict} result={:?} marker={:?}",
                result.as_ref().map(|a| a.is_some()),
                decision(&s)
            );
            assert!(s.is_current(&published_b));
            let hidden = s.current(ID).is_none()
                && decision(&s).is_none()
                && read(&s, ID, CHILD, StateScope::Document, "child").is_none();
            check_writer(&s, writer);
            let new = compute(&mut s, ID, "present");
            let answer = publish(&mut s, new);
            assert_eq!(decision(&s), Some(1));
            assert_eq!(read(&s, ID, CHILD, StateScope::Document, "child"), Some(9));
            compare_fresh(&s, &answer, reader, writer);
            eprintln!("reader={reader} recomputed=1 fresh=1");
            assert!(conflict && hidden);
            return;
        }
        publish(&mut s, a);
        assert!(s.is_current(&published_b));
    }
    check_writer(&s, writer);
    assert_eq!(decision(&s), Some(0));
    assert_eq!(read(&s, ID, CHILD, StateScope::Document, "child"), None);
    assert_eq!(s.current(ID).unwrap().parsed().state.writes, 1);
    assert_eq!(
        s.current(OTHER).unwrap().parsed().state.writes,
        usize::from(writer == 4)
    );
}

#[test]
#[ignore = "requires the selection and flag components"]
fn declined_child_read_conflicts_with_project_update() {
    race(1, 3, false);
}

#[test]
#[ignore = "requires the selection and flag components"]
fn accepted_child_read_conflicts_with_project_update() {
    race(2, 3, false);
}

#[test]
#[ignore = "requires the selection and flag components"]
fn unchanged_flag_allows_fallback() {
    race(1, 5, false);
}

#[test]
#[ignore = "requires the selection and flag components"]
fn local_flag_allows_both_publication_orders() {
    race(1, 4, false);
    race(1, 4, true);
}

#[test]
#[ignore = "requires the selection and flag components"]
fn reopening_invalidates_only_the_old_result() {
    let mut s = open(1, 4);
    let b = compute(&mut s, OTHER, "local");
    publish(&mut s, b);
    let old = compute(&mut s, ID, "fallback");
    s.close(ID).unwrap();
    s.open(ID, 1, source(1)).unwrap();
    assert!(s.try_publish(old).unwrap().is_none());
    check_writer(&s, 4);
    assert!(s.current(ID).is_none());
    assert_eq!(decision(&s), None);
    let new = compute(&mut s, ID, "fallback");
    let answer = publish(&mut s, new);
    assert_eq!(decision(&s), Some(0));
    compare_fresh(&s, &answer, 1, 4);
}
