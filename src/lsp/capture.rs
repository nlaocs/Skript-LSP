//! Explicit generation reload. The input to the replacement worker comes
//! from the original initialization, never from an arbitrary request path.
use super::{Connection, Documents, Event, ProjectConfig, Value, Worker, json, worker};

pub(super) fn describe(snapshot: &ssg::Snapshot) -> Value {
    let evidence = snapshot
        .evidence()
        .expect("capture reader supplies evidence");
    let table = &evidence.converters;
    json!({
        "snapshotId":snapshot.manifest().snapshot_id,
        "converters":{"state":table.state,"method":table.method,"reason":table.reason,
            "count":table.rows.as_ref().map(Vec::len),"missing":table.missing},
        "converterCoverage": evidence.converter_coverage,
        "pluralCoverage": evidence.plural_coverage,
        "unknownOrigins":evidence.unknown_origins,
        "updateFailed":evidence.update_failed,
        "retry":"Check the server registry and hooks, run skgen, then request skript/reloadCapture."
    })
}

pub(super) fn status(config: &ProjectConfig) -> Result<Value, String> {
    config
        .capture
        .as_ref()
        .and_then(|value| value.get())
        .cloned()
        .ok_or_else(|| "capture worker supplied no status".to_string())
}

pub(super) fn notify(connection: &Connection, status: &Value) -> Result<(), String> {
    let warning = status["updateFailed"] == true
        || status["converters"]["state"] != "complete"
        || !matches!(
            status["converterCoverage"].as_str(),
            Some("complete" | "unsupported")
        )
        || status["unknownOrigins"] != 0;
    super::send(
        connection,
        lsp_server::Notification::new(
            "window/logMessage".into(),
            json!({
                "type":if warning {2}else{3},"message":format!("Skript capture {status}")
            }),
        ),
    )
}

fn candidate(
    config: &ProjectConfig,
) -> Result<
    (
        Worker,
        Option<std::sync::Arc<super::completion::CatalogIndex>>,
        Value,
    ),
    String,
> {
    let mut next = Worker::start(config.clone(), worker::parser_factory())?;
    match next.events.recv() {
        Ok(Event::Ready(Ok(index), _)) => Ok((next, index, status(config)?)),
        other => {
            next.join()?;
            Err(match other {
                Ok(Event::Ready(Err(error), _)) | Ok(Event::Failed(error)) => error,
                _ => "replacement worker did not initialize".to_string(),
            })
        }
    }
}

pub(super) fn reload(
    config: &mut ProjectConfig,
    worker: &mut Worker,
    documents: &mut Documents,
    connection: &Connection,
    active: &Value,
) -> Result<Value, String> {
    config.capture = Some(Default::default());
    let (next, index, status) = match candidate(config) {
        Ok(candidate) => candidate,
        Err(error) => {
            let mut failed = active.clone();
            failed["updateFailed"] = json!(true);
            failed["error"] = json!(error);
            return Ok(failed);
        }
    };
    // No input is taken from the old worker after this point. Outstanding
    // work is cancelled and the new project batch keeps the client versions.
    documents.cancel_all();
    worker.join()?;
    *worker = next;
    documents.revisions.replace_environment();
    documents.completion_index = index;
    documents.restart_project(worker, connection, None)?;
    Ok(status)
}
