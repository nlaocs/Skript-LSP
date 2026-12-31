use skript_analysis::{Acquisition, AcquisitionStatus, Analysis, Session};
use std::{path::Path, sync::Arc};

const MAIN: &str = "file:///project/use.sk";
const LIB: &str = "file:///project/library.sk";
const CALL: &str = "on load:\n    set {_answer} to doubleValue(4)\n";
const DECL: &str = "function doubleValue(n: number) :: number:\n    return {_n} * 2\n";

fn asset(path: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(path)
}

fn snapshot() -> ssg::Snapshot {
    ssg::load_for_parsing(asset(
        "parser-wasm/tests/data/type-parser-versions/skript-2.15.4-storage-domain",
    ))
    .unwrap()
}

fn session() -> Session {
    let core = std::fs::read(asset("artifacts/core-library.wasm")).unwrap();
    Session::new("file:///project", &core, snapshot(), &[], vec![]).unwrap()
}

fn analyze(session: &mut Session) -> Arc<Analysis> {
    let pending = session.compute(MAIN).unwrap();
    session.publish(pending).unwrap()
}

// Use the parser's binding and original span for this fixture's single call.
fn call_edit(result: &Analysis) -> Option<(usize, String)> {
    let [definition] = result.imports() else {
        return None;
    };
    let symbol = &definition.function.definition;
    let node = result.parsed().ast.nodes.iter().find(|node| {
        node.function.as_ref().is_some_and(|call| {
            call.definition_id == symbol.definition_id
                && call.registration_id == symbol.registration_id
                && call.name == symbol.name
        })
    })?;
    let [origin] = node.span.origins.as_slice() else {
        return None;
    };
    let offset = origin.original_range.start as usize;
    result
        .source()
        .get(offset..)?
        .starts_with(&symbol.name)
        .then_some((offset, "twice".into()))
}

fn assert_bound(result: &Analysis, expected_byte_offset: usize) {
    assert!(
        result.diagnostics().is_empty(),
        "{:?}",
        result.diagnostics()
    );
    assert_eq!(result.version(), 7);
    assert_eq!(result.source(), CALL);
    let [definition] = result.imports() else {
        panic!("expected one global declaration")
    };
    assert_eq!(definition.function.document_id, LIB);
    assert_eq!(definition.span.start, expected_byte_offset);
    assert!(call_edit(result).is_some());
}

#[test]
fn moving_only_the_definition_rejects_old_edits_and_late_results() {
    let mut session = session();
    session.open(MAIN, 7, CALL).unwrap();
    session.open(LIB, 1, DECL).unwrap();
    let first = analyze(&mut session);
    assert_bound(&first, 0);
    for invalid in ["  ", "a\rb", &"x".repeat(1025)] {
        assert!(matches!(
            session.open(invalid, 1, ""),
            Err(skript_analysis::Error::InvalidDocument)
        ));
        assert!(session.is_current(&first));
    }
    let old_edit = session.propose(&first, call_edit).unwrap();
    let prefix = "# relocated\r\n\r\n";
    session.update(LIB, 2, format!("{prefix}{DECL}")).unwrap();
    assert!(session.resolve(old_edit).is_none());
    assert!(session.propose(&first, call_edit).is_none());
    let moved = analyze(&mut session);
    assert_bound(&moved, prefix.len());
    assert_bound(&first, 0);
    let old = session.compute(MAIN).unwrap();
    session.update(LIB, 3, DECL).unwrap();
    let current = analyze(&mut session);
    let edit = session.propose(&current, call_edit).unwrap();
    assert!(session.publish(old).is_none());
    assert!(Arc::ptr_eq(session.current(MAIN).unwrap(), &current));
    assert_bound(&current, 0);
    let stale = session.propose(&current, call_edit).unwrap();
    assert!(session.resolve(edit).is_some());
    session.close(MAIN).unwrap();
    session.open(MAIN, 7, CALL).unwrap();
    let reopened = analyze(&mut session);
    assert!(session.resolve(stale).is_none());
    let (offset, name) = session
        .resolve(session.propose(&reopened, call_edit).unwrap())
        .unwrap();
    let mut applied = CALL.to_owned();
    applied.replace_range(offset..offset + "doubleValue".len(), &name);
    assert_eq!(applied, "on load:\n    set {_answer} to twice(4)\n");
    session
        .update(
            LIB,
            4,
            DECL.replace("    return", "    invalid statement\n    return"),
        )
        .unwrap();
    let incomplete = analyze(&mut session);
    assert_bound(&incomplete, 0);
    assert!(session.propose(&incomplete, call_edit).is_none());
}

#[test]
fn broken_interpolation_and_reopening_do_not_revive_results() {
    let mut session = session();
    let original = "on load:\n    set {_score} to 3\n    send \"%{_score}%\" to console\n";
    session.open(MAIN, 37, original).unwrap();
    let first = analyze(&mut session);
    assert!(first.diagnostics().is_empty());
    let plan = session.propose(&first, |a| Some(a.version())).unwrap();
    session
        .update(MAIN, 38, original.replace("}%", "}"))
        .unwrap();
    assert!(session.resolve(plan).is_none());
    let broken = analyze(&mut session);
    assert_eq!(broken.diagnostics().len(), 1, "{:?}", broken.diagnostics());
    assert!(!broken.diagnostics()[0].ranges.is_empty());
    assert!(session.propose(&broken, |_| Some(())).is_none());
    let late_error = session.compute(MAIN).unwrap();
    session.update(MAIN, 39, original).unwrap();
    let repaired = analyze(&mut session);
    assert!(session.publish(late_error).is_none());
    assert!(repaired.diagnostics().is_empty());
    let old_edit = session.propose(&repaired, |a| Some(a.version())).unwrap();
    session.close(MAIN).unwrap();
    session.open(MAIN, 39, original).unwrap();
    let reopened = analyze(&mut session);
    assert!(session.resolve(old_edit).is_none());
    assert!(!session.is_current(&repaired));
    assert!(session.is_current(&reopened));
    let late = session.compute(MAIN).unwrap();
    session.close(MAIN).unwrap();
    session.open(MAIN, 39, original).unwrap();
    let current = analyze(&mut session);
    assert!(session.publish(late).is_none());
    assert!(session.is_current(&current));
    assert!(current.diagnostics().is_empty());
    session.update(MAIN, 39, original).unwrap();
    assert!(!session.is_current(&current));
    session.close(MAIN).unwrap();
    session.open(MAIN, 0, original).unwrap();
    let reset = analyze(&mut session);
    let plan = session.propose(&reset, |a| Some(a.version())).unwrap();
    assert_eq!(session.resolve(plan), Some(0));
    session
        .update(MAIN, 1, "unknown first\nunknown second\n")
        .unwrap();
    let invalid = analyze(&mut session);
    assert_eq!(
        invalid.diagnostics().len(),
        2,
        "{:?}",
        invalid.diagnostics()
    );
    assert_eq!(invalid.diagnostics()[0].ranges[0].start, 0);
    assert_eq!(
        invalid.diagnostics()[1].ranges[0].start,
        "unknown first\n".len()
    );
}

#[test]
fn recovery_with_unchanged_text_replaces_the_environment() {
    let core = std::fs::read(asset("artifacts/core-library.wasm")).unwrap();
    let capture = |status| {
        vec![Acquisition {
            origin: "server".into(),
            operation: "list".into(),
            scope: "world".into(),
            status,
        }]
    };
    let mut session = Session::new(
        "file:///project",
        &core,
        snapshot(),
        &[],
        capture(AcquisitionStatus::Failed),
    )
    .unwrap();
    session
        .open(MAIN, 7, "on load:\n    send \"ok\" to console\n")
        .unwrap();
    let failed = analyze(&mut session);
    let old = session.compute(MAIN).unwrap();
    session
        .reconfigure(
            &core,
            snapshot(),
            &[],
            capture(AcquisitionStatus::Complete(0)),
        )
        .unwrap();
    let recovered = analyze(&mut session);
    assert_ne!(failed.environment(), recovered.environment());
    let mut other = recovered.environment().clone();
    other.acquisitions[0].origin = "another server".into();
    assert_ne!(&other, recovered.environment());
    let mut other = recovered.environment().clone();
    other.acquisitions[0].scope = "another world".into();
    assert_ne!(&other, recovered.environment());
    assert_eq!(failed.source(), recovered.source());
    assert_eq!(failed.version(), recovered.version());
    assert!(session.publish(old).is_none());
    assert!(session.is_current(&recovered));
    assert!(!session.is_current(&failed));
    let stale = session.propose(&recovered, |_| Some(())).unwrap();
    session
        .reconfigure(&core, snapshot(), &[], capture(AcquisitionStatus::Failed))
        .unwrap();
    assert!(session.resolve(stale).is_none());
    let again = analyze(&mut session);
    assert_eq!(failed.environment(), again.environment());
    assert!(!session.is_current(&failed));
}

#[test]
fn identical_document_keys_do_not_share_declarations_or_publications() {
    let mut left = session();
    let mut right = session();
    for (owner, name) in [(&mut left, "doubleValue"), (&mut right, "otherValue")] {
        owner
            .open(LIB, 1, DECL.replace("doubleValue", name))
            .unwrap();
        owner
            .open(MAIN, 7, CALL.replace("doubleValue", name))
            .unwrap();
    }
    let a = analyze(&mut left);
    let b = analyze(&mut right);
    assert_eq!(a.environment(), b.environment());
    assert!(a.environment().acquisitions.is_empty());
    assert_bound(&a, 0);
    assert!(b.diagnostics().is_empty());
    assert_eq!(b.imports().len(), 1);
    assert_eq!(b.imports()[0].function.definition.name, "otherValue");
    assert!(!right.is_current(&a) && !left.is_current(&b));
    let plan = left.propose(&a, call_edit).unwrap();
    assert!(right.resolve(plan).is_none());
    assert!(
        right
            .resolve(right.propose(&b, call_edit).unwrap())
            .is_some()
    );
    let late = left.compute(MAIN).unwrap();
    let replacement = analyze(&mut left);
    assert!(left.publish(late).is_none());
    let foreign = right.compute(MAIN).unwrap();
    assert!(left.publish(foreign).is_none());
    assert!(left.is_current(&replacement));
    assert!(
        left.resolve(left.propose(&replacement, call_edit).unwrap())
            .is_some()
    );
}

#[test]
fn the_library_and_each_caller_can_use_the_same_project() {
    let mut session = session();
    let other = "file:///project/other.sk";
    session.open(LIB, 1, DECL).unwrap();
    session.open(MAIN, 7, CALL).unwrap();
    session.open(other, 7, CALL).unwrap();
    let pending = session.compute(LIB).unwrap();
    let library = session.publish(pending).unwrap();
    let plan = session
        .propose(&library, |a| {
            let registration = a.parsed().functions.registrations().first()?;
            Some(registration.declaration.name.clone())
        })
        .unwrap();
    assert_eq!(session.resolve(plan).unwrap(), "doubleValue");
    for id in [MAIN, other] {
        let pending = session.compute(id).unwrap();
        let result = session.publish(pending).unwrap();
        assert_bound(&result, 0);
        let edit = session.propose(&result, call_edit).unwrap();
        assert!(session.resolve(edit).is_some());
    }
}
