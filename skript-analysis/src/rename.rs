//! Complete static name checks. Adapters supply witnessed identities, current
//! provider certificates and project coverage. Lexical evidence can only veto.
use crate::{
    Access, Analysis, DocumentAnalysis, Proposal, Session, SymbolKind,
    source::{LocalCoverage, ascii_identifier},
};
use parser_wasm::DocumentParseResult;
use skript_parser::{FunctionDefinition, FunctionVersionPolicy, TextRange};
use std::sync::Arc;

pub fn complete_source(result: &DocumentParseResult) -> bool {
    result.function_namespace_complete
        && result.execution_status == parser_wasm::DocumentExecutionStatus::Complete
        && result.component_failures.is_empty()
        && result.unresolved_spans().next().is_none()
        && result.raw_tree.diagnostics.is_empty()
        && result.syntax.diagnostics.is_empty()
        && result.effects.diagnostics.iter().all(|diagnostic| {
            !matches!(
                diagnostic.severity,
                parser_wasm::host::DiagnosticSeverity::Error
            )
        })
        && result.source.virtual_source() == result.source.original()
        && result
            .text_macro_calls
            .iter()
            .all(|call| call.expansion.is_none())
        && result
            .tree_macro_calls
            .iter()
            .all(|call| call.expansion.is_none())
        && result
            .ast_macro_calls
            .iter()
            .all(|call| call.expansion.is_none())
}

pub fn function_name(
    definition: &FunctionDefinition,
    policy: FunctionVersionPolicy,
    new_name: Option<&str>,
) -> Result<(), String> {
    let old_name = &definition.name;
    if !ascii_identifier(old_name) {
        return Err(
            "The declaration name is outside the certified ASCII identifier edit grammar".into(),
        );
    }
    if definition
        .metadata
        .get("function.name.edit-grammar")
        .map(String::as_str)
        != Some("ascii-identifier-v1")
    {
        return Err(
            "The declaration producer has not certified a supported name-edit grammar".into(),
        );
    }
    if let Some(new_name) = new_name {
        if !ascii_identifier(new_name) || !policy.accepts_name(new_name) {
            return Err(
                "The new function name is not valid under this document's declaration policy"
                    .into(),
            );
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub struct LocalSite<'a> {
    pub name: &'a str,
    pub list: bool,
    pub alias_known: bool,
    pub range: TextRange,
    pub edit: Option<TextRange>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct RenamePlan {
    pub range: TextRange,
    pub placeholder: String,
    pub edits: Vec<TextRange>,
}

/// All sites must belong to the same execution scope and syntax context.
/// The owner still checks shared projections and provider liveness at delivery.
pub fn local_plan<'a>(
    source: &str,
    code: &[TextRange],
    target: LocalSite<'a>,
    sites: impl IntoIterator<Item = LocalSite<'a>>,
    new_name: Option<&str>,
) -> Result<RenamePlan, String> {
    let old_name = target.name;
    let Some(range) = target
        .edit
        .filter(|_| !target.list && ascii_identifier(old_name))
    else {
        return Err("This variable has no certified scalar identifier edit range; parameters and list families are not yet renameable".into());
    };
    if new_name.is_some_and(|name| !ascii_identifier(name)) {
        return Err("This provider's rename contract accepts only ASCII identifier names".into());
    }
    let mut coverage = LocalCoverage::new(source, code)
        .ok_or("Cannot verify local variable boundaries in this execution scope")?;
    let mut edits = Vec::new();
    let mut found = false;
    for site in sites {
        if !site.alias_known {
            return Err("A potential case alias in this scope cannot be excluded under the unknown runtime case policy".into());
        }
        if !coverage.observe(site.range, site.name, site.list, site.edit) {
            return Err("A local identity or edit does not match its whole name".into());
        }
        if site.name == old_name {
            let edit=site.edit.ok_or("A bound occurrence has no certified editable name; parameter and named-call bindings require additional source evidence")?;
            found |= edit == range && site.range == target.range;
            edits.push(edit);
        } else if std::iter::once(old_name).chain(new_name).any(|name| {
            site.name
                .split("::")
                .next()
                .is_some_and(|head| head.eq_ignore_ascii_case(name))
        }) {
            return Err("The old or new variable name has a competing static name, list family or potential case alias in this scope".into());
        }
    }
    edits.sort_by_key(|r| (r.start, r.end));
    if !found || !coverage.complete() || edits.windows(2).any(|pair| pair[0].end > pair[1].start) {
        return Err("No complete variable edit set is available".into());
    }
    Ok(RenamePlan {
        range,
        placeholder: old_name.to_owned(),
        edits,
    })
}

impl DocumentAnalysis {
    /// Inspect the required sites without producing an edit for a stale session.
    /// A session delivers edits via Session::propose_rename and Session::resolve.
    pub fn rename_targets(&self, byte: usize, new_name: Option<&str>) -> Option<RenamePlan> {
        if self
            .publication
            .as_ref()
            .is_some_and(|live| live.strong_count() == 0)
            || !self.rename_complete
            || !self.certificate.as_ref()?.is_current()
        {
            return None;
        }
        let (occurrence, binding, symbol) = self.bound(byte)?;
        let SymbolKind::Local { scope, context } = symbol.kind else {
            return self.function_targets(byte, binding, symbol, new_name);
        };
        if symbol.declaration.is_some() || self.index.uncertain.contains(&scope) {
            return None;
        }
        let site = |o: &crate::Occurrence| {
            let b = o.binding.as_ref()?;
            let s = self.symbol(b.symbol)?;
            if s.kind != (SymbolKind::Local { scope, context }) {
                return None;
            }
            let parameter = b.access == Access::Declaration;
            Some(LocalSite {
                name: &s.name,
                list: b.list,
                alias_known: b.alias_known,
                range: o.exact?,
                edit: if parameter { None } else { b.name_range },
            })
        };
        let target = site(occurrence)?;
        let code = self
            .index
            .code
            .iter()
            .filter_map(|&(r, owner)| (owner == scope).then_some(r))
            .collect::<Vec<_>>();
        let plan = local_plan(
            self.source(),
            &code,
            target,
            self.occurrences().iter().filter_map(site),
            new_name,
        )
        .ok()?;
        if self
            .occurrences()
            .iter()
            .filter_map(|o| o.binding.as_ref())
            .any(|b| b.symbol != symbol.id && b.name_range.is_some_and(|r| plan.edits.contains(&r)))
        {
            return None;
        }
        self.certificate.as_ref()?.is_current().then_some(plan)
    }

    fn function_targets(
        &self,
        byte: usize,
        binding: &crate::Binding,
        symbol: &crate::Symbol,
        new_name: Option<&str>,
    ) -> Option<RenamePlan> {
        let SymbolKind::Function {
            registration,
            definition,
            ..
        } = &symbol.kind
        else {
            return None;
        };
        let declaration = self
            .occurrence(symbol.declaration?)?
            .binding
            .as_ref()?
            .name_range?;
        let function = self
            .functions
            .iter()
            .find(|f| &f.registration_id == registration && &f.definition_id == definition)?;
        function_name(function, self.policy, new_name).ok()?;
        let old = &symbol.name;
        if new_name.is_some_and(|name| {
            self.functions.iter().any(|other| {
                !std::ptr::eq(other, function) && name.eq_ignore_ascii_case(&other.name)
            }) || self
                .catalog
                .functions()
                .any(|other| name.eq_ignore_ascii_case(&other.name))
                || name != old && self.lookups.iter().any(|n| name.eq_ignore_ascii_case(n))
        }) {
            return None;
        }
        let edits = self.references_at(byte, true);
        if edits.len() != 1 + symbol.references.len()
            || !edits.contains(&declaration)
            || edits
                .iter()
                .any(|r| self.source.get(r.start..r.end) != Some(old))
            || edits.windows(2).any(|pair| pair[0].end > pair[1].start)
        {
            return None;
        }
        Some(RenamePlan {
            range: binding.name_range?,
            placeholder: old.clone(),
            edits,
        })
    }
}
impl Session {
    /// Single-document plan. Project-wide edits require complete participant coverage.
    pub fn propose_rename(
        &self,
        analysis: &Arc<Analysis>,
        byte: usize,
        new_name: Option<&str>,
    ) -> Option<Proposal<RenamePlan>> {
        if self.documents.len() != 1 {
            return None;
        }
        self.propose(analysis, |a| a.rename_targets(byte, new_name))
    }
}
