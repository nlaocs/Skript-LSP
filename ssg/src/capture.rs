//! Opt-in generation selection and acquisition evidence.
use crate::{Snapshot, SnapshotError, loader, raw};
use serde::Deserialize;
use std::{fs, path::Path};

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DirectTable {
    pub scope: String,
    pub method: String,
    pub state: String,
    pub reason: Option<String>,
    pub missing: Vec<usize>,
    pub chains: Vec<usize>,
    pub rows: Option<Vec<DirectRow>>,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DirectRow {
    pub api_index: usize,
    pub from: String,
    pub to: String,
    pub flags: Option<i32>,
    pub implementation: String,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Registration {
    pub registration_order: usize,
    pub from: String,
    pub to: String,
    pub flags: i32,
    pub implementation: String,
    pub addon_name: Option<String>,
    pub addon_version: Option<String>,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Override {
    pub registration_order: usize,
    pub singular: String,
    pub plural: String,
    pub addon: Option<raw::Addon>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptureEvidence {
    pub converters: DirectTable,
    pub converter_coverage: String,
    pub converter_history: Vec<Registration>,
    pub plural_coverage: String,
    pub plural_history: Vec<Override>,
    pub unknown_origins: usize,
    /// The writer failed to replace this selection on its last attempt.
    pub update_failed: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Envelope {
    pub schema_version: u32,
    pub base: raw::Manifest,
    pub evidence: Monitoring,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Monitoring {
    converter_coverage: String,
    converter_history: Vec<Registration>,
    plural_coverage: String,
    plural_history: Vec<Override>,
}

fn require(condition: bool, field: &str) -> Result<(), SnapshotError> {
    if condition {
        Ok(())
    } else {
        Err(SnapshotError::validation(
            field,
            "inconsistent capture evidence",
        ))
    }
}

impl DirectTable {
    pub(crate) fn validate(&self, supported: bool) -> Result<Vec<raw::Converter>, SnapshotError> {
        let file = "Converters.json";
        require(
            self.scope == "direct"
                && matches!(
                    self.method.as_str(),
                    "ch.njol.skript.registrations.Converters.getConverters"
                        | "org.skriptlang.skript.lang.converter.Converters.getConverterInfos"
                ),
            file,
        )?;
        let Some(rows) = &self.rows else {
            require(
                self.missing.is_empty()
                    && self.chains.is_empty()
                    && matches!(
                        (self.state.as_str(), self.reason.as_deref()),
                        ("failed", Some("read-error"))
                            | ("unsupported", Some("api-missing"))
                            | ("not-requested", Some("disabled"))
                    ),
                file,
            )?;
            return Ok(Vec::new());
        };
        // A partial read still proves that converter registrations were present.
        crate::validate::require_empty_when_unsupported(file, supported, rows)?;
        let partial = !self.missing.is_empty() || rows.iter().any(|r| r.flags.is_none());
        require(
            if partial {
                self.state == "partial" && self.reason.as_deref() == Some("row-unreadable")
            } else {
                self.state == "complete" && self.reason.is_none()
            },
            file,
        )?;
        let mut indexes: Vec<_> = self
            .missing
            .iter()
            .chain(&self.chains)
            .copied()
            .chain(rows.iter().map(|r| r.api_index))
            .collect();
        indexes.sort_unstable();
        require(
            indexes.iter().copied().eq(0..indexes.len())
                && rows.windows(2).all(|w| w[0].api_index < w[1].api_index)
                && self.missing.windows(2).all(|w| w[0] < w[1])
                && self.chains.windows(2).all(|w| w[0] < w[1]),
            file,
        )?;
        for row in rows {
            require(
                !row.from.is_empty() && !row.to.is_empty() && !row.implementation.is_empty(),
                file,
            )?;
        }
        // A missing earlier row can change dispatch. Retain the observations,
        // but don't supply an incomplete selection to the parser.
        if partial {
            return Ok(Vec::new());
        }
        Ok(rows
            .iter()
            .enumerate()
            .map(|(order, row)| raw::Converter {
                from: row.from.clone(),
                to: row.to.clone(),
                flags: row.flags.unwrap(),
                registration_order: order,
                registration_id: format!("direct:{}", row.api_index),
                addon: raw::Addon {
                    name: "unknown".into(),
                    version: "unknown".into(),
                },
            })
            .collect())
    }
}

impl Monitoring {
    pub(crate) fn validate(
        self,
        converters: DirectTable,
        table: &raw::PluralRules,
        manifest: &raw::Manifest,
        update_failed: bool,
    ) -> Result<CaptureEvidence, SnapshotError> {
        let log = &self.plural_history;
        for (coverage, empty) in [
            (&self.plural_coverage, log.is_empty()),
            (&self.converter_coverage, self.converter_history.is_empty()),
        ] {
            require(
                match coverage.as_str() {
                    "complete" | "partial" => true,
                    "agent-failed" | "failed" | "unsupported" | "pending" => empty,
                    _ => false,
                },
                "monitoring",
            )?;
        }
        require(
            self.converter_history.iter().enumerate().all(|(i, r)| {
                r.registration_order == i
                    && !r.from.is_empty()
                    && !r.to.is_empty()
                    && !r.implementation.is_empty()
                    && r.addon_name.is_some() == r.addon_version.is_some()
            }),
            "converterHistory",
        )?;
        require(
            log.iter()
                .enumerate()
                .all(|(i, r)| r.registration_order == i),
            "pluralHistory",
        )?;
        let skript = manifest
            .plugins
            .iter()
            .find(|plugin| plugin.name == "Skript")
            .ok_or_else(|| SnapshotError::validation("Manifest.json", "missing Skript plugin"))?;
        let builtin = !table.plural_override_supported;
        require(
            !builtin || (self.plural_coverage == "unsupported" && log.is_empty()),
            "pluralCoverage",
        )?;
        let full = builtin || self.plural_coverage == "complete";
        let rules = &table.rules;
        let mut expected = vec![None; rules.len()];
        let mut low = 0;
        let mut high = rules.len();
        let mut earliest = vec![0; log.len()];
        let mut consistent = true;
        let matches = |i: usize, r: &Override| {
            rules[i].complete_word != Some(false)
                && rules[i].singular == r.singular
                && rules[i].plural == r.plural
        };
        for (i, entry) in log.iter().rev().enumerate() {
            while low < rules.len() && !matches(low, entry) {
                low += 1;
            }
            if low == rules.len() || full && low != i {
                consistent = false;
                break;
            }
            earliest[entry.registration_order] = low;
            low += 1;
        }
        if consistent {
            for entry in log {
                while high > 0 && !matches(high - 1, entry) {
                    high -= 1;
                }
                require(high > 0, "pluralHistory")?;
                high -= 1;
                let i = earliest[entry.registration_order];
                if full || high == i {
                    expected[i] = Some(entry);
                }
            }
        }
        let mut unknown_origins = 0;
        for (i, rule) in rules.iter().enumerate() {
            use raw::PluralRuleOrigin as Origin;
            let valid = match expected[i] {
                Some(entry) if entry.addon.is_some() => {
                    let owner = entry.addon.as_ref().unwrap();
                    rule.origin == Origin::Override
                        && rule.override_registration_order == Some(entry.registration_order)
                        && rule.addon.name == owner.name
                        && rule.addon.version == owner.version
                }
                None if consistent && full => {
                    rule.origin == Origin::BuiltIn
                        && rule.addon.name == "Skript"
                        && rule.addon.version == skript.version
                }
                _ => {
                    unknown_origins += 1;
                    rule.origin == Origin::Unknown
                }
            };
            require(valid, "PluralRules.json origin")?;
        }
        Ok(CaptureEvidence {
            converters,
            converter_coverage: self.converter_coverage,
            converter_history: self.converter_history,
            plural_coverage: self.plural_coverage,
            plural_history: self.plural_history,
            unknown_origins,
            update_failed,
        })
    }
}

// Java FileChannel uses POSIX record locks on Linux. File::lock_shared
// uses flock there, which does not conflict with those locks. An open file
// description lock protects each reader even if another reader in the same
// process closes its own descriptor for this file.
#[cfg(target_os = "linux")]
fn lock_selection(file: &fs::File) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;

    // SAFETY: flock contains only integers. A zero start and length cover
    // the entire file, including future growth. OFD requests require pid 0.
    let mut range: libc::flock = unsafe { std::mem::zeroed() };
    range.l_type = libc::F_RDLCK as _;
    range.l_whence = libc::SEEK_SET as _;
    loop {
        // SAFETY: file stays open and the kernel reads a valid flock for
        // the duration of the blocking call. It does not retain the pointer.
        if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_OFD_SETLKW, &range) } != -1 {
            return Ok(());
        }
        let error = std::io::Error::last_os_error();
        if error.kind() != std::io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn lock_selection(file: &fs::File) -> std::io::Result<()> {
    file.lock_shared()
}

/// Opens a selected generation. Does not fall back to the default directory
/// loader on a missing, damaged or incompatible capture.
pub fn load_capture(root: impl AsRef<Path>) -> Result<Snapshot, SnapshotError> {
    let root = root.as_ref();
    let path = root.join(".writer");
    let lock = fs::File::open(&path).map_err(|source| SnapshotError::Io {
        path: path.clone(),
        source,
    })?;
    lock_selection(&lock).map_err(|source| SnapshotError::Io { path, source })?;
    let pointer = loader::read_file(root, "CURRENT")?;
    let (id, digest) = pointer
        .split_once(' ')
        .ok_or_else(|| SnapshotError::validation("CURRENT", "missing selection"))?;
    require(
        id.len() == 36
            && id.bytes().enumerate().all(|(i, b)| {
                if matches!(i, 8 | 13 | 18 | 23) {
                    b == b'-'
                } else {
                    b.is_ascii_hexdigit()
                }
            })
            && digest.len() == 64
            && digest.bytes().all(|b| b.is_ascii_hexdigit()),
        "CURRENT",
    )?;
    let dir = root.join(id);
    require(
        !dir.is_symlink() && !root.join("Manifest.json").exists(),
        "generation directory",
    )?;
    let failed = fs::read_to_string(root.join("FAILED")).is_ok_and(|failed| failed == pointer);
    loader::load_impl(&dir, true, Some((digest, failed)))
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::lock_selection;
    use std::os::fd::AsRawFd;

    #[test]
    fn each_reader_blocks_posix_writers_until_its_own_close() {
        let marker = tempfile::NamedTempFile::new().unwrap();
        let writer_blocked = || {
            // SAFETY: all fields are integers. Query a write lock on the
            // entire file, as requested by the publishing FileChannel.
            let mut query: libc::flock = unsafe { std::mem::zeroed() };
            query.l_type = libc::F_WRLCK as _;
            query.l_whence = libc::SEEK_SET as _;
            // SAFETY: the open descriptor and writable flock outlive F_GETLK.
            let result = unsafe { libc::fcntl(marker.as_raw_fd(), libc::F_GETLK, &mut query) };
            assert_eq!(result, 0);
            i32::from(query.l_type) == libc::F_RDLCK
        };
        let first = marker.reopen().unwrap();
        let second = marker.reopen().unwrap();
        lock_selection(&first).unwrap();
        lock_selection(&second).unwrap();
        assert!(writer_blocked());
        drop(first);
        assert!(writer_blocked());
        drop(second);
        assert!(!writer_blocked());
    }
}
