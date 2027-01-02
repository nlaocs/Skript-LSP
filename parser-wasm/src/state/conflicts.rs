//! Candidate rollback must not make a stale selection publishable.
use super::*;

const PROJECT: &str = "file:///project";
const A: &str = "file:///project/a.sk";
const B: &str = "file:///project/b.sk";
const GUEST: &str = "test.read";
const PRIVATE: NamespaceVisibility = NamespaceVisibility::Private;

fn store() -> StateStore {
    let store = StateStore::new(StateStoreConfig::default()).unwrap();
    store
        .register_component(
            GUEST,
            &[NamespaceDeclaration::private("flags", "test.flags", 1)],
        )
        .unwrap();
    store
}

fn put(tx: &ParseTransaction, scope: StateScope, value: u8) {
    let mut call = tx.begin_invocation(GUEST).unwrap();
    call.put(
        scope,
        PRIVATE,
        "flags",
        "key",
        StateValue::new("test.flags", StateEncoding::Raw, vec![value]),
    )
    .unwrap();
    call.commit().unwrap();
}

fn marker(tx: &ParseTransaction) -> Option<u8> {
    let mut call = tx.begin_invocation(GUEST).unwrap();
    let value = call
        .get(StateScope::Document, PRIVATE, "flags", "key")
        .unwrap();
    call.rollback();
    value.map(|v| v.bytes[0])
}

fn flag(tx: &ParseTransaction, observe: bool) -> u8 {
    let mut child = tx.begin_invocation(GUEST).unwrap();
    if observe {
        child.observe_reads();
    }
    let value = child
        .get(StateScope::Project, PRIVATE, "flags", "key")
        .unwrap();
    child.commit().unwrap();
    value.map_or(0, |v| v.bytes[0])
}

#[test]
fn selection_depends_on_child_reads_even_after_rollback() {
    let mut mismatches = Vec::new();
    for observe in [false, true] {
        for decline in [false, true] {
            for competing in [false, true] {
                let store = store();
                let a = store.begin_parse(PROJECT, A, 1).unwrap();
                if observe {
                    a.enable_read_observations().unwrap();
                }
                let start = a.savepoint().unwrap();
                let decision = flag(&a, observe);
                assert_eq!(decision, 0);
                put(&a, StateScope::Document, 9);
                if decline {
                    a.rollback_to(&start).unwrap();
                    assert_eq!(marker(&a), None);
                }
                put(&a, StateScope::Document, decision);
                let reads = a.observed_reads_from(GUEST);
                assert_eq!(reads, usize::from(observe));
                let b = store.begin_parse(PROJECT, B, 1).unwrap();
                if competing {
                    put(&b, StateScope::Project, 1);
                }
                b.commit().unwrap();
                let conflict = match a.commit() {
                    Ok(summary) => {
                        assert_eq!(summary.read_write_set.reads.len(), usize::from(!decline));
                        false
                    }
                    Err(StateError::TransactionConflict { namespace }) if namespace == "flags" => {
                        true
                    }
                    other => panic!("unexpected publication: {other:?}"),
                };
                let next = store.begin_parse(PROJECT, A, 2).unwrap();
                let published = marker(&next);
                let fresh = flag(&next, false);
                eprintln!(
                    "observe={observe} decline={decline} competing={competing} reads={reads} conflict={conflict} published={published:?} fresh={fresh}"
                );
                assert_eq!(fresh, u8::from(competing));
                if conflict != competing || published != (!competing).then_some(0) {
                    mismatches.push((observe, decline, competing));
                }
            }
        }
    }
    assert!(mismatches.is_empty(), "{mismatches:?}");
}

fn update_project(store: &StateStore) {
    let b = store.begin_parse(PROJECT, B, 1).unwrap();
    put(&b, StateScope::Project, 1);
    b.commit().unwrap();
}

fn assert_conflict(a: &ParseTransaction) {
    assert!(
        matches!(a.commit(), Err(StateError::TransactionConflict { namespace }) if namespace == "flags")
    );
}

#[test]
fn nested_rollback_and_reread_do_not_refresh_the_initial_decision() {
    let store = store();
    let a = store.begin_parse(PROJECT, A, 1).unwrap();
    let outer = a.savepoint().unwrap();
    let child = a.savepoint().unwrap();
    assert_eq!(flag(&a, false), 0);
    let delta = a.defer_since(&child).unwrap();
    assert!(a.apply_delta(&delta).unwrap());
    a.rollback_to(&outer).unwrap();
    assert!(a.read_write_set().unwrap().reads.is_empty());
    update_project(&store);
    assert_eq!(flag(&a, false), 1);
    assert_conflict(&a);
}

#[test]
fn local_overlay_revisions_are_not_committed_input_versions() {
    let store = store();
    let a = store.begin_parse(PROJECT, A, 1).unwrap();
    put(&a, StateScope::Project, 7);
    let checkpoint = a.savepoint().unwrap();
    put(&a, StateScope::Project, 8);
    assert_eq!(flag(&a, false), 8);
    a.rollback_to(&checkpoint).unwrap();
    assert_eq!(flag(&a, false), 7);
    a.commit().unwrap();
    assert_eq!(flag(&store.begin_parse(PROJECT, B, 1).unwrap(), false), 7);
}

#[test]
fn only_operations_that_reveal_state_survive_discard() {
    for operation in ["put", "delete", "scan"] {
        let store = store();
        let a = store.begin_parse(PROJECT, A, 1).unwrap();
        let start = a.savepoint().unwrap();
        let mut call = a.begin_invocation(GUEST).unwrap();
        match operation {
            "put" => call
                .put(
                    StateScope::Project,
                    PRIVATE,
                    "flags",
                    "key",
                    StateValue::new("test.flags", StateEncoding::Raw, vec![7]),
                )
                .unwrap(),
            "delete" => assert!(
                !call
                    .delete(StateScope::Project, PRIVATE, "flags", "key")
                    .unwrap()
            ),
            "scan" => assert!(
                call.scan_prefix(StateScope::Project, PRIVATE, "flags", "k", 1)
                    .unwrap()
                    .is_empty()
            ),
            _ => unreachable!(),
        }
        call.commit().unwrap();
        a.rollback_to(&start).unwrap();
        update_project(&store);
        if operation == "put" {
            assert_eq!(a.commit().unwrap().writes, 0);
        } else {
            assert_conflict(&a);
        }
    }
}

#[test]
fn replayed_losing_reads_validate_without_becoming_adopted_reads() {
    let initial = store();
    let first = initial.begin_parse(PROJECT, A, 1).unwrap();
    first.enable_read_observations().unwrap();
    let body = first.body_observation_checkpoint().unwrap();
    let branch = first.savepoint().unwrap();
    let before = first.observation_checkpoint().unwrap();
    let mut child = first.begin_invocation(GUEST).unwrap();
    child.observe_reads();
    assert!(
        child
            .get(StateScope::Project, PRIVATE, "flags", "key")
            .unwrap()
            .is_none()
    );
    let invocation = child.read_certificate(&before).unwrap().unwrap();
    child.rollback();
    first.rollback_to(&branch).unwrap();
    let body = first.body_read_certificate(&body).unwrap().unwrap();
    first.cancel().unwrap();

    for replay_body in [false, true] {
        let store = store();
        let a = store.begin_parse(PROJECT, A, 1).unwrap();
        a.enable_read_observations().unwrap();
        let start = a.savepoint().unwrap();
        if replay_body {
            assert!(a.replay_body_read_certificate(&body).unwrap());
        } else {
            let mut replay = a.begin_invocation(GUEST).unwrap();
            replay.observe_reads();
            assert!(replay.replay_read_certificate(&invocation).unwrap());
            replay.rollback();
        }
        a.rollback_to(&start).unwrap();
        assert_eq!(a.read_write_set().unwrap(), StateReadWriteSet::default());
        update_project(&store);
        assert_conflict(&a);
    }
}
