use std::{env, fs, path::PathBuf};

use parser_wasm::bindings::nlaocs::skript_parser_addon::types::DocumentPayload;
use parser_wasm::host::{
    CORE_LIBRARY_COMPONENT_ID, ComponentInfo, DispatchRequest, DispatchTarget, HookDecision,
    HookPayload, HookPhase, InvocationContext, host_capabilities,
};
use parser_wasm::{ABI_VERSION, AbiVersion, CompatibilityError, HostConfig, HostError, ParserHost};

const GUEST_ID: &str = "example.external";

fn new_host() -> ParserHost {
    let mut config = HostConfig::default();
    config.runtime_profile.skript_version = Some("2.15.4".into());
    assert!(config.syntax_catalog.is_none());
    bundled_core::new_parser_host(config).expect("bundled Core must initialize")
}

fn load_on_fresh_host(file: &str, bytes: &[u8]) -> Vec<ComponentInfo> {
    let mut host = new_host();
    let core = host.components();
    assert_eq!(core.len(), 1);
    assert_eq!(core[0].component_id, CORE_LIBRARY_COMPONENT_ID);
    assert_eq!(core[0].load_order, 0);
    assert!(!core[0].disabled);

    let guest = host
        .load_addon(bytes)
        .unwrap_or_else(|e| panic!("{file} failed with {e}"));
    assert_eq!(guest.component_id, GUEST_ID);
    assert_eq!(guest.component_version, "0.1.0");
    assert_eq!(guest.load_order, 1);
    assert!(!guest.disabled);
    let loaded = host.components();
    assert_eq!(loaded, [core[0].clone(), guest]);
    println!("{file} initialized {GUEST_ID} after {CORE_LIBRARY_COMPONENT_ID}");
    loaded
}

fn assert_core_health(host: &mut ParserHost) {
    let request = DispatchRequest {
        context: InvocationContext {
            invocation_id: 1,
            subscription_id: String::new(),
            document_id: "file:///test.sk".into(),
            document_revision: 1,
            expansion: None,
            syntax_context: 0,
        },
        target: DispatchTarget::ParseStage,
        phase: HookPhase::Document,
        payload: HookPayload::Document(DocumentPayload {
            text: "on load:".into(),
        }),
    };
    let result = host.dispatch("file:///workspace", request).unwrap();
    assert!(result.failures.is_empty());
    assert_eq!(result.calls.len(), 1);
    assert_eq!(result.calls[0].component_id, CORE_LIBRARY_COMPONENT_ID);
    assert_eq!(result.calls[0].subscription_id, "core.health-check");
    assert!(matches!(result.decision, HookDecision::ContinueProcessing));
    let HookPayload::Document(document) = result.payload else {
        panic!("Core must preserve the document payload");
    };
    assert_eq!(document.text, "on load:");
}

#[test]
#[ignore = "requires external SDK components in SKRIPT_GUEST_DIR"]
fn external_addons_initialize_and_recover_after_rejection() {
    let dir = PathBuf::from(env::var_os("SKRIPT_GUEST_DIR").expect("set SKRIPT_GUEST_DIR"));
    let read = |file: &str| {
        fs::read(dir.join(file)).unwrap_or_else(|e| panic!("cannot read {file} ({e})"))
    };
    let capabilities = host_capabilities();
    assert_eq!(ABI_VERSION, AbiVersion::new(32, 0));
    assert!(capabilities.iter().all(|c| c.id != "example.absent"));
    let effect_versions: Vec<_> = capabilities
        .iter()
        .filter(|c| c.id == "parser.effect")
        .map(|c| c.version)
        .collect();
    assert_eq!(effect_versions, [1]);

    let normal = read("normal.wasm");
    let baseline = load_on_fresh_host("normal.wasm", &normal);
    for file in ["renamed.wasm", "optional.wasm"] {
        let bytes = read(file);
        if file == "optional.wasm" {
            assert!(
                bytes != normal,
                "the optional v2 fixture must differ from the v1 guest"
            );
        }
        assert_eq!(load_on_fresh_host(file, &bytes), baseline, "{file}");
    }

    let reject_and_retry = |file: &str| {
        let mut host = new_host();
        let error = host.load_addon(&read(file)).expect_err(file);
        assert_eq!(host.components(), baseline[..1], "{file}");
        assert_core_health(&mut host);
        assert_eq!(host.load_addon(&normal).unwrap(), baseline[1], "{file}");
        assert_eq!(host.components(), baseline, "{file}");
        println!("{file} returned {error}. Core health and same-ID retry passed.");
        error
    };

    for (file, expected) in [
        (
            "missing.wasm",
            CompatibilityError::MissingRequiredCapability {
                id: "example.absent".into(),
                minimum: 1,
            },
        ),
        (
            "newer.wasm",
            CompatibilityError::CapabilityVersionTooOld {
                id: "parser.effect".into(),
                minimum: 2,
                actual: 1,
            },
        ),
        (
            "abi.wasm",
            CompatibilityError::AbiVersionMismatch {
                expected: ABI_VERSION,
                actual: AbiVersion::new(33, 0),
            },
        ),
    ] {
        let error = reject_and_retry(file);
        let HostError::Compatibility {
            component_id,
            source,
        } = error
        else {
            panic!("{file} failed at the wrong stage with {error}");
        };
        assert_eq!(component_id, GUEST_ID);
        assert_eq!(source, expected, "{file}");
    }

    let error = reject_and_retry("declined.wasm");
    let HostError::InitializationRejected {
        component_id,
        message,
    } = error
    else {
        panic!("declined.wasm failed at the wrong stage with {error}");
    };
    assert_eq!(component_id, GUEST_ID);
    assert_eq!(message, "fixture declined host");
}
