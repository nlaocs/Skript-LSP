use super::*;
use crate::lsp::Documents;
use lsp_server::{Connection, Message};
use lsp_types::Uri;

const CALL: &str = "on load:\n    set {_sum} to triple(2)\n";
const LIBRARY: &str = "function triple(n: number) :: number:\n    return {_n} * 3\n";

// Drive the normal queue and parser by hand. Keep finished results off the
// protocol thread until the test chooses to deliver them.
fn compute(worker: &Worker, parser: &mut ParserAnalyzer) -> Vec<(Job, Analysis)> {
    let mut results = Vec::new();
    while let Some((uri, pending)) = worker.queue.lock().unwrap().pop() {
        if let Some(revision) = pending.release_through {
            parser.release(&uri, revision).unwrap();
        }
        if let Some(job) = pending.job {
            let result = parser.analyze(&job);
            assert!(
                diagnostics(&result).0.is_empty(),
                "{:?}",
                diagnostics(&result).0
            );
            results.push((job, result));
        }
    }
    results
}

fn paused_worker() -> Worker {
    Worker {
        queue: Default::default(),
        wake: bounded(1).0,
        events: unbounded().1,
        handle: None,
    }
}

#[test]
fn late_project_and_reopened_results_cannot_replace_current_answers() {
    let root = tempfile::tempdir().unwrap();
    let project = url::Url::from_directory_path(root.path()).unwrap();
    let caller: Uri = project.join("call.sk").unwrap().as_str().parse().unwrap();
    let library: Uri = project.join("math.sk").unwrap().as_str().parse().unwrap();
    let mut parser = analyzer();
    parser.project_uri = project.to_string();
    let worker = paused_worker();
    let (server, client) = Connection::memory();
    let mut documents = Documents::new(Default::default());
    documents.project_root = Some(root.path().to_owned());
    let open = |documents: &mut Documents, uri: &Uri, text: &str| {
        documents
            .open(
                serde_json::from_value(json!({"textDocument":{
                    "uri":uri,"languageId":"skript","version":7,"text":text
                }}))
                .unwrap(),
                &worker,
                &server,
            )
            .unwrap();
    };
    open(&mut documents, &library, LIBRARY);
    open(&mut documents, &caller, CALL);
    let at = position(CALL, CALL.find("triple").unwrap());
    for reopen in [false, true] {
        let (mut old, mut late) = compute(&worker, &mut parser)
            .into_iter()
            .find(|(job, _)| job.uri == caller)
            .unwrap();
        // Make any accidental publication observable on the wire.
        late.outcome = Outcome::Diagnostics(
            vec![crate::lsp::diagnostics::fatal("late", "obsolete".into())],
            "ok",
        );
        if reopen {
            documents
                .close(
                    serde_json::from_value(json!({"textDocument":{"uri":caller}})).unwrap(),
                    &worker,
                    &server,
                )
                .unwrap();
            open(&mut documents, &caller, CALL);
        } else {
            documents
                .change(
                    serde_json::from_value(json!({
                        "textDocument":{"uri":library,"version":8},
                        "contentChanges":[{"text":format!("# moved\n\n{LIBRARY}")}]
                    }))
                    .unwrap(),
                    &worker,
                    &server,
                )
                .unwrap();
        }
        assert!(old.control.token.is_cancelled());
        // Exercise identity checks independently of cooperative cancellation.
        old.control = Control::for_input(old.control.input.clone());
        assert!(!documents.current(&old));
        for (job, analysis) in compute(&worker, &mut parser) {
            assert!(
                documents
                    .finish(&job, analysis, &server, None, false)
                    .unwrap()
            );
        }
        let before = documents.semantic_project.clone();
        assert_eq!(before.len(), 2);
        let accepted = documents.open[&caller].semantic.clone().unwrap();
        let _ = client.receiver.try_iter().count();
        assert!(!documents.finish(&old, late, &server, None, false).unwrap());
        assert!(client.receiver.try_recv().is_err());
        assert_eq!(before.len(), documents.semantic_project.len());
        assert!(
            before
                .iter()
                .zip(&documents.semantic_project)
                .all(|(a, b)| Arc::ptr_eq(a, b))
        );
        assert!(Arc::ptr_eq(
            &accepted,
            documents.open[&caller].semantic.as_ref().unwrap()
        ));
        let project = before.iter().map(Arc::as_ref).collect::<Vec<_>>();
        let locations = accepted.definitions_at(at, &project);
        assert_eq!(locations.len(), 1);
        assert_eq!(locations[0].uri, library);
        assert_eq!(locations[0].range.start.line, 2);
        assert_eq!(accepted.references_at(at, &project, true).len(), 2);
        documents
            .rename_request(
                &worker,
                &server,
                1.into(),
                "textDocument/rename",
                json!({
                    "textDocument":{"uri":caller},"position":at,"newName":"timesThree"
                }),
                true,
            )
            .unwrap();
        let Message::Response(response) = client.receiver.try_recv().unwrap() else {
            panic!("expected rename response")
        };
        let edit = response.response_result.unwrap();
        let changes = edit["documentChanges"].as_array().unwrap();
        assert_eq!(changes.len(), 2);
        for (uri, version, line) in [(&caller, 7, 1), (&library, 8, 2)] {
            let change = changes
                .iter()
                .find(|c| c["textDocument"]["uri"] == json!(uri))
                .unwrap();
            assert_eq!(change["textDocument"]["version"], version);
            assert_eq!(change["edits"].as_array().unwrap().len(), 1);
            assert_eq!(change["edits"][0]["range"]["start"]["line"], line);
        }
        documents
            .restart_project(&worker, &server, Some(&caller))
            .unwrap();
    }
    let (cancelled, analysis) = compute(&worker, &mut parser).pop().unwrap();
    cancelled.control.cancel();
    assert!(
        !documents
            .finish(&cancelled, analysis, &server, None, false)
            .unwrap()
    );
    assert!(documents.semantic_project.is_empty());
    assert!(!documents.open[&cancelled.uri].completion_ready);
}

#[test]
fn revocation_after_computation_drops_flow_but_keeps_parser_feedback() {
    let mut parser = analyzer_with_catalog(crate::lsp::storage_tests::catalog());
    for status in ["complete", "fatal"] {
        let worker = paused_worker();
        let (server, client) = Connection::memory();
        let mut documents = Documents::new(Default::default());
        let uri: Uri = format!("file:///workspace/{status}.sk").parse().unwrap();
        let text = "on join:\n    set {_source} to \"value\"\n    set {_copy} to {_source}\n";
        documents
            .open(
                serde_json::from_value(json!({"textDocument":{
                    "uri":uri,"languageId":"skript","version":7,"text":text
                }}))
                .unwrap(),
                &worker,
                &server,
            )
            .unwrap();
        let (job, mut analysis) = compute(&worker, &mut parser).pop().unwrap();
        let semantic = analysis.semantic.as_ref().unwrap();
        assert!(semantic.transfer_certificate().unwrap().is_current());
        parser.release(uri.as_str(), job.revision).unwrap();
        assert!(!semantic.is_current());
        // Tag both kinds of diagnostics to observe exactly what reached the client.
        analysis.outcome = Outcome::Diagnostics(
            vec![
                crate::lsp::diagnostics::fatal("parse", "parser".into()),
                crate::lsp::diagnostics::fatal("flow", "inferred".into()),
            ],
            status,
        );
        analysis.flow_range = 1..2;
        assert!(
            documents
                .finish(&job, analysis, &server, None, false)
                .unwrap()
        );
        assert!(documents.semantic_project.is_empty());
        assert!(documents.open[&uri].semantic.is_none());
        let Message::Notification(report) = client.receiver.try_recv().unwrap() else {
            panic!("expected diagnostics")
        };
        assert_eq!(report.method, "textDocument/publishDiagnostics");
        assert_eq!(report.params["diagnostics"].as_array().unwrap().len(), 1);
        assert_eq!(report.params["diagnostics"][0]["message"], "parser");
    }
}
