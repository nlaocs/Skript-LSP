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
    pub(crate) fn validate(&self) -> Result<Vec<raw::Converter>, SnapshotError> {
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

/// Opens a selected generation. Does not fall back to the default directory
/// loader on a missing, damaged or incompatible capture.
pub fn load_capture(root: impl AsRef<Path>) -> Result<Snapshot, SnapshotError> {
    let root = root.as_ref();
    let path = root.join(".writer");
    let lock = fs::File::open(&path).map_err(|source| SnapshotError::Io {
        path: path.clone(),
        source,
    })?;
    lock.lock_shared()
        .map_err(|source| SnapshotError::Io { path, source })?;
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
