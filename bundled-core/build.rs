mod artifact;

use anyhow::{Context, Result};
use std::path::Path;

fn main() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    for path in artifact::INPUTS
        .iter()
        .copied()
        .chain([artifact::COMPONENT, artifact::RECEIPT])
    {
        println!("cargo::rerun-if-changed=../{path}");
    }
    let bytes = artifact::verify(root)
        .context("rebuild CoreLibrary with cargo run -p xtask --locked -- build-core-library")?;
    // Embed the checked buffer even if another build replaces the artifact.
    let out = std::env::var_os("OUT_DIR").unwrap();
    std::fs::write(Path::new(&out).join("core-library.wasm"), bytes)?;
    Ok(())
}
