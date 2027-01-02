//! Exercise the real server without replacing its host between submissions.
use super::*;

const PLAIN: &str = "on load:\n    set {_a} to 7\n    send \"CHECK.plain=%{_a}%\" to console\n";

fn client(file: &str) -> Client {
    let guest = PathBuf::from(std::env::var_os("SKRIPT_GUEST_DIR").unwrap()).join(file);
    let mut client = Client::initialized_with_capabilities(
        &[guest],
        json!({"textDocument":{"publishDiagnostics":{"versionSupport":true}}}),
    );
    client.uri = project_uri(&client, "plain.sk");
    client
}

fn project_uri(client: &Client, name: &str) -> Uri {
    url::Url::from_file_path(client.project.path().join(name))
        .unwrap()
        .as_str()
        .parse()
        .unwrap()
}

#[derive(Debug, PartialEq)]
struct Answer {
    diagnostics: Vec<Diagnostic>,
    definitions: Vec<Range>,
    references: Vec<Range>,
}

fn ranges(client: &mut Client, method: &str) -> Vec<Range> {
    let mut params =
        json!({"textDocument":{"uri":client.uri},"position":{"line":1,"character":10}});
    if method == "references" {
        params["context"] = json!({"includeDeclaration":true});
    }
    client.send(Request::new(
        3.into(),
        format!("textDocument/{method}"),
        params,
    ));
    let locations = client.response(3).response_result.unwrap();
    if locations.is_null() {
        return vec![];
    }
    locations
        .as_array()
        .unwrap_or_else(|| panic!("missing {method}: {locations}"))
        .iter()
        .map(|location| {
            assert_eq!(location["uri"], json!(client.uri));
            serde_json::from_value(location["range"].clone()).unwrap()
        })
        .collect()
}

fn answer(client: &mut Client, version: i32, add: bool) -> Answer {
    let report = client.diagnostics(version);
    assert!(
        report
            .diagnostics
            .iter()
            .all(|d| d.severity != Some(DiagnosticSeverity::ERROR)),
        "{report:?}"
    );
    let notes = report
        .diagnostics
        .iter()
        .filter(|d| d.code == Some(NumberOrString::String("example.add".into())))
        .count();
    assert_eq!(notes, usize::from(add), "{report:?}");
    let result = Answer {
        diagnostics: report.diagnostics,
        definitions: ranges(client, "definition"),
        references: ranges(client, "references"),
    };
    println!("{:?}@{version} {result:?}", client.uri);
    if !add {
        assert_eq!(result.definitions, [range(1, 8, 1, 12)]);
        assert_eq!(result.references.len(), 2);
    }
    result
}

fn fresh(trigger: &str) -> (Answer, Answer) {
    let mut server = client("healthy.wasm");
    server.open(1, PLAIN);
    let plain = answer(&mut server, 1, false);
    server.change(2, trigger);
    let added = answer(&mut server, 2, true);
    server.finish();
    (plain, added)
}

#[test]
#[ignore = "requires the packaged deadline guests"]
fn a_timed_out_handler_does_not_poison_independent_documents() {
    let trigger = format!("{PLAIN}    add 1 to {{_a}}\n");
    let baseline = fresh(&trigger);
    let mut server = client("fault.wasm");
    server.open(1, PLAIN);
    assert_eq!(answer(&mut server, 1, false), baseline.0);
    server.change(2, &trigger);
    let first = server.diagnostics(2);
    println!("first failure: {first:?}");
    server.close();
    assert!(server.diagnostics(2).diagnostics.is_empty());
    server.open(1, PLAIN);
    assert_eq!(answer(&mut server, 1, false), baseline.0);
    server.close();
    assert!(server.diagnostics(1).diagnostics.is_empty());
    server.uri = project_uri(&server, "other.sk");
    server.open(1, PLAIN);
    assert_eq!(answer(&mut server, 1, false), baseline.0);
    server.change(2, &trigger);
    let later = server.diagnostics(2);
    println!("dependent operation: {later:?}");
    server.finish();
    // Restart explicitly with a healthy replacement and compare both inputs.
    assert_eq!(fresh(&trigger), baseline);
    let timeout = diagnostic(&first, "parser.extension-timeout");
    assert_error(timeout);
    assert!(timeout.message.contains("example.deadline/add"));
    assert!(timeout.message.contains("timed out during hook"));
    let unavailable = diagnostic(&later, "parser.extension-unavailable");
    assert_error(unavailable);
    assert!(unavailable.message.contains("example.deadline/add"));
    assert!(unavailable.message.contains("timed out during hook"));
    assert!(unavailable.message.contains("restart") || unavailable.message.contains("reload"));
    for report in [&first, &later] {
        assert!(
            report
                .diagnostics
                .iter()
                .all(|d| { d.code != Some(NumberOrString::String("example.add".into())) })
        );
    }
    assert!(!later.diagnostics.iter().any(|d| d.code == timeout.code));
}
