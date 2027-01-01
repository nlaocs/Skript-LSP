//! The same encoder and contract check serve the workspace and external guests.

use anyhow::{Context, Result, bail, ensure};
use std::collections::BTreeSet;
use wit_component::{ComponentEncoder, DecodedWasm};

const CONTRACT: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/parser-addon.wasm"));

pub fn encode(module: &[u8]) -> Result<Vec<u8>> {
    let component = ComponentEncoder::default()
        .module(module)
        .context("invalid parser addon module metadata")?
        .validate(true)
        .encode()
        .context("failed to encode parser addon component")?;
    validate(&component)?;
    Ok(component)
}

pub fn validate(component: &[u8]) -> Result<()> {
    let DecodedWasm::WitPackage(resolve, package) = wit_component::decode(CONTRACT)? else {
        bail!("embedded parser contract is not a WIT package");
    };
    let expected = resolve.select_world(&[package], Some("parser-addon"))?;
    let DecodedWasm::Component(actual, world) =
        wit_component::decode(component).context("invalid parser addon component")?
    else {
        bail!("expected a component, found a WIT package");
    };
    // Keep the exact public export surface. Component subtyping permits
    // additional exports and omission of imports unused by a guest.
    let exports = |r: &wit_parser::Resolve, id: wit_parser::WorldId| {
        r.worlds[id]
            .exports
            .keys()
            .map(|k| r.name_world_key(k))
            .collect::<BTreeSet<_>>()
    };
    let names = exports(&actual, world);
    let required = exports(&resolve, expected);
    ensure!(
        names == required,
        "parser-addon exports {names:?}, expected {required:?}"
    );
    wit_component::targets(&resolve, expected, component)
        .context("component does not satisfy the parser-addon world")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_and_invalid_bytes_are_not_components() {
        assert!(validate(CONTRACT).is_err());
        assert!(validate(b"invalid").is_err());
        assert!(encode(b"invalid").is_err());
    }
}
