use super::*;

fn client(document_changes: bool) -> Client {
    let mut client = Client::spawn();
    let standard = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("parser-wasm/tests/data/type-parser-versions/skript-2.15.4-storage-domain");
    client.initialize_with_capabilities(&standard, &[], json!({
        "workspace":{"workspaceEdit":{"documentChanges":document_changes}},
        "textDocument":{"rename":{"prepareSupport":true},"publishDiagnostics":{"versionSupport":true}}
    }));
    client.response(1).response_result.unwrap();
    client.notify("initialized", json!({}));
    client
}

fn query(client: &mut Client, method: &str, at: Position) -> Response {
    let mut params = json!({"textDocument":{"uri":client.uri},"position":at});
    match method {
        "rename" => params["newName"] = json!("renamed"),
        "references" => params["context"] = json!({"includeDeclaration":true}),
        _ => {}
    }
    client.send(Request::new(
        3.into(),
        format!("textDocument/{method}"),
        params,
    ));
    client.response(3)
}

fn span(at: Position, length: u32) -> Range {
    Range::new(at, Position::new(at.line, at.character + length))
}

fn source(name: &str, rhs: &str) -> String {
    format!(
        "on load:\n    set {{_{name}}} to 7\n    set {{_b}} to 2\n    set {{_v}} to {rhs}\n    send \"value=%{{_v}}%\" to console\n"
    )
}

fn check_binding(client: &mut Client, read: Position, name: &str) {
    let width = name.len() as u32 + 3;
    let write = span(Position::new(1, 8), width);
    let usage = span(Position::new(3, read.character - 2), width);
    let refs = query(client, "references", Position::new(1, 10))
        .response_result
        .unwrap();
    assert_eq!(
        refs,
        json!([{"uri":client.uri,"range":write},{"uri":client.uri,"range":usage}])
    );
    assert_eq!(
        query(client, "definition", read).response_result.unwrap(),
        json!([{"uri":client.uri,"range":write}])
    );
    let items = client.completion(4, read.line, read.character);
    assert!(items["items"].as_array().unwrap().iter().any(|item| {
        item["label"] == format!("{{_{name}}}")
            && item["textEdit"]["range"] == json!(span(usage.start, 2))
    }));
}

#[test]
fn scalar_operands_rename_from_either_end() {
    let mut client = client(true);
    let mut version = 0;
    for (rhs, expected) in [
        ("{_a} + {_b}", "{_renamed} + {_b}"),
        ("{_a} - {_b}", "{_renamed} - {_b}"),
        ("{_a}", "{_renamed}"),
        ("{_a} * {_b}", "{_renamed} * {_b}"),
        ("({_a}) + ({_b})", "({_renamed}) + ({_b})"),
    ] {
        let original = source("a", rhs);
        let write = Position::new(1, 10);
        let read = Position::new(3, 18 + rhs.find('{').unwrap() as u32);
        for at in [write, read] {
            for prepare in [false, true] {
                version += 1;
                if version == 1 {
                    client.open(version, &original);
                } else {
                    client.change(version, &original);
                }
                assert!(client.diagnostics(version).diagnostics.is_empty(), "{rhs}");
                if prepare {
                    assert_eq!(
                        query(&mut client, "prepareRename", at)
                            .response_result
                            .unwrap(),
                        json!({"placeholder":"a","range":span(at,1)})
                    );
                }
                let edit = query(&mut client, "rename", at).response_result.unwrap();
                assert_eq!(
                    edit,
                    json!({"documentChanges":[{
                        "textDocument":{"uri":client.uri,"version":version},
                        "edits":[{"newText":"renamed","range":span(write,1)},{"newText":"renamed","range":span(read,1)}]
                    }]}),
                    "{rhs}"
                );
                check_binding(&mut client, read, "a");
                // All text in this fixture is ASCII, so columns also count bytes.
                let mut changed = original.clone();
                for change in edit["documentChanges"][0]["edits"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .rev()
                {
                    let range: Range = serde_json::from_value(change["range"].clone()).unwrap();
                    let base: usize = original
                        .split_inclusive('\n')
                        .take(range.start.line as usize)
                        .map(str::len)
                        .sum();
                    changed.replace_range(
                        base + range.start.character as usize..base + range.end.character as usize,
                        change["newText"].as_str().unwrap(),
                    );
                }
                assert_eq!(changed, source("renamed", expected));
                version += 1;
                client.change(version, &changed);
                assert!(client.diagnostics(version).diagnostics.is_empty());
                check_binding(&mut client, read, "renamed");
            }
        }
    }
    client.finish();
}

fn assert_refused(client: &mut Client, at: Position) {
    let prepare = query(client, "prepareRename", at);
    assert!(matches!(prepare.response_result, Err(_) | Ok(Value::Null)));
    assert!(query(client, "rename", at).response_result.is_err());
}

#[test]
fn invalid_expressions_cannot_hide_local_reads() {
    let mut client = client(true);
    for (i, rhs) in ["{_a}{_b}", "{_a} unknown {_b}", "{_a} <~> {_b}", "{_a"]
        .into_iter()
        .enumerate()
    {
        let text = source("a", rhs);
        let version = i as i32 + 1;
        if i == 0 {
            client.open(version, &text);
        } else {
            client.change(version, &text);
        }
        let diagnostics = client.diagnostics(version).diagnostics;
        assert!(
            diagnostics
                .iter()
                .any(|d| d.range.start.line == 3 && d.severity == Some(DiagnosticSeverity::ERROR)),
            "{rhs}: {diagnostics:?}"
        );
        assert_refused(&mut client, Position::new(1, 10));
        assert_refused(&mut client, Position::new(3, 18));
    }
    client.finish();
}

#[test]
fn local_rename_distinguishes_whole_names_and_list_families() {
    let mut client = client(true);
    let at = Position::new(1, 10);
    let read = Position::new(3, 18);
    for (i, other) in [
        "ab",
        "ab::slot",
        "items::*",
        "a::slot",
        "renamed::slot",
        "A",
    ]
    .into_iter()
    .enumerate()
    {
        let rhs = if other == "ab" {
            "{_a} + {_ab}"
        } else {
            "{_a}"
        };
        let text = source("a", rhs).replace("set {_b}", &format!("set {{_{other}}}"));
        let version = i as i32 + 1;
        if i == 0 {
            client.open(version, &text);
        } else {
            client.change(version, &text);
        }
        assert!(
            client.diagnostics(version).diagnostics.is_empty(),
            "{other}"
        );
        if matches!(other, "a::slot" | "A") {
            assert_refused(&mut client, at);
        } else {
            assert_eq!(
                query(&mut client, "prepareRename", at)
                    .response_result
                    .unwrap()["placeholder"],
                "a"
            );
            let result = query(&mut client, "rename", at).response_result;
            if other == "renamed::slot" {
                assert!(result.is_err());
            } else {
                let change = &result.unwrap()["documentChanges"][0];
                assert_eq!(change["textDocument"]["version"], version);
                assert_eq!(
                    change["edits"],
                    json!([
                        {"range":span(at,1),"newText":"renamed"},
                        {"range":span(read,1),"newText":"renamed"}
                    ])
                );
            }
        }
        assert!(
            client.completion(4, read.line, read.character)["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item["label"] == "{_a}")
        );
    }
    client.finish();
}

#[test]
fn local_rename_rechecks_versioned_edits_and_collisions() {
    let at = Position::new(1, 10);
    let original = source("a", "{_a}");
    let mut unsupported = client(false);
    unsupported.open(1, &original);
    unsupported.diagnostics(1);
    assert_refused(&mut unsupported, at);
    unsupported.finish();

    let mut client = client(true);
    client.open(1, &original);
    client.diagnostics(1);
    assert_eq!(
        query(&mut client, "prepareRename", at)
            .response_result
            .unwrap()["placeholder"],
        "a"
    );
    client.change(2, &source("a", "{_renamed}"));
    assert!(client.diagnostics(2).diagnostics.is_empty());
    assert!(query(&mut client, "rename", at).response_result.is_err());
    client.change(3, &source("a", "{_items::%{_a}%}"));
    assert!(client.diagnostics(3).diagnostics.is_empty());
    assert_refused(&mut client, at);
    client.finish();
}

#[test]
fn preparing_a_rename_does_not_authorize_a_later_broken_revision() {
    let mut client = client(true);
    let good = "on load:\n    set {_count} to 2\n    send \"%{_count}%\" to console\n";
    let at = Position::new(1, 10);
    client.open(37, good);
    assert!(client.diagnostics(37).diagnostics.is_empty());
    assert_eq!(
        query(&mut client, "prepareRename", at)
            .response_result
            .unwrap()["placeholder"],
        "count"
    );
    client.change(38, &good.replace("}%", "}"));
    assert!(!client.diagnostics(38).diagnostics.is_empty());
    assert!(query(&mut client, "rename", at).response_result.is_err());
    assert_refused(&mut client, at);
    for (version, reopen) in [(39, false), (39, true), (0, true)] {
        if reopen {
            client.open(version, good);
        } else {
            client.change(version, good);
        }
        assert!(client.diagnostics(version).diagnostics.is_empty());
        let edit = query(&mut client, "rename", at).response_result.unwrap();
        assert_eq!(
            edit,
            json!({"documentChanges":[{
                "textDocument":{"uri":client.uri,"version":version},
                "edits":[{"newText":"renamed","range":span(at,5)},
                         {"newText":"renamed","range":span(Position::new(2,13),5)}]
            }]})
        );
        client.close();
        assert!(client.diagnostics(version).diagnostics.is_empty());
    }
    client.finish();
}

#[test]
fn versioned_names_stay_on_the_same_lines_across_line_endings() {
    let mut client = client(true);
    for (version, separator) in [(1, "\r"), (2, "\r\n"), (3, "\n")] {
        let text = format!(
            "on load:\n    set {{_n}} to 3{separator}    set {{_next}} to 4\r    send \"😀%{{_n}}%\" to console"
        );
        if version == 1 {
            client.open(version, &text);
        } else {
            client.change(version, &text);
        }
        assert!(client.diagnostics(version).diagnostics.is_empty());
        let start = Position::new(1, 10);
        let read = Position::new(3, 15);
        for at in [start, read] {
            assert_eq!(
                query(&mut client, "rename", at).response_result.unwrap(),
                json!({"documentChanges":[{
                    "textDocument":{"uri":client.uri,"version":version},
                    "edits":[{"newText":"renamed","range":span(start,1)},{"newText":"renamed","range":span(read,1)}]
                }]})
            );
        }
    }
    client.finish();
}
