//! Snapshot directory I/O and the public loading pipeline.
//!
//! This module gates the schema before reading data, verifies both digests, then
//! deserializes, validates, and converts the complete snapshot atomically.

use crate::{SnapshotError, convert, digest, raw, validate};
use serde::de::DeserializeOwned;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use syntaxes::{Catalog, CatalogSource};

/// Highest SSG snapshot schema accepted by this reader.
pub const SCHEMA_VERSION: u32 = 7;
/// Oldest SSG snapshot schema accepted by this reader.
pub const MIN_SCHEMA_VERSION: u32 = 3;
/// Canonical manifest filename.
pub const MANIFEST_FILE: &str = "Manifest.json";

/// Data files covered by schema 3 and 4 content digests, in canonical order.
pub const LEGACY_DATA_FILES: [&str; 18] = [
    "Aliases.json",
    "ClassHierarchy.json",
    "Comparators.json",
    "Conditions.json",
    "Converters.json",
    "Differences.json",
    "Effects.json",
    "EventValues.json",
    "Events.json",
    "Expressions.json",
    "Functions.json",
    "Operations.json",
    "Operators.json",
    "PluralRules.json",
    "Properties.json",
    "Sections.json",
    "Structures.json",
    "Types.json",
];

/// Complete schema 3 and 4 snapshot inventory, including `Manifest.json`.
pub const LEGACY_ALL_FILES: [&str; 19] = [
    "Aliases.json",
    "ClassHierarchy.json",
    "Comparators.json",
    "Conditions.json",
    "Converters.json",
    "Differences.json",
    "Effects.json",
    "EventValues.json",
    "Events.json",
    "Expressions.json",
    "Functions.json",
    "Manifest.json",
    "Operations.json",
    "Operators.json",
    "PluralRules.json",
    "Properties.json",
    "Sections.json",
    "Structures.json",
    "Types.json",
];

/// Data files covered by schema 5 and 6 content digests, in canonical order.
pub const SCHEMA_5_6_DATA_FILES: [&str; 19] = [
    "Aliases.json",
    "ClassHierarchy.json",
    "Comparators.json",
    "Conditions.json",
    "Converters.json",
    "Differences.json",
    "Effects.json",
    "EventValues.json",
    "Events.json",
    "Expressions.json",
    "Functions.json",
    "Language.json",
    "Operations.json",
    "Operators.json",
    "PluralRules.json",
    "Properties.json",
    "Sections.json",
    "Structures.json",
    "Types.json",
];

/// Complete schema 5 and 6 snapshot inventory, including `Manifest.json`.
pub const SCHEMA_5_6_ALL_FILES: [&str; 20] = [
    "Aliases.json",
    "ClassHierarchy.json",
    "Comparators.json",
    "Conditions.json",
    "Converters.json",
    "Differences.json",
    "Effects.json",
    "EventValues.json",
    "Events.json",
    "Expressions.json",
    "Functions.json",
    "Language.json",
    "Manifest.json",
    "Operations.json",
    "Operators.json",
    "PluralRules.json",
    "Properties.json",
    "Sections.json",
    "Structures.json",
    "Types.json",
];

/// Data files covered by the current schema content digest, in canonical order.
pub const DATA_FILES: [&str; 20] = [
    "Aliases.json",
    "BlockData.json",
    "ClassHierarchy.json",
    "Comparators.json",
    "Conditions.json",
    "Converters.json",
    "Differences.json",
    "Effects.json",
    "EventValues.json",
    "Events.json",
    "Expressions.json",
    "Functions.json",
    "Language.json",
    "Operations.json",
    "Operators.json",
    "PluralRules.json",
    "Properties.json",
    "Sections.json",
    "Structures.json",
    "Types.json",
];

/// Complete current snapshot inventory, including `Manifest.json`.
pub const ALL_FILES: [&str; 21] = [
    "Aliases.json",
    "BlockData.json",
    "ClassHierarchy.json",
    "Comparators.json",
    "Conditions.json",
    "Converters.json",
    "Differences.json",
    "Effects.json",
    "EventValues.json",
    "Events.json",
    "Expressions.json",
    "Functions.json",
    "Language.json",
    "Manifest.json",
    "Operations.json",
    "Operators.json",
    "PluralRules.json",
    "Properties.json",
    "Sections.json",
    "Structures.json",
    "Types.json",
];

/// Returns the data-file inventory required by a supported schema version.
pub fn data_files_for_schema(schema_version: u32) -> Option<&'static [&'static str]> {
    match schema_version {
        3 | 4 => Some(&LEGACY_DATA_FILES),
        5 | 6 => Some(&SCHEMA_5_6_DATA_FILES),
        7 => Some(&DATA_FILES),
        _ => None,
    }
}

/// Returns the complete file inventory required by a supported schema version.
pub fn all_files_for_schema(schema_version: u32) -> Option<&'static [&'static str]> {
    match schema_version {
        3 | 4 => Some(&LEGACY_ALL_FILES),
        5 | 6 => Some(&SCHEMA_5_6_ALL_FILES),
        7 => Some(&ALL_FILES),
        _ => None,
    }
}

#[derive(Debug, Clone)]
/// Fully verified snapshot containing its source manifest and runtime catalog.
///
/// A snapshot keeps provenance and runtime data together: [`Snapshot::manifest`]
/// identifies the exact server/plugin environment, while [`Snapshot::catalog`]
/// exposes normalized indexes suitable for parser and LSP queries.
///
/// # Examples
///
/// ~~~no_run
/// use ssg::load;
///
/// let snapshot = load("run/plugins/SkriptSyntaxGenerator")?;
/// let manifest = snapshot.manifest();
///
/// println!(
///     "Minecraft {} with {} plugins: {} syntaxes",
///     manifest.server.minecraft_version,
///     manifest.plugins.len(),
///     snapshot.catalog().syntaxes().len(),
/// );
///
/// // Catalog queries preserve the registration order captured by SSG.
/// for expression in snapshot.catalog().expressions().take(3) {
///     println!("{}", expression.common.registration_id.as_str());
/// }
/// # Ok::<(), ssg::SnapshotError>(())
/// ~~~
pub struct Snapshot {
    directory: PathBuf,
    manifest: raw::Manifest,
    catalog: Catalog,
    evidence: Option<crate::CaptureEvidence>,
}

impl Snapshot {
    /// Registration and API observations, available only with the capture reader.
    pub fn evidence(&self) -> Option<&crate::CaptureEvidence> {
        self.evidence.as_ref()
    }

    /// Directory from which the verified snapshot was read.
    pub fn directory(&self) -> &Path {
        &self.directory
    }
    /// Returns the raw manifest used to identify the server and capabilities.
    pub fn manifest(&self) -> &raw::Manifest {
        &self.manifest
    }

    /// Returns the normalized immutable syntax catalog.
    pub fn catalog(&self) -> &Catalog {
        &self.catalog
    }

    /// Consumes the snapshot and returns its normalized catalog.
    pub fn into_catalog(self) -> Catalog {
        self.catalog
    }
}

/// Loads and atomically validates one complete supported SSG snapshot directory.
///
/// Unknown JSON fields are accepted, but required files, hashes, identities,
/// resolution states, references, and syntax patterns are verified before a
/// [`Snapshot`] is returned.
///
/// Loading is all-or-nothing. A successful return means every listed file was
/// read, both manifest digests matched, cross-file references were valid, and
/// every syntax pattern was parsed with the snapshot's plural rules.
///
/// # Examples
///
/// ~~~no_run
/// use ssg::{MIN_SCHEMA_VERSION, SCHEMA_VERSION, load};
///
/// let snapshot = load("path/to/generated-snapshot")?;
/// assert!((MIN_SCHEMA_VERSION..=SCHEMA_VERSION).contains(&snapshot.manifest().schema_version));
///
/// let catalog = snapshot.catalog();
/// if let Some(string_type) = catalog.type_by_code_name("string") {
///     println!("string is represented by {}", string_type.original_class.as_str());
/// }
/// # Ok::<(), ssg::SnapshotError>(())
/// ~~~
///
/// # Errors
///
/// Returns [`SnapshotError`] with file and JSON-path context for I/O, format,
/// integrity, semantic validation, or pattern failures.
pub fn load(directory: impl AsRef<Path>) -> Result<Snapshot, SnapshotError> {
    load_impl(directory.as_ref(), false, None)
}

/// Loads a current snapshot for CoreLibrary parsing, rejecting obsolete schemas
/// and missing metadata before normalizing the verified JSON or creating a host.
/// Optional metadata remains optional; present empty collections are accepted.
pub fn load_for_parsing(directory: impl AsRef<Path>) -> Result<Snapshot, SnapshotError> {
    load_impl(directory.as_ref(), true, None)
}

pub(crate) fn load_impl(
    directory: &Path,
    for_parsing: bool,
    selection: Option<(&str, bool)>,
) -> Result<Snapshot, SnapshotError> {
    if selection.is_none() && directory.join("CURRENT").exists() {
        return Err(SnapshotError::validation(
            "CURRENT",
            "use load_capture for selected generations",
        ));
    }
    if selection.is_some() && directory.join(MANIFEST_FILE).is_symlink() {
        return Err(SnapshotError::validation(
            MANIFEST_FILE,
            "manifest link outside generation",
        ));
    }
    let manifest_text = read_file(directory, MANIFEST_FILE)?;
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Schema {
        schema_version: u32,
    }
    // A newer schema can change every other manifest field, including enums.
    let schema: Schema = parse_json(MANIFEST_FILE, &manifest_text)?;

    let minimum = if for_parsing {
        SCHEMA_VERSION
    } else {
        MIN_SCHEMA_VERSION
    };
    if selection.is_none() && !(minimum..=SCHEMA_VERSION).contains(&schema.schema_version) {
        return Err(SnapshotError::UnsupportedSchema {
            minimum,
            maximum: SCHEMA_VERSION,
            actual: schema.schema_version,
        });
    }
    let (mut manifest, monitoring) = if let Some((hash, failed)) = selection {
        use sha2::{Digest, Sha256};
        if format!("{:x}", Sha256::digest(manifest_text.as_bytes())) != hash {
            return Err(SnapshotError::validation(
                "CURRENT",
                "manifest hash mismatch",
            ));
        }
        let envelope: crate::capture::Envelope = parse_json(MANIFEST_FILE, &manifest_text)?;
        if envelope.schema_version != 8 || envelope.base.schema_version != SCHEMA_VERSION {
            return Err(SnapshotError::validation(
                "Manifest.json",
                "unsupported capture format",
            ));
        }
        (envelope.base, Some((envelope.evidence, failed)))
    } else {
        (parse_json(MANIFEST_FILE, &manifest_text)?, None)
    };
    let data_files = data_files_for_schema(manifest.schema_version)
        .expect("schema range was checked immediately above");
    let all_files = all_files_for_schema(manifest.schema_version)
        .expect("schema range was checked immediately above");
    validate::manifest(&manifest, all_files)?;

    let mut serialized = BTreeMap::new();
    for file in data_files.iter().copied() {
        if selection.is_some() && directory.join(file).is_symlink() {
            return Err(SnapshotError::validation(file, "link outside generation"));
        }
        serialized.insert(file, read_file(directory, file)?);
    }

    let actual_digest = digest::content_digest(&serialized);
    if actual_digest != manifest.content_digest {
        return Err(SnapshotError::ContentDigest {
            expected: manifest.content_digest.clone(),
            actual: actual_digest,
        });
    }

    let actual_snapshot_id = digest::snapshot_id(&manifest);
    if actual_snapshot_id != manifest.snapshot_id {
        return Err(SnapshotError::SnapshotId {
            expected: manifest.snapshot_id.clone(),
            actual: actual_snapshot_id,
        });
    }

    let observed: Option<crate::DirectTable> = selection
        .map(|_| parse(&serialized, "Converters.json"))
        .transpose()?;
    let raw_snapshot = raw::Snapshot {
        aliases: parse(&serialized, "Aliases.json")?,
        block_data: if manifest.schema_version >= 7 {
            Some(parse(&serialized, "BlockData.json")?)
        } else {
            None
        },
        classes: parse(&serialized, "ClassHierarchy.json")?,
        comparators: parse(&serialized, "Comparators.json")?,
        conditions: parse(&serialized, "Conditions.json")?,
        converters: match &observed {
            Some(table) => table.validate(manifest.capabilities.syntax_kinds.converters)?,
            None => parse(&serialized, "Converters.json")?,
        },
        differences: parse(&serialized, "Differences.json")?,
        effects: parse(&serialized, "Effects.json")?,
        event_values: parse(&serialized, "EventValues.json")?,
        events: parse(&serialized, "Events.json")?,
        expressions: parse(&serialized, "Expressions.json")?,
        functions: parse(&serialized, "Functions.json")?,
        language: if manifest.schema_version >= 5 {
            parse_language(&serialized, "Language.json")?
        } else {
            BTreeMap::new()
        },
        operations: parse(&serialized, "Operations.json")?,
        operators: parse(&serialized, "Operators.json")?,
        plural_rules: parse(&serialized, "PluralRules.json")?,
        properties: parse(&serialized, "Properties.json")?,
        sections: parse(&serialized, "Sections.json")?,
        structures: parse(&serialized, "Structures.json")?,
        types: parse(&serialized, "Types.json")?,
    };

    validate::snapshot(&manifest, &raw_snapshot)?;
    if for_parsing {
        validate::parser_metadata(&raw_snapshot)?;
    }
    let evidence = match (monitoring, observed, selection) {
        (Some((monitor, failed)), Some(table), Some((hash, _))) => {
            manifest.schema_version = 8;
            manifest.snapshot_id = hash.into();
            Some(monitor.validate(table, &raw_snapshot.plural_rules, &manifest, failed)?)
        }
        _ => None,
    };
    let rules_json = &serialized["PluralRules.json"];
    let plural_rules = if evidence.is_some() {
        syntax_pattern_parser::syntax::PluralRules::from_capture_json(rules_json)
    } else {
        syntax_pattern_parser::syntax::PluralRules::from_json(rules_json)
    }
    .map_err(|error| SnapshotError::validation("PluralRules.json", error.to_string()))?;
    let source_documents = std::iter::once((MANIFEST_FILE.to_owned(), manifest_text.into_bytes()))
        .chain(
            serialized
                .into_iter()
                .map(|(name, text)| (name.to_owned(), text.into_bytes())),
        )
        .collect::<BTreeMap<_, _>>();
    let source = CatalogSource::from_json_documents(
        "ssg",
        manifest.schema_version,
        manifest.snapshot_id.clone(),
        source_documents,
    )
    .map_err(|error| SnapshotError::validation("snapshot source", error.to_string()))?
    .with_runtime(syntaxes::CatalogRuntime {
        server_name: manifest.server.name.clone(),
        server_version: manifest.server.version.clone(),
        minecraft_version: manifest.server.minecraft_version.clone(),
        java_version: manifest.server.java_version.clone(),
        language: manifest.language.clone(),
        plugins: manifest
            .plugins
            .iter()
            .map(|plugin| syntaxes::CatalogRuntimePlugin {
                load_order: plugin.load_order,
                name: plugin.name.clone(),
                version: plugin.version.clone(),
                main: plugin.main.clone(),
                enabled: plugin.enabled,
            })
            .collect(),
        capabilities: syntaxes::CatalogRuntimeCapabilities {
            syntax_api: manifest.capabilities.syntax_api.as_str().to_owned(),
            event_value_api: manifest.capabilities.event_value_api.as_str().to_owned(),
            syntax_kinds: syntaxes::CatalogSyntaxKindCapabilities {
                conditions: manifest.capabilities.syntax_kinds.conditions,
                effects: manifest.capabilities.syntax_kinds.effects,
                events: manifest.capabilities.syntax_kinds.events,
                expressions: manifest.capabilities.syntax_kinds.expressions,
                types: manifest.capabilities.syntax_kinds.types,
                functions: manifest.capabilities.syntax_kinds.functions,
                sections: manifest.capabilities.syntax_kinds.sections,
                structures: manifest.capabilities.syntax_kinds.structures,
                properties: manifest.capabilities.syntax_kinds.properties,
                arithmetic: manifest.capabilities.syntax_kinds.arithmetic,
                converters: manifest.capabilities.syntax_kinds.converters,
                comparators: manifest.capabilities.syntax_kinds.comparators,
                event_values: manifest.capabilities.syntax_kinds.event_values,
            },
            aliases: syntaxes::CatalogAliasCapabilities {
                supported: manifest.capabilities.aliases.supported,
                collected: manifest.capabilities.aliases.collected,
            },
        },
    });
    // Both views were built from the same validated `serialized` document set above.
    let conversion_known = evidence
        .as_ref()
        .map_or(!raw_snapshot.converters.is_empty(), |e| {
            e.converters.state == "complete"
        });
    let mut catalog = convert::catalog(raw_snapshot, plural_rules)?.with_unchecked_source(source);
    if let Some(rows) = evidence.as_ref().and_then(|e| e.converters.rows.as_ref()) {
        for row in rows {
            if catalog.class(&row.from).is_none() || catalog.class(&row.to).is_none() {
                return Err(SnapshotError::validation(
                    "Converters.json",
                    "missing endpoint",
                ));
            }
        }
    }
    if !conversion_known {
        catalog = catalog.with_incomplete_conversions();
    }

    Ok(Snapshot {
        directory: directory.to_owned(),
        manifest,
        catalog,
        evidence,
    })
}

fn parse_language(
    serialized: &BTreeMap<&'static str, String>,
    file: &'static str,
) -> Result<BTreeMap<String, String>, SnapshotError> {
    let value: serde_json::Value = parse_json(file, &serialized[file])?;
    let Some(object) = value.as_object() else {
        return Err(SnapshotError::validation(
            file,
            "language root must be an object",
        ));
    };

    object
        .iter()
        .map(|(key, value)| {
            let Some(value) = value.as_str() else {
                return Err(SnapshotError::validation(
                    format!("{file}.{key}"),
                    "language values must be strings",
                ));
            };
            Ok((key.clone(), value.to_owned()))
        })
        .collect()
}

fn parse<T: DeserializeOwned>(
    serialized: &BTreeMap<&'static str, String>,
    file: &'static str,
) -> Result<T, SnapshotError> {
    parse_json(file, &serialized[file])
}

fn parse_json<T: DeserializeOwned>(file: &'static str, text: &str) -> Result<T, SnapshotError> {
    let mut deserializer = serde_json::Deserializer::from_str(text);
    let value = serde_path_to_error::deserialize(&mut deserializer).map_err(|error| {
        SnapshotError::Json {
            file,
            path: error.path().to_string(),
            source: error.into_inner(),
        }
    })?;
    deserializer.end().map_err(|source| SnapshotError::Json {
        file,
        path: String::new(),
        source,
    })?;
    Ok(value)
}

pub(crate) fn read_file(directory: &Path, file: &'static str) -> Result<String, SnapshotError> {
    let path: PathBuf = directory.join(file);
    fs::read_to_string(&path).map_err(|source| {
        if source.kind() == std::io::ErrorKind::NotFound {
            SnapshotError::MissingFile { file }
        } else {
            SnapshotError::Io { path, source }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_nested_paths_for_data_file_json_errors() {
        let error = parse_json::<Vec<raw::Function>>(
            "Functions.json",
            r#"[{"registrationOrder":"not-a-number"}]"#,
        )
        .unwrap_err();

        match error {
            SnapshotError::Json { file, path, .. } => {
                assert_eq!(file, "Functions.json");
                assert_eq!(path, "[0].registrationOrder");
            }
            other => panic!("expected JSON error, found {other:?}"),
        }
    }

    #[test]
    fn ignores_unknown_data_file_fields_for_forward_compatibility() {
        let addon = parse_json::<raw::Addon>(
            "Types.json",
            r#"{
                "name":"TestAddon",
                "version":"1.0.0",
                "futureField":{"enabled":true}
            }"#,
        )
        .unwrap();

        assert_eq!(addon.name, "TestAddon");
        assert_eq!(addon.version, "1.0.0");
    }
}
