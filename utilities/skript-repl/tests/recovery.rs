//! Document submissions share one host until an explicit reload succeeds.
use serde_json::{Value, json};
use skript_repl::SkriptSession;
use std::path::{Path, PathBuf};

const PLAIN: &str = "on load:\n    set {_a} to 7\n    send \"CHECK.plain=%{_a}%\" to console\n";

fn load(guest: &Path) -> SkriptSession {
    let snapshot =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/current-multi-addon-2.15.4");
    SkriptSession::load_with_addons(snapshot, [guest]).unwrap()
}

fn submit(session: &mut SkriptSession, input: &str) -> Value {
    let report = session.analyze_document(input).unwrap();
    let data: Value = serde_json::from_str(&report.to_json().unwrap()).unwrap();
    let analysis = session.last_document().unwrap();
    assert_eq!(analysis.source(), input);
    let at = input.find("{_a}").unwrap() + 2;
    let spans = |ranges: Vec<skript_parser::TextRange>| {
        ranges
            .into_iter()
            .map(|r| [r.start, r.end])
            .collect::<Vec<_>>()
    };
    let answer = json!({
        "matched": report.matched(),
        "definitions": spans(analysis.definitions_at(at)),
        "references": spans(analysis.references_at(at, true)),
        "diagnostics": data["analysisDiagnostics"],
        "faults": data["faultRegions"],
        "state": data["state"],
        "retained": analysis.syntax_calls().iter()
            .filter(|c| c.component_id == "example.deadline" && c.subscription_id == "add")
            .count(),
    });
    println!("{input:?} {answer}");
    answer
}

fn accepted(session: &mut SkriptSession, input: &str, add: bool) -> Value {
    let answer = submit(session, input);
    assert_eq!(answer["matched"], true, "{answer}");
    assert_eq!(answer["retained"], usize::from(add));
    if !add {
        let start = input.find("{_a}").unwrap();
        assert_eq!(answer["definitions"], json!([[start, start + 4]]));
        assert_eq!(answer["references"].as_array().unwrap().len(), 2);
    }
    let diagnostics = answer["diagnostics"].as_array().unwrap();
    assert!(diagnostics.iter().all(|d| d["severity"] != "error"));
    assert_eq!(
        diagnostics
            .iter()
            .filter(|d| d["code"] == "example.add")
            .count(),
        usize::from(add)
    );
    answer
}

#[test]
#[ignore = "requires the packaged deadline guests"]
fn document_mode_keeps_independent_submissions_live_after_a_deadline() {
    let dir = PathBuf::from(std::env::var_os("SKRIPT_GUEST_DIR").unwrap());
    let healthy = dir.join("healthy.wasm");
    let edited = PLAIN.replace("to 7", "to 8");
    let trigger = format!("{PLAIN}    add 1 to {{_a}}\n");
    let seven = accepted(&mut load(&healthy), PLAIN, false);
    let eight = accepted(&mut load(&healthy), &edited, false);
    let added = accepted(&mut load(&healthy), &trigger, true);

    let scratch = tempfile::tempdir().unwrap();
    let active = scratch.path().join("deadline.wasm");
    std::fs::copy(dir.join("fault.wasm"), &active).unwrap();
    let mut session = load(&active);
    assert_eq!(accepted(&mut session, PLAIN, false), seven);
    let first = submit(&mut session, &trigger);
    for _ in 0..2 {
        assert_eq!(accepted(&mut session, &edited, false), eight);
        assert_eq!(accepted(&mut session, PLAIN, false), seven);
    }
    let later = submit(&mut session, &trigger);
    std::fs::copy(&healthy, &active).unwrap();
    session.reload().unwrap();
    assert!(session.last_document().is_none());
    assert_eq!(accepted(&mut session, &edited, false), eight);
    assert_eq!(accepted(&mut session, PLAIN, false), seven);
    assert_eq!(accepted(&mut session, &trigger, true), added);

    for (answer, code) in [
        (&first, "parser.extension-timeout"),
        (&later, "parser.extension-unavailable"),
    ] {
        assert_eq!(answer["matched"], false);
        let faults = answer["faults"].as_array().unwrap();
        assert_eq!(faults.len(), 1, "{answer}");
        assert_eq!(faults[0]["componentId"], "example.deadline");
        assert_eq!(faults[0]["subscriptionId"], "add");
        assert_eq!(faults[0]["code"], code);
        assert!(
            faults[0]["message"]
                .as_str()
                .unwrap()
                .contains("timed out during hook")
        );
        let diagnostics = answer["diagnostics"].as_array().unwrap();
        assert!(
            diagnostics
                .iter()
                .any(|d| d["code"] == code && d["severity"] == "error")
        );
        assert!(!diagnostics.iter().any(|d| d["code"] == "example.add"));
    }
    let message = later["faults"][0]["message"].as_str().unwrap();
    assert!(message.contains("reload") || message.contains("restart"));
}
