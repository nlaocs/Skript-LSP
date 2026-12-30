//! Mandatory parser component shared by the language server and the REPL.

use parser_wasm::{HostConfig, HostError, ParserHost};

/// The exact bytes checked by the build script.
pub static CORE_LIBRARY_COMPONENT: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/core-library.wasm"));

/// Returns the embedded CoreLibrary component.
pub fn core_library_component() -> &'static [u8] {
    CORE_LIBRARY_COMPONENT
}

/// Initialize the mandatory Core before callers load any optional addons.
/// The host checks the component ID, ABI and capabilities and inherits the
/// runtime profile from the supplied catalog.
pub fn new_parser_host(config: HostConfig) -> Result<ParserHost, HostError> {
    ParserHost::new(CORE_LIBRARY_COMPONENT, config)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_with_only_the_mandatory_core() {
        let mut config = HostConfig::default();
        config.runtime_profile.skript_version = Some("2.15.4".into());
        let host = new_parser_host(config).unwrap();
        let components = host.components();
        assert_eq!(components.len(), 1);
        assert_eq!(
            components[0].component_id,
            parser_wasm::host::CORE_LIBRARY_COMPONENT_ID
        );
        assert_eq!(components[0].load_order, 0);
        assert!(!components[0].disabled);
    }
}
