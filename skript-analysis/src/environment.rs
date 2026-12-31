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
    /// Exact observations remain available even when a caller supplies
    /// conflicting evidence and the effective acquisition is weakened.
    pub capture: Option<Arc<ssg::CaptureEvidence>>,
}

/// Prefer on-disk evidence. A contradictory report can prevent a negative
/// conclusion, but cannot supply missing rows or broaden the observed scope.
fn record_acquisition(entries: &mut Vec<Acquisition>, mut observed: Acquisition) -> bool {
    let mut conflict = false;
    entries.retain(|entry| {
        if entry.operation != observed.operation || entry.scope != observed.scope {
            return true;
        }
        conflict |= entry.status != observed.status;
        false
    });
    if conflict && let AcquisitionStatus::Complete(count) = observed.status {
        observed.status = AcquisitionStatus::Partial(count);
    }
    entries.push(observed);
    conflict
}

impl Environment {
    pub(crate) fn load(
        core: &[u8],
        snapshot: ssg::Snapshot,
        guests: &[&[u8]],
        acquisitions: Vec<Acquisition>,
        data: Vec<Dataset>,
    ) -> Result<Loaded, crate::Error> {
        let mut acquisitions = acquisitions;
        let manifest = snapshot.manifest();
        let mut weaken = false;
        if let Some(info) = snapshot.evidence() {
            let table = &info.converters;
            let count = table.rows.as_ref().map_or(0, Vec::len);
            weaken = record_acquisition(
                &mut acquisitions,
                Acquisition {
                    origin: table.method.clone(),
                    operation: "converters".into(),
                    scope: table.scope.clone(),
                    status: match table.state.as_str() {
                        "complete" => AcquisitionStatus::Complete(count),
                        "partial" => AcquisitionStatus::Partial(count),
                        "failed" => AcquisitionStatus::Failed,
                        _ => AcquisitionStatus::Unknown,
                    },
                },
            );
            let known = snapshot.catalog().plural_rules().rules().len() - info.unknown_origins;
            record_acquisition(
                &mut acquisitions,
                Acquisition {
                    origin: info.plural_coverage.clone(),
                    operation: "plural-origins".into(),
                    scope: "effective".into(),
                    status: if info.unknown_origins != 0 {
                        AcquisitionStatus::Partial(known)
                    } else {
                        AcquisitionStatus::Complete(known)
                    },
                },
            );
        }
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
            capture: snapshot.evidence().cloned().map(Arc::new),
            acquisitions,
        };
        // Persistent guest namespaces must never address another session's
        // database, even if both callers supply exactly the same project URI.
        let directory = tempfile::tempdir()?;
        let catalog = snapshot.into_catalog();
        let catalog = Arc::new(if weaken {
            catalog.with_incomplete_conversions()
        } else {
            catalog
        });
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
