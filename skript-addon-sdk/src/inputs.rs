//! Borrow the children of the current hook. No parsing, host calls or caching.
use crate::wit::{
    EffectCandidate, EffectCapture, EffectExpressionCapture, InputFamily, InputPattern, MappedSpan,
    ParsedCapture, RegisteredExpressionPayload, RegisteredSyntaxHandler,
    RegisteredSyntaxHandlerTarget, SyntaxKind, TypeCaptureState,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputError {
    UnknownPattern,
    UnknownRole,
    WrongKind,
    Duplicate(u64),
    Missing(u64),
    Unexpected(u64),
    WrongType(u64),
}

/// Captured registration spelling and normalized type alternatives, not a
/// claim about the type or cardinality of a selected child.
#[derive(Debug, Clone, Copy)]
pub enum Kind {
    Expression {
        spelling: &'static str,
        alternatives: &'static [(&'static str, bool)],
        nullable: bool,
        literals: bool,
        expressions: bool,
        time: i32,
    },
    Regex(&'static str),
}

#[derive(Debug, Clone, Copy)]
pub struct Slot {
    pub name: &'static str,
    pub index: u64,
    pub kind: Kind,
}

impl Slot {
    pub const fn regex(name: &'static str, index: u64, body: &'static str) -> Self {
        Self {
            name,
            index,
            kind: Kind::Regex(body),
        }
    }
}

#[derive(Debug)]
pub struct Pattern {
    pub index: u64,
    pub source: &'static str,
    pub slots: &'static [Slot],
    pub action: &'static str,
    /// Snapshot that supplied the registration spelling.
    pub version: &'static str,
    /// Runtime restriction, only for explicitly versioned mappings.
    pub provider_version: Option<&'static str>,
    pub definition: &'static str,
    pub registration: &'static str,
}

impl Pattern {
    pub fn slot(&self, name: &str) -> Result<&'static Slot, InputError> {
        self.slots
            .iter()
            .find(|s| s.name == name)
            .ok_or(InputError::UnknownRole)
    }
}

/// A generated family is intentionally keyed by provider and full class.
/// Snapshot IDs describe the source. The host selects actual registrations
/// and checks each (index, source) pair before invoking a callback.
pub struct Schema {
    pub provider: &'static str,
    pub class: &'static str,
    pub kind: SyntaxKind,
    pub patterns: &'static [Pattern],
}

impl Schema {
    pub fn handler(&self, key: &str) -> RegisteredSyntaxHandler {
        let mut patterns = Vec::<InputPattern>::new();
        for p in self.patterns {
            if !patterns.iter().any(|r| {
                r.index == p.index
                    && r.source == p.source
                    && r.provider_version.as_deref() == p.provider_version
            }) {
                patterns.push(InputPattern {
                    provider_version: p.provider_version.map(str::to_owned),
                    index: p.index,
                    source: p.source.into(),
                });
            }
        }
        crate::syntax_handler(
            key,
            self.kind,
            RegisteredSyntaxHandlerTarget::Inputs(InputFamily {
                provider: self.provider.into(),
                element_class: self.class.into(),
                patterns,
            }),
        )
    }

    pub fn pattern(&self, index: u64, source: &str) -> Result<&'static Pattern, InputError> {
        self.patterns
            .iter()
            .find(|p| p.index == index && p.source == source)
            .ok_or(InputError::UnknownPattern)
    }

    pub fn effect<'a>(&self, candidate: &'a EffectCandidate) -> Result<Inputs<'a>, InputError> {
        if self.kind != SyntaxKind::Effect || candidate.element_class.as_deref() != Some(self.class)
        {
            return Err(InputError::WrongKind);
        }
        Inputs::new(
            self.pattern(candidate.pattern_index, &candidate.pattern)?,
            &candidate.captures,
            &candidate.parsed_captures,
        )
    }

    pub fn expression<'a>(
        &self,
        candidate: &'a RegisteredExpressionPayload,
    ) -> Result<Inputs<'a>, InputError> {
        if self.kind != SyntaxKind::Expression || candidate.element_class != self.class {
            return Err(InputError::WrongKind);
        }
        Inputs::new(
            self.pattern(candidate.pattern_index, &candidate.pattern)?,
            &candidate.captures,
            &candidate.parsed_captures,
        )
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Expression<'a> {
    pub slot: &'static Slot,
    pub source: &'a EffectExpressionCapture,
    pub parsed: &'a ParsedCapture,
}

#[derive(Debug, Clone, Copy)]
pub enum Value<'a> {
    Explicit(Expression<'a>),
    Default(Expression<'a>),
    Null(&'a EffectExpressionCapture),
    Omitted(&'a EffectExpressionCapture),
}

#[derive(Debug, Clone, Copy)]
pub struct Regex<'a> {
    pub slot: &'static Slot,
    pub span: &'a MappedSpan,
    pub text: &'a str,
    pub parsed: Option<&'a ParsedCapture>,
}

fn index(raw: &EffectCapture) -> u64 {
    match raw {
        EffectCapture::Expression(v) => v.capture_index,
        EffectCapture::Regex(v) => v.capture_index,
    }
}

fn unique<T>(mut items: impl Iterator<Item = T>, i: u64) -> Result<Option<T>, InputError> {
    let first = items.next();
    if items.next().is_some() {
        return Err(InputError::Duplicate(i));
    }
    Ok(first)
}

impl<'a> Regex<'a> {
    /// For an explicitly declared regex on a hand-written registration.
    pub fn read(
        candidate: &'a RegisteredExpressionPayload,
        slot: &'static Slot,
    ) -> Result<Self, InputError> {
        let result = Self::get(&candidate.captures, &candidate.parsed_captures, slot)?;
        let Kind::Regex(body) = slot.kind else {
            return Err(InputError::WrongKind);
        };
        let EffectCapture::Regex(raw) = candidate
            .captures
            .iter()
            .find(|c| index(c) == slot.index)
            .ok_or(InputError::Missing(slot.index))?
        else {
            return Err(InputError::WrongKind);
        };
        let span = &raw.pattern_span;
        if candidate
            .pattern
            .get(span.start as usize..span.end as usize)
            .and_then(|v| v.strip_prefix('<'))
            .and_then(|v| v.strip_suffix('>'))
            != Some(body)
        {
            return Err(InputError::UnknownPattern);
        }
        Ok(result)
    }

    fn get(
        raw: &'a [EffectCapture],
        parsed: &'a [ParsedCapture],
        slot: &'static Slot,
    ) -> Result<Self, InputError> {
        let i = slot.index;
        if !matches!(slot.kind, Kind::Regex(_)) {
            return Err(InputError::WrongKind);
        }
        let Some(EffectCapture::Regex(r)) = unique(raw.iter().filter(|c| index(c) == i), i)? else {
            return Err(InputError::Missing(i));
        };
        Ok(Self {
            slot,
            span: &r.span,
            text: &r.value,
            parsed: unique(parsed.iter().filter(|p| p.capture_index == i), i)?,
        })
    }
}

pub struct Inputs<'a> {
    pub pattern: &'static Pattern,
    raw: &'a [EffectCapture],
    parsed: &'a [ParsedCapture],
}

impl<'a> Inputs<'a> {
    pub fn new(
        pattern: &'static Pattern,
        raw: &'a [EffectCapture],
        parsed: &'a [ParsedCapture],
    ) -> Result<Self, InputError> {
        for (pos, capture) in raw.iter().enumerate() {
            let i = index(capture);
            if raw[..pos].iter().any(|other| index(other) == i) {
                return Err(InputError::Duplicate(i));
            }
            let slot = pattern
                .slots
                .iter()
                .find(|s| s.index == i)
                .ok_or(InputError::Unexpected(i))?;
            match (&slot.kind, capture) {
                (Kind::Expression { spelling, .. }, EffectCapture::Expression(c))
                    if c.expression == *spelling => {}
                (Kind::Regex(_), EffectCapture::Regex(_)) => {}
                _ => return Err(InputError::WrongType(i)),
            }
        }
        for (pos, child) in parsed.iter().enumerate() {
            let i = child.capture_index;
            if parsed[..pos].iter().any(|other| other.capture_index == i) {
                return Err(InputError::Duplicate(i));
            }
            if !raw.iter().any(|c| index(c) == i) {
                return Err(InputError::Unexpected(i));
            }
        }
        Ok(Self {
            pattern,
            raw,
            parsed,
        })
    }

    pub fn value(&self, name: &str) -> Result<Value<'a>, InputError> {
        let slot = self.pattern.slot(name)?;
        let i = slot.index;
        if !matches!(slot.kind, Kind::Expression { .. }) {
            return Err(InputError::WrongKind);
        }
        let Some(EffectCapture::Expression(source)) = self.raw.iter().find(|c| index(c) == i)
        else {
            return Err(InputError::Missing(i));
        };
        let parsed = self.parsed.iter().find(|child| child.capture_index == i);
        match (source.state, parsed) {
            (TypeCaptureState::Null, None) => Ok(Value::Null(source)),
            (TypeCaptureState::Omitted, None) => Ok(Value::Omitted(source)),
            (TypeCaptureState::Explicit, Some(parsed)) => Ok(Value::Explicit(Expression {
                slot,
                source,
                parsed,
            })),
            (TypeCaptureState::Default, Some(parsed)) => Ok(Value::Default(Expression {
                slot,
                source,
                parsed,
            })),
            (_, None) => Err(InputError::Missing(i)),
            _ => Err(InputError::Unexpected(i)),
        }
    }
    pub fn expression(&self, name: &str) -> Result<Expression<'a>, InputError> {
        match self.value(name)? {
            Value::Default(v) | Value::Explicit(v) => Ok(v),
            _ => Err(InputError::Missing(self.pattern.slot(name)?.index)),
        }
    }
    /// A regex on an unselected branch has no raw capture. A zero-width match does.
    pub fn optional_regex(&self, name: &str) -> Result<Option<Regex<'a>>, InputError> {
        match self.regex(name) {
            Ok(value) => Ok(Some(value)),
            Err(InputError::Missing(_)) => Ok(None),
            Err(error) => Err(error),
        }
    }
    pub fn regex(&self, name: &str) -> Result<Regex<'a>, InputError> {
        Regex::get(self.raw, self.parsed, self.pattern.slot(name)?)
    }
}
