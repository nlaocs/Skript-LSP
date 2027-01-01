use crate::bindings::exports::nlaocs::skript_parser_addon::{
    addon, ast_macro, hooks, semantic_transfer, text_macro, tree_macro,
};
use crate::bindings::nlaocs::skript_parser_addon::types as wit;
use crate::{
    ABI_VERSION, AbiVersion, Capability, CapabilityRequirement, CompatibilityError,
    validate_compatibility,
};

pub use wit::HostProfile;

/// An initialization-only addon. It declares no hook or macro subscriptions.
/// The SDK checks the host profile before calling the author's initializer.
pub trait Addon {
    /// Stable component identity.
    const ID: &'static str;
    /// Addon version, independent of the SDK and parser ABI.
    const VERSION: &'static str;

    /// Required and optional host features.
    fn capabilities() -> Vec<CapabilityRequirement> {
        Vec::new()
    }

    /// Return an error message to decline the host.
    fn initialize(_profile: &HostProfile) -> Result<(), String> {
        Ok(())
    }
}

impl<A: Addon> addon::Guest for A {
    fn manifest() -> wit::ComponentManifest {
        wit::ComponentManifest {
            component_id: A::ID.into(),
            component_version: A::VERSION.into(),
            abi: wit::AbiVersion {
                major: ABI_VERSION.major,
                minor: ABI_VERSION.minor,
            },
            capabilities: A::capabilities()
                .into_iter()
                .map(|c| wit::CapabilityRequirement {
                    id: c.id,
                    minimum_version: c.minimum_version,
                    required: c.required,
                })
                .collect(),
            subscriptions: Vec::new(),
            registered_syntax_handlers: Vec::new(),
            catalog_annotations: Vec::new(),
            state_namespaces: Vec::new(),
            incremental_local_subscriptions: Vec::new(),
            incremental_header_handlers: Vec::new(),
            incremental_body_subscriptions: Vec::new(),
            incremental_body_handler_subscriptions: Vec::new(),
        }
    }

    fn initialize(profile: HostProfile) -> Result<(), wit::CompatibilityError> {
        let available = profile
            .capabilities
            .iter()
            .map(|c| Capability::new(&c.id, c.version))
            .collect::<Vec<_>>();
        validate_compatibility(
            ABI_VERSION,
            AbiVersion::new(profile.abi.major, profile.abi.minor),
            &A::capabilities(),
            &available,
        )
        .map_err(wit::CompatibilityError::from)?;
        A::initialize(&profile).map_err(|message| wit::CompatibilityError {
            kind: wit::CompatibilityErrorKind::InvalidManifest,
            subject: A::ID.into(),
            message,
        })
    }

    fn prepare_source_step(
        _: wit::SourcePreparationContext,
    ) -> Result<wit::SourcePreparationStatus, wit::AddonError> {
        Err(unsupported())
    }
}

impl From<CompatibilityError> for wit::CompatibilityError {
    fn from(error: CompatibilityError) -> Self {
        use wit::CompatibilityErrorKind as Kind;
        let (kind, subject) = match &error {
            CompatibilityError::AbiVersionMismatch { .. } => (Kind::AbiVersionMismatch, "abi"),
            CompatibilityError::MissingRequiredCapability { id, .. } => {
                (Kind::MissingCapability, id.as_str())
            }
            CompatibilityError::CapabilityVersionTooOld { id, .. } => {
                (Kind::CapabilityVersionTooOld, id.as_str())
            }
            CompatibilityError::BlankCapabilityId
            | CompatibilityError::DuplicateCapability { .. } => {
                (Kind::InvalidManifest, "capabilities")
            }
        };
        wit::CompatibilityError {
            kind,
            subject: subject.into(),
            message: error.to_string(),
        }
    }
}

fn unsupported() -> wit::AddonError {
    wit::AddonError {
        kind: wit::AddonErrorKind::UnsupportedCapability,
        message: "no handler registered".into(),
        diagnostics: Vec::new(),
    }
}

impl<A: Addon> semantic_transfer::Guest for A {
    fn evaluate(
        _: semantic_transfer::Request,
    ) -> Result<Option<semantic_transfer::Output>, wit::AddonError> {
        Ok(None)
    }
}

impl<A: Addon> hooks::Guest for A {
    fn invoke(_: wit::HookInvocation) -> Result<wit::HookOutput, wit::AddonError> {
        Err(unsupported())
    }
}

impl<A: Addon> text_macro::Guest for A {
    fn expand(_: wit::TextMacroInput) -> Result<wit::TextMacroOutput, wit::AddonError> {
        Err(unsupported())
    }
}

impl<A: Addon> tree_macro::Guest for A {
    fn expand(_: wit::TreeMacroInput) -> Result<wit::TreeMacroOutput, wit::AddonError> {
        Err(unsupported())
    }
}

impl<A: Addon> ast_macro::Guest for A {
    fn expand(_: wit::AstMacroInput) -> Result<wit::AstMacroOutput, wit::AddonError> {
        Err(unsupported())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Declines;

    impl Addon for Declines {
        const ID: &'static str = "example.external";
        const VERSION: &'static str = "0.1.0";

        fn capabilities() -> Vec<CapabilityRequirement> {
            vec![CapabilityRequirement::required("parser.effect", 1)]
        }

        fn initialize(_: &HostProfile) -> Result<(), String> {
            Err("fixture declined host".into())
        }
    }

    #[test]
    fn guest_checks_requirements_before_calling_the_initializer() {
        let manifest = <Declines as addon::Guest>::manifest();
        assert_eq!(manifest.component_id, Declines::ID);
        assert_eq!(manifest.component_version, Declines::VERSION);
        assert!(manifest.subscriptions.is_empty());
        assert!(manifest.capabilities[0].required);
        let mut profile = HostProfile {
            abi: manifest.abi,
            capabilities: Vec::new(),
            registered_handler_bindings: Vec::new(),
            runtime: wit::RuntimeProfile {
                snapshot_schema_version: None,
                snapshot_id: None,
                server_name: None,
                server_version: None,
                minecraft_version: None,
                java_version: None,
                language: None,
                skript_version: Some("2.15.4".into()),
                plugins: Vec::new(),
                snapshot_capabilities: None,
            },
        };
        let init = <Declines as addon::Guest>::initialize;
        let missing = init(profile.clone()).unwrap_err();
        assert_eq!(missing.kind, wit::CompatibilityErrorKind::MissingCapability);
        assert_eq!(missing.subject, "parser.effect");
        profile.capabilities.push(wit::Capability {
            id: "parser.effect".into(),
            version: 1,
        });
        let refusal = init(profile).unwrap_err();
        assert_eq!(refusal.kind, wit::CompatibilityErrorKind::InvalidManifest);
        assert_eq!(refusal.subject, Declines::ID);
        assert_eq!(refusal.message, "fixture declined host");
    }
}
