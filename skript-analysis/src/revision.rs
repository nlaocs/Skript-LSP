use std::sync::Arc;

/// One live owner per analysis session. A fixed host can keep the same
/// environment for its entire lifetime. Replacing it invalidates all work.
#[derive(Default)]
pub struct Revisions {
    session: Arc<()>,
    environment: Arc<()>,
    epoch: u64,
}

/// Captured when work is issued, before any parsing or queueing.
#[derive(Clone, Debug)]
pub struct Revision {
    session: Arc<()>,
    environment: Arc<()>,
    epoch: u64,
    document: Arc<str>,
    opening: u64,
    source: u64,
    attempt: Arc<()>,
}

impl Revisions {
    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    /// Call on any change in project inputs, including closed files on disk.
    pub fn advance(&mut self) -> Result<(), &'static str> {
        self.epoch = self.epoch.checked_add(1).ok_or("project epoch exhausted")?;
        Ok(())
    }

    pub fn replace_environment(&mut self) {
        self.environment = Arc::new(());
    }

    /// Keep this ticket in the document slot and hand a clone to the worker.
    /// Opening and source are internal counters, independent of client versions.
    pub fn start(&self, document: &str, opening: u64, source: u64) -> Revision {
        Revision {
            session: self.session.clone(),
            environment: self.environment.clone(),
            epoch: self.epoch,
            document: document.into(),
            opening,
            source,
            attempt: Arc::new(()),
        }
    }

    pub fn is_current(&self, input: &Revision, document: &str, opening: u64, source: u64) -> bool {
        Arc::ptr_eq(&self.session, &input.session)
            && Arc::ptr_eq(&self.environment, &input.environment)
            && self.epoch == input.epoch
            && input.document.as_ref() == document
            && input.opening == opening
            && input.source == source
    }
}

impl Revision {
    pub fn same_attempt(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.attempt, &other.attempt)
    }
}
