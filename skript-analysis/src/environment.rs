use parser_wasm::{HostConfig, ParserHost, state::StateStoreConfig};
use sha2::{Digest, Sha256};
use std::sync::Arc;

/// Additional evidence supplied by the caller. Missing evidence is unknown:
/// an empty table in a catalog does not establish a successful query.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Acquisition {
    pub origin: String,
    pub operation: String,
    pub scope: String,
    pub status: AcquisitionStatus,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AcquisitionStatus {
    Unknown,
    Failed,
    Partial(usize),
    Complete(usize),
}

/// Describes inputs, without sharing mutable parser or guest state.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Environment {
    pub core: [u8; 32],
    pub guests: Vec<[u8; 32]>,
    pub schema: u32,
    pub snapshot_id: String,
    pub content_digest: String,
    pub acquisitions: Vec<Acquisition>,
}

impl Environment {
    pub(crate) fn load(
        core: &[u8],
        snapshot: ssg::Snapshot,
        guests: &[&[u8]],
        acquisitions: Vec<Acquisition>,
    ) -> Result<(Arc<Self>, ParserHost, tempfile::TempDir), crate::Error> {
        let manifest = snapshot.manifest();
        let environment = Self {
            core: Sha256::digest(core).into(),
            guests: guests
                .iter()
                .map(|bytes| Sha256::digest(bytes).into())
                .collect(),
            schema: manifest.schema_version,
            snapshot_id: manifest.snapshot_id.clone(),
            content_digest: manifest.content_digest.clone(),
            acquisitions,
        };
        // Persistent guest namespaces must never address another session's
        // database, even if both callers supply exactly the same project URI.
        let directory = tempfile::tempdir()?;
        let mut host = ParserHost::new(
            core,
            HostConfig {
                syntax_catalog: Some(Arc::new(snapshot.into_catalog())),
                state_store: StateStoreConfig {
                    data_directory: Some(directory.path().to_owned()),
                    ..Default::default()
                },
                ..Default::default()
            },
        )?;
        for guest in guests {
            host.load_addon(guest)?;
        }
        Ok((Arc::new(environment), host, directory))
    }
}
