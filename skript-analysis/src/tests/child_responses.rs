//! Separate the host doing work from its owner only while simulating a
//! generation change. Production sessions serialize access with &mut self.
mod selection;

use super::*;
use std::{cell::RefCell, path::PathBuf, rc::Rc};

const ID: &str = "file:///project/a.sk";
const OTHER: &str = "file:///project/b.sk";
const INPUT: &str = "on load:\n    add 1 to {_a}\n";

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn guest(file: &str) -> Vec<u8> {
    std::fs::read(PathBuf::from(std::env::var_os("SKRIPT_GUEST_DIR").unwrap()).join(file)).unwrap()
}

fn snapshot() -> ssg::Snapshot {
    ssg::load_for_parsing(
        root().join("utilities/skript-repl/tests/data/current-multi-addon-2.15.4"),
    )
    .unwrap()
}

fn core() -> Vec<u8> {
    std::fs::read(root().join("artifacts/core-library.wasm")).unwrap()
}

#[derive(Clone, Copy, Debug)]
enum Change {
    Edit,
    Reopen,
    Dependency,
    Environment,
    Handler,
}

impl Change {
    fn session(self) -> Session {
        let mut session = Session::new(
            "file:///project",
            &core(),
            snapshot(),
            &[&guest("query.wasm")],
            vec![],
        )
        .unwrap();
        session.open(ID, 1, INPUT).unwrap();
        if matches!(self, Self::Dependency) {
            session
                .open(OTHER, 1, "function other():\n    stop\n")
                .unwrap();
        }
        session
    }

    fn apply(self, session: &mut Session) {
        match self {
            Self::Edit => session.update(ID, 2, INPUT.replace('1', "2")).unwrap(),
            Self::Reopen => {
                session.close(ID).unwrap();
                session.open(ID, 1, INPUT).unwrap();
            }
            Self::Dependency => session
                .update(OTHER, 2, "function updated():\n    stop\n")
                .unwrap(),
            Self::Environment => session
                .reconfigure(
                    &core(),
                    snapshot(),
                    &[&guest("query.wasm")],
                    vec![Acquisition {
                        origin: "server".into(),
                        operation: "list".into(),
                        scope: "world".into(),
                        status: AcquisitionStatus::Complete(0),
                    }],
                )
                .unwrap(),
            Self::Handler => session
                .reconfigure(&core(), snapshot(), &[&guest("change.wasm")], vec![])
                .unwrap(),
        }
    }
}

fn compare(session: &mut Session, change: Change) -> String {
    let pending = session.compute(ID).unwrap();
    let answer = session.publish(pending).unwrap();
    assert!(session.is_current(&answer));
    assert!(answer.accepted(), "{:?}", answer.diagnostics());
    let calls: Vec<_> = answer
        .syntax_calls()
        .iter()
        .filter(|call| call.component_id.starts_with("example."))
        .map(|call| (call.component_id.as_str(), call.subscription_id.as_str()))
        .collect();
    let expected = if matches!(change, Change::Handler) {
        "example.syntax"
    } else {
        "example.deadline"
    };
    assert!(
        !calls.is_empty() && calls.iter().all(|c| c.0 == expected),
        "{calls:?}"
    );
    let codes: Vec<_> = answer
        .diagnostics()
        .iter()
        .map(|d| d.code.as_str())
        .collect();
    assert_eq!(
        codes,
        [if matches!(change, Change::Handler) {
            "example.change"
        } else {
            "example.add"
        }]
    );
    let at = answer.source().find("{_a}").unwrap() + 2;
    format!(
        "{:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?}",
        session.environment,
        answer.source(),
        answer.version(),
        calls,
        answer.diagnostics(),
        answer.definitions_at(at),
        answer.references_at(at, true),
        answer.parsed().state.writes
    )
}

#[test]
#[ignore = "requires independently packaged guests"]
fn generation_changes_retire_pending_and_completed_work() {
    use Change::*;
    for change in [Edit, Reopen, Dependency, Environment, Handler] {
        let mut owner = change.session();
        let completed = owner.compute(ID).unwrap();
        let mut worker = change.session();
        // Run the actual old host with the outstanding generation, while
        // retaining a separate host for the owner's next operations.
        std::mem::swap(&mut worker.host, &mut owner.host);
        std::mem::swap(&mut worker.storage, &mut owner.storage);
        worker.generation = owner.generation.clone();
        worker.native_revision = owner.native_revision;
        let shared = Rc::new(RefCell::new(owner));
        let target = shared.clone();
        parser_wasm::host::before_child_response(move |component| {
            assert_eq!(component, "example.deadline");
            change.apply(&mut target.borrow_mut());
        });
        let outcome = worker.compute(ID);
        if let Err(error) = &outcome {
            eprintln!("{change:?} old host: {error:?}");
        }
        assert!(matches!(
            outcome,
            Err(Error::Parse(DocumentParseError::Cancelled { .. }))
        ));
        assert!(worker.generation.is_cancelled());
        let mut owner = shared.borrow_mut();
        assert!(owner.publish(completed).is_none());
        assert!(owner.current(ID).is_none());
        let actual = compare(&mut owner, change);
        let mut fresh = change.session();
        change.apply(&mut fresh);
        assert_eq!(actual, compare(&mut fresh, change));
        eprintln!(
            "{change:?}: old cancelled, publication refused, replacement matches fresh parse"
        );
    }
}

fn has_mark(session: &Session, id: &str) -> bool {
    use parser_wasm::state::{NamespaceVisibility, StateScope};
    let revision = session.documents[id]
        .host_revision
        .unwrap_or(session.native_revision);
    let tx = session
        .host
        .begin_parse(&session.project, id, revision)
        .unwrap();
    let mut call = tx.begin_invocation("example.deadline").unwrap();
    let value = call
        .get(
            StateScope::Document,
            NamespaceVisibility::Private,
            "changes",
            "visited",
        )
        .unwrap();
    call.rollback();
    tx.cancel().unwrap();
    value.is_some()
}

#[test]
#[ignore = "requires independently packaged guests"]
fn unpublished_document_writes_stay_private() {
    let mut session = Change::Edit.session();
    let old = session.compute(ID).unwrap();
    assert!(!has_mark(&session, ID));
    session.update(ID, 2, "on load:\n    stop\n").unwrap();
    assert!(session.try_publish(old).unwrap().is_none());
    assert!(!has_mark(&session, ID));
    session.update(ID, 3, INPUT).unwrap();
    let current = session.compute(ID).unwrap();
    assert!(!has_mark(&session, ID));
    assert_eq!(
        session
            .try_publish(current)
            .unwrap()
            .unwrap()
            .parsed()
            .state
            .writes,
        1
    );
    assert!(has_mark(&session, ID));
}

#[test]
#[ignore = "requires independently packaged guests"]
fn independent_documents_publish_in_either_order() {
    for reverse in [false, true] {
        let mut session = Change::Edit.session();
        session.open(OTHER, 1, INPUT).unwrap();
        let first = session.compute(ID).unwrap();
        let second = session.compute(OTHER).unwrap();
        assert!(!has_mark(&session, ID) && !has_mark(&session, OTHER));
        let (a, b, one, two) = if reverse {
            (second, first, OTHER, ID)
        } else {
            (first, second, ID, OTHER)
        };
        session.try_publish(a).unwrap().unwrap();
        assert!(has_mark(&session, one) && !has_mark(&session, two));
        session.try_publish(b).unwrap().unwrap();
        assert!(has_mark(&session, ID) && has_mark(&session, OTHER));
    }
}

#[path = "../../../parser-wasm/tests/support/probe.rs"]
mod probe;

#[test]
#[ignore = "requires independently packaged guests"]
fn staged_writes_require_the_original_registration_set() {
    let mut owner = Change::Edit.session();
    let old = owner.compute(ID).unwrap();
    assert!(owner.host.unload_addon("example.deadline").unwrap());
    assert!(matches!(
        owner.try_publish(old),
        Err(Error::Host(HostError::Cancelled(_)))
    ));
    assert!(owner.current(ID).is_none());
    assert!(!has_mark(&owner, ID));
}

const WORD: &str = "probe tok7";

fn expression_host() -> ParserHost {
    let base = ssg::load(root().join("parser-wasm/tests/data/type-parser-versions/skript-2.15.4"))
        .unwrap();
    let mut host = ParserHost::new(
        &core(),
        parser_wasm::host::HostConfig {
            syntax_catalog: Some(Arc::new(probe::catalog(base.catalog()))),
            ..Default::default()
        },
    )
    .unwrap();
    for file in ["word.wasm", "probe.wasm"] {
        host.load_addon(&guest(file)).unwrap();
    }
    host
}

fn word_trial(
    host: &mut ParserHost,
    token: parser_wasm::DocumentCancellationToken,
    revision: u64,
    key: &str,
) -> Result<String, HostError> {
    use skript_parser::{
        ExpressionParseContext, ExpressionParseRequest, ExpressionParserConfig, MappedSource,
    };
    parser_wasm::host::observe_generation(host, token);
    let tx = host.begin_parse("file:///project", ID, revision)?;
    let result = host.parse_expression_in_parse(
        &tx,
        parser_wasm::host::InvocationContext {
            invocation_id: revision,
            subscription_id: String::new(),
            document_id: ID.to_owned(),
            document_revision: revision,
            expansion: None,
            syntax_context: 7,
        },
        ExpressionParseRequest {
            source: &MappedSource::identity(WORD),
            range: TextRange::new(0, WORD.len()),
            expected_types: vec![],
            context: ExpressionParseContext {
                syntax_context: 7,
                ..Default::default()
            },
        },
        ExpressionParserConfig {
            root_registrations: Some([probe::registration(key)].into()),
            ..Default::default()
        },
    );
    let changes = tx.read_write_set()?;
    tx.cancel()?;
    if result.is_err() {
        assert!(changes.writes.is_empty());
    }
    let result = result?;
    assert!(result.failures.is_empty());
    let selected = &result.matches.selected.unwrap().node;
    let handlers = result
        .calls
        .iter()
        .filter(|c| c.component_id == "example.probe")
        .map(|c| c.subscription_id.as_str())
        .collect::<Vec<_>>();
    assert!(!handlers.is_empty() && handlers.iter().all(|id| *id == key));
    assert_eq!(
        selected.metadata["example.probe/child"],
        if key == "Fallback" {
            "fallback"
        } else {
            "fixture.word tok7 6..10 java.lang.String/single"
        }
    );
    Ok(format!(
        "{:?} {:?} {:?} {:?} {:?} {:?}",
        handlers,
        selected.metadata,
        selected.span.mapped,
        selected.parsed_capture_refs().count(),
        result.effects.diagnostics,
        changes.writes
    ))
}

#[test]
#[ignore = "requires independently packaged guests"]
fn session_changes_interrupt_the_external_word_provider() {
    use Change::*;
    let mut host = expression_host();
    for (i, change) in [Edit, Reopen, Dependency, Environment, Handler]
        .into_iter()
        .enumerate()
    {
        let mut session = change.session();
        session.update(ID, 1, WORD).unwrap();
        let token = session.generation.clone();
        let controller = Rc::new(RefCell::new(session));
        let target = controller.clone();
        parser_wasm::host::before_child_response(move |component| {
            assert_eq!(component, "example.probe");
            let mut session = target.borrow_mut();
            match change {
                Edit => session.update(ID, 2, format!("{WORD}\n")).unwrap(),
                Reopen => {
                    session.close(ID).unwrap();
                    session.open(ID, 1, WORD).unwrap();
                }
                _ => change.apply(&mut session),
            }
        });
        let revision = 1 + 2 * i as u64;
        let failure = word_trial(&mut host, token, revision, "Ask").unwrap_err();
        assert!(
            skript_parser::parse_cancellation(&failure).is_some(),
            "{failure:?}"
        );
        let key = if matches!(change, Handler) {
            "Fallback"
        } else {
            "Ask"
        };
        let fresh = word_trial(
            &mut expression_host(),
            parser_wasm::DocumentCancellationToken::new(),
            1,
            key,
        )
        .unwrap();
        let current = word_trial(
            &mut host,
            controller.borrow().generation.clone(),
            revision + 1,
            key,
        )
        .unwrap();
        assert_eq!(current, fresh);
        eprintln!("{change:?}: word response cancelled, no writes, current {key} matches fresh");
    }
}
