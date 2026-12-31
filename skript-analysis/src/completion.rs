//! Editing choices in original byte offsets. No host access, semantic writes or publication.
pub mod context;
use super::{Completion, DocumentAnalysis};
use crate::source::{Lexical, lexical_context};
use parser_wasm::host::{EditorCompletionBatch, EditorCompletionProposal};
use skript_parser::TextRange;
use std::collections::HashSet;
use syntax_pattern_parser::syntax::{PatternElement, PluralRules, SpannedPatternElement};
use syntaxes::{Syntax, SyntaxKind};

pub const MAX_ITEMS: usize = 512;
pub const MAX_VARIANTS: usize = 16;
pub const MAX_TEMPLATE_BYTES: usize = 1024;
#[derive(Clone)]
pub enum Part {
    Text(String),
    Slot(String),
}
pub fn variants(
    elements: &[SpannedPatternElement],
    depth: usize,
    limited: &mut bool,
    plural_rules: &syntax_pattern_parser::syntax::PluralRules,
) -> Vec<Vec<Part>> {
    if depth > 32 {
        *limited = true;
        return Vec::new();
    }
    let mut output = vec![Vec::new()];
    for element in elements {
        let choices = match &element.value {
            PatternElement::Literal(text) => vec![vec![Part::Text(text.clone())]],
            PatternElement::TypeExpr(types) => vec![vec![Part::Slot(
                types.display_with(plural_rules).to_string(),
            )]],
            PatternElement::Regex(_) => vec![vec![Part::Slot("value".into())]],
            PatternElement::Group(group) => variants(group, depth + 1, limited, plural_rules),
            PatternElement::Choice(branches) => {
                let mut choices = Vec::new();
                for branch in branches {
                    choices.extend(variants(branch, depth + 1, limited, plural_rules));
                    if choices.len() > MAX_VARIANTS {
                        choices.truncate(MAX_VARIANTS);
                        *limited = true;
                        break;
                    }
                }
                choices
            }
            PatternElement::Option(option) => {
                let mut choices = vec![Vec::new()];
                choices.extend(variants(option, depth + 1, limited, plural_rules));
                choices
            }
            PatternElement::ParseTag(_) | PatternElement::ParseMark(_) | PatternElement::Empty => {
                vec![Vec::new()]
            }
        };
        let mut next = Vec::new();
        'products: for prefix in &output {
            for choice in &choices {
                if next.len() == MAX_VARIANTS {
                    *limited = true;
                    break 'products;
                }
                let mut parts = prefix.clone();
                parts.extend(choice.clone());
                if parts
                    .iter()
                    .map(|p| match p {
                        Part::Text(t) | Part::Slot(t) => t.len(),
                    })
                    .sum::<usize>()
                    > MAX_TEMPLATE_BYTES
                {
                    *limited = true;
                    continue;
                }
                next.push(parts);
            }
        }
        output = next;
    }
    output
}
pub fn escape(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('$', "\\$")
        .replace('}', "\\}")
}
pub fn normalize_parts(parts: Vec<Part>) -> Vec<Part> {
    let mut output = Vec::new();
    for part in parts {
        match part {
            Part::Text(text) => match output.last_mut() {
                Some(Part::Text(previous)) => previous.push_str(&text),
                _ => output.push(Part::Text(text)),
            },
            part => output.push(part),
        }
    }
    for part in &mut output {
        if let Part::Text(text) = part {
            let leading = text.starts_with(char::is_whitespace);
            let trailing = text.ends_with(char::is_whitespace);
            let normalized = text.split_whitespace().collect::<Vec<_>>().join(" ");
            *text = if normalized.is_empty() {
                if leading { " ".into() } else { String::new() }
            } else {
                format!(
                    "{}{}{}",
                    if leading { " " } else { "" },
                    normalized,
                    if trailing { " " } else { "" }
                )
            };
        }
    }
    if let Some(Part::Text(first)) = output.first_mut() {
        *first = first.trim_start().to_owned();
    }
    if let Some(Part::Text(last)) = output.last_mut() {
        *last = last.trim_end().to_owned();
    }
    output
}
pub fn preview(parts: &[Part]) -> String {
    parts
        .iter()
        .map(|part| match part {
            Part::Text(text) => text.clone(),
            Part::Slot(label) => format!("%{label}%"),
        })
        .collect::<String>()
}
pub fn render(parts: &[Part], snippets: bool) -> String {
    let mut output = String::new();
    let mut slot = 0;
    for part in parts {
        match part {
            Part::Text(text) => {
                output.push_str(&if snippets { escape(text) } else { text.clone() })
            }
            Part::Slot(label) if snippets => {
                slot += 1;
                output.push_str(&format!("${{{slot}:{}}}", escape(label)));
            }
            Part::Slot(_) => break,
        }
    }
    output
}

pub fn templates(
    syntax: &Syntax,
    elements: &[SpannedPatternElement],
    rules: &PluralRules,
    limited: &mut bool,
) -> Vec<(String, Vec<Part>)> {
    let mut output = Vec::new();
    let variants = variants(elements, 0, limited, rules);
    let mut seen = HashSet::new();
    for mut parts in variants {
        if let Syntax::Event(event) = syntax {
            if event.has_on_prefix {
                parts.insert(0, Part::Text("on ".into()));
            }
        }
        if matches!(
            syntax.kind(),
            SyntaxKind::Event | SyntaxKind::Section | SyntaxKind::Structure
        ) {
            parts.push(Part::Text(":".into()));
        }
        parts = normalize_parts(parts);
        let leading = parts
            .iter()
            .take_while(|p| matches!(p, Part::Text(_)))
            .map(|p| match p {
                Part::Text(t) => t.as_str(),
                _ => unreachable!(),
            })
            .collect::<String>();
        if leading.trim().is_empty() || !seen.insert(render(&parts, true)) {
            continue;
        }
        output.push((leading, parts));
    }
    output
}

pub struct TemplateEdit<'a> {
    pub source: &'a str,
    pub line_end: usize,
    pub section: bool,
    pub comments: &'a [TextRange],
    pub kind: SyntaxKind,
    pub leading: &'a str,
    pub parts: &'a [Part],
}

impl TemplateEdit<'_> {
    pub fn insertion(&self, query: &str, word_end: usize, snippets: bool) -> (String, bool, bool) {
        let header = matches!(
            self.kind,
            SyntaxKind::Event | SyntaxKind::Section | SyntaxKind::Structure
        );
        let end = word_end;
        let after = &self.source[end..self.line_end];
        let colon_end = ((header || self.section) && after.trim_start().starts_with(':'))
            .then(|| end + after.len() - after.trim_start().len() + 1);
        let tail_start = colon_end.unwrap_or(end);
        // Native comment trivia is outside the edit and is not an argument.
        // Keep real source suffixes, including a # inside a string literal.
        let tail_end = self
            .comments
            .iter()
            .filter(|comment| {
                comment.start >= tail_start
                    && comment.end <= self.line_end
                    && self.source[comment.end..self.line_end].trim().is_empty()
            })
            .map(|comment| comment.start)
            .min()
            .unwrap_or(self.line_end);
        let suffix = !self.source[tail_start..tail_end].trim().is_empty();
        let use_snippets = snippets && !suffix;
        let mut insertion = if suffix {
            // Preserve arguments and fixed words already present to the right.
            self.leading
                .split_whitespace()
                .take(query.split_whitespace().count().max(1))
                .collect::<Vec<_>>()
                .join(" ")
        } else {
            render(self.parts, use_snippets)
        };
        if colon_end.is_some() {
            // Keep the original colon outside the edit even when a plain-text
            // template stops before its first argument slot.
            insertion = insertion.trim_end_matches(':').trim_end().to_owned();
        }
        if self.source[end..self.line_end].starts_with(char::is_whitespace) {
            insertion = insertion.trim_end().to_owned();
        }
        (insertion, use_snippets, suffix)
    }
}

/// Keep an existing exact suffix outside an edit. Never overwrite a mismatched suffix.
pub fn without_suffix(insert: &str, suffix: &str, snippet: bool) -> Option<String> {
    let escaped;
    let suffix = if snippet {
        escaped = escape(suffix);
        &escaped
    } else {
        suffix
    };
    Some(insert.strip_suffix(suffix)?.to_owned())
}

#[derive(Debug)]
pub struct Member<'a> {
    pub owner: &'a str,
    pub proposal: &'a EditorCompletionProposal,
    pub identity: String,
    pub inferred: bool,
    pub label: String,
    pub replace: TextRange,
    pub insert: &'a str,
    pub snippet: bool,
}

#[derive(Default, Debug)]
pub struct Members<'a> {
    pub items: Vec<Member<'a>>,
    pub incomplete: bool,
    pub exclusive: bool,
}

pub fn members<'a>(
    batches: &'a [EditorCompletionBatch],
    source: &str,
    code: TextRange,
    offset: usize,
    snippets: bool,
) -> Members<'a> {
    let mut result = Members::default();
    let mut seen = HashSet::new();
    for batch in batches {
        let [origin] = batch.span.origins.as_slice() else {
            continue;
        };
        let (Ok(start), Ok(end)) = (
            usize::try_from(origin.original_range.start),
            usize::try_from(origin.original_range.end),
        ) else {
            continue;
        };
        if start < code.start
            || end > code.end
            || source.get(start..end) != Some(batch.input.as_str())
        {
            continue;
        }
        for proposal in &batch.output.proposals {
            if proposal.end > batch.input.len() || proposal.start > proposal.end {
                continue;
            }
            let range = TextRange::new(start + proposal.start, start + proposal.end);
            let (Some(prefix), Some(suffix)) = (
                source.get(range.start..offset),
                source.get(offset..range.end),
            ) else {
                continue;
            };
            let inferred = batch.output.inferred;
            result.exclusive |= batch.output.exclusive && !inferred;
            result.incomplete |= !batch.output.complete || inferred;
            if !proposal.filter_text.starts_with(prefix) || !proposal.filter_text.ends_with(suffix)
            {
                continue;
            }
            let identity = format!("editor-query:{}:{}", batch.owner, proposal.id);
            if !seen.insert(identity.clone()) {
                continue;
            }
            let snippet = snippets && proposal.snippet.is_some();
            let insert = if snippets {
                proposal.snippet.as_ref().unwrap_or(&proposal.insert_text)
            } else {
                &proposal.insert_text
            };
            let label = if inferred && !proposal.label.starts_with("[inferred] ") {
                format!("[inferred] {}", proposal.label)
            } else {
                proposal.label.clone()
            };
            result.items.push(Member {
                owner: &batch.owner,
                proposal,
                identity,
                inferred,
                label,
                replace: range,
                insert,
                snippet,
            });
            if result.items.len() == MAX_ITEMS {
                result.incomplete = true;
                return result;
            }
        }
    }
    result
}

#[derive(Debug)]
pub struct SyntaxEdit {
    pub identity: String,
    pub kind: SyntaxKind,
    pub label: String,
    pub replace: TextRange,
    pub insert: String,
    pub snippet: bool,
}

#[derive(Default, Debug)]
pub struct Suggestions<'a> {
    pub locals: Vec<Completion>,
    pub members: Members<'a>,
    pub syntax: Vec<SyntaxEdit>,
    pub incomplete: bool,
}

impl DocumentAnalysis {
    /// Prefix templates and observed local and guest candidates. Richer application
    /// contexts may further restrict or rank these speculative proposals.
    pub fn suggestions_at(&self, byte: usize, snippets: bool) -> Option<Suggestions<'_>> {
        let mut out = Suggestions::default();
        let (row, _) = self.index.lines.at(byte)?;
        if !self.source.is_char_boundary(byte) {
            return None;
        }
        let Some(raw) = self.editing_lines.get(&(row as u32)) else {
            return Some(out);
        };
        if context::blocked(raw, byte, &self.index.blocked) {
            return Some(out);
        }
        let line = context::structure_query_line(&self.source, &self.entry_scopes, raw, byte);
        if matches!(
            line.scope,
            context::Scope::Entries(_) | context::Scope::Pending
        ) {
            return Some(out);
        }
        let start = line.code_start;
        let prefix = self.source.get(start..byte)?;
        let after = self.source.get(byte..line.range.end)?;
        let state = lexical_context(prefix);
        if matches!(state, Lexical::String | Lexical::Comment) {
            return Some(out);
        }
        out.members = members(
            &self.batches,
            &self.source,
            TextRange::new(start, line.range.end),
            byte,
            snippets,
        );
        out.incomplete = out.members.incomplete;
        if out.members.exclusive || matches!(line.scope, context::Scope::Raw) {
            return Some(out);
        }
        out.locals = self.completions_at(byte)?;
        if matches!(state, Lexical::Variable(_)) || prefix.is_empty() {
            return Some(out);
        }
        let suffix = &after[..after.find(|ch| !context::word(ch)).unwrap_or(after.len())];
        let query = prefix.to_lowercase();
        for syntax in self.catalog.syntaxes() {
            let Some(common) = syntax.common() else {
                continue;
            };
            let kind = syntax.kind();
            if !context::allows(
                kind,
                line.root,
                matches!(line.scope, context::Scope::Expressions),
                line.scope,
            ) {
                continue;
            }
            for (i, pattern) in common.patterns.iter().enumerate() {
                if pattern.source.len() > MAX_TEMPLATE_BYTES {
                    out.incomplete = true;
                    continue;
                }
                for (leading, parts) in templates(
                    syntax,
                    &pattern.parsed.elements,
                    self.catalog.plural_rules(),
                    &mut out.incomplete,
                ) {
                    if !leading.to_lowercase().starts_with(&query) {
                        continue;
                    }
                    let (text, snippet, _) = TemplateEdit {
                        source: &self.source,
                        line_end: line.range.end,
                        section: line.section,
                        comments: &line.comments,
                        kind,
                        leading: &leading,
                        parts: &parts,
                    }
                    .insertion(prefix, byte + suffix.len(), snippets);
                    let Some(insert) = without_suffix(&text, suffix, snippet) else {
                        continue;
                    };
                    out.syntax.push(SyntaxEdit {
                        identity: format!("{}:{i}", common.registration_id.as_str()),
                        kind,
                        label: preview(&parts),
                        replace: TextRange::new(start, byte),
                        insert,
                        snippet,
                    });
                    if out.syntax.len() == MAX_ITEMS {
                        out.incomplete = true;
                        return Some(out);
                    }
                }
            }
        }
        Some(out)
    }
}

/// Index within a category in the queried result, before application ranking.
pub enum Choice {
    Syntax(usize),
    Local(usize),
    Member(usize),
}

#[derive(Debug, PartialEq, Eq)]
pub struct Edit {
    pub replace: TextRange,
    pub insert: String,
    pub snippet: bool,
}
impl Suggestions<'_> {
    pub(crate) fn edit(&self, choice: Choice) -> Option<Edit> {
        let (replace, insert, snippet) = match choice {
            Choice::Syntax(i) => {
                let s = self.syntax.get(i)?;
                (s.replace, s.insert.as_str(), s.snippet)
            }
            Choice::Local(i) => {
                let c = self.locals.get(i)?;
                (c.replace, c.insert.as_str(), false)
            }
            Choice::Member(i) => {
                let m = self.members.items.get(i)?;
                (m.replace, m.insert, m.snippet)
            }
        };
        Some(Edit {
            replace,
            insert: insert.to_owned(),
            snippet,
        })
    }
}
