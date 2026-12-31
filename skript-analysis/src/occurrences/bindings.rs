use super::*;
use crate::source::{LocalCoverage, ascii_identifier};
use serde::Deserialize;
use skript_parser::OriginKind;

const IDENTITY: &str = "nlaocs.skript.variable-identity";
const PARAMETERS: &str = "skript.semantic.parameters";
const CHANGE: &str = "skript.semantic.variable-change";
const READ: &str = "skript.semantic.variable-read";

impl Index {
    fn symbol(&mut self, name: String, kind: SymbolKind) -> SymbolId {
        if let Some(existing) = self
            .symbols
            .iter()
            .find(|s| s.kind == kind && s.name == name)
        {
            return existing.id;
        }
        let id = SymbolId(self.generation, self.symbols.len());
        self.symbols.push(Symbol {
            id,
            name,
            kind,
            declaration: None,
            import: None,
            writes: vec![],
            references: vec![],
        });
        id
    }

    fn link(
        &mut self,
        id: OccurrenceId,
        symbol: SymbolId,
        access: Access,
        evidence: &'static str,
        name_range: Option<TextRange>,
    ) {
        let target = &mut self.symbols[symbol.1];
        match access {
            Access::Declaration => target.declaration = Some(id),
            Access::Write | Access::Mutation => target.writes.push(id),
            _ => target.references.push(id),
        }
        self.items[id.1].binding = Some(Binding {
            symbol,
            access,
            evidence,
            name_range,
            value: ValueEvidence::default(),
            alias_known: false,
            list: false,
        });
    }

    pub(super) fn bind(
        &mut self,
        result: &DocumentParseResult,
        source: &str,
        imports: &[Definition],
        nodes: &HashMap<u64, &AstNode>,
        witnesses: &SemanticWitnesses<'_>,
    ) {
        let syntax_count = self.items.len();
        let roots: Vec<_> = self
            .items
            .iter()
            .filter(|item| item.parent.is_none() && item.exact.is_some())
            .map(|item| item.id)
            .collect();
        for root in roots {
            let header = &result.ast.nodes[self.items[root.1].node.unwrap()];
            let range = virtual_range(header).unwrap();
            self.collect_code(result, source, root, range);
            for registration in result.functions.registrations() {
                let declaration = &registration.declaration;
                if declaration.span != range
                    || declaration.source != result.source.virtual_source()
                    || header.kind != parser_wasm::host::SyntaxKind::Structure
                {
                    continue;
                }
                let definition = &registration.definition;
                let symbol = self.symbol(
                    definition.name.clone(),
                    SymbolKind::Function {
                        registration: definition.registration_id.clone(),
                        definition: definition.definition_id.clone(),
                        document: result.functions.document_id().into(),
                    },
                );
                self.link(
                    root,
                    symbol,
                    Access::Declaration,
                    "function registration",
                    crate::navigation::declared_name(result, declaration),
                );
            }
            if let Some(parameters) = parameters(result, header, witnesses) {
                for (i, (name, span, parameter)) in parameters.into_iter().enumerate() {
                    let exact = span.origins[0].original_range;
                    let alias_known = parameter.alias_known;
                    let list = !parameter.single;
                    let id = OccurrenceId(self.generation, self.items.len());
                    self.items[root.1].children.push(id);
                    self.items.push(Occurrence {
                        id,
                        scope: root,
                        parent: Some(root),
                        role: ChildRole::Parameter(i),
                        children: vec![],
                        span: Some(span),
                        exact: Some(exact),
                        selection: None,
                        parameter: Some(parameter),
                        binding: None,
                        node: None,
                    });
                    let symbol = self.symbol(
                        name,
                        SymbolKind::Local {
                            scope: root,
                            context: header.syntax_context,
                        },
                    );
                    self.link(id, symbol, Access::Declaration, PARAMETERS, Some(exact));
                    if let Some(binding) = &mut self.items[id.1].binding {
                        binding.alias_known = alias_known;
                        binding.list = list;
                    }
                }
            }
        }
        for (i, import) in imports.iter().enumerate() {
            let definition = &import.function.definition;
            let symbol = self.symbol(
                definition.name.clone(),
                SymbolKind::Function {
                    registration: definition.registration_id.clone(),
                    definition: definition.definition_id.clone(),
                    document: import.function.document_id.clone(),
                },
            );
            self.symbols[symbol.1].import = Some(i);
        }
        for i in 0..syntax_count {
            let item = &self.items[i];
            let Some(outer) = item.exact else {
                if result.ast.nodes[item.node.unwrap()]
                    .summary
                    .as_ref()
                    .is_some_and(|s| s.kind == "variable")
                {
                    self.uncertain.insert(item.scope);
                }
                continue;
            };
            let node = &result.ast.nodes[item.node.unwrap()];
            let id = item.id;
            if let Some(call) = &node.function {
                let mut matching = self.symbols.iter().filter(|symbol| {
                    let SymbolKind::Function {
                        registration,
                        definition,
                        ..
                    } = &symbol.kind
                    else {
                        return false;
                    };
                    *registration == call.registration_id
                        && *definition == call.definition_id
                        && symbol.name == call.name
                });
                if let Some(symbol) = matching.next()
                    && matching.next().is_none()
                {
                    let name = source
                        .get(outer.start..outer.end)
                        .filter(|text| !call.name.is_empty() && text.starts_with(&call.name))
                        .map(|_| TextRange::new(outer.start, outer.start + call.name.len()));
                    self.link(id, symbol.id, Access::Call, "function resolution", name);
                }
                continue;
            }
            if !node.summary.as_ref().is_some_and(|s| s.kind == "variable") {
                continue;
            }
            let Some((name, range, alias_known, list)) = local(node, outer, source, witnesses)
            else {
                let known_global = witnesses.unique_issuer(node).is_some()
                    && variable_identity(node).is_some_and(|v| {
                        v.scope == "global" && v.resolution == "static" && !v.name.is_empty()
                    });
                if !known_global {
                    self.uncertain.insert(item.scope);
                }
                continue;
            };
            let Some(parent) = item.parent else {
                self.uncertain.insert(item.scope);
                continue;
            };
            if self.items[parent.1].exact.is_none() || self.items[item.scope.1].exact.is_none() {
                self.uncertain.insert(item.scope);
                continue;
            }
            let owner = &result.ast.nodes[self.items[parent.1].node.unwrap()];
            let access = access(node, owner, nodes, witnesses);
            let symbol = self.symbol(
                name,
                SymbolKind::Local {
                    scope: item.scope,
                    context: node.syntax_context,
                },
            );
            self.link(
                id,
                symbol,
                access,
                match access {
                    Access::Write | Access::Mutation => CHANGE,
                    Access::Read => READ,
                    _ => IDENTITY,
                },
                range,
            );
            if let Some(binding) = &mut self.items[id.1].binding {
                binding.alias_known = alias_known;
                binding.list = list;
            }
        }
    }

    /// Match the accepted scope to raw code lines, including incomplete
    /// statements. A block comment has no code span.
    fn collect_code(
        &mut self,
        result: &DocumentParseResult,
        source: &str,
        root: OccurrenceId,
        header: TextRange,
    ) {
        let raw = &result.raw_tree;
        let Some(scope) = raw.roots.iter().filter_map(|id| raw.get(*id)).find(|node| {
            node.code_span
                .as_ref()
                .is_some_and(|span| span.virtual_range.start == header.start)
                && header.end <= node.line.span.virtual_range.end
        }) else {
            return;
        };
        let mut pending = vec![scope.id];
        while let Some(id) = pending.pop() {
            let Some(node) = raw.get(id) else { continue };
            let [line] = node.line.span.origins.as_slice() else {
                continue;
            };
            if line.kind != OriginKind::Exact
                || node.kind == skript_parser::RawNodeKind::Invalid
                || source
                    .get(line.original_range.start..line.original_range.end)
                    .map(|s| s.trim_end_matches(['\r', '\n']))
                    != Some(node.line.raw_text.as_str())
            {
                continue;
            }
            pending.extend_from_slice(&node.children);
            if let Some(code) = &node.code_span
                && let [origin] = code.origins.as_slice()
                && origin.kind == OriginKind::Exact
            {
                if blocked(&self.blocked, origin.original_range) {
                    self.uncertain.insert(root);
                } else {
                    self.code.push((origin.original_range, root));
                }
            }
        }
    }
}

fn variable_identity(node: &AstNode) -> Option<VariableIdentity> {
    let summary = node.summary.as_ref()?;
    let mut records = summary
        .public_data
        .iter()
        .filter(|record| record.schema_id == IDENTITY);
    let record = records.next()?;
    if records.next().is_some() || record.schema_version != 1 {
        return None;
    }
    let data: VariableIdentity = serde_json::from_str(&record.json).ok()?;
    Some(data)
}

fn is_local(data: &VariableIdentity) -> bool {
    data.scope == "local" && data.resolution == "static" && !data.name.is_empty()
}

fn local(
    node: &AstNode,
    outer: TextRange,
    source: &str,
    witnesses: &SemanticWitnesses<'_>,
) -> Option<(String, Option<TextRange>, bool, bool)> {
    let summary = node.summary.as_ref()?;
    if summary.kind != "variable" || witnesses.unique_issuer(node).is_none() {
        return None;
    }
    let data = variable_identity(node)?;
    if !is_local(&data) {
        return None;
    }
    let name_range = if let Some(range) = data.name_range {
        if range.grammar != "ascii-identifier-v1" || !ascii_identifier(&data.name) {
            return None;
        }
        let start = outer.start.checked_add(range.start.try_into().ok()?)?;
        let end = outer.start.checked_add(range.end.try_into().ok()?)?;
        if start >= end || end > outer.end {
            return None;
        }
        Some(TextRange::new(start, end))
    } else {
        None
    };
    let mut sites = LocalCoverage::new(source, &[outer])?;
    (sites.observe_variable(outer, &data.name, data.list, name_range) && sites.complete())
        .then_some((data.name, name_range, data.alias_key.is_some(), data.list))
}

fn contract<'a>(
    node: &'a AstNode,
    key: &str,
    witnesses: &SemanticWitnesses<'_>,
) -> Option<&'a str> {
    let mut entries = node.metadata.iter().filter(|e| e.key == key);
    let entry = entries.next()?;
    let owner = witnesses.metadata_owner(node, entry)?;
    (entries.next().is_none()
        && (witnesses.unique_issuer(node) == Some(owner)
            || witnesses.composed_metadata_valid(node, entry)))
    .then_some(entry.value.as_str())
}

fn parameters(
    result: &DocumentParseResult,
    node: &AstNode,
    witnesses: &SemanticWitnesses<'_>,
) -> Option<Vec<(String, MappedSpan, ParameterType)>> {
    let data = parameter_bindings(std::iter::once((
        PARAMETERS,
        contract(node, PARAMETERS, witnesses)?,
    )))?;
    let header = virtual_range(node)?;
    let base = if data.version == 2 { header.start } else { 0 };
    let mut names = HashSet::new();
    let mut accepted = Vec::new();
    for parameter in data.parameters {
        let start = base.checked_add(parameter.start.try_into().ok()?)?;
        let end = base.checked_add(parameter.end.try_into().ok()?)?;
        let name = &parameter.identity.name;
        let spelling = if parameter.single {
            name.as_str()
        } else {
            name.strip_suffix("::*")?
        };
        if !is_local(&parameter.identity)
            || spelling.is_empty()
            || parameter.identity.list == parameter.single
            || parameter.class_name.is_empty()
            || !names.insert(spelling.to_owned())
            || start < header.start
            || start >= end
            || end > header.end
            || !matches!(result.source.virtual_source().get(start..end)?, raw if raw==spelling || raw==name)
        {
            return None;
        }
        let span = result.source.map_range(TextRange::new(start, end)).ok()?;
        if !matches!(span.origins.as_slice(),[o] if o.kind==OriginKind::Exact) {
            return None;
        }
        accepted.push((
            name.clone(),
            span,
            ParameterType {
                class_name: parameter.class_name,
                single: parameter.single,
                alias_known: parameter.identity.alias_key.is_some(),
            },
        ));
    }
    Some(accepted)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VariableChange {
    version: u32,
    target_capture: u64,
    binding_role: String,
    mode: String,
}

fn access(
    node: &AstNode,
    parent: &AstNode,
    nodes: &HashMap<u64, &AstNode>,
    witnesses: &SemanticWitnesses<'_>,
) -> Access {
    if parent.metadata.iter().any(|e| e.key == CHANGE) {
        if parent.kind != parser_wasm::host::SyntaxKind::Effect {
            return Access::Unknown;
        }
        let Some(change) = contract(parent, CHANGE, witnesses)
            .and_then(|s| serde_json::from_str::<VariableChange>(s).ok())
            .filter(|c| c.version == 6)
        else {
            return Access::Unknown;
        };
        let Some(target) = capture_node(parent, change.target_capture, nodes) else {
            return Access::Unknown;
        };
        if target == node.id {
            return if change.binding_role == "binding" && change.mode == "set" {
                Access::Write
            } else if change.binding_role == "binding"
                && matches!(
                    change.mode.as_str(),
                    "delete" | "reset" | "add" | "remove" | "remove-all"
                )
            {
                Access::Mutation
            } else {
                Access::Unknown
            };
        }
    }
    if contract(node, READ, witnesses)
        .and_then(|json| VariableRead::parse(json, node.children.is_empty()))
        .is_some()
    {
        Access::Read
    } else {
        Access::Unknown
    }
}
