//! Editing scopes from the current native Structure result and its frozen declarations.
use super::*;
#[cfg(test)]
use context::validator_scope;
pub(super) use skript_analysis::completion::context::{EntryScope, Scope};
#[cfg(test)]
use skript_parser::StructureEntryValue;
use syntaxes::EntryKind;
#[cfg(test)]
use syntaxes::{EntryData, EntryValidator};

impl Document {
    pub(super) fn structure_query_line(&self, line: &Line, offset: usize) -> Line {
        context::structure_query_line(&self.source, &self.entry_scopes, line, offset)
    }

    pub(super) fn entry_completion(
        &self,
        line: &Line,
        offset: usize,
        index: usize,
        snippets: bool,
    ) -> Result<CompletionList, String> {
        let scope = &self.entry_scopes[index];
        let prefix = &self.source[line.code_start..offset];
        let mut items = Vec::new();
        let end = line
            .comments
            .iter()
            .map(|r| r.start)
            .filter(|start| *start >= offset)
            .min()
            .unwrap_or(line.range.end);
        let suffix = &self.source[offset..end];
        // Preserve an existing separator, value and comment when editing only its key.
        let separators = scope
            .declarations
            .iter()
            .map(|d| d.separator.as_deref().unwrap_or(": ").trim_end())
            .filter(|s| !s.is_empty());
        let separator_at = separators.filter_map(|s| suffix.find(s)).min();
        for (index, data) in scope.declarations.iter().enumerate() {
            if !starts(&data.key, prefix)
                || !data.multiple
                    && scope
                        .present
                        .iter()
                        .any(|(seen, node)| *seen == index && Some(*node) != line.node)
            {
                continue;
            }
            let section = matches!(
                data.kind,
                EntryKind::Trigger | EntryKind::Container | EntryKind::Section
            );
            let (insert, end, snippet) = if let Some(separator) = separator_at {
                (data.key.clone(), offset + separator, false)
            } else {
                let separator = if section {
                    ":"
                } else {
                    data.separator.as_deref().unwrap_or(": ")
                };
                let mut insert = if !section && snippets {
                    escape(&data.key)
                } else {
                    data.key.clone()
                };
                if !section && snippets {
                    insert.push_str(&escape(separator));
                } else {
                    insert.push_str(separator);
                }
                if !section && snippets {
                    insert.push_str("${1:value}");
                }
                let replace_end = self.source[offset..end].trim_end().len() + offset;
                (insert, replace_end, !section && snippets)
            };
            let detail = format!(
                "Structure entry / {} / {:?}",
                if data.optional {
                    "optional"
                } else {
                    "required"
                },
                data.kind
            );
            let mut item = self.item(
                &data.key,
                &insert,
                &detail,
                &scope.registration,
                CompletionItemKind::PROPERTY,
                TextRange::new(line.code_start, end),
                snippet,
            )?;
            item.filter_text = Some(data.key.clone());
            item.sort_text = Some(format!("{}:{index:04}", if data.optional { 1 } else { 0 }));
            item.data = Some(
                serde_json::json!({"structureEntry":true,"registrationId":scope.registration,"entryKey":data.key}),
            );
            items.push(item);
        }
        let limited = items.len() > MAX_ITEMS;
        items.truncate(MAX_ITEMS);
        Ok(CompletionList {
            is_incomplete: limited,
            items,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_key_declarations_track_the_selected_index_not_every_matching_node() {
        let source: Arc<str> = Arc::from("root:\n    name: first\n    ");
        let mapped = skript_parser::MappedSource::identity(Arc::clone(&source));
        let tree = skript_parser::parse_raw_tree(
            &mapped,
            skript_parser::RawTreeOptions::for_skript_version(2, 15),
        );
        let raw = tree
            .iter()
            .find(|node| node.kind == RawNodeKind::Simple)
            .unwrap();
        let data = EntryData {
            key: "name".into(),
            default_value: None,
            optional: false,
            multiple: false,
            entry_data_class: syntaxes::ClassName("test.Entry".into()),
            kind: EntryKind::KeyValue,
            separator: Some(": ".into()),
            value_type: None,
            string_mode: None,
            return_types: Vec::new(),
            flags: None,
            nested_validator: None,
        };
        let validator = EntryValidator {
            entry_data: vec![data.clone(), data.clone()],
        };
        let span = raw.code_span.clone().unwrap();
        let values = vec![skript_parser::StructureEntry {
            raw_node_id: Some(raw.id),
            declaration_index: 0,
            key_span: None,
            key: data.key.clone(),
            entry_data_class: data.entry_data_class.clone(),
            kind: data.kind,
            source: raw.text.clone(),
            span: skript_parser::MatchSpan {
                local_range: span.virtual_range,
                mapped: span,
            },
            defaulted: false,
            value: StructureEntryValue::Raw("first".into()),
        }];
        let mut document = Document::test_fixture(source);
        let mut scopes = HashMap::new();
        validator_scope(
            &tree,
            tree.roots[0],
            &validator,
            &values,
            "owner",
            None,
            &mut scopes,
            &mut document.entry_scopes,
            &mut document.context,
        );
        assert_eq!(document.entry_scopes[0].present, [(0, raw.id)]);
        document.context.get_mut(&2).unwrap().scope = Scope::Entries(0);
        let items = document.at(Position::new(2, 4), true).unwrap().items;
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].label, "name");
        for format in [
            lsp_types::MarkupKind::PlainText,
            lsp_types::MarkupKind::Markdown,
        ] {
            Arc::get_mut(&mut document.index)
                .unwrap()
                .documentation_format = format.clone();
            let entry = document
                .at(Position::new(2, 4), true)
                .unwrap()
                .items
                .remove(0);
            let text = match (&format, entry.documentation.as_ref().unwrap()) {
                (lsp_types::MarkupKind::PlainText, lsp_types::Documentation::String(text)) => text,
                (
                    lsp_types::MarkupKind::Markdown,
                    lsp_types::Documentation::MarkupContent(content),
                ) => &content.value,
                _ => panic!("entry documentation honors format"),
            };
            assert!(
                text.contains("Structure entry") && text.contains("name") && text.contains("owner"),
                "{text}"
            );
            assert_eq!(entry.text_edit, items[0].text_edit);
            assert_eq!(entry.data, items[0].data);
        }
    }

    #[test]
    fn entry_value_scope_uses_selected_declaration_and_rejects_ambiguous_recovery() {
        let source: Arc<str> = Arc::from("root:\n    name: first\n    name: sin(");
        let mapped = skript_parser::MappedSource::identity(Arc::clone(&source));
        let tree = skript_parser::parse_raw_tree(
            &mapped,
            skript_parser::RawTreeOptions::for_skript_version(2, 15),
        );
        let node = tree
            .iter()
            .filter(|node| node.kind == RawNodeKind::Simple)
            .last()
            .unwrap()
            .id;
        let raw = EntryData {
            key: "name".into(),
            default_value: None,
            optional: true,
            multiple: false,
            entry_data_class: syntaxes::ClassName("test.Entry".into()),
            kind: EntryKind::KeyValue,
            separator: Some(": ".into()),
            value_type: None,
            string_mode: None,
            return_types: Vec::new(),
            flags: None,
            nested_validator: None,
        };
        let mut expression = raw.clone();
        expression.kind = EntryKind::Expression;
        expression.flags = Some(1);
        let mut document = Document::test_fixture(source);
        document.entry_scopes.push(EntryScope {
            declarations: vec![raw, expression],
            present: vec![(1, node)],
            aliases: HashMap::new(),
            registration: "owner".into(),
        });
        let line = document.context.get_mut(&2).unwrap();
        line.scope = Scope::Entries(0);
        line.node = Some(node);
        let line = line.clone();
        let offset = line.range.end;
        assert!(matches!(
            document.structure_query_line(&line, offset).scope,
            Scope::Expressions
        ));
        document.entry_scopes[0].present[0].0 = 0;
        assert!(matches!(
            document.structure_query_line(&line, offset).scope,
            Scope::Raw
        ));
        document.entry_scopes[0].present.clear();
        assert!(matches!(
            document.structure_query_line(&line, offset).scope,
            Scope::Entries(0)
        ));
    }

    #[test]
    fn conditions_scope_excludes_effect_and_section_templates() {
        let mut document = Document::test_fixture(Arc::from("root:\n    i"));
        document.context.get_mut(&1).unwrap().scope = Scope::Conditions;
        let index = Arc::get_mut(&mut document.index).unwrap();
        index.templates.clear();
        for (kind, text) in [
            (SyntaxKind::Effect, "inject"),
            (SyntaxKind::Section, "if"),
            (SyntaxKind::Condition, "is set"),
        ] {
            index.templates.push(Template {
                finite_capture: false,
                documentation: None,
                kind,
                label: text.into(),
                detail: "fixture".into(),
                identity: text.into(),
                leading: text.into(),
                folded: text.into(),
                parts: vec![Part::Text(text.into())],
            });
        }
        let result = document.at(Position::new(1, 5), false).unwrap();
        assert!(!result.items.is_empty());
        assert!(
            result
                .items
                .iter()
                .all(|item| item.data.as_ref().unwrap()["syntaxKind"] == "Condition")
        );
    }
}
