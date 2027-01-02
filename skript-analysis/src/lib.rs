//! Document analysis with a caller-supplied CoreLibrary and verified syntax catalog.
pub mod completion;
pub mod diagnostics;
mod environment;
pub mod evidence;
pub mod navigation;
mod occurrences;
pub mod rename;
mod revision;
pub use occurrences::{
    Access, Binding, ChildRole, Completion, Occurrence, OccurrenceId, ParameterType, Selection,
    Symbol, SymbolId, SymbolKind, ValueEvidence,
};
pub mod source;

pub use diagnostics::{Diagnostic, DiagnosticStage, Rejection, Severity};
pub use environment::{
    Acquisition, AcquisitionStatus, Dataset, Environment, capture_data, read_pin,
};
pub use revision::{Revision, Revisions};

use parser_wasm::{
    DocumentParseError, DocumentParseRequest, DocumentParseResult, DocumentParserConfig, HostError,
    ParserHost, host::SyntaxKind,
};
use skript_parser::{FunctionScope, ImportedFunction, OriginKind, TextRange};
use std::{collections::BTreeMap, sync::Arc};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid project URI")]
    InvalidProject(#[from] url::ParseError),
    #[error("invalid addon data: {0}")]
    Data(String),
    #[error("analysis failed: {0}")]
    Mapping(String),
    #[error("invalid document identifier")]
    InvalidDocument,
    #[error("could not isolate guest storage")]
    Storage(#[from] std::io::Error),
    #[error("document already open")]
    AlreadyOpen,
    #[error("document is not open")]
    Closed,
    #[error("revision counter exhausted")]
    Exhausted,
    #[error(transparent)]
    Parse(#[from] DocumentParseError),
    #[error(transparent)]
    Host(#[from] HostError),
}

struct Document {
    opening: u64,
    source_revision: u64,
    host_revision: Option<u64>,
    version: i32,
    source: Arc<str>,
    active: Option<Revision>,
    // Dropping the slot also revokes access to new edit plans on retained results.
    published: Option<(Arc<Analysis>, Arc<()>)>,
}

/// One host and guest state store per project. No filesystem discovery:
/// the caller supplies the complete set of open inputs.
pub struct Session {
    project: String,
    environment: Arc<Environment>,
    catalog: Arc<syntaxes::Catalog>,
    host: ParserHost,
    // Dropped after the host closes its database handles.
    storage: tempfile::TempDir,
    revisions: Revisions,
    generation: parser_wasm::DocumentCancellationToken,
    documents: BTreeMap<String, Document>,
    native_revision: u64,
}

/// Immutable even after the document is closed. Check with the owning session
/// before using it for a response.
pub struct Analysis {
    input: Revision,
    environment: Arc<Environment>,
    version: i32,
    result: DocumentParseResult,
    analysis: DocumentAnalysis,
    imports: Vec<Definition>,
    import_certificates: Option<Vec<parser_wasm::host::StaticNameRenameCertificate>>,
}

/// Read-only decisions from one completed parse. Build this before substituting
/// an editor recovery tree. All offsets refer to the original UTF-8 input.
pub struct DocumentAnalysis {
    source: Arc<str>,
    diagnostics: Vec<Diagnostic>,
    index: occurrences::Index,
    catalog: Arc<syntaxes::Catalog>,
    editing_lines: BTreeMap<u32, completion::context::Line>,
    entry_scopes: Vec<completion::context::EntryScope>,
    batches: Vec<parser_wasm::host::EditorCompletionBatch>,
    calls: Vec<parser_wasm::host::HookCall>,
    publication: Option<std::sync::Weak<()>>,
    rename_complete: bool,
    functions: Vec<skript_parser::FunctionDefinition>,
    lookups: Vec<String>,
    policy: skript_parser::FunctionVersionPolicy,
    certificate: Option<parser_wasm::host::StaticNameRenameCertificate>,
    complete: bool,
}

impl DocumentAnalysis {
    pub fn from_result(
        result: &DocumentParseResult,
        catalog: Arc<syntaxes::Catalog>,
        imports: &[Definition],
    ) -> Result<Self, Error> {
        let source = Arc::<str>::from(result.source.original());
        let index = occurrences::Index::build(result, &source, imports)?;
        let mut editing_lines =
            completion::context::raw_context(&result.raw_tree, &source, &index.lines, true)
                .map_err(Error::Mapping)?;
        let entry_scopes = completion::context::apply(result, &mut editing_lines);
        Ok(Self {
            editing_lines,
            entry_scopes,
            diagnostics: diagnostics::collect(result).map_err(Error::Mapping)?,
            index,
            source,
            catalog,
            batches: result.editor_completions.clone(),
            calls: result.syntax_calls.clone(),
            publication: None,
            rename_complete: rename::complete_source(result),
            functions: result.functions.definitions(),
            lookups: result
                .functions
                .lookups()
                .iter()
                .map(|f| f.name.clone())
                .collect(),
            policy: result.functions.policy(),
            certificate: result.static_name_rename.clone(),
            complete: matches!(
                result.execution_status,
                parser_wasm::DocumentExecutionStatus::Complete
            ),
        })
    }
    pub fn source(&self) -> &str {
        &self.source
    }
    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.diagnostics
    }
    pub fn syntax_calls(&self) -> &[parser_wasm::host::HookCall] {
        &self.calls
    }
    pub fn editing_lines(&self) -> &BTreeMap<u32, completion::context::Line> {
        &self.editing_lines
    }
    pub fn entry_scopes(&self) -> &[completion::context::EntryScope] {
        &self.entry_scopes
    }
    /// Execution may finish successfully and still produce syntax errors.
    pub fn accepted(&self) -> bool {
        self.complete
            && self
                .diagnostics
                .iter()
                .all(|d| d.severity != Severity::Error)
    }
    pub fn complete(&self) -> bool {
        self.complete
    }
}

impl std::ops::Deref for Analysis {
    type Target = DocumentAnalysis;
    fn deref(&self) -> &Self::Target {
        &self.analysis
    }
}

/// A global declaration supplied to the parser, in original byte offsets.
pub struct Definition {
    pub function: ImportedFunction,
    pub span: TextRange,
}

/// Computation and publication can be scheduled independently.
pub struct Pending(Analysis, parser_wasm::host::DocumentCommit);

/// Keeps a caller's validated edit private until the final freshness check.
pub struct Proposal<T> {
    analysis: Arc<Analysis>,
    edit: T,
    requires_certificate: bool,
}

impl Analysis {
    pub fn environment(&self) -> &Environment {
        &self.environment
    }
    pub fn document(&self) -> &str {
        self.result.functions.document_id()
    }
    pub fn version(&self) -> i32 {
        self.version
    }
    pub fn parsed(&self) -> &DocumentParseResult {
        &self.result
    }
    pub fn imports(&self) -> &[Definition] {
        &self.imports
    }

    fn editable(&self) -> bool {
        self.diagnostics.is_empty()
            && self
                .import_certificates
                .as_ref()
                .is_some_and(|certificates| certificates.iter().all(|c| c.is_current()))
            && matches!(
                self.result.execution_status,
                parser_wasm::DocumentExecutionStatus::Complete
            )
            && self
                .result
                .static_name_rename
                .as_ref()
                .is_some_and(|certificate| certificate.is_current())
    }
}

impl Session {
    pub fn new(
        project: impl Into<String>,
        core: &[u8],
        snapshot: ssg::Snapshot,
        guests: &[&[u8]],
        acquisitions: Vec<Acquisition>,
    ) -> Result<Self, Error> {
        Self::new_with_data(project, core, snapshot, guests, acquisitions, Vec::new())
    }

    pub fn new_with_data(
        project: impl Into<String>,
        core: &[u8],
        snapshot: ssg::Snapshot,
        guests: &[&[u8]],
        acquisitions: Vec<Acquisition>,
        data: Vec<Dataset>,
    ) -> Result<Self, Error> {
        let project = project.into();
        url::Url::parse(&project)?;
        let environment::Loaded {
            environment,
            catalog,
            host,
            storage,
        } = Environment::load(core, snapshot, guests, acquisitions, data)?;
        Ok(Self {
            project,
            catalog,
            environment,
            host,
            storage,
            revisions: Revisions::default(),
            generation: parser_wasm::DocumentCancellationToken::new(),
            documents: BTreeMap::new(),
            native_revision: 0,
        })
    }

    /// Build the replacement before switching. Failed loads keep the old host.
    pub fn reconfigure(
        &mut self,
        core: &[u8],
        snapshot: ssg::Snapshot,
        guests: &[&[u8]],
        acquisitions: Vec<Acquisition>,
    ) -> Result<(), Error> {
        self.reconfigure_with_data(core, snapshot, guests, acquisitions, Vec::new())
    }

    pub fn reconfigure_with_data(
        &mut self,
        core: &[u8],
        snapshot: ssg::Snapshot,
        guests: &[&[u8]],
        acquisitions: Vec<Acquisition>,
        data: Vec<Dataset>,
    ) -> Result<(), Error> {
        let loaded = Environment::load(core, snapshot, guests, acquisitions, data)?;
        self.host = loaded.host;
        self.storage = loaded.storage;
        self.environment = loaded.environment;
        self.catalog = loaded.catalog;
        self.revisions.replace_environment();
        self.invalidate();
        Ok(())
    }

    fn invalidate(&mut self) {
        // Invalidate suspended work as well as completed snapshots. An edit
        // to a dependency or replacement of the environment counts too.
        std::mem::take(&mut self.generation).cancel();
        for document in self.documents.values_mut() {
            document.host_revision = None;
            document.active = None;
            document.published = None;
        }
    }

    fn advance(&mut self) -> Result<u64, Error> {
        self.revisions.advance().map_err(|_| Error::Exhausted)?;
        self.invalidate();
        Ok(self.revisions.epoch())
    }

    pub fn open(
        &mut self,
        id: &str,
        version: i32,
        source: impl Into<Arc<str>>,
    ) -> Result<(), Error> {
        // Match the host state store before mutating project membership.
        if id.trim().is_empty() || id.len() > 1024 || id.chars().any(char::is_control) {
            return Err(Error::InvalidDocument);
        }
        if self.documents.contains_key(id) {
            return Err(Error::AlreadyOpen);
        }
        let opening = self.advance()?;
        self.documents.insert(
            id.into(),
            Document {
                opening,
                source_revision: opening,
                host_revision: None,
                version,
                source: source.into(),
                active: None,
                published: None,
            },
        );
        Ok(())
    }

    /// The client version is metadata. Even identical replacements invalidate work.
    pub fn update(
        &mut self,
        id: &str,
        version: i32,
        source: impl Into<Arc<str>>,
    ) -> Result<(), Error> {
        if !self.documents.contains_key(id) {
            return Err(Error::Closed);
        }
        let revision = self.advance()?;
        let document = self.documents.get_mut(id).unwrap();
        document.source_revision = revision;
        document.version = version;
        document.source = source.into();
        Ok(())
    }

    pub fn close(&mut self, id: &str) -> Result<(), Error> {
        if !self.documents.contains_key(id) {
            return Err(Error::Closed);
        }
        self.advance()?;
        self.host
            .release_document(&self.project, id, self.native_revision)?;
        self.documents.remove(id);
        Ok(())
    }

    fn parse(
        &mut self,
        id: &str,
        imports: Vec<ImportedFunction>,
        dependency: bool,
    ) -> Result<(DocumentParseResult, parser_wasm::host::DocumentCommit), Error> {
        // A declaration scan must not advance the state-store fence of a
        // different, still-current attempt in this generation.
        let revision = match self.documents[id].host_revision {
            Some(revision) if dependency => revision,
            _ => {
                self.native_revision = self
                    .native_revision
                    .checked_add(1)
                    .ok_or(Error::Exhausted)?;
                self.documents
                    .get_mut(id)
                    .ok_or(Error::Closed)?
                    .host_revision = Some(self.native_revision);
                self.native_revision
            }
        };
        let request = DocumentParseRequest::new(
            &self.project,
            id,
            revision,
            self.documents[id].source.clone(),
        );
        Ok(self.host.stage_document(
            request,
            DocumentParserConfig {
                cancellation: self.generation.clone(),
                imported_functions: imports,
                ..Default::default()
            },
        )?)
    }

    /// Collect global declarations before checking bodies. A caller may be
    /// analyzed before or after the file that supplies its definitions.
    pub fn compute(&mut self, id: &str) -> Result<Pending, Error> {
        let document = self.documents.get_mut(id).ok_or(Error::Closed)?;
        let input = self
            .revisions
            .start(id, document.opening, document.source_revision);
        document.active = Some(input.clone());
        document.published = None;
        let mut imports = Vec::new();
        let mut import_certificates = Some(Vec::new());
        let keys: Vec<_> = self.documents.keys().cloned().collect();
        if keys.len() > 1 {
            for key in &keys {
                let (parsed, _) = self.parse(key, Vec::new(), true)?;
                collect_definitions(&parsed, &mut imports);
            }
        }
        for other in keys.iter().filter(|key| key.as_str() != id) {
            let dependencies = imports
                .iter()
                .filter(|item| item.function.document_id != *other)
                .map(|item| item.function.clone())
                .collect();
            let (parsed, _) = self.parse(other, dependencies, true)?;
            // A valid header may still be navigable when its body is broken.
            // Retain the binding, but require every participant for edits.
            let problems = diagnostics::collect(&parsed).map_err(Error::Mapping)?;
            import_certificates = import_certificates.and_then(|mut certificates| {
                if !matches!(
                    parsed.execution_status,
                    parser_wasm::DocumentExecutionStatus::Complete
                ) || !problems.is_empty()
                {
                    return None;
                }
                certificates.push(parsed.static_name_rename?);
                Some(certificates)
            });
        }
        imports.retain(|item| item.function.document_id != id);
        let (result, commit) = self.parse(
            id,
            imports.iter().map(|item| item.function.clone()).collect(),
            false,
        )?;
        let document = &self.documents[id];
        let analysis = Analysis {
            input,
            environment: self.environment.clone(),
            version: document.version,
            analysis: DocumentAnalysis::from_result(&result, self.catalog.clone(), &imports)?,
            result,
            imports,
            import_certificates,
        };
        Ok(Pending(analysis, commit))
    }

    fn accepts(&self, analysis: &Analysis) -> bool {
        let id = analysis.document();
        self.documents.get(id).is_some_and(|document| {
            self.revisions.is_current(
                &analysis.input,
                id,
                document.opening,
                document.source_revision,
            ) && document
                .active
                .as_ref()
                .is_some_and(|active| active.same_attempt(&analysis.input))
        })
    }

    /// Reject late work before changing any shared result.
    pub fn publish(&mut self, pending: Pending) -> Option<Arc<Analysis>> {
        self.try_publish(pending).ok().flatten()
    }

    /// Distinguish an obsolete attempt from failure to commit guest state.
    pub fn try_publish(&mut self, pending: Pending) -> Result<Option<Arc<Analysis>>, Error> {
        let Pending(mut analysis, commit) = pending;
        if !self.accepts(&analysis) {
            return Ok(None);
        }
        analysis.result.state = commit.commit(&mut self.host)?;
        let live = Arc::new(());
        analysis.analysis.publication = Some(Arc::downgrade(&live));
        analysis.analysis.rename_complete &= self.documents.len() == 1;
        let analysis = Arc::new(analysis);
        let document = self
            .documents
            .get_mut(analysis.document())
            .ok_or(Error::Closed)?;
        document.published = Some((analysis.clone(), live));
        Ok(Some(analysis))
    }

    pub fn current(&self, id: &str) -> Option<&Arc<Analysis>> {
        self.documents.get(id)?.published.as_ref().map(|(a, _)| a)
    }

    pub fn is_current(&self, analysis: &Analysis) -> bool {
        self.accepts(analysis)
            && self
                .current(analysis.document())
                .is_some_and(|current| std::ptr::eq(current.as_ref(), analysis))
    }

    /// The caller still owns binding, collision and source-range checks.
    /// Build only from the supplied result, never from a cached edit.
    pub fn propose<T>(
        &self,
        analysis: &Arc<Analysis>,
        build: impl FnOnce(&Analysis) -> Option<T>,
    ) -> Option<Proposal<T>> {
        if !self.is_current(analysis) || !analysis.editable() {
            return None;
        }
        Some(Proposal {
            analysis: analysis.clone(),
            edit: build(analysis)?,
            requires_certificate: true,
        })
    }

    /// Bind a speculative edit to this exact publication, including its
    /// environment. An incomplete statement can have completions even when
    /// the document cannot authorize a rename.
    pub fn propose_completion(
        &self,
        analysis: &Arc<Analysis>,
        byte: usize,
        snippets: bool,
        choice: completion::Choice,
    ) -> Option<Proposal<completion::Edit>> {
        if !self.is_current(analysis) {
            return None;
        }
        let edit = analysis.suggestions_at(byte, snippets)?.edit(choice)?;
        Some(Proposal {
            analysis: analysis.clone(),
            edit,
            requires_certificate: false,
        })
    }
    pub fn resolve<T>(&self, proposal: Proposal<T>) -> Option<T> {
        (self.is_current(&proposal.analysis)
            && (!proposal.requires_certificate || proposal.analysis.editable()))
        .then_some(proposal.edit)
    }
}

fn collect_definitions(result: &DocumentParseResult, imports: &mut Vec<Definition>) {
    let witnesses = result.semantic_witnesses();
    for registration in result.functions.registrations() {
        let declaration = &registration.declaration;
        if declaration.scope == FunctionScope::Local
            || declaration.source != result.source.virtual_source()
            || !result.ast.nodes.iter().any(|node| {
                node.kind == SyntaxKind::Structure
                    && node.span.virtual_range.start <= declaration.span.start as u64
                    && node.span.virtual_range.end >= declaration.span.end as u64
                    && witnesses.native_valid(node)
            })
        {
            continue;
        }
        let Ok(span) = result.source.map_range(declaration.span) else {
            continue;
        };
        let [origin] = span.origins.as_slice() else {
            continue;
        };
        if origin.kind != OriginKind::Exact {
            continue;
        }
        imports.push(Definition {
            function: ImportedFunction {
                definition: registration.definition.clone(),
                document_id: result.functions.document_id().into(),
                document_revision: result.functions.revision(),
            },
            span: origin.original_range,
        });
    }
}

#[cfg(test)]
mod tests;
