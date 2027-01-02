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
