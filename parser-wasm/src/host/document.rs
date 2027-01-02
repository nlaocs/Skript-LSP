//! End-to-end parsing of one document revision.
//!
//! This module owns the transaction boundary that the individual host methods
//! intentionally leave to their callers. Syntax errors remain data in the
//! returned partial document. Extension faults retain their cause and uncertain
//! regions; fatal host failures, cancellation, and stale revisions roll back
//! both StateStore writes and document-scoped dynamic syntax.

use std::{
    fmt,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

#[cfg(test)]
use std::sync::atomic::AtomicUsize;

use skript_parser::{
    ExpressionParseContext, FunctionRegistrySnapshot, MappedSource, RawTree, RawTreeOptions,
    StructureDocument, StructureParseRequest, StructureParserConfig, parse_raw_tree,
};
use syntaxes::{DynamicRegistryError, DynamicSyntaxSavepoint, DynamicSyntaxSnapshot};

use crate::state::{CommitSummary, ParseTransaction, StateError};

use super::{
    AstMacroCall, AstMacroRequest, AstMacroResult, AstTree, ComponentFailure, HookCall,
    HookDecision, HookEffects, HostError, InvocationContext, MappedSpan, MatchSpan, ParserHost,
    ParserTextRange, TextMacroCall, TextMacroRequest, TextMacroResult, TreeMacroCall,
    TreeMacroRequest, TreeMacroResult, WasmStructureParseResult, ast_tree, empty_effects,
    extension_failure, mapped_span_to_wit, merge_effects,
};

/// Cooperative cancellation shared by the caller and one document parse.
///
/// Cancellation is observed between pipeline stages, inside native syntax
/// matching and before commit. Running WASM is interrupted at epoch checks only
/// when the component explicitly promises cancellation safety; otherwise the
/// token is observed immediately after its bounded call returns normally.
/// A running regex retains its existing quota before native probes can run.
#[derive(Debug, Clone, Default)]
pub struct DocumentCancellationToken {
    cancelled: Arc<AtomicBool>,
    #[cfg(test)]
    native_probe_budget: Option<Arc<AtomicUsize>>,
}

impl DocumentCancellationToken {
    /// Creates a token in the active state.
    pub fn new() -> Self {
        Self::default()
    }

    /// Requests cancellation. Calling this more than once is harmless.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    /// Returns whether cancellation has been requested.
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    #[cfg(test)]
    pub(super) fn after_native_probes(budget: usize) -> Self {
        Self { native_probe_budget: Some(Arc::new(AtomicUsize::new(budget))), ..Self::new() }
    }

    pub(super) fn native_cancelled(&self) -> bool {
        #[cfg(test)]
        if let Some(budget) = &self.native_probe_budget
            && budget
                .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |value| {
                    value.checked_sub(1)
                })
                .is_err()
        {
            self.cancel();
        }
        self.is_cancelled()
    }
}

/// Stage at which cooperative document cancellation was observed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocumentParseStage {
    Start,
    TextMacro,
    RawTree,
    TreeMacro,
    DocumentDeclarations,
    Syntax,
    AstMacro,
    Commit,
}

impl fmt::Display for DocumentParseStage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self {
            Self::Start => "start",
            Self::TextMacro => "text macro",
            Self::RawTree => "raw tree",
            Self::TreeMacro => "tree macro",
            Self::DocumentDeclarations => "document declarations",
            Self::Syntax => "syntax",
            Self::AstMacro => "AST macro",
            Self::Commit => "commit",
        };
        formatter.write_str(name)
    }
}

/// Fatal failure of the end-to-end document pipeline.
#[derive(Debug, thiserror::Error)]
pub enum DocumentParseError {
    /// A host, parser, component, catalog, or transaction operation failed.
    #[error(transparent)]
    Host(HostError),
    /// This revision lost a race with a newer parse of the same document.
    #[error("document {document_id}@{actual} is stale; latest revision is {latest}")]
    StaleRevision {
        document_id: String,
        actual: u64,
        latest: u64,
    },
    /// The caller cancelled this document revision before it could commit.
    #[error("document {document_id}@{document_revision} was cancelled during {stage}")]
    Cancelled {
        document_id: String,
        document_revision: u64,
        stage: DocumentParseStage,
    },
}

impl From<HostError> for DocumentParseError {
    fn from(error: HostError) -> Self {
        match error {
            HostError::StateStore(StateError::StaleDocumentRevision {
                document_id,
                actual,
                latest,
            })
            | HostError::DynamicSyntax(DynamicRegistryError::StaleDocumentRevision {
                document_id,
                actual,
                latest,
            }) => Self::StaleRevision {
                document_id,
                actual,
                latest,
            },
            error => Self::Host(error),
        }
    }
}

/// Owned input for one complete document revision.
#[derive(Debug, Clone)]
pub struct DocumentParseRequest {
    pub project_uri: String,
    pub context: InvocationContext,
    pub source: MappedSource,
}

impl DocumentParseRequest {
    /// Creates an identity-mapped document request with the root syntax context.
    pub fn new(
        project_uri: impl Into<String>,
        document_id: impl Into<String>,
        document_revision: u64,
        source: impl Into<Arc<str>>,
    ) -> Self {
        let document_id = document_id.into();
        Self {
            project_uri: project_uri.into(),
            context: InvocationContext {
                invocation_id: document_revision,
                subscription_id: String::new(),
                document_id,
                document_revision,
                expansion: None,
                syntax_context: 0,
            },
            source: MappedSource::identity(source),
        }
    }

    /// Uses a caller-provided invocation context and mapped source.
    pub fn with_context(
        project_uri: impl Into<String>,
        context: InvocationContext,
        source: MappedSource,
    ) -> Self {
        Self {
            project_uri: project_uri.into(),
            context,
            source,
        }
    }
}

/// Version-sensitive lexer, nested syntax, and cancellation configuration.
#[derive(Debug, Clone)]
pub struct DocumentParserConfig {
    /// Explicit lexical behavior, or runtime-profile-derived behavior when absent.
    pub raw_tree: Option<RawTreeOptions>,
    /// Resource and nested parser configuration for the syntax phase.
    pub structure: StructureParserConfig,
    /// Accepted global definitions from other current project document revisions.
    pub imported_functions: Vec<skript_parser::ImportedFunction>,
    /// Native project source membership and immutable foreign header records.
    pub declarations: super::DeclarationInputs,
    /// Cooperative cancellation checked at stage boundaries and native syntax probes.
    pub cancellation: DocumentCancellationToken,
}

impl Default for DocumentParserConfig {
    fn default() -> Self {
        Self {
            raw_tree: None,
            structure: StructureParserConfig::default(),
            imported_functions: Vec::new(),
            declarations: super::DeclarationInputs::default(),
            cancellation: DocumentCancellationToken::new(),
        }
    }
}

/// Fully parsed partial AST and every accepted side effect for one committed revision.
/// Execution completeness is independent of ordinary input syntax errors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocumentExecutionStatus {
    Complete,
    Partial,
}

/// Known data can be retained here without certifying the affected region's meaning.
#[derive(Debug, Clone)]
pub struct ExtensionFaultRegion {
    pub span: MappedSpan,
    pub fault: skript_parser::ExtensionFault,
}

/// A current-source recovery owner whose semantic dependency is unavailable.
/// It is not a guest failure or an ordinary input syntax error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DependencyUnavailableKind { FunctionNamespace, SourceMacro }

#[derive(Debug, Clone)]
pub struct DependencyUnavailableRegion {
    pub kind: DependencyUnavailableKind,
    pub span: MappedSpan,
    pub name: String,
}

#[derive(Debug)]
pub struct DocumentParseResult {
    /// Revoked when the provider universe changes, including during another parse.
    pub static_name_rename: Option<super::StaticNameRenameCertificate>,
    pub function_namespace_complete: bool,
    pub dependency_unavailable: Vec<DependencyUnavailableRegion>,
    pub execution_status: DocumentExecutionStatus,
    pub fault_regions: Vec<ExtensionFaultRegion>,
    /// Current-revision, nonsemantic editing suggestions. Never AST/type authority.
    pub editor_completions: Vec<super::EditorCompletionBatch>,
    /// Current document's frozen native registry, including declaration prototypes.
    /// Parser/editing information, never executable-body or runtime-value authority.
    pub dynamic_syntax: Arc<DynamicSyntaxSnapshot>,
    /// Source-discovery calls are separate from selected syntax semantic issuers.
    pub declaration_calls: Vec<HookCall>,
    /// Authenticated header data and its complete input fence, never foreign AST.
    pub declaration_exports: Option<super::DeclarationExports>,
    /// Editing-only original header locations for the current consumer revision.
    pub declaration_locations: Option<super::DeclarationLocations>,
    pub source: MappedSource,
    pub raw_tree: RawTree,
    /// Native parser trace including unknown and recovered nodes.
    pub syntax: StructureDocument,
    /// Data-only AST; `fault_regions` identify semantics that remain uncertain.
    pub ast: AstTree,
    pub functions: FunctionRegistrySnapshot,
    pub effects: HookEffects,
    pub text_macro_decision: HookDecision,
    pub tree_macro_decision: HookDecision,
    pub ast_macro_decision: HookDecision,
    pub text_macro_calls: Vec<TextMacroCall>,
    pub tree_macro_calls: Vec<TreeMacroCall>,
    pub ast_macro_calls: Vec<AstMacroCall>,
    pub syntax_calls: Vec<HookCall>,
    pub component_failures: Vec<ComponentFailure>,
    pub state: CommitSummary,
    semantic_proofs: super::semantic_proof::SemanticProofRegistry,
    pub(super) transfer_fence: Option<super::semantic_transfer::Fence>,
}

impl DocumentParseResult {
    /// All current-source regions whose semantics cannot be certified.
    pub fn unresolved_spans(&self) -> impl Iterator<Item = &MappedSpan> {
        self.fault_regions.iter().map(|region| &region.span).chain(
            self.dependency_unavailable
                .iter()
                .map(|region| &region.span),
        )
    }

    /// Validates provider/native facts against the immutable pre-AST semantic proof.
    pub fn semantic_witnesses(&self) -> super::semantic_proof::SemanticWitnesses<'_> {
        self.semantic_proofs.view_for_source(&self.ast, &self.source)
    }

    /// Convenience query; build `semantic_witnesses` once when checking many nodes.
    pub fn semantic_witness_valid(&self, node: &super::AstNode, issuer: &str) -> bool {
        self.semantic_witnesses().provider_valid(node, issuer)
    }

    /// Projects confirmed native children retained after entry-validation errors for a read-only editor.
    /// Canonical AST macro input and rejected Structure adoption remain unchanged.
    pub fn editor_ast(&self) -> super::AstTree {
        super::ast_tree::editor_view(&self.source, &self.syntax, &self.ast)
    }
}

struct UncommittedDocument {
    macro_dependencies_complete: bool,
    dynamic_syntax: Arc<DynamicSyntaxSnapshot>,
    declaration_calls: Vec<HookCall>,
    fault_regions: Vec<ExtensionFaultRegion>,
    source: MappedSource,
    raw_tree: RawTree,
    syntax: StructureDocument,
    ast: AstTree,
    semantic_proofs: super::semantic_proof::SemanticProofRegistry,
    functions: FunctionRegistrySnapshot,
    effects: HookEffects,
    text_macro_decision: HookDecision,
    tree_macro_decision: HookDecision,
    ast_macro_decision: HookDecision,
    text_macro_calls: Vec<TextMacroCall>,
    tree_macro_calls: Vec<TreeMacroCall>,
    ast_macro_calls: Vec<AstMacroCall>,
    syntax_calls: Vec<HookCall>,
    component_failures: Vec<ComponentFailure>,
}

#[cfg(test)]
#[path = "document/tests/preparation.rs"]
mod preparation_tests;

impl ParserHost {
    /// Runs Text, RawTree, Tree, and two-pass Structure parsing atomically.
    ///
    /// Recoverable syntax failures remain in `syntax` as unknown or incomplete
    /// nodes. The method commits StateStore writes only after the entire current
    /// revision completes, and rolls back document-scoped dynamic registrations
    /// together with state when a fatal error or cancellation occurs.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use parser_wasm::{
    ///     DocumentParseError, DocumentParseRequest, DocumentParserConfig, ParserHost,
    /// };
    ///
    /// fn parse(mut host: ParserHost) -> Result<(), DocumentParseError> {
    ///     let result = host.parse_document(
    ///         DocumentParseRequest::new(
    ///             "file:///workspace",
    ///             "file:///workspace/main.sk",
    ///             1,
    ///             "on load:\n    send 1\n",
    ///         ),
    ///         DocumentParserConfig::default(),
    ///     )?;
    ///
    ///     assert_eq!(result.syntax.roots.len(), 1);
    ///     Ok(())
    /// }
    /// # let _ = parse;
    /// ```
    pub fn parse_document(
        &mut self,
        request: DocumentParseRequest,
        config: DocumentParserConfig,
    ) -> Result<DocumentParseResult, DocumentParseError> {
        self.parse_document_observed(request, config, None, None)
    }

    /// Compute a read-only snapshot without publishing guest state or caches.
    /// The snapshot owns its frozen syntax. Its state summary is provisional
    /// until the caller accepts this exact attempt and commits the returned
    /// transaction. Dropping the transaction discards all staged writes.
    pub fn stage_document(
        &mut self,
        request: DocumentParseRequest,
        config: DocumentParserConfig,
    ) -> Result<(DocumentParseResult, DocumentCommit), DocumentParseError> {
        let mut pending = None;
        let result = self.parse_document_observed(request, config, None, Some(&mut pending))?;
        Ok((
            result,
            pending.expect("a successful staged parse has a transaction"),
        ))
    }

    /// Runs the same atomic parse while exposing read-only, provisional editing layouts.
    /// The observer cannot commit state; final adoption and body validation still run normally.
    pub fn parse_document_with_preparation(
        &mut self,
        request: DocumentParseRequest,
        config: DocumentParserConfig,
        observer: &mut dyn for<'p> FnMut(skript_parser::StructurePreparationEvent<'p>),
    ) -> Result<DocumentParseResult, DocumentParseError> {
        self.parse_document_observed(request, config, Some(observer), None)
    }

    fn parse_document_observed(
        &mut self,
        request: DocumentParseRequest,
        config: DocumentParserConfig,
        structure_preparation: Option<
            &mut dyn for<'p> FnMut(skript_parser::StructurePreparationEvent<'p>),
        >,
        deferred: Option<&mut Option<DocumentCommit>>,
    ) -> Result<DocumentParseResult, DocumentParseError> {
        #[cfg(test)]
        let _measurement = self.measurement_scope("document.total");
        check_cancelled(
            &request.context,
            &config.cancellation,
            DocumentParseStage::Start,
        )?;
        // Recovery changes provider/preparation authority and can clear the
        // incremental session. Stabilize it before creating document fences,
        // never by refreshing an already computed result after the fact.
        let previous_cancellation = self.native_cancellation.replace(config.cancellation.clone());
        let recovery = (|| -> Result<(), HostError> {
            for index in 0..self.components.len() {
                let entry = &self.components[index];
                if entry.disabled || entry.unloaded
                    || !(entry.restart_pending || entry.store.data().epoch_cancelled) {
                    continue;
                }
                if let Err(error) = self.ensure_component_ready(index)
                    && (matches!(&error, HostError::Cancelled(_)) || !self.components[index].disabled) {
                    return Err(error);
                }
                // A failed recovery that disabled its provider keeps the
                // existing target-matched unavailable/partial-result path.
            }
            Ok(())
        })();
        self.native_cancellation = previous_cancellation;
        if let Err(error) = recovery {
            return Err(match error {
                HostError::Cancelled(_) => DocumentParseError::Cancelled {
                    document_id: request.context.document_id.clone(),
                    document_revision: request.context.document_revision,
                    stage: DocumentParseStage::Start,
                },
                error => error.into(),
            });
        }
        check_cancelled(&request.context, &config.cancellation, DocumentParseStage::Start)?;
        let transaction = self.begin_parse(
            &request.project_uri,
            &request.context.document_id,
            request.context.document_revision,
        )?;
        let dynamic_savepoint = match self
            .dynamic_syntax_registry
            .as_ref()
            .map(|registry| {
                registry.savepoint(
                    &request.context.document_id,
                    request.context.document_revision,
                )
            })
            .transpose()
        {
            Ok(savepoint) => savepoint,
            Err(error) => {
                let _ = transaction.cancel();
                return Err(HostError::from(error).into());
            }
        };

        if let Err(error) =
            self.begin_incremental_document(&transaction, Arc::from(request.source.original()))
        {
            let _ = transaction.cancel();
            return Err(error.into());
        }

        let previous_cancellation = self
            .native_cancellation
            .replace(config.cancellation.clone());
        let function_namespace_complete = self.native_function_namespace_complete
            && config.structure.expression.function_namespace_complete;
        let previous_namespace = std::mem::replace(
            &mut self.native_function_namespace_complete,
            function_namespace_complete,
        );
        let previous_dependencies = self.native_dependency_unavailable.replace(Vec::new());
        let previous_receipts = self.semantic_receipts.replace(
            super::semantic_proof::ReceiptRegistry::with_sequence(self.semantic_receipt_sequence.clone()),
        );
        // A document fence exists even without an editing provider. Editing
        // observations and semantic transfers share lifetime, not authority.
        let session = self.new_editor_session(&request);
        let declaration_fence = Arc::clone(&session.fence);
        let transfer_fence = self.transfer_fence(Arc::clone(&session.fence));
        let editor_session=if self.editor_routes().is_empty(){None}else{Some(session)};
        let previous_editor=std::mem::replace(&mut self.editor_session,editor_session);
        let previous_project = self.project_declarations.take();
        let parsed = match structure_preparation {
            Some(observer) => self.parse_document_uncommitted_observed(
                &transaction,
                &request,
                &config,
                Some(observer),
            ),
            None => self.parse_document_uncommitted(&transaction, &request, &config),
        };
        let editor_completions=self.editor_session.take().map(|s|s.batches).unwrap_or_default();
        self.editor_session=previous_editor;
        self.native_cancellation = previous_cancellation;
        self.semantic_receipts = previous_receipts;
        self.native_function_namespace_complete = previous_namespace;
        let dependency_unavailable = std::mem::replace(
            &mut self.native_dependency_unavailable,
            previous_dependencies,
        )
        .unwrap_or_default();
        let project_frame = self.project_declarations.take();
        self.project_declarations = previous_project;
        let parsed = match parsed {
            Ok(parsed) => parsed,
            Err(error) => {
                self.finish_incremental_document(
                    &request.context.document_id,
                    request.context.document_revision,
                    false,
                );
                self.rollback_document(&transaction, dynamic_savepoint.as_ref())?;
                return Err(error);
            }
        };

        if let Err(error) = check_cancelled(
            &request.context,
            &config.cancellation,
            DocumentParseStage::Commit,
        ) {
            self.finish_incremental_document(
                &request.context.document_id,
                request.context.document_revision,
                false,
            );
            self.rollback_document(&transaction, dynamic_savepoint.as_ref())?;
            return Err(error);
        }

        // Validate native records while the final frozen registry is still live.
        // Do not publish any record if the document commit later fails.
        let gathered = (|| -> Result<Option<super::DeclarationExports>, HostError> {
            let Some(frame) = &project_frame else { return Ok(None); };
            let annotations = self.dynamic_syntax_registry.as_ref().ok_or(HostError::DynamicSyntaxUnavailable)?
                .native_bindings(&request.context.document_id, request.context.document_revision)?;
            let frame = frame.lock().map_err(|_| super::project_declarations::invalid("project declaration arena poisoned"))?;
            frame.finish(annotations, &super::project_declarations::ProviderStamp::capture(self),
                parsed.component_failures.is_empty() && parsed.fault_regions.is_empty() && parsed.macro_dependencies_complete
                    && !dependency_unavailable.iter().any(|region|region.kind==DependencyUnavailableKind::SourceMacro))
                .map(Some).map_err(super::project_declarations::invalid)
        })();
        let declaration_exports = match gathered {
            Ok(exports) => exports,
            Err(error) => {
                self.finish_incremental_document(&request.context.document_id, request.context.document_revision, false);
                self.rollback_document(&transaction, dynamic_savepoint.as_ref())?;
                return Err(error.into());
            }
        };
        let project_cache_ready = project_frame.as_ref().is_none_or(|frame| frame.lock().ok()
            .is_some_and(|frame| !frame.project_mode || frame.imports_complete));
        let state = if let Some(slot) = deferred {
            // Read-only consumers use the frozen snapshot in the result.
            // Neither prepass registrations nor caches may escape a losing
            // attempt through the mutable host while publication is pending.
            self.finish_incremental_document(
                &request.context.document_id,
                request.context.document_revision,
                false,
            );
            if let (Some(registry), Some(base)) =
                (&self.dynamic_syntax_registry, &dynamic_savepoint)
            {
                registry.abort_document_to(base).map_err(HostError::from)?;
            }
            let summary = CommitSummary {
                writes: 0,
                read_write_set: transaction.read_write_set().map_err(HostError::from)?,
            };
            *slot = Some(DocumentCommit {
                providers: self.completion_type_certificate(),
                transaction,
                cancellation: config.cancellation,
            });
            summary
        } else {
            let state = match transaction.commit() {
                Ok(state) => state,
                Err(error) => {
                    self.finish_incremental_document(
                        &request.context.document_id,
                        request.context.document_revision,
                        false,
                    );
                    self.rollback_document(&transaction, dynamic_savepoint.as_ref())?;
                    return Err(HostError::from(error).into());
                }
            };

            self.allow_body_cache_publication(
                parsed
                    .semantic_proofs
                    .authenticates_result(&parsed.ast, &parsed.source),
            );
            self.finish_incremental_document(
                &request.context.document_id,
                request.context.document_revision,
                project_cache_ready
                    && parsed.macro_dependencies_complete
                    && parsed.component_failures.is_empty()
                    && parsed.fault_regions.is_empty()
                    && dependency_unavailable.is_empty(),
            );
            state
        };

        Ok(DocumentParseResult {
            dynamic_syntax: parsed.dynamic_syntax,
            declaration_calls: parsed.declaration_calls,
            declaration_locations: declaration_exports.as_ref().map(|exports| exports.locations(declaration_fence)),
            declaration_exports,
            transfer_fence,
            editor_completions,
            static_name_rename: self.static_name_rename_certificate(),
            function_namespace_complete,
            dependency_unavailable: dependency_unavailable.clone(),
            execution_status: if parsed.macro_dependencies_complete && parsed.fault_regions.is_empty()
                && dependency_unavailable.is_empty()
            {
                DocumentExecutionStatus::Complete
            } else {
                DocumentExecutionStatus::Partial
            },
            fault_regions: parsed.fault_regions,
            source: parsed.source,
            raw_tree: parsed.raw_tree,
            syntax: parsed.syntax,
            ast: parsed.ast,
            functions: parsed.functions,
            effects: parsed.effects,
            text_macro_decision: parsed.text_macro_decision,
            tree_macro_decision: parsed.tree_macro_decision,
            ast_macro_decision: parsed.ast_macro_decision,
            text_macro_calls: parsed.text_macro_calls,
            tree_macro_calls: parsed.tree_macro_calls,
            ast_macro_calls: parsed.ast_macro_calls,
            syntax_calls: parsed.syntax_calls,
            component_failures: parsed.component_failures,
            state,
            semantic_proofs: parsed.semantic_proofs,
        })
    }

    fn parse_document_uncommitted(
        &mut self,
        transaction: &ParseTransaction,
        request: &DocumentParseRequest,
        config: &DocumentParserConfig,
    ) -> Result<UncommittedDocument, DocumentParseError> {
        self.parse_document_uncommitted_observed(transaction, request, config, None)
    }

    fn parse_document_uncommitted_observed(
        &mut self,
        transaction: &ParseTransaction,
        request: &DocumentParseRequest,
        config: &DocumentParserConfig,
        structure_preparation: Option<
            &mut dyn for<'p> FnMut(skript_parser::StructurePreparationEvent<'p>),
        >,
    ) -> Result<UncommittedDocument, DocumentParseError> {
        let document_state = transaction.savepoint().map_err(HostError::from)?;
        let document_dynamic = self
            .dynamic_syntax_registry
            .as_ref()
            .map(|registry| {
                registry.savepoint(
                    &request.context.document_id,
                    request.context.document_revision,
                )
            })
            .transpose()
            .map_err(HostError::from)?;
        check_cancelled(
            &request.context,
            &config.cancellation,
            DocumentParseStage::TextMacro,
        )?;
        #[cfg(test)]
        let measurement = self.measurement_scope("document.text_macro");
        let TextMacroResult {
            decision: text_macro_decision,
            source,
            effects: text_effects,
            calls: text_macro_calls,
            failures: text_failures,
        } = self
            .expand_text_in_parse(
                transaction,
                TextMacroRequest {
                    context: request.context.clone(),
                    source: request.source.clone(),
                },
            )
            .map_err(|error| {
                document_host_error(error, &request.context, DocumentParseStage::TextMacro)
            })?;
        #[cfg(test)]
        drop(measurement);

        let global_macro_fault = !text_failures.is_empty();
        if global_macro_fault {
            transaction
                .rollback_to(&document_state)
                .map_err(HostError::from)?;
            if let (Some(registry), Some(savepoint)) =
                (&self.dynamic_syntax_registry, &document_dynamic)
            {
                registry.rollback_to(savepoint).map_err(HostError::from)?;
            }
        }
        check_cancelled(
            &request.context,
            &config.cancellation,
            DocumentParseStage::RawTree,
        )?;
        let raw_options = config.raw_tree.unwrap_or_else(|| self.raw_tree_options());
        #[cfg(test)]
        let measurement = self.measurement_scope("document.raw_tree");
        let raw_tree = parse_raw_tree(&source, raw_options);
        #[cfg(test)]
        drop(measurement);

        check_cancelled(
            &request.context,
            &config.cancellation,
            DocumentParseStage::TreeMacro,
        )?;
        #[cfg(test)]
        let measurement = self.measurement_scope("document.tree_macro");
        let TreeMacroResult {
            decision: tree_macro_decision,
            source,
            tree: raw_tree,
            effects: tree_effects,
            calls: tree_macro_calls,
            failures: tree_failures,
            declaration_calls:macro_declaration_calls,declaration_failures:macro_declaration_failures,
            discovery_complete:macro_dependencies_complete,unavailable:macro_unavailable,unavailable_all:_,
        } = if global_macro_fault {
            TreeMacroResult {
                declaration_calls:Vec::new(),declaration_failures:Vec::new(),discovery_complete:false,
                unavailable:Vec::new(),unavailable_all:false,
                decision: HookDecision::ContinueProcessing,
                source,
                tree: raw_tree,
                effects: empty_effects(),
                calls: Vec::new(),
                failures: Vec::new(),
            }
        } else {
            self.expand_tree_in_parse(
                transaction,
                TreeMacroRequest {
                    context: request.context.clone(),
                    source,
                    tree: raw_tree,
                },
            )
            .map_err(|error| {
                document_host_error(error, &request.context, DocumentParseStage::TreeMacro)
            })?
        };
        #[cfg(test)]
        drop(measurement);

        check_cancelled(
            &request.context,
            &config.cancellation,
            DocumentParseStage::DocumentDeclarations,
        )?;
        let mut fault_regions = document_fault_regions(&source, &text_failures, "Preprocess")?;
        fault_regions.extend(document_fault_regions(
            &source,
            &tree_failures,
            "TreeMacro",
        )?);
        if let Some(regions)=self.native_dependency_unavailable.as_mut(){regions.extend(macro_unavailable.iter().cloned());}
        let mut syntax_tree = raw_tree.clone();
        for node in &mut syntax_tree.nodes {
            let node_span = mapped_span_to_wit(node.span.clone());
            if global_macro_fault
                || macro_unavailable.iter().any(|region|macro_dependency_covers_node(&region.span,&node_span))
                || fault_regions
                    .iter()
                    .any(|region| fault_contains(&region.span, &node_span))
            {
                node.kind = skript_parser::RawNodeKind::Invalid;
            }
        }
        // Share the already masked native tree with invocation leases; do not
        // clone its node arena merely to expose bounded declaration queries.
        let mut syntax_tree = Arc::new(syntax_tree);
        let mut declaration_effects = empty_effects();
        let mut declaration_calls = macro_declaration_calls;
        let mut declaration_failures = Vec::new();
        if !global_macro_fault {
            self.begin_project_declarations(request, &config.declarations).map_err(|error|
                document_host_error(error, &request.context, DocumentParseStage::DocumentDeclarations))?;
        }
        if !global_macro_fault
            && let Some(prepared) = self.prepare_document_declarations(
                transaction, &request.context, &source, Arc::clone(&syntax_tree),
            ).map_err(|error| document_host_error(
                error, &request.context, DocumentParseStage::DocumentDeclarations,
            ))?
        {
            declaration_effects = prepared.effects;
            declaration_calls.extend(prepared.calls);
            declaration_failures = prepared.failures;
        }
        check_cancelled(&request.context, &config.cancellation, DocumentParseStage::DocumentDeclarations)?;
        fault_regions.extend(document_fault_regions(&source, &declaration_failures, "DocumentDeclarations")?);
        for node in &mut Arc::make_mut(&mut syntax_tree).nodes {
            let span = mapped_span_to_wit(node.span.clone());
            if fault_regions.iter().any(|region| fault_contains(&region.span, &span)) {
                node.kind = skript_parser::RawNodeKind::Invalid;
            }
        }
        // Freeze after all declaration providers finish. Recoverable body errors
        // remain diagnostics and never make the prototype executable or pure.
        let dynamic_syntax = Arc::new(self.dynamic_syntax_snapshot(transaction)?);
        check_cancelled(&request.context, &config.cancellation, DocumentParseStage::Syntax)?;
        #[cfg(test)]
        let measurement = self.measurement_scope("document.structure_syntax_total");
        let parsed = self.parse_structures_in_parse_observed(
            transaction,
            request.context.clone(),
            StructureParseRequest {
                source: &source,
                tree: &syntax_tree,
                context: ExpressionParseContext::default(),
            },
            config.structure.clone(),
            &config.imported_functions,
            structure_preparation,
            true,
        );
        #[cfg(test)]
        drop(measurement);
        let WasmStructureParseResult {
            document: mut syntax,
            functions,
            effects: syntax_effects,
            calls: syntax_calls,
            failures: syntax_failures,
        } = parsed.map_err(|error| {
            if skript_parser::parse_cancellation(&error).is_some() {
                DocumentParseError::Cancelled {
                    document_id: request.context.document_id.clone(),
                    document_revision: request.context.document_revision,
                    stage: DocumentParseStage::Syntax,
                }
            } else {
                error.into()
            }
        })?;
        check_cancelled(
            &request.context,
            &config.cancellation,
            DocumentParseStage::Syntax,
        )?;

        check_cancelled(
            &request.context,
            &config.cancellation,
            DocumentParseStage::AstMacro,
        )?;
        for region in &fault_regions {
            let range = ParserTextRange::new(
                region.span.virtual_range.start as usize,
                region.span.virtual_range.end as usize,
            );
            if range.is_valid_for(source.virtual_source()) {
                syntax.diagnostics.push(skript_parser::StructureDiagnostic {
                    raw_node_id: None,
                    kind: skript_parser::StructureDiagnosticKind::ExtensionFault,
                    span: MatchSpan {
                        local_range: range,
                        mapped: source.map_range(range).map_err(|error| {
                            HostError::SourceMapping {
                                message: error.to_string(),
                            }
                        })?,
                    },
                    message: region.fault.to_string(),
                });
            }
        }
        #[cfg(test)]
        let measurement = self.measurement_scope("document.ast_conversion");
        let ast = ast_tree::from_structure_document(&source, &syntax);
        let current_headers=self.semantic_receipts.as_ref().map(|r|r.entry_scopes.current_headers(self)).unwrap_or_default();
        if let Some(registry)=self.semantic_receipts.as_mut() {
            registry.entry_scopes.bind_native(super::semantic_proof::entry_scopes::source_identity(&source),&syntax,&ast,&current_headers);
        }
        #[cfg(test)]
        drop(measurement);
        #[cfg(test)]
        let measurement = self.measurement_scope("document.semantic_proof");
        let semantic_proofs = super::semantic_proof::SemanticProofRegistry::capture(
            &ast,
            self.semantic_receipts.as_ref(),
            &syntax_calls,
        ).bind_source(&source);
        #[cfg(test)]
        drop(measurement);
        #[cfg(test)]
        let measurement = self.measurement_scope("document.ast_macro");
        let AstMacroResult {
            decision: ast_macro_decision,
            source,
            tree: ast,
            effects: ast_effects,
            calls: ast_macro_calls,
            failures: ast_failures,
        } = if global_macro_fault {
            AstMacroResult {
                decision: HookDecision::ContinueProcessing,
                source,
                tree: ast,
                effects: empty_effects(),
                calls: Vec::new(),
                failures: Vec::new(),
            }
        } else {
            self.expand_ast_in_parse(
                transaction,
                AstMacroRequest {
                    context: request.context.clone(),
                    source,
                    tree: ast,
                },
            )
            .map_err(|error| {
                document_host_error(error, &request.context, DocumentParseStage::AstMacro)
            })?
        };
        #[cfg(test)]
        drop(measurement);

        check_cancelled(
            &request.context,
            &config.cancellation,
            DocumentParseStage::AstMacro,
        )?;
        fault_regions.extend(document_fault_regions(&source, &syntax_failures, "Syntax")?);
        fault_regions.extend(document_fault_regions(&source, &ast_failures, "AstMacro")?);
        let mut effects = empty_effects();
        merge_effects(&mut effects, text_effects);
        merge_effects(&mut effects, tree_effects);
        merge_effects(&mut effects, declaration_effects);
        merge_effects(&mut effects, syntax_effects);
        merge_effects(&mut effects, ast_effects);
        let mut component_failures = text_failures;
        component_failures.extend(tree_failures);
        component_failures.extend(macro_declaration_failures);
        component_failures.extend(declaration_failures);
        component_failures.extend(syntax_failures);
        component_failures.extend(ast_failures);

        if global_macro_fault {
            transaction
                .rollback_to(&document_state)
                .map_err(HostError::from)?;
            effects.context_updates.clear();
            effects.parse_requests.clear();
            effects.parse_results.clear();
        }
        Ok(UncommittedDocument {
            macro_dependencies_complete,
            dynamic_syntax,
            declaration_calls,
            fault_regions,
            source,
            raw_tree,
            syntax,
            ast,
            semantic_proofs,
            functions,
            effects,
            text_macro_decision,
            tree_macro_decision,
            ast_macro_decision,
            text_macro_calls,
            tree_macro_calls,
            ast_macro_calls,
            syntax_calls,
            component_failures,
        })
    }

    fn rollback_document(
        &self,
        transaction: &ParseTransaction,
        dynamic_savepoint: Option<&DynamicSyntaxSavepoint>,
    ) -> Result<(), HostError> {
        let dynamic_result = match (&self.dynamic_syntax_registry, dynamic_savepoint) {
            (Some(registry), Some(savepoint)) => registry.abort_document_to(savepoint),
            _ => Ok(()),
        };
        let state_result = transaction.cancel();
        dynamic_result?;
        state_result?;
        Ok(())
    }
}

/// The tentative writes of one staged document. A cancellation, a newer
/// document revision or a conflicting write prevents publication.
pub struct DocumentCommit {
    providers: super::CompletionTypeCertificate,
    transaction: ParseTransaction,
    cancellation: DocumentCancellationToken,
}

impl DocumentCommit {
    /// Publish once, after the session has checked the owning attempt.
    pub fn commit(self, host: &mut ParserHost) -> Result<CommitSummary, HostError> {
        // The provider fence is independent of per-document editor sessions.
        if self.cancellation.is_cancelled()
            || !self.providers.is_current()
            || !Arc::ptr_eq(&self.providers.0, &host.completion_types.0)
        {
            return Err(skript_parser::ParseCancelled.into());
        }
        Ok(self.transaction.commit()?)
    }
}

fn document_host_error(
    error: HostError,
    context: &InvocationContext,
    stage: DocumentParseStage,
) -> DocumentParseError {
    if skript_parser::parse_cancellation(&error).is_some() {
        DocumentParseError::Cancelled {
            document_id: context.document_id.clone(),
            document_revision: context.document_revision,
            stage,
        }
    } else {
        error.into()
    }
}

fn check_cancelled(
    context: &InvocationContext,
    cancellation: &DocumentCancellationToken,
    stage: DocumentParseStage,
) -> Result<(), DocumentParseError> {
    if cancellation.is_cancelled() {
        return Err(DocumentParseError::Cancelled {
            document_id: context.document_id.clone(),
            document_revision: context.document_revision,
            stage,
        });
    }
    Ok(())
}

fn document_fault_regions(
    source: &MappedSource,
    failures: &[ComponentFailure],
    phase: &str,
) -> Result<Vec<ExtensionFaultRegion>, HostError> {
    let mut regions = Vec::new();
    for failure in failures {
        let span = match &failure.affected_span {
            Some(span) => span.clone(),
            None => mapped_span_to_wit(
                source
                    .map_range(ParserTextRange::new(0, source.virtual_source().len()))
                    .map_err(|error| HostError::SourceMapping {
                        message: error.to_string(),
                    })?,
            ),
        };
        regions.push(ExtensionFaultRegion {
            fault: extension_failure(failure, phase.to_owned(), "source region".to_owned()),
            span,
        });
    }
    Ok(regions)
}

/// Negative macro evidence masks a whole native node only when its complete
/// original extent is covered. A transformed ancestor has several origins; one
/// contained child fragment must never erase that ancestor and its siblings.
fn macro_dependency_covers_node(affected:&MappedSpan,node:&MappedSpan)->bool {
    if node.origins.is_empty() {return false;}
    let mut ranges=affected.origins.iter().map(|o|(o.original_range.start,o.original_range.end)).collect::<Vec<_>>();
    ranges.sort_unstable();
    node.origins.iter().all(|origin| {
        let start=origin.original_range.start;let end=origin.original_range.end;
        if start==end {return ranges.iter().any(|(a,b)|*a<=start&&start<=*b);}
        let mut covered=start;
        for (a,b) in &ranges {
            if *b<=covered {continue;}
            if *a>covered {return false;}
            covered=covered.max(*b);if covered>=end {return true;}
        }
        false
    })
}

fn fault_contains(fault: &MappedSpan, node: &MappedSpan) -> bool {
    fault.origins.iter().any(|affected| {
        node.origins.iter().any(|origin| {
            affected.original_range.start <= origin.original_range.start
                && origin.original_range.end <= affected.original_range.end
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::HostConfig;

    #[test]
    fn source_macro_coverage_does_not_mask_an_ancestor_with_only_one_affected_fragment() {
        let source=MappedSource::identity("abcdefghijkl");
        let span=|a,b|mapped_span_to_wit(source.map_range(ParserTextRange::new(a,b)).unwrap());
        let affected=span(4,8);let child=span(4,8);
        let mut ancestor=span(0,12);ancestor.origins=vec![span(0,4).origins[0].clone(),child.origins[0].clone(),span(8,12).origins[0].clone()];
        assert!(!macro_dependency_covers_node(&affected,&ancestor));
        assert!(macro_dependency_covers_node(&affected,&child));
        let mut contiguous=affected.clone();contiguous.origins=vec![span(4,6).origins[0].clone(),span(6,8).origins[0].clone()];
        assert!(macro_dependency_covers_node(&contiguous,&child),"adjacent fragments cover the original child");
        contiguous.origins=vec![span(4,5).origins[0].clone(),span(7,8).origins[0].clone()];
        assert!(!macro_dependency_covers_node(&contiguous,&child),"a gap is not full coverage");
        assert!(macro_dependency_covers_node(&span(0,12),&ancestor),"whole-document fallback still masks all origins");
    }

    fn native_test_host() -> ParserHost {
        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data/type-parser-versions/skript-2.16.2-java25");
        ParserHost::new(
            include_bytes!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../artifacts/core-library.wasm"
            )),
            HostConfig {
                syntax_catalog: Some(Arc::new(ssg::load(fixture).unwrap().into_catalog())),
                ..HostConfig::default()
            },
        )
        .unwrap()
    }

    #[test]
    fn standalone_namespace_recovery_does_not_accumulate_document_dependency_regions() {
        let mut host = native_test_host();
        assert!(host.native_dependency_unavailable.is_none());
        let text = "on load:\n    absent_namespace_call()\n    send 2 to console\n";
        for revision in 510..513 {
            let request = DocumentParseRequest::new(
                "file:///workspace",
                "file:///namespace-standalone.sk",
                revision,
                text,
            );
            let transaction = host
                .begin_parse(&request.project_uri, &request.context.document_id, revision)
                .unwrap();
            let source = MappedSource::identity(text);
            let tree = parse_raw_tree(&source, RawTreeOptions::for_skript_version(2, 16));
            let unavailable = tree
                .nodes
                .iter()
                .find(|node| node.text == "absent_namespace_call()")
                .unwrap()
                .id;
            let mut config = StructureParserConfig::default();
            config.expression.function_namespace_complete = false;
            let result = host
                .parse_structures_in_parse(
                    &transaction,
                    request.context,
                    StructureParseRequest {
                        source: &source,
                        tree: &tree,
                        context: ExpressionParseContext::default(),
                    },
                    config,
                )
                .unwrap();
            assert!(result.failures.is_empty());
            assert!(result.document.diagnostics.is_empty());
            let skript_parser::StructureDocumentNode::Structure(matches) =
                &result.document.roots[0]
            else {
                panic!("Event must remain claimed")
            };
            let skript_parser::StructureBody::Trigger(body) =
                &matches.selected.as_ref().unwrap().body
            else {
                panic!("Event body must be parsed")
            };
            assert!(body.iter().any(|node| matches!(node, skript_parser::SectionBodyNode::Unclaimed(id) if *id == unavailable)));
            assert!(
                host.native_dependency_unavailable.is_none(),
                "standalone observations have no document collector"
            );
            assert!(
                host.native_function_namespace_complete,
                "standalone policy restored"
            );
            transaction.cancel().unwrap();
        }
        let mut config = DocumentParserConfig::default();
        config.structure.expression.function_namespace_complete = false;
        let result = host
            .parse_document(
                DocumentParseRequest::new(
                    "file:///workspace",
                    "file:///namespace-standalone.sk",
                    513,
                    text,
                ),
                config,
            )
            .unwrap();
        assert_eq!(
            result.dependency_unavailable.len(),
            1,
            "only the current document contributes regions"
        );
        assert_eq!(
            result.dependency_unavailable[0].name,
            "absent_namespace_call"
        );
        assert!(host.native_dependency_unavailable.is_none());
        let complete = host
            .parse_document(
                DocumentParseRequest::new(
                    "file:///workspace",
                    "file:///namespace-standalone.sk",
                    514,
                    "on load:\n    send 2 to console\n",
                ),
                DocumentParserConfig::default(),
            )
            .unwrap();
        assert!(complete.dependency_unavailable.is_empty());
        assert!(host.native_dependency_unavailable.is_none());
    }

    fn native_token(budget: usize) -> DocumentCancellationToken {
        DocumentCancellationToken {
            native_probe_budget: Some(Arc::new(AtomicUsize::new(budget))),
            ..DocumentCancellationToken::new()
        }
    }

    #[test]
    fn native_cancellation_stops_direct_dispatch_before_the_first_guest() {
        use crate::host::{DispatchRequest, DispatchTarget, HookPayload, HookPhase};

        let mut host = native_test_host();
        let request =
            DocumentParseRequest::new("file:///workspace", "file:///native-dispatch.sk", 1, "");
        let transaction = host
            .begin_parse(&request.project_uri, &request.context.document_id, 1)
            .unwrap();
        let dispatch = || DispatchRequest {
            context: request.context.clone(),
            target: DispatchTarget::ParseStage,
            phase: HookPhase::Document,
            payload: HookPayload::Document(
                crate::bindings::nlaocs::skript_parser_addon::types::DocumentPayload {
                    text: String::new(),
                },
            ),
        };
        for component in &mut host.components {
            component.store.set_fuel(0).unwrap();
        }
        let token = DocumentCancellationToken::new();
        token.cancel();
        host.native_cancellation = Some(token);
        let error = host
            .dispatch_with_transaction(&transaction, dispatch())
            .unwrap_err();
        assert!(matches!(error, HostError::Cancelled(_)), "{error:?}");
        for component in &host.components {
            // prepare_store would replenish fuel before entering a guest.
            assert_eq!(component.store.get_fuel().unwrap(), 0);
            assert!(component.store.data().invocation.is_none());
            assert!(component.store.data().dynamic_syntax_update.is_none());
        }
        assert!(transaction.read_write_set().unwrap().writes.is_empty());
        transaction.savepoint().unwrap();

        // Prove the same target has a callable guest rather than an empty registry.
        host.native_cancellation = None;
        let control = host
            .dispatch_with_transaction(&transaction, dispatch())
            .unwrap();
        assert!(control.fault.is_none());
        assert!(control.failures.is_empty());
        assert_eq!(control.calls.len(), 1);
        assert_eq!(control.calls[0].component_id, "nlaocs.core-library");
        assert!(host.components[0].store.get_fuel().unwrap() > 0);
        transaction.cancel().unwrap();
    }

    #[test]
    fn builtin_additional_parse_shares_native_cancellation_with_its_new_session() {
        use crate::host::{ParseRequest, SubscriptionRegistry, WitParseResultStatus, WitTextRange};

        let mut host = native_test_host();
        // No guest dispatch can observe cancellation in this test. Only the
        // request entry and the new native ExpressionSession have probes.
        host.registry = SubscriptionRegistry::default();
        for component in &mut host.components {
            component.store.set_fuel(0).unwrap();
        }
        let document =
            DocumentParseRequest::new("file:///workspace", "file:///native-additional.sk", 1, "1");
        let transaction = host
            .begin_parse(&document.project_uri, &document.context.document_id, 1)
            .unwrap();
        let request = ParseRequest {
            request_id: 1,
            parser_id: skript_parser::HOST_EXPRESSION_PARSER_ID.to_owned(),
            input: "1".to_owned(),
            expected_types: Vec::new(),
            span: MappedSpan {
                virtual_range: WitTextRange { start: 0, end: 1 },
                origins: Vec::new(),
            },
            options: Vec::new(),
        };
        let token = native_token(1);
        host.native_cancellation = Some(token.clone());
        let next_token = host.next_parse_result_token;
        let error = host
            .execute_parse_requests(&transaction, None, &document.context, None, vec![request.clone()])
            .unwrap_err();
        assert!(
            matches!(
                error,
                HostError::ExpressionParser(skript_parser::ExpressionParseError::Cancelled(_))
            ),
            "{error:?}"
        );
        assert!(token.is_cancelled());
        assert!(host.active_parse_requests.is_empty());
        assert_eq!(host.next_parse_result_token, next_token);
        for component in &host.components {
            assert_eq!(component.store.get_fuel().unwrap(), 0);
            assert!(component.store.data().invocation.is_none());
        }
        assert!(transaction.read_write_set().unwrap().writes.is_empty());

        // The builtin request is otherwise valid and returns ordinary no-match
        // data without any registered leaf parser. Cancellation must be an Err.
        host.native_cancellation = None;
        let control = host
            .execute_parse_requests(&transaction, None, &document.context, None, vec![request])
            .unwrap();
        assert_eq!(control.len(), 1);
        assert!(matches!(
            control[0].wire.status,
            WitParseResultStatus::Failed
        ));
        assert_eq!(host.next_parse_result_token, next_token + 1);
        assert!(host.active_parse_requests.is_empty());
        transaction.cancel().unwrap();
    }

    #[test]
    fn native_probe_cancellation_in_tree_macro_restores_scope_and_next_revision() {
        let mut host = native_test_host();
        let token = native_token(0);
        let prepared = std::cell::Cell::new(false);
        let mut observer = |event: skript_parser::StructurePreparationEvent<'_>| {
            if matches!(
                event,
                skript_parser::StructurePreparationEvent::Headers { .. }
            ) {
                prepared.set(true);
            }
        };
        let error = host
            .parse_document_with_preparation(
                DocumentParseRequest::new(
                    "file:///workspace",
                    "file:///early-native-cancel.sk",
                    1,
                    "on join:\n    message \"hello\"\n",
                ),
                DocumentParserConfig {
                    cancellation: token.clone(),
                    ..Default::default()
                },
                &mut observer,
            )
            .unwrap_err();
        assert!(
            matches!(
                error,
                DocumentParseError::Cancelled {
                    stage: DocumentParseStage::TreeMacro,
                    ..
                }
            ),
            "{error:?}"
        );
        assert!(token.is_cancelled());
        assert!(
            !prepared.get(),
            "early traversal cancellation must precede Syntax preparation"
        );
        assert!(host.native_cancellation.is_none());
        assert!(host.active_parse_requests.is_empty());
        for component in &host.components {
            assert!(component.store.data().invocation.is_none());
            assert!(component.store.data().dynamic_syntax_update.is_none());
            assert!(!component.disabled);
        }
        let next = host
            .parse_document(
                DocumentParseRequest::new(
                    "file:///workspace",
                    "file:///early-native-cancel.sk",
                    2,
                    "on load:\n    send 1 to console\n",
                ),
                DocumentParserConfig::default(),
            )
            .unwrap();
        assert!(next.component_failures.is_empty());
        assert!(next.syntax.diagnostics.is_empty());
        assert!(host.native_cancellation.is_none());
    }

    #[test]
    fn native_cancellation_unwinds_nested_syntax_and_allows_the_next_revision() {
        let mut host = native_test_host();
        let sources = [
            "on join:\n    message \"hello\"\n",
            "function local(n: number) :: number:\n    return {_n}\non load:\n    send local(log(8)) to console\n",
            "command /canceltest:\n    trigger:\n        if 1 is 1:\n            send log(8) to console\n",
        ];
        let mut revision = 0;
        for (index, source) in sources.into_iter().enumerate() {
            revision += 1;
            let token = native_token(usize::MAX);
            // The cancellation scope includes preprocessing and TreeMacro probes.
            // Measure only probes after actual accepted headers, while bodies are
            // still pending, so this test targets nested Syntax cancellation.
            let header_budget = std::cell::Cell::new(None);
            let mut baseline_observer = |event: skript_parser::StructurePreparationEvent<'_>| {
                if let skript_parser::StructurePreparationEvent::Headers { headers, .. } = event {
                    assert!(
                        !headers.is_empty(),
                        "accepted headers must precede body parsing"
                    );
                    let remaining = token
                        .native_probe_budget
                        .as_ref()
                        .unwrap()
                        .load(Ordering::Relaxed);
                    assert!(header_budget.replace(Some(remaining)).is_none());
                }
            };
            let baseline = host
                .parse_document_with_preparation(
                    DocumentParseRequest::new(
                        "file:///workspace",
                        "file:///native-cancel.sk",
                        revision,
                        source,
                    ),
                    DocumentParserConfig {
                        cancellation: token.clone(),
                        ..Default::default()
                    },
                    &mut baseline_observer,
                )
                .unwrap();
            assert!(host.native_cancellation.is_none());
            assert!(baseline.component_failures.is_empty());
            assert!(
                baseline.syntax.diagnostics.is_empty(),
                "{source}\n{:#?}",
                baseline.syntax.diagnostics
            );
            assert_eq!(baseline.functions.len(), usize::from(index == 1));
            let probes = header_budget
                .get()
                .expect("actual Headers checkpoint must run")
                - token
                    .native_probe_budget
                    .as_ref()
                    .unwrap()
                    .load(Ordering::Relaxed);
            assert!(probes > 2);
            for budget in [0, probes / 2, probes - 1] {
                revision += 1;
                let token = native_token(usize::MAX);
                let armed = std::cell::Cell::new(false);
                let mut observer = |event: skript_parser::StructurePreparationEvent<'_>| {
                    if let skript_parser::StructurePreparationEvent::Headers { headers, .. } = event
                    {
                        assert!(!headers.is_empty());
                        assert!(
                            !armed.replace(true),
                            "budget must arm once after accepted headers"
                        );
                        token
                            .native_probe_budget
                            .as_ref()
                            .unwrap()
                            .store(budget, Ordering::Relaxed);
                    }
                };
                let started = std::time::Instant::now();
                let error = host
                    .parse_document_with_preparation(
                        DocumentParseRequest::new(
                            "file:///workspace",
                            "file:///native-cancel.sk",
                            revision,
                            source,
                        ),
                        DocumentParserConfig {
                            cancellation: token.clone(),
                            ..Default::default()
                        },
                        &mut observer,
                    )
                    .unwrap_err();
                assert!(
                    armed.get(),
                    "cancellation must occur after actual header preparation"
                );
                println!(
                    "native-cancel,{index},{budget},{probes},{},cancelled",
                    started.elapsed().as_nanos()
                );
                assert!(
                    matches!(
                        error,
                        DocumentParseError::Cancelled {
                            stage: DocumentParseStage::Syntax,
                            ..
                        }
                    ),
                    "{error:?}"
                );
                assert!(token.is_cancelled());
                assert!(host.native_cancellation.is_none());
                assert!(host.active_parse_requests.is_empty());
                for component in &host.components {
                    assert!(component.store.data().invocation.is_none());
                    assert!(component.store.data().dynamic_syntax_update.is_none());
                }
                host.dynamic_syntax_registry
                    .as_ref()
                    .unwrap()
                    .begin_document_update("test.cleanup", 0, "file:///native-cancel.sk", revision)
                    .unwrap();
                revision += 1;
                let next = host
                    .parse_document(
                        DocumentParseRequest::new(
                            "file:///workspace",
                            "file:///native-cancel.sk",
                            revision,
                            "on load:\n    send 1 to console\n",
                        ),
                        DocumentParserConfig::default(),
                    )
                    .unwrap();
                assert!(next.component_failures.is_empty());
                assert!(next.syntax.diagnostics.is_empty());
                assert_eq!(next.functions.len(), 0);
                assert!(host.native_cancellation.is_none());
            }
        }
    }

    #[test]
    fn native_interruption_discards_pending_state_and_unfreezes_dynamic_syntax() {
        let mut host = native_test_host();
        host.state_store
            .register_component(
                "test.cleanup",
                &[crate::state::NamespaceDeclaration::private(
                    "native-cancel",
                    "test.cancel.v1",
                    1,
                )],
            )
            .unwrap();
        let request = DocumentParseRequest::new(
            "file:///workspace",
            "file:///native-state.sk",
            1,
            "on load:\n    send log(8) to console\n",
        );
        let transaction = host
            .begin_parse(&request.project_uri, &request.context.document_id, 1)
            .unwrap();
        let registry = host.dynamic_syntax_registry.as_ref().unwrap().clone();
        let savepoint = registry.savepoint(&request.context.document_id, 1).unwrap();
        let mut invocation = transaction.begin_invocation("test.cleanup").unwrap();
        invocation
            .put(
                crate::state::StateScope::Document,
                crate::state::NamespaceVisibility::Private,
                "native-cancel",
                "value",
                crate::state::StateValue::new(
                    "test.cancel.v1",
                    crate::state::StateEncoding::Raw,
                    b"pending".to_vec(),
                ),
            )
            .unwrap();
        invocation.commit().unwrap();
        assert!(!transaction.read_write_set().unwrap().writes.is_empty());
        // This direct uncommitted call intentionally exercises the wrapper's
        // rollback helper below, so install the same native token scope here.
        // Whole-pipeline probes must remain active. Arm cancellation only after
        // actual header acceptance and syntax freeze, before body parsing.
        let token = native_token(usize::MAX);
        let armed = std::cell::Cell::new(false);
        let mut observer = |event: skript_parser::StructurePreparationEvent<'_>| {
            if let skript_parser::StructurePreparationEvent::Headers { headers, .. } = event {
                assert!(!headers.is_empty());
                assert!(!armed.replace(true));
                assert!(
                    matches!(
                        registry.begin_document_update(
                            "test.cleanup",
                            0,
                            &request.context.document_id,
                            1
                        ),
                        Err(DynamicRegistryError::Frozen { .. })
                    ),
                    "the actual syntax registry must already be frozen"
                );
                token
                    .native_probe_budget
                    .as_ref()
                    .unwrap()
                    .store(0, Ordering::Relaxed);
            }
        };
        let previous_cancellation = host.native_cancellation.replace(token.clone());
        let parsed = host.parse_document_uncommitted_observed(
            &transaction,
            &request,
            &DocumentParserConfig {
                cancellation: token.clone(),
                ..Default::default()
            },
            Some(&mut observer),
        );
        host.native_cancellation = previous_cancellation;
        assert!(
            armed.get(),
            "actual Syntax preparation must precede cancellation"
        );
        let error = parsed.err().expect("native parsing must cancel");
        assert!(
            token.is_cancelled(),
            "a native probe must trigger the token"
        );
        assert!(host.native_cancellation.is_none());
        assert!(
            matches!(
                error,
                DocumentParseError::Cancelled {
                    stage: DocumentParseStage::Syntax,
                    ..
                }
            ),
            "{error:?}"
        );
        // The public document wrapper uses this same rollback after any native error.
        host.rollback_document(&transaction, Some(&savepoint))
            .unwrap();
        assert!(matches!(
            transaction.commit(),
            Err(StateError::TransactionClosed)
        ));
        registry
            .begin_document_update("test.cleanup", 0, &request.context.document_id, 1)
            .unwrap();
        let probe = host
            .begin_parse("file:///workspace", &request.context.document_id, 2)
            .unwrap();
        let mut invocation = probe.begin_invocation("test.cleanup").unwrap();
        assert!(
            invocation
                .get(
                    crate::state::StateScope::Document,
                    crate::state::NamespaceVisibility::Private,
                    "native-cancel",
                    "value"
                )
                .unwrap()
                .is_none()
        );
        invocation.rollback();
        probe.cancel().unwrap();
    }

    #[test]
    fn cancellation_after_syntax_freeze_closes_state_and_restores_registry() {
        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../syntax-pattern-parser/tests/data/corpus/multi-addon-2.15.4");
        let catalog = Arc::new(ssg::load(fixture).unwrap().into_catalog());
        let mut host = ParserHost::new(
            include_bytes!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../artifacts/core-library.wasm"
            )),
            HostConfig {
                syntax_catalog: Some(catalog),
                ..HostConfig::default()
            },
        )
        .unwrap();
        host.state_store
            .register_component(
                "test.cleanup",
                &[crate::state::NamespaceDeclaration::private(
                    "cancel-test",
                    "test.cancel.v1",
                    1,
                )],
            )
            .unwrap();
        let request = DocumentParseRequest::new(
            "file:///workspace",
            "file:///cancel.sk",
            1,
            "on load:\n    send 1 to console\n".to_owned(),
        );
        let config = DocumentParserConfig::default();
        let transaction = host
            .begin_parse(&request.project_uri, &request.context.document_id, 1)
            .unwrap();
        let registry = host.dynamic_syntax_registry.as_ref().unwrap().clone();
        let savepoint = registry.savepoint(&request.context.document_id, 1).unwrap();
        host.parse_document_uncommitted(&transaction, &request, &config)
            .unwrap();
        assert!(matches!(
            registry.rollback_to(&savepoint),
            Err(DynamicRegistryError::Frozen { .. })
        ));
        let mut invocation = transaction.begin_invocation("test.cleanup").unwrap();
        invocation
            .put(
                crate::state::StateScope::Document,
                crate::state::NamespaceVisibility::Private,
                "cancel-test",
                "value",
                crate::state::StateValue::new(
                    "test.cancel.v1",
                    crate::state::StateEncoding::Raw,
                    b"pending".to_vec(),
                ),
            )
            .unwrap();
        invocation.commit().unwrap();
        assert!(!transaction.read_write_set().unwrap().writes.is_empty());
        config.cancellation.cancel();
        assert!(matches!(
            check_cancelled(
                &request.context,
                &config.cancellation,
                DocumentParseStage::Commit
            ),
            Err(DocumentParseError::Cancelled {
                stage: DocumentParseStage::Commit,
                ..
            })
        ));
        host.rollback_document(&transaction, Some(&savepoint))
            .unwrap();
        assert!(matches!(
            transaction.commit(),
            Err(StateError::TransactionClosed)
        ));
        registry
            .begin_document_update("test.cleanup", 0, &request.context.document_id, 1)
            .unwrap();
        host.parse_document(
            DocumentParseRequest::new(
                "file:///workspace",
                "file:///cancel.sk",
                2,
                "on load:\n    send 1 to console\n".to_owned(),
            ),
            DocumentParserConfig::default(),
        )
        .unwrap();
        let probe = host
            .begin_parse("file:///workspace", "file:///cancel.sk", 3)
            .unwrap();
        let mut invocation = probe.begin_invocation("test.cleanup").unwrap();
        assert!(
            invocation
                .get(
                    crate::state::StateScope::Document,
                    crate::state::NamespaceVisibility::Private,
                    "cancel-test",
                    "value"
                )
                .unwrap()
                .is_none()
        );
        invocation.rollback();
        probe.cancel().unwrap();
    }
}
