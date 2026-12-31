use parser_wasm::host::{AddonDataPin, AddonDataSource};
use parser_wasm::{HostConfig, ParserHost, state::StateStoreConfig};
use sha2::{Digest, Sha256};
use std::{path::PathBuf, sync::Arc};

pub type Dataset = (AddonDataPin, PathBuf);

/// Read a trusted pin separately from the untrusted data file.
pub fn read_pin(path: impl AsRef<std::path::Path>) -> Result<AddonDataPin, String> {
    use std::io::Read;
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    file.take(65537)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > 65536 {
        return Err("addon pin too large".into());
    }
    serde_json::from_slice(&bytes).map_err(|e| e.to_string())
}

/// Capture data once, with the same individual and aggregate bounds for every host.
pub fn capture_data(inputs: Vec<Dataset>) -> Result<Vec<AddonDataSource>, String> {
    if inputs.len() > 64 {
        return Err("too many addon dataset sources".into());
    }
    let mut remaining = 16 * 1024 * 1024;
    inputs
        .into_iter()
        .map(|(pin, path)| {
            let source = AddonDataSource::from_file_with_budget(pin, path, remaining)?;
            remaining -= source.byte_length();
            Ok(source)
        })
        .collect()
}

pub(crate) struct Loaded {
    pub environment: Arc<Environment>,
    pub catalog: Arc<syntaxes::Catalog>,
    pub host: ParserHost,
    pub storage: tempfile::TempDir,
}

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
    /// Content digests of supplied data, in loading order.
    pub datasets: Vec<String>,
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
        data: Vec<Dataset>,
    ) -> Result<Loaded, crate::Error> {
        let manifest = snapshot.manifest();
        let environment = Self {
            core: Sha256::digest(core).into(),
            guests: guests
                .iter()
                .map(|bytes| Sha256::digest(bytes).into())
                .collect(),
            datasets: data.iter().map(|(pin, _)| pin.sha256.clone()).collect(),
            schema: manifest.schema_version,
            snapshot_id: manifest.snapshot_id.clone(),
            content_digest: manifest.content_digest.clone(),
            acquisitions,
        };
        // Persistent guest namespaces must never address another session's
        // database, even if both callers supply exactly the same project URI.
        let directory = tempfile::tempdir()?;
        let catalog = Arc::new(snapshot.into_catalog());
        let mut host = ParserHost::new(
            core,
            HostConfig {
                syntax_catalog: Some(catalog.clone()),
                addon_data_sources: capture_data(data).map_err(crate::Error::Data)?,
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
        Ok(Loaded {
            environment: Arc::new(environment),
            catalog,
            host,
            storage: directory,
        })
    }
}
