use super::*;

#[cfg(feature = "test-child-responses")]
mod child_responses;

#[test]
fn input_identity_includes_owner_environment_membership_and_source() {
    let mut revisions = Revisions::default();
    let ticket = revisions.start("a", 1, 2);
    assert!(revisions.is_current(&ticket, "a", 1, 2));
    assert!(!Revisions::default().is_current(&ticket, "a", 1, 2));
    assert!(!revisions.is_current(&ticket, "b", 1, 2));
    assert!(!revisions.is_current(&ticket, "a", 2, 2));
    assert!(!revisions.is_current(&ticket, "a", 1, 3));
    assert!(!ticket.same_attempt(&revisions.start("a", 1, 2)));
    revisions.replace_environment();
    assert!(!revisions.is_current(&ticket, "a", 1, 2));
    let ticket = revisions.start("a", 1, 2);
    revisions.advance().unwrap();
    assert!(!revisions.is_current(&ticket, "a", 1, 2));
}

#[test]
fn guest_writes_are_private_to_each_host() {
    use parser_wasm::state::{NamespaceVisibility, StateEncoding, StateScope, StateValue};
    use std::path::Path;

    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let core = std::fs::read(root.join("artifacts/core-library.wasm")).unwrap();
    let a = std::fs::read(root.join("artifacts/semantic-state-addon-a.wasm")).unwrap();
    let b = std::fs::read(root.join("artifacts/semantic-state-addon-b.wasm")).unwrap();
    let create = |side: &str, guests: &[&[u8]]| {
        let snapshot = ssg::load_for_parsing(
            root.join("utilities/skript-repl/tests/data/current-multi-addon-2.15.4"),
        )
        .unwrap();
        Session::new("file:///project", &core, snapshot, guests, vec![])
            .unwrap_or_else(|error| panic!("{side} initialization: {error:?}"))
    };
    let mut left = create("left", &[&a, &b]);
    let mut right = create("right", &[&a, &b]);
    assert_eq!(left.environment, right.environment);
    let reversed = create("reversed", &[&b, &a]);
    assert_ne!(left.environment, reversed.environment);
    assert_eq!(left.environment.guests[0], reversed.environment.guests[1]);

    const ID: &str = "file:///project/events.sk";
    const GUEST: &str = "test.semantic-state-a";
    let persisted = |session: &mut Session, version, value: Option<&[u8]>| {
        let transaction = session
            .host
            .begin_parse(&session.project, "file:///project/store", version)
            .unwrap();
        let mut call = transaction.begin_invocation(GUEST).unwrap();
        let scope = StateScope::PersistentProject;
        let private = NamespaceVisibility::Private;
        let previous = call.get(scope, private, "semantic-state", "key").unwrap();
        if let Some(bytes) = value {
            call.put(
                scope,
                private,
                "semantic-state",
                "key",
                StateValue::new("test.semantic-state", StateEncoding::Raw, bytes),
            )
            .unwrap();
        }
        call.commit().unwrap();
        transaction.commit().unwrap();
        previous.map(|value| value.bytes)
    };
    assert_eq!(persisted(&mut left, 1, Some(b"left")), None);
    assert_eq!(persisted(&mut right, 1, Some(b"right")), None);
    assert_eq!(persisted(&mut left, 2, None), Some(b"left".to_vec()));
    assert_eq!(persisted(&mut right, 2, None), Some(b"right".to_vec()));

    let write = |session: &mut Session| {
        let transaction = session
            .host
            .begin_parse(&session.project, "file:///project/config", 1)
            .unwrap();
        let mut call = transaction.begin_invocation(GUEST).unwrap();
        call.put(
            StateScope::Project,
            NamespaceVisibility::Private,
            "semantic-state",
            "mode",
            StateValue::new("test.semantic-state", StateEncoding::Raw, b"document"),
        )
        .unwrap();
        call.commit().unwrap();
        transaction.commit().unwrap();
    };
    let read = |session: &mut Session| {
        session.native_revision += 1;
        let transaction = session
            .host
            .begin_parse(&session.project, ID, session.native_revision)
            .unwrap();
        let mut call = transaction.begin_invocation(GUEST).unwrap();
        let result = call
            .get(
                StateScope::Document,
                NamespaceVisibility::Private,
                "semantic-state",
                "value",
            )
            .unwrap();
        call.rollback();
        transaction.cancel().unwrap();
        result.map(|value| value.bytes)
    };
    // Never interpret a missing write as isolation if the guest did not finish.
    let analyze = |session: &mut Session, stage: &str| {
        let pending = session
            .compute(ID)
            .unwrap_or_else(|error| panic!("{stage} compute: {error:?}"));
        let analysis = session
            .publish(pending)
            .unwrap_or_else(|| panic!("{stage} publication rejected"));
        let parsed = analysis.parsed();
        let revision = session.native_revision;
        let writes = parsed.state.writes;
        let calls = analysis.syntax_calls().to_vec();
        eprintln!(
            "{stage}: accepted={} diagnostics={} revision={revision} writes={writes} calls={}",
            analysis.accepted(),
            analysis.diagnostics().len(),
            calls.len()
        );
        assert!(
            analysis.accepted()
                && analysis.diagnostics().is_empty()
                && parsed.fault_regions.is_empty()
                && parsed.component_failures.is_empty(),
            "{stage}: status={:?} diagnostics={:?} faults={:?} failures={:?}",
            parsed.execution_status,
            analysis.diagnostics(),
            parsed.fault_regions,
            parsed.component_failures
        );
        for _ in 0..3 {
            let _ = analysis.suggestions_at(16, false).unwrap();
            let _ = analysis.hover_at(18);
            let _ = analysis.references_at(18, true);
            let _ = analysis.definitions_at(18);
        }
        assert_eq!(session.native_revision, revision, "{stage}");
        assert_eq!(analysis.parsed().state.writes, writes, "{stage}");
        assert_eq!(analysis.syntax_calls(), calls, "{stage}");
        assert!(session.is_current(&analysis), "{stage}");
    };
    write(&mut left);
    for (stage, session) in [("left initial", &mut left), ("right initial", &mut right)] {
        session
            .open(ID, 7, "on load:\n    send 1 to console\n")
            .unwrap();
        analyze(session, stage);
    }
    assert_eq!(read(&mut left), Some(b"accepted".to_vec()), "left initial");
    assert_eq!(read(&mut right), None, "right initial");
    write(&mut right);
    analyze(&mut right, "right recompute");
    assert_eq!(
        read(&mut right),
        Some(b"accepted".to_vec()),
        "right recompute"
    );
    left.close(ID).unwrap();
    assert_eq!(read(&mut left), None, "left closed");
    assert_eq!(
        read(&mut right),
        Some(b"accepted".to_vec()),
        "right retained"
    );
}
