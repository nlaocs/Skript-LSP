#![doc = include_str!("../README.md")]
#![warn(rustdoc::broken_intra_doc_links)]

pub use skript_addon_sdk::{contract::*, type_language};

#[cfg(feature = "host")]
/// Wasmtime-generated Component Model bindings.
///
/// This module is generated from the WIT package and is intentionally not a
/// hand-authored API. Prefer the stable host types re-exported from this crate.
#[allow(missing_docs)]
pub mod bindings;
#[cfg(feature = "host")]
/// Native Wasmtime host, component registry, hook dispatch, and macro pipelines.
pub mod host;
#[cfg(feature = "host")]
/// Transactional state shared by parser hooks and addon components.
pub mod state;

#[cfg(feature = "host")]
pub use host::{
    AstMacroCall, AstMacroRequest, AstMacroResult, DependencyUnavailableRegion,
    DocumentCancellationToken, DocumentExecutionStatus, DocumentParseError, DocumentParseRequest,
    DocumentParseResult, DocumentParseStage, DocumentParserConfig, ExtensionFaultRegion,
    DeclarationInputs, DeclarationSource, DeclarationExports, DeclarationLocations,
    HostConfig, HostError, ParserHost, RuntimeAliasCapabilities, RuntimePlugin, RuntimeProfile,
    RuntimeSnapshotCapabilities, RuntimeSyntaxKindCapabilities, TreeMacroCall, TreeMacroRequest,
    TreeMacroResult, WasmConditionParseResult, WasmEffectParseResult, WasmExpressionParseResult,
    WasmPatternMatchResult, WasmSectionParseResult, WasmStructureParseResult,
};
#[cfg(feature = "host")]
pub use state::{ParseTransaction, StateError, StateStore};
