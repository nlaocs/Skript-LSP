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
    let call = bound_at(result, CALL.find("doubleValue").unwrap());
    let selection = call.selection.as_ref().unwrap();
    assert_eq!(
        selection.registration.as_ref(),
        Some(&definition.function.definition.registration_id)
    );
    let target = result
        .symbol(call.binding.as_ref().unwrap().symbol)
        .unwrap();
    assert_eq!(target.import, Some(0));
    assert_eq!(target.references, [call.id]);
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
    assert_eq!(failed.acquisition_gaps().count(), 1);
    assert_eq!(recovered.acquisition_gaps().count(), 0);
    assert!(failed.diagnostics().is_empty());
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

fn bound_at(result: &Analysis, byte: usize) -> &skript_analysis::Occurrence {
    let mut sites = result.occurrences_at(byte).filter(|o| o.binding.is_some());
    let site = sites.next().unwrap();
    assert!(sites.all(|o| o.exact.unwrap().start != site.exact.unwrap().start));
    site
}

#[test]
fn repeated_operands_share_identity_but_never_imply_execution() {
    use skript_analysis::{Access, ChildRole};
    let mut project = session();
    let source = "on load:\n    set {_n} to 4\n    set {_total} to {_n} * {_n}\n";
    project.open(MAIN, 1, source).unwrap();
    for (i, tail) in ["", "    set {_n} to 8\n"].into_iter().enumerate() {
        if i > 0 {
            project.update(MAIN, 2, format!("{source}{tail}")).unwrap();
        }
        let result = analyze(&mut project);
        let mut sites = source
            .match_indices("{_n}")
            .map(|(byte, _)| bound_at(&result, byte));
        let write = sites.next().unwrap();
        let left = sites.next().unwrap();
        let right = sites.next().unwrap();
        assert_ne!(left.exact, right.exact);
        assert_eq!(
            (left.role.clone(), right.role.clone()),
            (ChildRole::Left, ChildRole::Right)
        );
        assert_eq!(left.parent, right.parent);
        let operation = result.occurrence(left.parent.unwrap()).unwrap();
        assert_eq!(operation.children, [left.id, right.id]);
        let selection = operation.selection.as_ref().unwrap();
        assert!(selection.registration.is_some() && selection.pattern.is_none());
        let assignment = result.occurrence(operation.parent.unwrap()).unwrap();
        let selected = assignment.selection.as_ref().unwrap();
        assert!(selected.native && selected.provider.is_some());
        assert!(selected.pattern_index.is_some() && selected.pattern.is_some());
        assert_eq!(
            result.syntax(assignment.id).unwrap().syntax_id,
            selected.syntax_id
        );
        let target = write.binding.as_ref().unwrap();
        assert_eq!(target.access, Access::Write);
        for operand in [left, right] {
            let usage = operand.binding.as_ref().unwrap();
            assert_eq!(usage.symbol, target.symbol);
            assert_eq!(usage.access, Access::Read);
            assert!(usage.value.reaching_write.is_none());
            assert!(usage.value.executed.is_none());
            assert!(usage.value.concrete_value.is_none());
            let symbol = result.symbol(usage.symbol).unwrap();
            assert_eq!(symbol.writes.len(), 1 + i);
            assert_eq!(symbol.references, [left.id, right.id]);
            assert!(symbol.declaration.is_none());
        }
    }
}

#[test]
fn equal_parameter_uses_bind_to_their_own_headers() {
    let mut project = session();
    let text = "function red(n: number) :: number:\n    return {_n}\nfunction blue(n: number) :: number:\n    return {_n}\n";
    project.open(MAIN, 1, text).unwrap();
    for version in 1..=2 {
        if version == 2 {
            project
                .update(
                    MAIN,
                    2,
                    text.replacen("(n:", "(m:", 1).replacen("{_n}", "{_m}", 1),
                )
                .unwrap();
        }
        let result = analyze(&mut project);
        let mut previous = None;
        for (header, usage) in result
            .source()
            .match_indices(": number)")
            .zip(result.source().match_indices("return "))
        {
            let read = bound_at(&result, usage.0 + 7);
            let symbol = result
                .symbol(read.binding.as_ref().unwrap().symbol)
                .unwrap();
            let declaration = result.occurrence(symbol.declaration.unwrap()).unwrap();
            assert_eq!(declaration.exact.unwrap().start, header.0 - 1);
            assert_eq!(declaration.scope, read.scope);
            assert_eq!(symbol.references, [read.id]);
            assert_ne!(Some(symbol.id), previous);
            previous = Some(symbol.id);
        }
        assert!(previous.is_some());
    }
}

#[test]
fn handles_never_cross_publications_or_sessions() {
    let mut project = session();
    project.open(MAIN, 1, DECL).unwrap();
    let old = analyze(&mut project);
    let site = bound_at(&old, DECL.find("{_n}").unwrap());
    let id = site.id;
    let symbol = site.binding.as_ref().unwrap().symbol;
    let check = |other: &Analysis| {
        assert!(other.occurrence(id).is_none());
        assert!(other.symbol(symbol).is_none());
        assert!(other.syntax(id).is_none());
    };
    let pending = project.propose(&old, |_| Some(id)).unwrap();
    check(&analyze(&mut project));
    assert!(project.resolve(pending).is_none());
    project.close(MAIN).unwrap();
    project.open(MAIN, 1, DECL).unwrap();
    check(&analyze(&mut project));
    project
        .open(LIB, 1, "on load:\n    set {_n} to 4\n")
        .unwrap();
    let other = project.compute(LIB).unwrap();
    check(&project.publish(other).unwrap());
    let mut independent = session();
    independent.open(MAIN, 1, DECL).unwrap();
    check(&analyze(&mut independent));
    assert!(old.occurrence(id).is_some());
    assert!(project.propose(&old, |_| Some(id)).is_none());
}

#[test]
fn completion_reads_current_code_without_extending_the_binding_set() {
    let mut project = session();
    let head = "on load:\r";
    let write = "    set {_limit} to 6\r\n";
    let body = "    send \"😀%{_li}%\" to console # {_li}\n    exe\n";
    for (index, (prefix, assignment, expected)) in [
        ("", write, 1),
        ("# note\n", write, 1),
        ("", "", 0),
        ("", write, 1),
    ]
    .into_iter()
    .enumerate()
    {
        let text = format!("{prefix}{head}{assignment}{body}");
        if index == 0 {
            project.open(MAIN, 1, text.clone()).unwrap();
        } else {
            project
                .update(MAIN, index as i32 + 1, text.clone())
                .unwrap();
        }
        let result = analyze(&mut project);
        let cursor = text.find("{_li}").unwrap() + 4;
        let comment = text.rfind("{_li}").unwrap() + 4;
        let before = format!("{:?}", result.symbols());
        let diagnostics = result.diagnostics();
        assert!(
            diagnostics
                .iter()
                .any(|d| d.ranges.iter().any(|r| &text[r.start..r.end] == "exe"))
        );
        let candidates = result.completions_at(cursor).unwrap();
        assert_eq!(candidates.len(), expected);
        if let Some(candidate) = candidates.first() {
            let mut applied = text.clone();
            applied.replace_range(
                candidate.replace.start..candidate.replace.end,
                &candidate.insert,
            );
            assert_eq!(applied, text.replacen("{_li}", "{_limit}", 1));
            assert!(
                result
                    .symbol(candidate.symbol)
                    .unwrap()
                    .references
                    .is_empty()
            );
        }
        assert!(result.completions_at(comment).unwrap().is_empty());
        assert!(
            result
                .completions_at(text.find('😀').unwrap() + 1)
                .is_none()
        );
        assert_eq!(before, format!("{:?}", result.symbols()));
        assert_eq!(diagnostics, result.diagnostics());
        assert!(project.propose(&result, |_| Some(())).is_none());
    }
}

#[test]
fn failed_candidates_and_partial_headers_are_never_declarations() {
    use skript_analysis::DiagnosticStage;
    let mut project = session();
    project
        .open(MAIN, 1, "function doubleValue(n: num")
        .unwrap();
    let partial = analyze(&mut project);
    assert!(!partial.diagnostics().is_empty());
    assert!(partial.symbols().is_empty());
    project.update(MAIN, 2, DECL).unwrap();
    let complete = analyze(&mut project);
    assert_eq!(
        complete
            .symbols()
            .iter()
            .filter(|s| s.declaration.is_some())
            .count(),
        2
    );
    assert!(partial.symbols().is_empty());
    project
        .update(MAIN, 3, "on load:\n    set {_x} to\n")
        .unwrap();
    let failed = analyze(&mut project);
    assert!(!failed.symbols().iter().any(|s| s.name == "x"));
    assert!(
        failed
            .diagnostics()
            .iter()
            .any(|d| matches!(d.stage, DiagnosticStage::Syntax(_))
                && d.rejected
                    .iter()
                    .any(|r| r.registration.is_some()
                        && !r.trace.failure.span.mapped.origins.is_empty())),
        "{:?}",
        failed.diagnostics()
    );
    project
        .update(MAIN, 4, "on load:\n    set {_x} to 3\n")
        .unwrap();
    let repaired = analyze(&mut project);
    assert!(repaired.diagnostics().is_empty());
    assert_eq!(repaired.symbols()[0].writes.len(), 1);
    let command = "command /nested:\n    permission: p\n    permission: q\n    trigger:\n        set {_lost} to\n";
    project.update(MAIN, 5, command).unwrap();
    let rejected = analyze(&mut project);
    assert!(
        rejected.diagnostics().iter().any(|d| !d.rejected.is_empty()
            && d.ranges
                .iter()
                .any(|r| r.start == command.find("set").unwrap())),
        "{:?}",
        rejected.diagnostics()
    );
    assert!(!rejected.symbols().iter().any(|s| s.name == "lost"));
}

#[test]
fn plural_parameter_keeps_the_next_slot_and_the_runtime_name() {
    use skript_analysis::ChildRole;
    let mut project = session();
    let text = "function scaled(samples: numbers, factor: number) :: number:\n    return {_factor}\non load:\n    set {_distance} to abs(3)\n";
    project.open(MAIN, 1, text).unwrap();
    let result = analyze(&mut project);
    let read = bound_at(&result, text.find("{_factor}").unwrap());
    let symbol = result
        .symbol(read.binding.as_ref().unwrap().symbol)
        .unwrap();
    assert_eq!(symbol.references, [read.id]);
    assert_eq!(
        result.occurrence(symbol.declaration.unwrap()).unwrap().role,
        ChildRole::Parameter(1)
    );
    let plural = result
        .symbols()
        .iter()
        .find(|s| s.name == "samples::*")
        .unwrap();
    let name = result
        .occurrence(plural.declaration.unwrap())
        .unwrap()
        .exact
        .unwrap();
    assert_eq!(&text[name.start..name.end], "samples");
    let call = result
        .occurrences_at(text.find("abs(").unwrap())
        .find(|site| {
            result
                .syntax(site.id)
                .is_some_and(|node| node.function.is_some())
        })
        .unwrap();
    let selected = call.selection.as_ref().unwrap();
    assert!(selected.registration.is_some() && selected.definition.is_some());
}

#[test]
fn completion_edits_belong_to_one_publication() {
    use skript_analysis::completion::Choice;
    let mut session = session();
    let broken = "on load:\r    bro";
    session.open(MAIN, 1, broken).unwrap();
    let first = analyze(&mut session);
    assert!(!first.accepted());
    let choices = first.suggestions_at(broken.len(), false).unwrap();
    let i = choices
        .syntax
        .iter()
        .position(|s| s.insert == "broadcast ")
        .unwrap();
    let edit = || {
        session
            .propose_completion(&first, broken.len(), false, Choice::Syntax(i))
            .unwrap()
    };
    assert_eq!(
        session.resolve(edit()).unwrap().replace.start,
        broken.find("bro").unwrap()
    );
    let stale = edit();
    let local = "on load:\r    set {_total} to 3\r    send {_TOl} to console";
    session.update(MAIN, 2, local).unwrap();
    assert!(session.resolve(stale).is_none());
    let current = analyze(&mut session);
    let at = local.find("l} to console").unwrap();
    let old = session
        .propose_completion(&current, at, false, Choice::Local(0))
        .unwrap();
    let choice = session
        .resolve(
            session
                .propose_completion(&current, at, false, Choice::Local(0))
                .unwrap(),
        )
        .unwrap();
    assert_eq!(choice.insert, "{_tota");
    session.close(MAIN).unwrap();
    session.open(MAIN, 2, local).unwrap();
    let reopened = analyze(&mut session);
    assert!(session.resolve(old).is_none());
    let stale = session
        .propose_completion(&reopened, at, false, Choice::Local(0))
        .unwrap();
    session.open(LIB, 3, DECL).unwrap();
    assert!(session.resolve(stale).is_none());
}

#[test]
fn header_completion_keeps_the_colon_before_a_comment() {
    let mut session = session();
    session.open(MAIN, 1, "on l # keep").unwrap();
    let analysis = analyze(&mut session);
    let suggestions = analysis.suggestions_at(4, false).unwrap();
    assert!(
        suggestions.syntax.iter().any(|c| c.insert == "on load:"),
        "{suggestions:?}"
    );
    let comment = analysis.suggestions_at(9, false).unwrap();
    assert!(
        comment.locals.is_empty() && comment.members.items.is_empty() && comment.syntax.is_empty()
    );
}

#[test]
fn navigation_and_rename_use_the_same_bound_sites() {
    let mut session = session();
    let text = "function sample(other: number) :: number:\r    set {_copy} to {_other}\r    return {_copy}\r";
    session.open(MAIN, 1, text).unwrap();
    let a = analyze(&mut session);
    let decl = text.find("other").unwrap();
    let use_site = text.rfind("other").unwrap();
    assert!(a.hover_at(decl).unwrap().parameter.as_ref().unwrap().single);
    assert_eq!(a.definitions_at(use_site)[0].start, decl);
    assert!(a.rename_targets(use_site, None).is_none());
    let target = text.rfind("copy").unwrap();
    assert_eq!(a.references_at(target, true).len(), 2);
    assert_eq!(a.references_at(target, false).len(), 1);
    let plan = session.propose_rename(&a, target, Some("result")).unwrap();
    assert_eq!(session.resolve(plan).unwrap().edits.len(), 2);
    assert!(session.propose_rename(&a, target, Some("other")).is_none());
    let old = session.propose_rename(&a, target, None).unwrap();
    session.update(MAIN, 1, text).unwrap();
    assert!(a.rename_targets(target, None).is_none());
    assert!(session.resolve(old).is_none());
    for bad in [
        "send {money::%player%}",
        "set {_total::1} to 3",
        "set {_TOTAL} to 3",
    ] {
        let body = format!("on join:\n    set {{_total}} to 3\n    {bad}\n");
        session.update(MAIN, 2, &*body).unwrap();
        let analysis = analyze(&mut session);
        assert!(analysis.accepted(), "{bad}");
        assert!(
            analysis
                .symbols()
                .iter()
                .any(|s| s.name == "total" && s.writes.len() == 1)
        );
        assert!(
            analysis
                .rename_targets(body.find("total").unwrap(), Some("price"))
                .is_none()
        );
    }
}

#[test]
fn a_function_call_selects_the_declaration_and_only_its_name_is_editable() {
    let mut session = session();
    let source = "function increment(x: number) :: number:\n    return {_x} + 1\non load:\n    send increment(5) to console\n";
    session.open(MAIN, 1, source).unwrap();
    let analysis = analyze(&mut session);
    let call = source.rfind("increment").unwrap();
    assert_eq!(analysis.definitions_at(call)[0].start, 0);
    let plan = session
        .propose_rename(&analysis, call, Some("increase"))
        .unwrap();
    let edits = session.resolve(plan).unwrap().edits;
    assert_eq!(edits.len(), 2);
    for range in edits {
        assert_eq!(&source[range.start..range.end], "increment");
    }
}

#[test]
fn deletion_is_a_binding_change_not_a_read() {
    let text = "on load:\n    set {_counter} to 3\n    delete {_counter}\n";
    let mut session = session();
    session.open(MAIN, 1, text).unwrap();
    let result = analyze(&mut session);
    let pos = text.find("counter").unwrap();
    assert!(result.accepted());
    assert_eq!(result.references_at(pos, true).len(), 2);
    assert!(result.references_at(pos, false).is_empty());
}
