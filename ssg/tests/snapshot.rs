use sha2::{Digest, Sha256};
use ssg::{SnapshotError, load};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use syntaxes::{ResolutionState, Syntax};

fn modern_fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../syntax-pattern-parser/tests/data/corpus/multi-addon-2.15.4")
}

fn legacy_fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/legacy-2.6.4-mc-1.12.2")
}

fn current_parser_fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../utilities/skript-repl/tests/data/current-multi-addon-2.15.4")
}

fn current_parser_copy() -> tempfile::TempDir {
    let directory = tempfile::tempdir().unwrap();
    for file in ssg::ALL_FILES {
        fs::copy(
            current_parser_fixture().join(file),
            directory.path().join(file),
        )
        .unwrap();
    }
    directory
}

fn selected_capture(rows: serde_json::Value) -> tempfile::TempDir {
    capture_with_edits(rows, "complete", |_, _| {})
}

fn capture_with_edits(
    mut rows: serde_json::Value,
    coverage: &str,
    edit: impl FnOnce(&mut serde_json::Value, &mut serde_json::Value),
) -> tempfile::TempDir {
    use serde_json::{Value, json};
    let root = tempfile::tempdir().unwrap();
    let id = "00000000-0000-4000-8000-000000000001";
    let dir = root.path().join(id);
    fs::create_dir(&dir).unwrap();
    for file in ssg::ALL_FILES {
        fs::copy(current_parser_fixture().join(file), dir.join(file)).unwrap();
    }
    rows["scope"] = json!("direct");
    rows["method"] = json!("org.skriptlang.skript.lang.converter.Converters.getConverterInfos");
    rows["chains"] = json!([]);
    fs::write(dir.join("Converters.json"), rows.to_string()).unwrap();
    let read =
        |file| -> Value { serde_json::from_slice(&fs::read(dir.join(file)).unwrap()).unwrap() };
    let mut plurals = read("PluralRules.json");
    let mut base = read("Manifest.json");
    edit(
        &mut plurals["rules"],
        &mut base["capabilities"]["syntaxKinds"],
    );
    fs::write(dir.join("Manifest.json"), base.to_string()).unwrap();
    fs::write(dir.join("PluralRules.json"), plurals.to_string()).unwrap();
    refresh_manifest(&dir);
    let first = &plurals["rules"][0];
    let manifest = json!({
        "schemaVersion": 8, "base": read("Manifest.json"),
        "evidence": {
            "converterCoverage":"pending", "converterHistory":[],
            "pluralCoverage":coverage, "pluralHistory":[{
                "singular":first["singular"], "plural":first["plural"],
                "registrationOrder":0, "addon":first["addon"]
            }]
        }
    })
    .to_string();
    let hash = hex_digest(Sha256::digest(manifest.as_bytes()));
    fs::write(dir.join("Manifest.json"), manifest).unwrap();
    fs::write(root.path().join(".writer"), []).unwrap();
    fs::write(root.path().join("CURRENT"), format!("{id} {hash}")).unwrap();
    root
}

#[test]
fn whole_word_registration_is_distinct_from_an_identically_spelled_suffix() {
    use serde_json::json;
    let empty = json!({"state":"complete","rows":[],"missing":[]});
    let root = capture_with_edits(empty, "partial", |rules, _| {
        for row in &mut rules.as_array_mut().unwrap()[1..] {
            row["origin"] = json!("unknown");
            row["addon"] = json!({"name":"unknown","version":"unknown"});
        }
        rules[0]["singular"] = rules[1]["singular"].clone();
        rules[0]["plural"] = rules[1]["plural"].clone();
        assert_eq!(rules[0]["completeWord"], true);
        assert_eq!(rules[1]["completeWord"], false);
    });
    let snapshot = ssg::load_capture(root.path()).unwrap();
    let rules = snapshot.catalog().plural_rules().rules();
    assert_eq!(
        snapshot.evidence().unwrap().unknown_origins,
        rules.len() - 1
    );
}

#[test]
fn only_a_successful_empty_read_proves_absence() {
    use serde_json::json;
    let empty = selected_capture(json!({"state":"complete","rows":[],"missing":[]}));
    let known = ssg::load_capture(empty.path()).unwrap();
    assert!(known.catalog().conversion_known());
    assert!(known.catalog().converters().is_empty());
    assert!(ssg::load(empty.path()).is_err());
    assert!(ssg::load_for_parsing(known.directory()).is_err());
    let failure = selected_capture(json!({"state":"failed","reason":"read-error","missing":[]}));
    let failed = ssg::load_capture(failure.path()).unwrap();
    assert!(!failed.catalog().conversion_known());
    assert!(failed.evidence().unwrap().converters.rows.is_none());
    assert_ne!(known.manifest().snapshot_id, failed.manifest().snapshot_id);
    let legacy = current_parser_copy();
    fs::write(legacy.path().join("Converters.json"), "[]").unwrap();
    refresh_manifest(legacy.path());
    let old = ssg::load_for_parsing(legacy.path()).unwrap();
    assert!(!old.catalog().conversion_known());
    assert!(old.evidence().is_none());
}

#[test]
fn gaps_retain_observations_without_claiming_dispatch_order() {
    use serde_json::json;
    let mut table = json!({"state":"partial","reason":"row-unreadable","missing":[0],
        "rows":[{"apiIndex":1,"from":"java.lang.String","to":"java.lang.Integer",
                 "flags":0,"implementation":"Example"}]});
    let root = selected_capture(table.clone());
    let partial = ssg::load_capture(root.path()).unwrap();
    assert!(!partial.catalog().conversion_known());
    assert!(partial.catalog().converters().is_empty());
    let observed = &partial.evidence().unwrap().converters;
    assert_eq!(observed.rows.as_ref().unwrap()[0].flags, Some(0));
    assert_eq!(observed.missing, vec![0]);
    let unsupported = capture_with_edits(table.clone(), "complete", |_, kinds| {
        kinds["converters"] = json!(false);
    });
    let error = ssg::load_capture(unsupported.path()).err().unwrap();
    assert!(
        matches!(error, SnapshotError::Validation { ref path, .. } if path == "Converters.json")
    );
    table["missing"] = json!([1]);
    assert!(ssg::load_capture(selected_capture(table).path()).is_err());
    fs::copy(root.path().join("CURRENT"), root.path().join("FAILED")).unwrap();
    let kept = ssg::load_capture(root.path()).unwrap();
    assert_eq!(kept.manifest().snapshot_id, partial.manifest().snapshot_id);
    assert!(kept.evidence().unwrap().update_failed);
    fs::write(kept.directory().join("Converters.json"), "[]").unwrap();
    assert!(ssg::load_capture(root.path()).is_err());
    assert_eq!(observed.missing.len(), 1);
}

fn edit_current_types(directory: &Path, edit: impl FnOnce(&mut serde_json::Value)) {
    let path = directory.join("Types.json");
    let mut types =
        serde_json::from_str::<serde_json::Value>(&fs::read_to_string(&path).unwrap()).unwrap();
    edit(&mut types);
    fs::write(path, serde_json::to_vec(&types).unwrap()).unwrap();
    refresh_manifest(directory);
}

fn entity_data(types: &mut serde_json::Value) -> &mut serde_json::Value {
    types
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|value| value["originalClass"] == "ch.njol.skript.entity.EntityData")
        .unwrap()
}

#[test]
fn parser_contract_accepts_the_complete_current_export() {
    let snapshot = ssg::load_for_parsing(current_parser_fixture()).unwrap();
    assert_eq!(snapshot.manifest().schema_version, 7);
    assert_eq!(snapshot.manifest().plugins.len(), 9);
    assert!(
        snapshot
            .catalog()
            .type_by_code_name("entitydata")
            .unwrap()
            .type_literals
            .iter()
            .any(|literal| literal.text == "player")
    );
}

#[test]
fn parser_contract_rejects_old_and_future_schemas_before_reading_data() {
    for schema in [3, 4, 5, 6, 8] {
        let directory = tempfile::tempdir().unwrap();
        let manifest = serde_json::json!({"schemaVersion": schema, "capabilities": {"syntaxApi": "future-api"}});
        fs::write(
            directory.path().join("Manifest.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
        let error = ssg::load_for_parsing(directory.path()).unwrap_err();
        assert!(
            matches!(error, SnapshotError::UnsupportedSchema { minimum: 7, maximum: 7, actual } if actual == schema)
        );
        assert!(error.to_string().contains("SkriptSyntaxGenerator"));
    }
}

#[test]
fn parser_contract_rejects_absent_or_null_entity_data_sources() {
    for (field, null) in [
        ("typeLiterals", false),
        ("typeLiterals", true),
        ("registeredParserPatterns", false),
        ("registeredParserPatterns", true),
    ] {
        let directory = current_parser_copy();
        edit_current_types(directory.path(), |types| {
            let entity = entity_data(types).as_object_mut().unwrap();
            if null {
                entity.insert(field.to_owned(), serde_json::Value::Null);
            } else {
                entity.remove(field);
            }
        });
        load(directory.path()).expect("the archive reader may inspect incomplete metadata");
        let error = ssg::load_for_parsing(directory.path()).unwrap_err();
        assert!(
            matches!(&error, SnapshotError::ParserMetadata { path, .. } if path.ends_with(field))
        );
        assert!(
            error
                .to_string()
                .contains("Regenerate the complete snapshot")
        );
    }
}

#[test]
fn parser_contract_accepts_present_empty_collections_and_absent_unused_supplier_data() {
    for supplier in [true, false] {
        let directory = current_parser_copy();
        edit_current_types(directory.path(), |types| {
            let entity = entity_data(types).as_object_mut().unwrap();
            entity.insert("hasSupplier".into(), supplier.into());
            // Empty is an explicit collection result, not unavailable metadata.
            if supplier {
                entity.insert("typeLiterals".into(), serde_json::json!([]));
            } else {
                entity.remove("typeLiterals");
                entity.remove("literalValues");
            }
            entity.insert("registeredParserPatterns".into(), serde_json::json!([]));
        });
        ssg::load_for_parsing(directory.path()).unwrap();
    }
}

#[test]
fn parser_contract_rejects_missing_parser_and_entity_literal_classes() {
    for missing in ["parserClass", "representedClass"] {
        let directory = current_parser_copy();
        edit_current_types(directory.path(), |types| {
            let entity = entity_data(types);
            if missing == "parserClass" {
                entity.as_object_mut().unwrap().remove(missing);
            } else {
                entity["typeLiterals"][0]
                    .as_object_mut()
                    .unwrap()
                    .remove(missing);
            }
        });
        let error = ssg::load_for_parsing(directory.path()).unwrap_err();
        assert!(
            matches!(error, SnapshotError::ParserMetadata { path, .. } if path.ends_with(missing))
        );
    }
}

#[test]
fn parser_contract_rejects_blank_or_uncollected_required_classes() {
    for field in ["parserClass", "representedClass"] {
        for class in ["", "  ", "missing.UncollectedClass"] {
            let directory = current_parser_copy();
            edit_current_types(directory.path(), |types| {
                let entity = entity_data(types);
                if field == "parserClass" {
                    entity[field] = class.into();
                } else {
                    entity["typeLiterals"][0][field] = class.into();
                }
            });
            assert!(
                matches!(ssg::load_for_parsing(directory.path()), Err(SnapshotError::ParserMetadata { path, .. }) if path.ends_with(field))
            );
        }
    }
}

#[test]
fn parser_contract_rejects_invalid_registered_and_literal_value_classes() {
    for (collection, field) in [
        ("registeredParserPatterns", "dataClass"),
        ("registeredParserPatterns", "representedClass"),
        ("typeLiterals", "valueClass"),
    ] {
        for class in ["", "  ", "missing.UncollectedClass"] {
            let directory = current_parser_copy();
            edit_current_types(directory.path(), |types| {
                entity_data(types)[collection][0][field] = class.into();
            });
            assert!(
                matches!(ssg::load_for_parsing(directory.path()), Err(SnapshotError::ParserMetadata { path, .. }) if path.ends_with(field))
            );
        }
    }
}

#[test]
fn optional_cardinality_source_metadata_reaches_the_public_catalog() {
    let snapshot = load(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../parser-wasm/tests/data/type-parser-versions/skript-2.16.2-java25"),
    )
    .expect("complete paired cardinality snapshot must load");
    for class in [
        "ch.njol.skript.expressions.ExprWorld",
        "ch.njol.skript.expressions.ExprYawPitch",
    ] {
        let expression = snapshot
            .catalog()
            .expressions()
            .find(|expression| expression.common.element_class.as_str() == class)
            .unwrap();
        assert_eq!(
            expression.return_type_multiplicity,
            Some(syntaxes::Multiplicity::Both)
        );
        let source = expression.return_type_multiplicity_source.as_ref().unwrap();
        assert_eq!(source.expression_index, 0);
        assert!(source.requires_explicit_input && source.requires_parsed_input);
        assert_eq!(
            source.is_single_method_declaring_class,
            "ch.njol.skript.expressions.base.PropertyExpression"
        );
        assert_eq!(source.init_method_declaring_class, class);
    }
    let lore = snapshot
        .catalog()
        .expressions()
        .find(|expression| {
            expression.common.element_class.as_str()
                == "org.skriptlang.skript.bukkit.item.elements.ExprLore"
        })
        .unwrap();
    assert!(lore.return_type_multiplicity_source.is_none());
    let historical = load(modern_fixture()).unwrap();
    assert!(
        historical
            .catalog()
            .expressions()
            .all(|expression| expression.return_type_multiplicity_source.is_none())
    );
}

#[test]
fn loads_and_indexes_modern_multi_addon_snapshot() {
    let snapshot = load(modern_fixture()).expect("modern schema 3 fixture must load");
    let manifest = snapshot.manifest();
    let catalog = snapshot.catalog();

    assert_eq!(manifest.schema_version, 3);
    assert_eq!(manifest.server.minecraft_version, "1.21.11");
    assert_eq!(manifest.plugins.len(), 9);
    assert!(manifest.capabilities.syntax_kinds.structures);
    assert!(manifest.capabilities.aliases.collected);

    assert_eq!(catalog.events().count(), 316);
    assert_eq!(catalog.conditions().count(), 297);
    assert_eq!(catalog.effects().count(), 285);
    assert_eq!(catalog.expressions().count(), 1043);
    assert_eq!(catalog.types().count(), 257);
    assert_eq!(catalog.functions().count(), 63);
    assert_eq!(catalog.sections().count(), 86);
    assert_eq!(catalog.structures().count(), 22);
    assert_eq!(catalog.syntaxes().len(), 2369);

    assert!(matches!(catalog.syntaxes().first(), Some(Syntax::Event(_))));
    assert!(matches!(
        catalog.syntaxes().get(316),
        Some(Syntax::Condition(_))
    ));

    let player = catalog
        .type_by_code_name("player")
        .expect("player type must be indexed");
    assert_eq!(player.original_class.as_str(), "org.bukkit.entity.Player");
    assert!(catalog.is_type_assignable("player", "entity"));
    assert!(catalog.is_class_assignable("org.bukkit.entity.Player", "org.bukkit.entity.Entity"));

    let uuid = catalog.functions_named("uuid");
    assert_eq!(uuid.len(), 1);
    assert_eq!(uuid[0].name, "uuid");
    assert_eq!(uuid[0].parameters.len(), 1);

    assert!(
        catalog
            .converters_from("java.lang.Number")
            .iter()
            .any(|converter| converter.to.as_str() == "java.lang.Integer")
    );
    assert!(
        catalog
            .event_values_for("org.bukkit.event.player.PlayerJoinEvent")
            .iter()
            .any(|value| value.value_class.as_str() == "org.bukkit.entity.Player")
    );
    assert!(catalog.alias("stone").is_some());

    let material = catalog
        .type_by_code_name("material")
        .expect("material type must be indexed");
    assert!(material.usage.is_empty());
    assert!(material.enum_values.iter().any(|value| value == "stone"));
    assert!(!material.has_parser);
    assert!(
        catalog
            .type_literals("stone")
            .all(|value| value.code_name.as_str() != "material")
    );

    let first_plural_rule = &catalog.plural_rules().rules()[0];
    assert_eq!(first_plural_rule.addon().name(), "SkriptDummyAddon");
}

#[test]
fn loads_schema_four_fixture_without_language_file() {
    let directory = materialize_snapshot(4, None);
    let snapshot = load(directory.path()).expect("schema 4 fixture must load");

    assert_eq!(snapshot.manifest().schema_version, 4);
    assert!(snapshot.catalog().language_entries().next().is_none());

    let source = snapshot
        .catalog()
        .source()
        .expect("SSG-loaded catalogs must retain their source view");
    assert_eq!(
        source.document_names().collect::<Vec<_>>(),
        ssg::LEGACY_ALL_FILES.to_vec()
    );
    assert_eq!(source.document("Language.json"), None);
}

#[test]
fn schema_five_loads_language_and_exposes_its_inventory() {
    let language = serde_json::json!({
        "message.empty": "",
        "message.send": "Send",
        "message.teleport": "Teleport"
    });
    let directory = materialize_snapshot(5, Some(language));
    let snapshot = load(directory.path()).expect("schema 5 fixture must load");

    assert_eq!(ssg::SCHEMA_5_6_DATA_FILES.len(), 19);
    assert_eq!(ssg::SCHEMA_5_6_ALL_FILES.len(), 20);
    assert_eq!(ssg::data_files_for_schema(3).unwrap().len(), 18);
    assert_eq!(ssg::all_files_for_schema(4).unwrap().len(), 19);
    assert_eq!(
        ssg::data_files_for_schema(5).unwrap(),
        ssg::SCHEMA_5_6_DATA_FILES
    );
    assert_eq!(
        ssg::all_files_for_schema(5).unwrap(),
        ssg::SCHEMA_5_6_ALL_FILES
    );
    assert_eq!(
        ssg::data_files_for_schema(6).unwrap(),
        ssg::SCHEMA_5_6_DATA_FILES
    );
    assert_eq!(
        ssg::all_files_for_schema(6).unwrap(),
        ssg::SCHEMA_5_6_ALL_FILES
    );

    let expected_files = ssg::SCHEMA_5_6_ALL_FILES
        .iter()
        .map(|file| (*file).to_owned())
        .collect::<Vec<_>>();
    assert_eq!(snapshot.manifest().files, expected_files);

    let catalog = snapshot.catalog();
    assert_eq!(catalog.language_value("message.send"), Some("Send"));
    assert_eq!(catalog.language_value("message.empty"), Some(""));
    assert_eq!(catalog.language_value("missing.key"), None);
    assert_eq!(
        catalog.language_entries().collect::<Vec<_>>(),
        vec![
            ("message.empty", ""),
            ("message.send", "Send"),
            ("message.teleport", "Teleport")
        ]
    );

    let language_bytes = fs::read(directory.path().join("Language.json")).unwrap();
    let source = catalog
        .source()
        .expect("SSG-loaded catalogs must retain their source view");
    assert_eq!(
        source.document_names().collect::<Vec<_>>(),
        ssg::SCHEMA_5_6_ALL_FILES.to_vec()
    );
    assert_eq!(
        source.document("Language.json"),
        Some(language_bytes.as_slice())
    );
}

#[test]
fn schema_six_loads_structured_default_expression_metadata() {
    let directory = materialize_snapshot(6, Some(serde_json::json!({})));
    let snapshot = load(directory.path()).expect("schema 6 fixture must load");
    let descriptor = snapshot
        .catalog()
        .types()
        .find_map(|value| value.default_expression.as_ref())
        .expect("fixture must include a default Expression");

    assert!(!descriptor.implementation_class.as_str().is_empty());
    assert!(descriptor.literal.is_some());
    assert!(descriptor.return_type.is_some());
    assert!(descriptor.single.is_some());
}

#[test]
fn schema_seven_loads_block_data_and_retains_source() {
    let directory = materialize_snapshot(7, None);
    let snapshot = load(directory.path()).expect("schema 7 fixture must load");

    assert_eq!(ssg::DATA_FILES.len(), 20);
    assert_eq!(ssg::ALL_FILES.len(), 21);
    assert_eq!(ssg::data_files_for_schema(7).unwrap(), ssg::DATA_FILES);
    assert_eq!(ssg::all_files_for_schema(7).unwrap(), ssg::ALL_FILES);
    assert_eq!(
        snapshot.manifest().files,
        ssg::ALL_FILES
            .iter()
            .map(|file| (*file).to_owned())
            .collect::<Vec<_>>()
    );

    let block_data: ssg::raw::BlockData =
        serde_json::from_slice(&fs::read(directory.path().join("BlockData.json")).unwrap())
            .unwrap();
    assert_eq!(block_data.state, ssg::raw::BlockDataState::Collected);
    assert!(block_data.complete);
    assert_eq!(
        block_data.registry_provider.as_deref(),
        Some("Paper registry")
    );
    assert_eq!(
        block_data.blocks["minecraft:oak_log"].properties["axis"],
        ["x", "y", "z"]
    );

    let source = snapshot
        .catalog()
        .source()
        .expect("SSG-loaded catalogs must retain their source view");
    assert_eq!(
        source.document_names().collect::<Vec<_>>(),
        ssg::ALL_FILES.to_vec()
    );
    let block_data_bytes = fs::read(directory.path().join("BlockData.json")).unwrap();
    assert_eq!(
        source.document("BlockData.json"),
        Some(block_data_bytes.as_slice())
    );
}

#[test]
fn schema_seven_rejects_a_non_object_block_data_root() {
    let directory = materialize_snapshot(7, None);
    fs::write(
        directory.path().join("BlockData.json"),
        serde_json::to_vec(&serde_json::json!([])).unwrap(),
    )
    .unwrap();
    refresh_manifest(directory.path());

    assert!(matches!(
        load(directory.path()).unwrap_err(),
        SnapshotError::Json {
            file: "BlockData.json",
            ..
        }
    ));
}

#[test]
fn schema_seven_validates_block_data_root_contents() {
    let directory = materialize_snapshot(7, None);
    let path = directory.path().join("BlockData.json");
    let mut block_data: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    block_data["registryProvider"] = serde_json::Value::String("  ".to_owned());
    fs::write(&path, serde_json::to_vec(&block_data).unwrap()).unwrap();
    refresh_manifest(directory.path());

    assert!(matches!(
        load(directory.path()).unwrap_err(),
        SnapshotError::Validation { path, message }
            if path == "BlockData.json.registryProvider" && message == "value must not be blank"
    ));
}

#[test]
fn schema_seven_rejects_blocks_for_an_unsupported_runtime() {
    let directory = materialize_snapshot(7, None);
    let path = directory.path().join("BlockData.json");
    let mut block_data: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    block_data["state"] = serde_json::Value::String("unsupported".to_owned());
    block_data["complete"] = serde_json::Value::Bool(false);
    fs::write(&path, serde_json::to_vec(&block_data).unwrap()).unwrap();
    refresh_manifest(directory.path());

    assert!(matches!(
        load(directory.path()).unwrap_err(),
        SnapshotError::Validation { path, message }
            if path == "BlockData.json.blocks"
                && message == "unsupported or unresolved BlockData must not contain blocks"
    ));
}

#[test]
fn schema_seven_rejects_a_blank_default_block_state() {
    let directory = materialize_snapshot(7, None);
    let path = directory.path().join("BlockData.json");
    let mut block_data: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    block_data["blocks"]["minecraft:stone"]["defaultState"] =
        serde_json::Value::String(" ".to_owned());
    fs::write(&path, serde_json::to_vec(&block_data).unwrap()).unwrap();
    refresh_manifest(directory.path());

    assert!(matches!(
        load(directory.path()).unwrap_err(),
        SnapshotError::Validation { path, message }
            if path == "BlockData.json.blocks.minecraft:stone.defaultState"
                && message == "value must not be blank"
    ));
}

#[test]
fn schema_five_requires_language_file() {
    let directory = materialize_snapshot(5, None);
    fs::remove_file(directory.path().join("Language.json")).unwrap();

    assert!(matches!(
        load(directory.path()).unwrap_err(),
        SnapshotError::MissingFile {
            file: "Language.json"
        }
    ));
}

#[test]
fn schema_five_requires_language_object_with_string_values() {
    let non_object = materialize_snapshot(5, Some(serde_json::json!([])));
    assert!(matches!(
        load(non_object.path()).unwrap_err(),
        SnapshotError::Validation { path, message }
            if path == "Language.json" && message == "language root must be an object"
    ));

    let non_string = materialize_snapshot(5, Some(serde_json::json!({"message.send": true})));
    assert!(matches!(
        load(non_string.path()).unwrap_err(),
        SnapshotError::Validation { path, message }
            if path == "Language.json.message.send" && message == "language values must be strings"
    ));
}

#[test]
fn loads_legacy_264_on_minecraft_1122() {
    let snapshot = load(legacy_fixture()).expect("legacy schema 3 fixture must load");
    let manifest = snapshot.manifest();
    let catalog = snapshot.catalog();

    assert_eq!(manifest.server.minecraft_version, "1.12.2");
    assert_eq!(manifest.plugins[1].version, "2.6.4");
    assert_eq!(
        manifest.capabilities.syntax_api,
        ssg::raw::SyntaxApi::LegacyStatic
    );
    assert_eq!(
        manifest.capabilities.event_value_api,
        ssg::raw::EventValueApi::Legacy
    );
    assert!(!manifest.capabilities.syntax_kinds.structures);
    assert!(!manifest.capabilities.syntax_kinds.properties);
    assert!(!manifest.capabilities.syntax_kinds.arithmetic);

    let capabilities = &catalog
        .source()
        .expect("SSG catalog must retain its source")
        .runtime
        .as_ref()
        .expect("SSG catalog must retain runtime metadata")
        .capabilities;
    assert_eq!(capabilities.syntax_api, "legacy-static");
    assert!(!capabilities.syntax_kinds.structures);
    assert!(capabilities.aliases.supported);
    assert!(capabilities.aliases.collected);

    assert_eq!(catalog.events().count(), 125);
    assert_eq!(catalog.conditions().count(), 66);
    assert_eq!(catalog.effects().count(), 73);
    assert_eq!(catalog.expressions().count(), 260);
    assert_eq!(catalog.types().count(), 65);
    assert_eq!(catalog.functions().count(), 29);
    assert_eq!(catalog.sections().count(), 5);
    assert_eq!(catalog.structures().count(), 0);
    assert!(catalog.properties().is_empty());
    assert!(catalog.operators().is_empty());
    assert!(catalog.operations().is_empty());
    assert!(catalog.differences().is_empty());
    assert!(catalog.alias("stone").is_some());
    assert!(catalog.expressions().all(|expression| {
        expression.return_type_multiplicity_state == ResolutionState::Unresolved
            && expression.accepted_changers_state == ResolutionState::Unresolved
    }));
}

#[test]
fn into_catalog_exposes_the_complete_source_view() {
    let snapshot = load(modern_fixture()).expect("modern schema 3 fixture must load");
    let expected_snapshot_id = snapshot.manifest().snapshot_id.clone();
    let catalog = snapshot.into_catalog();
    let source = catalog
        .source()
        .expect("SSG-loaded catalogs must retain their source view");

    assert_eq!(source.format, "ssg");
    assert_eq!(source.schema_version, 3);
    assert_eq!(source.snapshot_id, expected_snapshot_id);
    let capabilities = &source
        .runtime
        .as_ref()
        .expect("SSG catalog must retain runtime metadata")
        .capabilities;
    assert_eq!(capabilities.syntax_api, "registry");
    assert!(capabilities.syntax_kinds.structures);
    assert!(capabilities.aliases.supported);
    assert!(capabilities.aliases.collected);
    assert_eq!(
        source.document_names().collect::<Vec<_>>(),
        ssg::LEGACY_ALL_FILES.to_vec()
    );

    let manifest = fs::read(modern_fixture().join("Manifest.json")).unwrap();
    let effects = fs::read(modern_fixture().join("Effects.json")).unwrap();
    assert_eq!(source.document("Manifest.json"), Some(manifest.as_slice()));
    assert_eq!(source.document("Effects.json"), Some(effects.as_slice()));

    let effect = catalog
        .syntaxes()
        .iter()
        .find(|syntax| matches!(syntax, Syntax::Effect(_)))
        .expect("modern fixture must contain an effect");
    let registration_id = effect.registration_id().as_str().to_owned();
    let definition_id = effect.definition_id().as_str().to_owned();
    assert!(
        source
            .records_by_registration_id(&registration_id)
            .iter()
            .any(|record| record.document == "Effects.json")
    );
    assert!(
        source
            .records_by_definition_id(&definition_id)
            .iter()
            .any(|record| record.document == "Effects.json")
    );
}

#[test]
fn rejects_unsupported_schema_before_reading_data_files() {
    let directory = tempfile::tempdir().unwrap();
    let mut manifest: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(modern_fixture().join("Manifest.json")).unwrap())
            .unwrap();
    manifest["schemaVersion"] = 8.into();
    fs::write(
        directory.path().join("Manifest.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();

    let error = load(directory.path()).unwrap_err();
    assert!(matches!(
        error,
        SnapshotError::UnsupportedSchema {
            minimum: 3,
            maximum: 7,
            actual: 8
        }
    ));
}

#[test]
fn reports_manifest_json_paths() {
    let directory = tempfile::tempdir().unwrap();
    let mut manifest: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(modern_fixture().join("Manifest.json")).unwrap())
            .unwrap();
    manifest["server"].as_object_mut().unwrap().remove("name");
    fs::write(
        directory.path().join("Manifest.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();

    let error = load(directory.path()).unwrap_err();
    match error {
        SnapshotError::Json { file, path, .. } => {
            assert_eq!(file, "Manifest.json");
            assert!(path.contains("server"), "unexpected JSON path: {path}");
        }
        other => panic!("expected JSON error, found {other:?}"),
    }
}

#[test]
fn rejects_missing_and_tampered_files() {
    let missing = tempfile::tempdir().unwrap();
    fs::copy(
        modern_fixture().join("Manifest.json"),
        missing.path().join("Manifest.json"),
    )
    .unwrap();
    assert!(matches!(
        load(missing.path()).unwrap_err(),
        SnapshotError::MissingFile {
            file: "Aliases.json"
        }
    ));

    let tampered = tempfile::tempdir().unwrap();
    copy_snapshot(&modern_fixture(), tampered.path());
    let types = tampered.path().join("Types.json");
    let mut text = fs::read_to_string(&types).unwrap();
    text.push(' ');
    fs::write(types, text).unwrap();
    assert!(matches!(
        load(tampered.path()).unwrap_err(),
        SnapshotError::ContentDigest { .. }
    ));
}

#[test]
fn ignores_unknown_manifest_fields() {
    let directory = tempfile::tempdir().unwrap();
    copy_snapshot(&modern_fixture(), directory.path());
    let manifest_path = directory.path().join("Manifest.json");
    let mut manifest: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&manifest_path).unwrap()).unwrap();
    manifest.as_object_mut().unwrap().insert(
        "futureField".to_owned(),
        serde_json::json!({ "value": true }),
    );
    fs::write(manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();

    load(directory.path()).expect("unknown fields must not break schema 3 readers");
}

fn copy_snapshot(source: &Path, target: &Path) {
    for file in ssg::LEGACY_ALL_FILES {
        fs::copy(source.join(file), target.join(file)).unwrap();
    }
}

fn materialize_snapshot(
    schema_version: u32,
    language: Option<serde_json::Value>,
) -> tempfile::TempDir {
    assert!((4..=7).contains(&schema_version));

    let directory = tempfile::tempdir().unwrap();
    copy_snapshot(&modern_fixture(), directory.path());

    if schema_version >= 4 {
        let path = directory.path().join("Expressions.json");
        let mut expressions: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        for expression in expressions.as_array_mut().unwrap() {
            let has_return_type = expression
                .get("returnType")
                .is_some_and(|value| !value.is_null());
            expression["returnTypeState"] = serde_json::json!(if has_return_type {
                "static"
            } else {
                "unresolved"
            });

            let has_possible_return_types = expression
                .get("possibleReturnTypes")
                .and_then(serde_json::Value::as_array)
                .is_some_and(|values| !values.is_empty());
            expression["possibleReturnTypesState"] =
                serde_json::json!(if has_possible_return_types {
                    "partial"
                } else {
                    "unresolved"
                });
        }
        fs::write(&path, serde_json::to_vec(&expressions).unwrap()).unwrap();
    }

    if schema_version >= 5 {
        let path = directory.path().join("ClassHierarchy.json");
        let mut classes: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        for class in classes.as_array_mut().unwrap() {
            class["methods"] = serde_json::json!([]);
        }
        fs::write(&path, serde_json::to_vec(&classes).unwrap()).unwrap();

        let language = language.unwrap_or_else(|| serde_json::json!({}));
        fs::write(
            directory.path().join("Language.json"),
            serde_json::to_vec(&language).unwrap(),
        )
        .unwrap();
    }

    if schema_version >= 6 {
        let path = directory.path().join("Types.json");
        let mut types: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        for value in types.as_array_mut().unwrap() {
            let return_type = value["originalClass"].clone();
            let Some(implementation_class) = value
                .as_object_mut()
                .and_then(|object| object.remove("defaultExpressionClass"))
            else {
                continue;
            };
            let literal = implementation_class
                .as_str()
                .is_some_and(|class| class == "ch.njol.skript.lang.util.SimpleLiteral");
            value["defaultExpression"] = serde_json::json!({
                "implementationClass": implementation_class,
                "literal": literal,
                "returnType": return_type,
                "single": true
            });
        }
        fs::write(&path, serde_json::to_vec(&types).unwrap()).unwrap();
    }

    if schema_version >= 7 {
        fs::write(
            directory.path().join("BlockData.json"),
            serde_json::to_vec(&valid_block_data()).unwrap(),
        )
        .unwrap();
    }

    let manifest_path = directory.path().join("Manifest.json");
    let mut manifest: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&manifest_path).unwrap()).unwrap();
    manifest["schemaVersion"] = schema_version.into();

    let files = ssg::all_files_for_schema(schema_version).unwrap();
    manifest["files"] = serde_json::Value::Array(
        files
            .iter()
            .map(|file| serde_json::Value::String((*file).to_owned()))
            .collect(),
    );

    fs::write(manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    refresh_manifest(directory.path());

    directory
}

fn valid_block_data() -> serde_json::Value {
    serde_json::json!({
        "state": "collected",
        "complete": true,
        "registryProvider": "Paper registry",
        "blocks": {
            "minecraft:oak_log": {
                "defaultState": "minecraft:oak_log[axis=y]",
                "properties": {
                    "axis": ["x", "y", "z"]
                }
            },
            "minecraft:stone": {
                "defaultState": "minecraft:stone",
                "properties": {}
            }
        },
        "failures": []
    })
}

fn refresh_manifest(directory: &Path) {
    let manifest_path = directory.join("Manifest.json");
    let mut manifest: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&manifest_path).unwrap()).unwrap();
    let schema_version = manifest["schemaVersion"].as_u64().unwrap() as u32;
    let data_files = ssg::data_files_for_schema(schema_version).unwrap();
    let serialized = data_files
        .iter()
        .map(|file| {
            (
                (*file).to_owned(),
                fs::read_to_string(directory.join(file)).unwrap(),
            )
        })
        .collect::<BTreeMap<_, _>>();
    manifest["contentDigest"] = serde_json::Value::String(content_digest(&serialized));
    manifest["snapshotId"] = serde_json::Value::String(snapshot_id(&manifest));
    fs::write(manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();
}

fn content_digest(files: &BTreeMap<String, String>) -> String {
    let mut digest = Sha256::new();
    for (index, (file_name, json)) in files.iter().enumerate() {
        if index > 0 {
            digest.update(b"|");
        }
        append_sized(&mut digest, file_name);
        append_sized(&mut digest, json);
    }
    hex_digest(digest.finalize())
}

fn snapshot_id(manifest: &serde_json::Value) -> String {
    let plugin_fingerprints = manifest["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .map(plugin_fingerprint)
        .collect::<Vec<_>>();
    let mut files = manifest["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|file| file.as_str().unwrap().to_owned())
        .collect::<Vec<_>>();
    files.sort();

    let encoded = fingerprint(&[
        manifest["schemaVersion"].as_u64().unwrap().to_string(),
        manifest["contentDigest"].as_str().unwrap().to_owned(),
        server_fingerprint(&manifest["server"]),
        manifest["language"].as_str().unwrap().to_owned(),
        fingerprint(&plugin_fingerprints),
        capabilities_fingerprint(&manifest["capabilities"]),
        fingerprint(&files),
    ]);
    hex_digest(Sha256::digest(encoded.as_bytes()))
}

fn server_fingerprint(server: &serde_json::Value) -> String {
    fingerprint(&[
        server["name"].as_str().unwrap().to_owned(),
        server["version"].as_str().unwrap().to_owned(),
        server["bukkitVersion"].as_str().unwrap().to_owned(),
        server["minecraftVersion"].as_str().unwrap().to_owned(),
        server["javaVersion"].as_str().unwrap().to_owned(),
    ])
}

fn plugin_fingerprint(plugin: &serde_json::Value) -> String {
    fingerprint(&[
        plugin["loadOrder"].as_u64().unwrap().to_string(),
        plugin["name"].as_str().unwrap().to_owned(),
        plugin["version"].as_str().unwrap().to_owned(),
        plugin["main"].as_str().unwrap().to_owned(),
        plugin["enabled"].as_bool().unwrap().to_string(),
        joined_array(&plugin["depend"]),
        joined_array(&plugin["softDepend"]),
        joined_array(&plugin["loadBefore"]),
        plugin["jarSha256"].as_str().unwrap_or_default().to_owned(),
    ])
}

fn capabilities_fingerprint(capabilities: &serde_json::Value) -> String {
    let kinds = &capabilities["syntaxKinds"];
    let kind_bits = [
        "conditions",
        "effects",
        "events",
        "expressions",
        "types",
        "functions",
        "sections",
        "structures",
        "properties",
        "arithmetic",
        "converters",
        "comparators",
        "eventValues",
    ]
    .iter()
    .map(|field| {
        if kinds[*field].as_bool().unwrap() {
            '1'
        } else {
            '0'
        }
    })
    .collect::<String>();
    let aliases = format!(
        "{}:{}",
        u8::from(capabilities["aliases"]["supported"].as_bool().unwrap()),
        u8::from(capabilities["aliases"]["collected"].as_bool().unwrap())
    );

    fingerprint(&[
        capabilities["syntaxApi"].as_str().unwrap().to_owned(),
        capabilities["eventValueApi"].as_str().unwrap().to_owned(),
        kind_bits,
        aliases,
    ])
}

fn joined_array(values: &serde_json::Value) -> String {
    values
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap())
        .collect::<Vec<_>>()
        .join(",")
}

fn fingerprint(parts: &[String]) -> String {
    parts
        .iter()
        .map(|part| format!("{}:{part}", java_len(part)))
        .collect::<Vec<_>>()
        .join("|")
}

fn append_sized(digest: &mut Sha256, value: &str) {
    digest.update(java_len(value).to_string().as_bytes());
    digest.update(b":");
    digest.update(value.as_bytes());
}

fn java_len(value: &str) -> usize {
    value.encode_utf16().count()
}

fn hex_digest(bytes: impl AsRef<[u8]>) -> String {
    bytes
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[test]
fn server_origin_evidence_participates_in_snapshot_identity() {
    let snapshot=load(Path::new(env!("CARGO_MANIFEST_DIR")).join("../parser-wasm/tests/data/type-parser-versions/skript-2.15.4-storage-domain")).unwrap();
    assert_eq!(snapshot.catalog().source().unwrap().snapshot_id,snapshot.manifest().snapshot_id);
    assert_ne!(snapshot.catalog().source().unwrap().source_digest,snapshot.manifest().content_digest,"raw source identity also covers Manifest; it is not the SSG data-only digest");
    assert_eq!(snapshot.manifest().server.implementation_class.as_deref(),Some("org.bukkit.craftbukkit.CraftServer"));
}
