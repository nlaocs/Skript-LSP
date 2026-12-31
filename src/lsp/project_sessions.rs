//! Protocol-thread generation fences for worker-owned project analysis.
use super::*;

impl Documents {
    pub(super) fn project_snapshot(&self) -> Option<project::ProjectSnapshot> {
        Some(project::ProjectSnapshot {
            epoch: self.revisions.epoch(),
            root: self.project_root.as_ref()?.clone(),
            open: self
                .open
                .iter()
                .map(|(uri, document)| project::ProjectSource {
                    uri: uri.clone(),
                    generation: document.generation,
                    source_epoch: document.source_epoch,
                    source: Arc::clone(&document.source),
                })
                .collect(),
        })
    }

    pub(super) fn restart_project(
        &mut self,
        worker: &Worker,
        connection: &Connection,
        focused: Option<&Uri>,
    ) -> Result<(), String> {
        if self.project_root.is_none() {
            return Ok(());
        }
        self.revisions.advance()?;
        self.semantic_project.clear();
        let snapshot = Arc::new(self.project_snapshot().expect("project root checked"));
        let mut uris = self.open.keys().cloned().collect::<Vec<_>>();
        uris.sort_by(|left, right| left.as_str().cmp(right.as_str()));
        if let Some(focused) = focused {
            if let Some(index) = uris.iter().position(|uri| uri == focused) {
                let focused = uris.remove(index);
                uris.push(focused);
            }
        }
        let mut jobs = Vec::with_capacity(uris.len());
        for uri in uris {
            let revision = self.id()?;
            let document = self.open.get_mut(&uri).unwrap();
            document.cancel_requests(connection, ErrorCode::ContentModified)?;
            document.refresh_completion(connection, &uri, "project-changed")?;
            document.control.cancel();
            document.control = Control::for_input(self.revisions.start(
                uri.as_str(),
                document.generation,
                document.source_epoch,
            ));
            document.revision = revision;
            document.hover = None;
            document.semantic = None;
            document.inlay = None;
            document.tokens = None;
            document.completion = None;
            document.syntax_completion = None;
            document.prepared_completion = None;
            document.prepared_state = None;
            document.completion_ready = false;
            jobs.push(Job {
                uri,
                generation: document.generation,
                revision,
                version: document.version,
                source: Arc::clone(&document.source),
                control: document.control.clone(),
                queued_at: Instant::now(),
                project: Some(Arc::clone(&snapshot)),
            });
        }
        worker.submit_all(jobs);
        Ok(())
    }

    /// The protocol thread is the sole writer of the open set. Validate the
    /// producer before publishing either the project or any document output.
    pub(super) fn finish(
        &mut self,
        job: &Job,
        analysis: worker::Analysis,
        connection: &Connection,
        legend: Option<&semantic_tokens::Legend>,
        snippets: bool,
    ) -> Result<bool, String> {
        if !self.current(job) || self.open[&job.uri].completion_ready {
            return Ok(false);
        }
        if let Some(error) = analysis.semantic_error {
            log(connection, format!("semantic tokens unavailable: {error}"))?;
        }
        if let Some(error) = analysis.completion_error {
            log(connection, format!("completion unavailable: {error}"))?;
        }
        if let Some(error) = analysis.annotations_error {
            log(
                connection,
                format!("semantic annotations unavailable: {error}"),
            )?;
        }
        // A terminal failure still owes queued requests an empty response.
        // Only a completed analysis can replace the shared symbol set.
        let document = self.open.get_mut(&job.uri).unwrap();
        document.tokens = Some(SemanticTokens::default());
        document.completion_ready = true;
        document.prepared_completion = None;
        document.prepared_state = None;
        if let Outcome::Diagnostics(mut diagnostics, status) = analysis.outcome {
            // A provider can be revoked between computation and delivery.
            // Even a mapping failure may carry inferred flow warnings.
            let current = analysis
                .semantic
                .as_ref()
                .is_none_or(|item| item.is_current());
            if !current {
                diagnostics.drain(analysis.flow_range);
            }
            if status != "fatal" {
                if analysis
                    .project_semantics
                    .iter()
                    .all(|item| item.is_current())
                {
                    self.semantic_project = analysis.project_semantics;
                }
                document.hover = analysis.hover;
                document.completion = analysis.completion;
                if current {
                    document.semantic = analysis.semantic;
                    document.inlay = analysis.inlay;
                } else if let Some(completion) = &mut document.completion {
                    completion.semantic_types = None;
                }
                if let (Some(snapshot), Some(legend)) = (analysis.semantic_tokens, legend) {
                    document.tokens = Some(snapshot.full(legend));
                }
            }
            publish(connection, job.uri.clone(), job.version, diagnostics)?;
        }
        let hierarchy_stamp = self.hierarchy_stamp();
        let document = self.open.get_mut(&job.uri).unwrap();
        document.finish_annotations(connection, &self.semantic_project, &hierarchy_stamp)?;
        document.finish_token_requests(connection)?;
        document.finish_completion_requests(connection, snippets)?;
        document.finish_signature_requests(connection)?;
        document.refresh_completion(connection, &job.uri, "final")?;
        Ok(true)
    }
}
