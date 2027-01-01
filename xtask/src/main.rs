//! Workspace build orchestration for parser-addon WebAssembly Components.
//!
//! Commands compile guest crates, convert core modules to Component Model artifacts,
//! check the parser world, and place generated files in `artifacts/`.

#[path = "../../bundled-core/artifact.rs"]
mod artifact;
mod component;
mod generate;

use anyhow::{Context, Result, bail, ensure};
use std::ffi::OsString;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

const TARGET: &str = "wasm32-unknown-unknown";
const PROFILE: &str = "core-library";

struct ComponentSpec {
    package: &'static str,
    module_name: &'static str,
    artifact_name: &'static str,
    display_name: &'static str,
    feature: Option<&'static str>,
}

const CORE_LIBRARY: ComponentSpec = ComponentSpec {
    package: "core-library",
    module_name: "core_library.wasm",
    artifact_name: "core-library.wasm",
    display_name: "CoreLibrary",
    feature: None,
};

const DYNAMIC_SYNTAX_ADDON: ComponentSpec = ComponentSpec {
    package: "dynamic-syntax-addon",
    module_name: "dynamic_syntax_addon.wasm",
    artifact_name: "dynamic-syntax-addon.wasm",
    display_name: "dynamic syntax test addon",
    feature: None,
};

const CATALOG_DATA_ADDON: ComponentSpec = ComponentSpec {
    package: "catalog-data-addon",
    module_name: "catalog_data_addon.wasm",
    artifact_name: "catalog-data-addon.wasm",
    display_name: "Catalog Data test addon",
    feature: None,
};

const EFFECT_ADDON: ComponentSpec = ComponentSpec {
    package: "effect-addon",
    module_name: "effect_addon.wasm",
    artifact_name: "effect-addon.wasm",
    display_name: "Effect hook test addon",
    feature: None,
};
const MATCHING_ADDON: ComponentSpec = ComponentSpec {
    package: "matching-addon",
    module_name: "matching_addon.wasm",
    artifact_name: "matching-addon.wasm",
    display_name: "matching hook test addon",
    feature: None,
};

const FUNCTION_ADDON: ComponentSpec = ComponentSpec {
    package: "function-addon",
    module_name: "function_addon.wasm",
    artifact_name: "function-addon.wasm",
    display_name: "Function parser test addon",
    feature: None,
};

const TEXT_MACRO_ADDON: ComponentSpec = ComponentSpec {
    package: "text-macro-addon",
    module_name: "text_macro_addon.wasm",
    artifact_name: "text-macro-addon.wasm",
    display_name: "text macro test addon",
    feature: None,
};
const TREE_MACRO_ADDON: ComponentSpec = ComponentSpec {
    package: "tree-macro-addon",
    module_name: "tree_macro_addon.wasm",
    artifact_name: "tree-macro-addon.wasm",
    display_name: "tree macro test addon",
    feature: None,
};
const AST_MACRO_ADDON: ComponentSpec = ComponentSpec {
    package: "ast-macro-addon",
    module_name: "ast_macro_addon.wasm",
    artifact_name: "ast-macro-addon.wasm",
    display_name: "AST macro test addon",
    feature: None,
};

const TYPE_PARSER_ADDON: ComponentSpec = ComponentSpec {
    package: "type-parser-addon",
    module_name: "type_parser_addon.wasm",
    artifact_name: "type-parser-addon.wasm",
    display_name: "Type parser test addon",
    feature: None,
};

const EXPRESSION_DATA_ADDON_A: ComponentSpec = ComponentSpec {
    package: "expression-data-addon",
    module_name: "expression_data_addon.wasm",
    artifact_name: "expression-data-addon-a.wasm",
    display_name: "expression data test addon A",
    feature: None,
};

const EXPRESSION_DATA_ADDON_B: ComponentSpec = ComponentSpec {
    package: "expression-data-addon",
    module_name: "expression_data_addon.wasm",
    artifact_name: "expression-data-addon-b.wasm",
    display_name: "expression data test addon B",
    feature: Some("addon-b"),
};

const BODY_LIFECYCLE_ADDON: ComponentSpec = ComponentSpec {
    package: "expression-data-addon",
    module_name: "expression_data_addon.wasm",
    artifact_name: "body-lifecycle-addon.wasm",
    display_name: "body lifecycle test addon",
    feature: Some("body-lifecycle"),
};

const SEMANTIC_STATE_ADDON_A: ComponentSpec = ComponentSpec {
    package: "expression-data-addon", module_name: "expression_data_addon.wasm",
    artifact_name: "semantic-state-addon-a.wasm", display_name: "semantic State test addon A",
    feature: Some("semantic-state"),
};
const SEMANTIC_STATE_ADDON_B: ComponentSpec = ComponentSpec {
    package: "expression-data-addon", module_name: "expression_data_addon.wasm",
    artifact_name: "semantic-state-addon-b.wasm", display_name: "semantic State test addon B",
    feature: Some("semantic-state,addon-b"),
};

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    match args.next().as_deref().and_then(|arg| arg.to_str()) {
        Some("generate-inputs") => generate::run(args),
        Some("generate-probe-inputs") => {
            let source = args.next().context("expected fixture snapshot")?;
            let output = args.next().context("expected guest source directory")?;
            ensure!(args.next().is_none(), "unexpected fixture argument");
            generate::probe::write(Path::new(&source), Path::new(&output))
        }
        Some("componentize") => {
            let input = args.next().context("expected input module")?;
            let output = args.next().context("expected output component")?;
            ensure!(args.next().is_none(), "unexpected componentize argument");
            let bytes = component::encode(&fs::read(input)?)?;
            replace(Path::new(&output), &bytes)
        }
        Some("check-component") => {
            let input = args.next().context("expected component")?;
            ensure!(args.next().is_none(), "unexpected check-component argument");
            component::validate(&fs::read(input)?)
        }
        Some("build-core-library") => build_core_library(),
        Some("build-test-components") => build_test_components(),
        Some("build-tree-macro-addon") => build_components(&[&TREE_MACRO_ADDON]),
        Some(command) => bail!("unknown xtask command {command:?}"),
        None => bail!(
            "usage: cargo run -p xtask -- <build-core-library|build-test-components|build-tree-macro-addon|componentize MODULE OUT|check-component FILE>"
        ),
    }
}

fn build_core_library() -> Result<()> {
    let root = workspace_root()?;
    let output = root.join(artifact::COMPONENT);
    let receipt = root.join(artifact::RECEIPT);
    fs::create_dir_all(root.join("artifacts"))?;
    // Leave the last component intact on failure, but never certify it as
    // the result of a new, interrupted build.
    replace(&receipt, b"building\n")?;
    let inputs = artifact::inputs(&root)?;
    let target = compile(&root, &[&CORE_LIBRARY])?;
    let bytes = encode_component(&target, &CORE_LIBRARY)?;
    ensure!(
        artifact::inputs(&root)? == inputs,
        "CoreLibrary inputs changed during compilation"
    );
    // Publish the hashes first. Until the atomic component replacement, the
    // old bytes fail verification unless they already equal this build.
    let unchanged = fs::read(&output).is_ok_and(|old| old == bytes);
    replace(&receipt, artifact::receipt(&inputs, &bytes).as_bytes())?;
    if !unchanged {
        replace(&output, &bytes)?;
    }
    artifact::verify(&root)?;
    println!("CoreLibrary component: {}", output.display());
    Ok(())
}

fn replace(path: &Path, bytes: &[u8]) -> Result<()> {
    let dir = path.parent().context("expected an output file path")?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(bytes)?;
    file.persist(path)
        .with_context(|| format!("publishing {}", path.display()))?;
    Ok(())
}

fn build_test_components() -> Result<()> {
    build_components(&[
        &AST_MACRO_ADDON,
        &CATALOG_DATA_ADDON,
        &DYNAMIC_SYNTAX_ADDON,
        &EFFECT_ADDON,
        &MATCHING_ADDON,
        &FUNCTION_ADDON,
        &TEXT_MACRO_ADDON,
        &TREE_MACRO_ADDON,
        &TYPE_PARSER_ADDON,
    ])?;
    build_components(&[&EXPRESSION_DATA_ADDON_A])?;
    build_components(&[&EXPRESSION_DATA_ADDON_B])?;
    build_components(&[&BODY_LIFECYCLE_ADDON])?;
    build_components(&[&SEMANTIC_STATE_ADDON_A])?;
    build_components(&[&SEMANTIC_STATE_ADDON_B])
}

fn build_components(specs: &[&ComponentSpec]) -> Result<()> {
    let root = workspace_root()?;
    let target = compile(&root, specs)?;
    let dir = root.join("artifacts");
    fs::create_dir_all(&dir)?;
    for spec in specs {
        let path = dir.join(spec.artifact_name);
        replace(&path, &encode_component(&target, spec)?)?;
        println!("{} component: {}", spec.display_name, path.display());
    }
    Ok(())
}

fn compile(root: &Path, specs: &[&ComponentSpec]) -> Result<PathBuf> {
    let first = specs
        .first()
        .context("at least one parser addon component must be requested")?;
    let target_root = std::env::var_os("CARGO_TARGET_DIR")
        .map(std::path::absolute)
        .transpose()?
        .unwrap_or_else(|| root.join("target"));
    let target_dir = if specs.len() == 1 {
        target_root.join(format!("{}-component", first.package))
    } else {
        target_root.join("test-components")
    };
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| OsString::from("cargo"));
    let mut command = Command::new(cargo);
    command.current_dir(root).args(["build", "--locked"]);
    for spec in specs {
        command.args(["--package", spec.package]);
    }
    if specs.len() == 1
        && let Some(feature) = first.feature
    {
        command.args(["--no-default-features", "--features", feature]);
    }
    let status = command
        .args(["--target", TARGET, "--profile", PROFILE, "--target-dir"])
        .arg(&target_dir)
        .status()
        .context("failed to start Cargo for parser addon components")?;
    if !status.success() {
        bail!("parser addon component build failed with {status}");
    }

    Ok(target_dir)
}

fn encode_component(target_dir: &Path, spec: &ComponentSpec) -> Result<Vec<u8>> {
    let module_path = target_dir.join(TARGET).join(PROFILE).join(spec.module_name);
    let module = fs::read(&module_path).with_context(|| {
        format!(
            "{} core Wasm is missing: {}",
            spec.display_name,
            module_path.display()
        )
    })?;
    component::encode(&module).with_context(|| format!("invalid {} component", spec.display_name))
}

fn workspace_root() -> Result<PathBuf> {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map(Path::to_path_buf)
        .context("xtask must be located directly under the workspace root")
}

#[test]
fn missing_output_file_name_is_an_error() {
    assert!(replace(Path::new(""), b"").is_err());
}

#[test]
fn receipt_binds_the_component_and_its_build_inputs() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    for input in artifact::INPUTS {
        let path = root.join(input);
        if path.extension().is_some() {
            fs::create_dir_all(path.parent().unwrap())?;
            fs::write(path, input)?;
        } else {
            fs::create_dir_all(path)?;
        }
    }
    let output = root.join(artifact::COMPONENT);
    let receipt = root.join(artifact::RECEIPT);
    fs::create_dir_all(root.join("artifacts"))?;
    let inputs = artifact::inputs(root)?;
    replace(&receipt, artifact::receipt(&inputs, b"old").as_bytes())?;
    assert!(artifact::verify(root).is_err());
    replace(&output, b"new")?;
    assert!(artifact::verify(root).is_err());
    replace(&receipt, artifact::receipt(&inputs, b"new").as_bytes())?;
    assert_eq!(artifact::verify(root)?, b"new");
    replace(&receipt, b"building\n")?;
    assert!(artifact::verify(root).is_err());
    replace(&receipt, artifact::receipt(&inputs, b"new").as_bytes())?;
    for name in [
        "skript-addon-sdk/wit/extra.wit",
        "skript-addon-sdk/src/guest.rs",
    ] {
        let path = root.join(name);
        fs::write(&path, "added")?;
        assert!(artifact::verify(root).is_err());
        let current = artifact::inputs(root)?;
        replace(&receipt, artifact::receipt(&current, b"new").as_bytes())?;
        assert_eq!(artifact::verify(root)?, b"new");
        fs::write(&path, "changed")?;
        assert!(artifact::verify(root).is_err());
        fs::remove_file(path)?;
        assert!(artifact::verify(root).is_err());
        replace(&receipt, artifact::receipt(&inputs, b"new").as_bytes())?;
        assert_eq!(artifact::verify(root)?, b"new");
    }
    Ok(())
}
