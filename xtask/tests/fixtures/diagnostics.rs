//! Record the fields read at each side of the parser boundary.
use sdk::wit::{Diagnostic, DiagnosticSeverity, MappedSpan, OriginKind};
use std::fmt::Write;

fn span(value: &MappedSpan) -> String {
    let range = &value.virtual_range;
    let mut output = format!("{}..{}", range.start, range.end);
    for origin in &value.origins {
        let kind = match origin.kind {
            OriginKind::Exact => "Exact",
            OriginKind::Replaced => "Replaced",
            OriginKind::Anchored => "Anchored",
        };
        let range = &origin.original_range;
        write!(
            output,
            "[{kind} {}..{} {:?}]",
            range.start, range.end, origin.expansion
        )
        .unwrap();
    }
    output
}

pub fn encode(values: &[Diagnostic]) -> String {
    let mut output = String::new();
    for (i, item) in values.iter().enumerate() {
        if i != 0 {
            output.push_str(" | ");
        }
        let severity = match item.severity {
            DiagnosticSeverity::Error => "Error",
            DiagnosticSeverity::Warning => "Warning",
            DiagnosticSeverity::Information => "Information",
            DiagnosticSeverity::Hint => "Hint",
        };
        write!(
            output,
            "{:?} {:?} {severity} {}",
            item.code,
            item.message,
            span(&item.span)
        )
        .unwrap();
        for related in &item.related {
            write!(output, " => {:?} {}", related.message, span(&related.span)).unwrap();
        }
    }
    output
}

// A rejecting parent cannot return its observations in metadata. Check all
// fields before making the call used to count that observation.
pub fn combined() -> String {
    [
        r#""word.notice" "check the token" Warning 6..10[Exact 6..10 None] => "last" 9..10[Exact 9..10 None] => "first" 6..7[Exact 6..7 None]"#,
        r#""word.info" "token recognized" Information 6..10[Exact 6..10 None] => "digit" 9..10[Exact 9..10 None]"#,
        r#""word.hint" "inspect the prefix" Hint 6..10[Exact 6..10 None] => "prefix" 6..9[Exact 6..9 None]"#,
    ]
    .join(" | ")
}
