//! Provider contracts and native capture checks shared by read-only queries and editors.
use parser_wasm::host::{AstNode, CaptureValue, source_geometry};
use serde::Deserialize;
use skript_parser::TextRange;
use std::collections::{BTreeMap, HashMap};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VariableIdentity {
    pub name: String,
    pub scope: String,
    pub resolution: String,
    pub alias_key: Option<String>,
    pub list: bool,
    #[serde(default)]
    pub name_range: Option<VariableNameRange>,
}

#[derive(Deserialize)]
pub struct VariableNameRange {
    pub start: u64,
    pub end: u64,
    #[serde(default)]
    pub grammar: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParameterBindings {
    pub version: u32,
    pub parameters: Vec<ParameterBinding>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ParameterBinding {
    pub identity: VariableIdentity,
    pub class_name: String,
    pub single: bool,
    pub start: u64,
    pub end: u64,
}

/// Shared provider contract used by semantic facts and current-header completion.
/// Repeated or unsupported records cannot certify parameter declarations.
pub fn parameter_bindings<'a>(
    metadata: impl Iterator<Item = (&'a str, &'a str)>,
) -> Option<ParameterBindings> {
    let mut values =
        metadata.filter_map(|(key, value)| (key == "skript.semantic.parameters").then_some(value));
    let value = values.next()?;
    if values.next().is_some() {
        return None;
    }
    let data: ParameterBindings = serde_json::from_str(value).ok()?;
    matches!(data.version, 1 | 2).then_some(data)
}

/// Only accepted final AST projections participate: TreeEdit can retain unused
/// old virtual bytes while appending the replacement fragment.
#[derive(Clone, Copy)]
pub struct ExactProjection {
    pub virtual_range: TextRange,
    pub original: TextRange,
    pub context: u64,
}

pub fn exact_projection(
    mapped: &skript_parser::MappedSource,
    node: &AstNode,
) -> Option<ExactProjection> {
    let virtual_range = TextRange::new(
        node.span.virtual_range.start.try_into().ok()?,
        node.span.virtual_range.end.try_into().ok()?,
    );
    if mapped
        .virtual_source()
        .get(virtual_range.start..virtual_range.end)?
        != node.text
    {
        return None;
    }
    let span = mapped.map_range(virtual_range).ok()?;
    let [origin] = span.origins.as_slice() else {
        return None;
    };
    (origin.kind == skript_parser::OriginKind::Exact).then_some(ExactProjection {
        virtual_range,
        original: origin.original_range,
        context: node.syntax_context,
    })
}

/// Union each affine/hygiene family first so nested nodes count only once.
/// Then sweep half-open endpoints; more than one family means ambiguous origin.
pub fn projection_conflicts(active: &[ExactProjection]) -> Vec<TextRange> {
    let mut groups: BTreeMap<(i128, u64), Vec<TextRange>> = BTreeMap::new();
    for projection in active.iter().filter(|p| !p.original.is_empty()) {
        groups
            .entry((
                projection.virtual_range.start as i128 - projection.original.start as i128,
                projection.context,
            ))
            .or_default()
            .push(projection.original);
    }
    let mut events: BTreeMap<usize, i64> = BTreeMap::new();
    for ranges in groups.values_mut() {
        ranges.sort_by_key(|r| (r.start, r.end));
        let mut merged: Vec<TextRange> = Vec::new();
        for range in ranges.iter().copied() {
            if let Some(last) = merged.last_mut()
                && range.start <= last.end
            {
                last.end = last.end.max(range.end);
            } else {
                merged.push(range);
            }
        }
        for range in merged {
            *events.entry(range.start).or_default() += 1;
            *events.entry(range.end).or_default() -= 1;
        }
    }
    let mut conflicts: Vec<TextRange> = Vec::new();
    let mut count = 0i64;
    let mut previous = 0;
    for (at, delta) in events {
        if count > 1 && previous < at {
            if let Some(last) = conflicts.last_mut()
                && last.end == previous
            {
                last.end = at;
            } else {
                conflicts.push(TextRange::new(previous, at));
            }
        }
        count += delta;
        previous = at;
    }
    conflicts
}

pub fn unique_projection(conflicts: &[TextRange], original: TextRange) -> bool {
    if original.is_empty() {
        return false;
    }
    let next = conflicts.partition_point(|range| range.end <= original.start);
    conflicts
        .get(next)
        .is_none_or(|range| range.start >= original.end)
}

pub fn capture_node(node: &AstNode, index: u64, nodes: &HashMap<u64, &AstNode>) -> Option<u64> {
    if !source_geometry::pattern_capture_geometry_is_current(node) {
        return None;
    }
    let native = format!("{}{index}", source_geometry::PATTERN_CAPTURE_PREFIX);
    let mut slots = node
        .captures
        .iter()
        .filter(|capture| capture.name == native);
    let CaptureValue::Span(slot) = &slots.next()?.value else {
        return None;
    };
    if slots.next().is_some() {
        return None;
    }
    let prefix = format!("{index}:");
    let mut matches = node
        .captures
        .iter()
        .filter(|capture| capture.name.starts_with(&prefix));
    let capture = matches.next()?;
    if matches.next().is_some() {
        return None;
    }
    let CaptureValue::Node(id) = capture.value else {
        return None;
    };
    if !node.children.contains(&id) {
        return None;
    }
    let child = nodes.get(&id)?;
    (slot.virtual_range.start <= child.span.virtual_range.start
        && child.span.virtual_range.end <= slot.virtual_range.end)
        .then_some(id)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VariableRead {
    pub version: u32,
    pub requested_types: Vec<String>,
    pub may_refresh_player: bool,
    #[serde(default)]
    pub no_refresh_types: Vec<String>,
    #[serde(default)]
    pub missing_value: Option<MissingVariableValue>,
}
#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum MissingVariableValue {
    Empty,
}

impl VariableRead {
    pub fn parse(json: &str, leaf: bool) -> Option<Self> {
        let read: Self = serde_json::from_str(json).ok()?;
        (leaf && matches!(read.version, 1..=3) && !read.requested_types.is_empty()).then_some(read)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsupported_read_records_do_not_establish_access() {
        let valid =
            r#"{"version":3,"requestedTypes":["java.lang.Object"],"mayRefreshPlayer":false}"#;
        assert!(VariableRead::parse(valid, true).is_some());
        assert!(VariableRead::parse(valid, false).is_none());
        for invalid in [
            "bad".into(),
            valid.replace('3', "99"),
            valid.replace("\"java.lang.Object\"", ""),
        ] {
            assert!(VariableRead::parse(&invalid, true).is_none());
        }
    }
}
