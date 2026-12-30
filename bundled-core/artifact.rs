//! Shared by xtask and the build script. Neither needs to link the host or
//! compile the crate that embeds the component to check its inputs.

use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::Path;

pub const COMPONENT: &str = "artifacts/core-library.wasm";
pub const RECEIPT: &str = "artifacts/core-library.sha256";

// Local dependencies of the wasm32 guest (parser-wasm without its host feature)
// plus the encoder, workspace profile and locked third-party dependencies.
pub const INPUTS: &[&str] = &[
    "Cargo.toml",
    "Cargo.lock",
    "core-library/Cargo.toml",
    "core-library/README.md",
    "core-library/src",
    "parser-wasm/Cargo.toml",
    "parser-wasm/README.md",
    "parser-wasm/src",
    "parser-wasm/wit",
    "syntax-pattern-parser/Cargo.toml",
    "syntax-pattern-parser/README.md",
    "syntax-pattern-parser/src",
    "xtask/Cargo.toml",
    "xtask/src",
    "bundled-core/artifact.rs",
];

pub fn inputs(root: &Path) -> Result<String> {
    let mut hash = Sha256::new();
    for path in INPUTS {
        hash_path(root, Path::new(path), &mut hash).with_context(|| format!("reading {path}"))?;
    }
    Ok(format!("{:x}", hash.finalize()))
}

fn hash_path(root: &Path, path: &Path, hash: &mut Sha256) -> Result<()> {
    let full = root.join(path);
    if full.is_dir() {
        let mut entries = fs::read_dir(full)?.collect::<Result<Vec<_>, _>>()?;
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            hash_path(root, &path.join(entry.file_name()), hash)?;
        }
    } else {
        let name = path
            .to_str()
            .context("non-UTF-8 build input")?
            .replace('\\', "/");
        hash.update((name.len() as u64).to_le_bytes());
        hash.update(name.as_bytes());
        hash.update(Sha256::digest(fs::read(full)?));
    }
    Ok(())
}

pub fn receipt(inputs: &str, bytes: &[u8]) -> String {
    format!("inputs {inputs}\ncomponent {:x}\n", Sha256::digest(bytes))
}

pub fn verify(root: &Path) -> Result<Vec<u8>> {
    let bytes = fs::read(root.join(COMPONENT)).context("missing CoreLibrary component")?;
    let saved = fs::read_to_string(root.join(RECEIPT)).context("missing CoreLibrary receipt")?;
    ensure!(
        saved == receipt(&inputs(root)?, &bytes),
        "CoreLibrary is stale, mismatched or incomplete"
    );
    Ok(bytes)
}
