//! Skript-compatible parsing of registered Function calls.
//!
//! Call syntax and signature matching are independent from the source of a
//! [`FunctionDefinition`]. SSG catalog definitions and document-defined Functions
//! supplied by an expression environment use the same call parser.
//!
//! Name, argument, exact-signature, list-signature, and named-argument behavior
//! is based on Skript 2.15.4's
//! [`FunctionReferenceParser`](https://github.com/SkriptLang/Skript/blob/2.15.4/src/main/java/org/skriptlang/skript/common/function/FunctionReferenceParser.java)
//! and
//! [`FunctionArgumentParser`](https://github.com/SkriptLang/Skript/blob/2.15.4/src/main/java/org/skriptlang/skript/common/function/FunctionArgumentParser.java).
//! [`crate::FunctionVersionPolicy`] gates version-dependent features.

use crate::expression::{
    ExpressionCandidate, ExpressionExpectedType, ExpressionNode, ExpressionNodeKind,
    ExpressionParseEnvironment, ExpressionParseError, ExpressionSession, PrefixParse,
};
use crate::pattern_match::{
    find_parenthesis_end, find_quote_end, find_variable_end, java_trim_range,
};
use crate::{FailureTrace, PatternFailure, PatternFailureReason, TextRange, choose_failure_trace};
use std::collections::{BTreeMap, HashSet};
use syntaxes::{ClassName, Function, Multiplicity, ParameterModifier};

/// One Function signature consumable by the native call parser.
///
/// Catalog-backed and document-backed Functions use this same shape.
/// An environment-provided definition with the same parameter signature takes
/// precedence over the catalog definition, matching Skript's local namespace
/// lookup before its global namespace.
///
/// # Examples
///
/// An environment can expose a Function declared by the current document
/// without changing the call parser:
///
/// ```
/// use skript_parser::{FunctionDefinition, FunctionParameterDefinition};
/// use std::collections::BTreeMap;
/// use syntaxes::ClassName;
///
/// let definition = FunctionDefinition {
///     parser_id: "document.function".to_owned(),
///     name: "double".to_owned(),
///     definition_id: "document:function:double".to_owned(),
///     registration_id: "document:function:double:0".to_owned(),
///     registration_order: 0,
///     return_type: Some(ClassName("java.lang.Number".to_owned())),
///     return_type_is_single: true,
///     parameters: vec![FunctionParameterDefinition {
///         name: "value".to_owned(),
///         parameter_type: ClassName("java.lang.Number".to_owned()),
///         single: true,
///         optional: false,
///     }],
///     metadata: BTreeMap::new(),
/// };
/// assert_eq!(definition.name, "double");
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionDefinition {
    pub parser_id: String,
    pub name: String,
    pub definition_id: String,
    pub registration_id: String,
    pub registration_order: usize,
    pub return_type: Option<ClassName>,
    pub return_type_is_single: bool,
    pub parameters: Vec<FunctionParameterDefinition>,
    pub metadata: BTreeMap<String, String>,
}

impl FunctionDefinition {
    /// Stable semantic signature witness independent of reusable registration IDs.
    pub fn signature_key(&self) -> String {
        serde_json::json!({
            "name": self.name,
            "returnType": self.return_type.as_ref().map(ClassName::as_str),
            "single": self.return_type_is_single,
            "parameters": self.parameters.iter().map(|parameter| serde_json::json!({
                "name":parameter.name,
                "className":parameter.parameter_type.as_str(),
                "single":parameter.single,
                "optional":parameter.optional,
            })).collect::<Vec<_>>(),
        })
        .to_string()
    }

    /// Projects one catalog signature using the same component types and
    /// parameter flags as the call parser. This does not select an overload.
    pub fn from_catalog(function: &Function) -> Self {
        Self {
            parser_id: "core.function".to_owned(),
            name: function.name.clone(),
            definition_id: function.definition_id.as_str().to_owned(),
            registration_id: function.registration_id.as_str().to_owned(),
            registration_order: function.registration_order,
            return_type: function.return_type.as_ref().map(component_type),
            return_type_is_single: function.return_type_is_single,
            parameters: function
                .parameters
                .iter()
                .map(|parameter| FunctionParameterDefinition {
                    name: parameter.name.clone(),
                    parameter_type: component_type(&parameter.parameter_type),
                    single: parameter.single,
                    optional: parameter.modifiers.contains(&ParameterModifier::Optional),
                })
                .collect(),
            metadata: BTreeMap::from([
                ("function.addon".to_owned(), function.addon.name.clone()),
                (
                    "function.addon-version".to_owned(),
                    function.addon.version.clone(),
                ),
            ]),
        }
    }

    /// Current complete call argument ranges using the native named/optional
    /// argument binder. A plural list signature requires whole-list resolution
    /// and deliberately provides no positional editing proof.
    pub fn argument_expectations(
        &self,
        input: &str,
        policy: crate::FunctionVersionPolicy,
    ) -> Option<Vec<(TextRange, ExpressionExpectedType)>> {
        let call = parse_call_syntax(
            input,
            TextRange::new(0, input.len()),
            &[input.len()],
            policy,
        )?;
        if call.name != self.name
            || self.is_list_signature()
            || call.arguments.len() > self.parameters.len()
            || (!self.allows_named_arguments()
                && call.arguments.iter().any(|a| a.kind == ArgumentKind::Named))
        {
            return None;
        }
        let mapped = map_exact_arguments(&self.parameters, &call.arguments)?;
        Some(
            mapped
                .into_iter()
                .zip(&self.parameters)
                .flat_map(|(argument, parameter)| {
                    argument
                        .values
                        .into_iter()
                        .map(|range| {
                            (
                                range,
                                ExpressionExpectedType {
                                    class_name: parameter.parameter_type.clone(),
                                    plural: !parameter.single,
                                },
                            )
                        })
                        .collect::<Vec<_>>()
                })
                .collect(),
        )
    }

    pub(crate) fn shape(&self) -> Vec<(ClassName, bool)> {
        self.parameters
            .iter()
            .map(|parameter| (parameter.parameter_type.clone(), parameter.single))
            .collect()
    }

    fn return_multiplicity(&self) -> Multiplicity {
        if self.return_type_is_single {
            Multiplicity::Single
        } else {
            Multiplicity::Multiple
        }
    }

    fn is_list_signature(&self) -> bool {
        self.parameters.len() == 1 && !self.parameters[0].single
    }

    fn allows_named_arguments(&self) -> bool {
        self.metadata
            .get("function.named-arguments")
            .is_none_or(|value| value != "false")
    }
}

/// One parameter in a Function definition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionParameterDefinition {
    pub name: String,
    pub parameter_type: ClassName,
    pub single: bool,
    pub optional: bool,
}

/// Request for non-catalog Function definitions visible in the current scope.
pub struct FunctionLookupRequest<'a> {
    pub name: &'a str,
    pub context: &'a crate::ExpressionParseContext,
}

/// Structured identity and argument mapping for one resolved Function call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionCall {
    pub name: String,
    pub definition_id: String,
    pub registration_id: String,
    pub arguments: Vec<FunctionArgument>,
}

/// Mapping from a declared parameter to its parsed child Expressions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionArgument {
    pub parameter_name: String,
    pub supplied_name: Option<String>,
    pub child_start: usize,
    pub child_count: usize,
    pub omitted: bool,
}

impl FunctionCall {
    /// Validates declaration-ordered, exclusive ownership of the call's children.
    ///
    /// # Errors
    /// Returns an explanation for blank identities, duplicate parameters, or
    /// invalid child ranges. This checks structure, not a provider's semantics.
    pub fn validate_children(&self, child_count: usize) -> Result<(), String> {
        if [&self.name, &self.definition_id, &self.registration_id]
            .iter()
            .any(|value| value.trim().is_empty())
        {
            return Err("Function name and registration identities must not be blank".to_owned());
        }
        let mut names = std::collections::BTreeSet::new();
        let mut next = 0;
        for argument in &self.arguments {
            if argument.parameter_name.trim().is_empty()
                || !names.insert(argument.parameter_name.as_str())
                || argument
                    .supplied_name
                    .as_ref()
                    .is_some_and(|name| name.trim().is_empty())
            {
                return Err("Function parameter names must be nonblank and unique".to_owned());
            }
            let end = argument
                .child_start
                .checked_add(argument.child_count)
                .ok_or("Function argument child range overflows")?;
            if argument.child_start != next || end > child_count {
                return Err(
                    "Function argument children must be contiguous, ordered, and in range"
                        .to_owned(),
                );
            }
            if argument.omitted != (argument.child_count == 0)
                || (argument.omitted && argument.supplied_name.is_some())
            {
                return Err(
                    "Function omitted arguments must have no supplied name or children".to_owned(),
                );
            }
            next = end;
        }
        if next != child_count {
            return Err("Function has children not owned by a parameter".to_owned());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ArgumentKind {
    Named,
    Unnamed,
}

#[derive(Debug, Clone)]
struct ParsedArgument {
    kind: ArgumentKind,
    name: Option<String>,
    value: TextRange,
    raw: TextRange,
}

#[derive(Debug)]
struct CallSyntax {
    name: String,
    arguments: Vec<ParsedArgument>,
    range: TextRange,
}

enum Selection {
    None,
    Unresolved(FailureTrace),
    One(Box<ExpressionCandidate>),
    Ambiguous,
}

struct DefinitionParse {
    candidate: Option<ExpressionCandidate>,
    failure: Option<FailureTrace>,
}

struct ParameterParse {
    nodes: Option<Vec<ExpressionNode>>,
    failure: Option<FailureTrace>,
}

pub(crate) fn parse_function_call<E: ExpressionParseEnvironment>(
    session: &mut ExpressionSession<'_, E>,
    range: TextRange,
    candidate_ends: &[usize],
    expected_types: &[ExpressionExpectedType],
    depth: usize,
) -> Result<PrefixParse, ExpressionParseError> {
    let Some(call) = parse_call_syntax(
        session.source().virtual_source(),
        range,
        candidate_ends,
        session.function_policy(),
    ) else {
        return Ok(PrefixParse::default());
    };
    resolve_function_call(session, &call, Some(expected_types), depth)
}

pub(crate) enum FunctionStatementParse {
    NotCall,
    Selected(ExpressionNode),
    Unselected(Option<FailureTrace>),
}

/// A statement requires the complete call and may discard any return value.
/// Its argument effects are adopted only after unique signature resolution.
pub(crate) fn parse_function_statement<E: ExpressionParseEnvironment>(
    session: &mut ExpressionSession<'_, E>,
    range: TextRange,
    depth: usize,
) -> Result<FunctionStatementParse, ExpressionParseError> {
    session.check_cancelled()?;
    let Some(call) = parse_call_syntax(
        session.source().virtual_source(),
        range,
        &[range.end],
        session.function_policy(),
    ) else {
        return Ok(FunctionStatementParse::NotCall);
    };
    session
        .begin_semantic_candidate()
        .map_err(environment_error)?;
    let parsed = (|| {
        let mut parsed = resolve_function_call(session, &call, None, depth)?;
        session.check_cancelled()?;
        if let Some(candidate) = parsed.candidates.pop() {
            session.select_expression(&candidate.node)?;
            Ok(FunctionStatementParse::Selected(candidate.node))
        } else {
            Ok(FunctionStatementParse::Unselected(parsed.failure))
        }
    })();
    let accepted = matches!(&parsed, Ok(FunctionStatementParse::Selected(_)));
    session
        .finish_semantic_candidate(accepted)
        .map_err(environment_error)?;
    parsed
}

fn resolve_function_call<E: ExpressionParseEnvironment>(
    session: &mut ExpressionSession<'_, E>,
    call: &CallSyntax,
    expected_types: Option<&[ExpressionExpectedType]>,
    depth: usize,
) -> Result<PrefixParse, ExpressionParseError> {
    if !session.function_namespace_complete() {
        return Err(crate::FunctionNamespaceUnavailable {
            name: call.name.clone(),
            span: session.map_range(call.range)?.mapped,
        }
        .into());
    }
    if duplicate_named_argument(&call.arguments) {
        return Ok(PrefixParse::default());
    }
    let all_definitions = session.function_definitions(&call.name)?;
    let definitions = all_definitions
        .iter()
        .filter(|definition| {
            expected_types.is_none_or(|expected| {
                definition.return_type.is_some()
                    && (session.return_type_matches(definition.return_type.as_ref(), expected)
                        || !session.catalog().conversion_known())
                    && session
                        .multiplicity_matches(Some(definition.return_multiplicity()), expected)
            })
        })
        .collect::<Vec<_>>();
    if definitions.is_empty() {
        return Ok(PrefixParse {
            candidates: Vec::new(),
            failure: rejected_return_failure(
                session,
                call,
                &all_definitions,
                expected_types,
                depth,
            )?,
        });
    }

    let exact = definitions
        .iter()
        .copied()
        .filter(|definition| !definition.is_list_signature())
        .collect::<Vec<_>>();
    let (exact, exact_failure) =
        select_unique(session, call, &exact, depth, false, expected_types)?;
    match exact {
        Selection::Unresolved(trace) => {
            return Ok(PrefixParse {
                candidates: Vec::new(),
                failure: Some(trace),
            });
        }
        Selection::One(candidate) => {
            return Ok(PrefixParse {
                candidates: vec![*candidate],
                failure: None,
            });
        }
        Selection::Ambiguous => return Ok(PrefixParse::default()),
        Selection::None => {}
    }

    let list = definitions
        .iter()
        .copied()
        .filter(|definition| definition.is_list_signature())
        .collect::<Vec<_>>();
    let (list, list_failure) = select_unique(session, call, &list, depth, true, expected_types)?;
    Ok(match list {
        Selection::Unresolved(trace) => PrefixParse {
            candidates: Vec::new(),
            failure: Some(trace),
        },
        Selection::One(candidate) => PrefixParse {
            candidates: vec![*candidate],
            failure: None,
        },
        Selection::None => PrefixParse {
            candidates: Vec::new(),
            failure: choose_failure_trace(
                choose_failure_trace(exact_failure, list_failure),
                rejected_return_failure(session, call, &all_definitions, expected_types, depth)?,
            ),
        },
        Selection::Ambiguous => PrefixParse::default(),
    })
}

/// Only failed typed requests enter this path. Bind each rejected signature's
/// arguments with their real parameter types; never reparse the call as Object.
/// Recovery scopes discard all context, state, receipts and memoized resolutions.
fn rejected_return_failure<E: ExpressionParseEnvironment>(
    session: &mut ExpressionSession<'_, E>,
    call: &CallSyntax,
    definitions: &[FunctionDefinition],
    expected: Option<&[ExpressionExpectedType]>,
    depth: usize,
) -> Result<Option<FailureTrace>, ExpressionParseError> {
    let Some(expected) =
        expected.filter(|expected| !expected.is_empty() && session.catalog().conversion_known())
    else {
        return Ok(None);
    };
    let rejected = definitions
        .iter()
        .filter(|definition| {
            definition.return_type.is_some()
                && !(session.return_type_matches(definition.return_type.as_ref(), expected)
                    && session
                        .multiplicity_matches(Some(definition.return_multiplicity()), expected))
        })
        .collect::<Vec<_>>();
    for list in [false, true] {
        let mut selected = None;
        for definition in rejected
            .iter()
            .filter(|definition| definition.is_list_signature() == list)
        {
            session.check_cancelled()?;
            let checkpoint = session.begin_recovery_scope().map_err(environment_error)?;
            let parsed = (|| {
                session
                    .begin_expression_candidate()
                    .map_err(environment_error)?;
                if list {
                    parse_list_definition(session, call, definition, depth)
                } else {
                    parse_exact_definition(session, call, definition, depth)
                }
            })();
            // Also unwind on parse errors and cancellation. No diagnostic probe
            // may leave an adopted argument or live deferred guest receipt.
            session
                .finish_recovery_scope(checkpoint, false)
                .map_err(environment_error)?;
            let Some(candidate) = parsed?.candidate else {
                continue;
            };
            if selected.is_some() {
                return Ok(None);
            } // ambiguous binding
            selected = Some(candidate.node);
        }
        if let Some(node) = selected {
            return Ok(session.type_mismatch_trace(
                node.span,
                node.return_type.as_ref(),
                &node.possible_return_types,
                node.possible_return_types_state,
                expected,
            ));
        }
    }
    Ok(None)
}

fn select_unique<E: ExpressionParseEnvironment>(
    session: &mut ExpressionSession<'_, E>,
    call: &CallSyntax,
    definitions: &[&FunctionDefinition],
    depth: usize,
    list_signature: bool,
    expected: Option<&[ExpressionExpectedType]>,
) -> Result<(Selection, Option<FailureTrace>), ExpressionParseError> {
    let mut selected = None;
    let mut failure = None;
    let mut unresolved = None;
    for definition in definitions {
        session.check_cancelled()?;
        session
            .begin_semantic_candidate()
            .map_err(environment_error)?;
        session
            .begin_expression_candidate()
            .map_err(environment_error)?;
        let parsed = if list_signature {
            parse_list_definition(session, call, definition, depth)
        } else {
            parse_exact_definition(session, call, definition, depth)
        };
        let mut parsed = match parsed {
            Ok(parsed) => parsed,
            Err(error) => {
                session
                    .defer_expression_candidate(false)
                    .map_err(environment_error)?;
                session
                    .finish_semantic_candidate(false)
                    .map_err(environment_error)?;
                return Err(error);
            }
        };
        // A return conversion can affect overload selection just as an
        // argument conversion can. Check it before committing any effects.
        if let (Some(expected), Some(candidate)) = (expected, &parsed.candidate)
            && !session.return_type_matches(candidate.node.return_type.as_ref(), expected)
        {
            let node = &candidate.node;
            parsed.failure = session
                .type_mismatch_trace(
                    node.span.clone(),
                    node.return_type.as_ref(),
                    &node.possible_return_types,
                    node.possible_return_types_state,
                    expected,
                )
                .and_then(|trace| conversion_unknown(&trace));
            parsed.candidate = None;
        }
        if parsed
            .failure
            .as_ref()
            .is_some_and(FailureTrace::conversion_unknown)
        {
            unresolved = choose_failure_trace(unresolved, parsed.failure);
        } else {
            failure = choose_failure_trace(failure, parsed.failure);
        }
        let Some(mut candidate) = parsed.candidate else {
            session
                .defer_expression_candidate(false)
                .map_err(environment_error)?;
            session
                .finish_semantic_candidate(false)
                .map_err(environment_error)?;
            continue;
        };
        candidate.node.effects = session
            .defer_expression_candidate(true)
            .map_err(environment_error)?;
        session
            .finish_semantic_candidate(true)
            .map_err(environment_error)?;
        if selected.is_none() {
            selected = Some(candidate);
            continue;
        }
        return Ok((Selection::Ambiguous, failure));
    }
    // A viable but unsettled overload prevents a unique choice, including
    // falling through to a list signature when an exact one might apply.
    if let Some(trace) = unresolved {
        return Ok((Selection::Unresolved(trace), None));
    }
    Ok((
        selected.map_or(Selection::None, |candidate| {
            Selection::One(Box::new(candidate))
        }),
        failure,
    ))
}

fn parse_exact_definition<E: ExpressionParseEnvironment>(
    session: &mut ExpressionSession<'_, E>,
    call: &CallSyntax,
    definition: &FunctionDefinition,
    depth: usize,
) -> Result<DefinitionParse, ExpressionParseError> {
    if call
        .arguments
        .iter()
        .any(|argument| argument.kind == ArgumentKind::Named)
        && !definition.allows_named_arguments()
    {
        return Ok(DefinitionParse {
            candidate: None,
            failure: None,
        });
    }
    let required = definition
        .parameters
        .iter()
        .filter(|parameter| !parameter.optional)
        .count();
    if call.arguments.len() < required || call.arguments.len() > definition.parameters.len() {
        return Ok(DefinitionParse {
            candidate: None,
            failure: None,
        });
    }
    let Some(mapped) = map_exact_arguments(&definition.parameters, &call.arguments) else {
        return Ok(DefinitionParse {
            candidate: None,
            failure: None,
        });
    };
    build_candidate(session, call, definition, mapped, depth)
}

fn parse_list_definition<E: ExpressionParseEnvironment>(
    session: &mut ExpressionSession<'_, E>,
    call: &CallSyntax,
    definition: &FunctionDefinition,
    depth: usize,
) -> Result<DefinitionParse, ExpressionParseError> {
    let parameter = &definition.parameters[0];
    if call
        .arguments
        .iter()
        .any(|argument| argument.kind == ArgumentKind::Named)
        && !definition.allows_named_arguments()
    {
        return Ok(DefinitionParse {
            candidate: None,
            failure: None,
        });
    }
    if call.arguments.len() > 1
        && call
            .arguments
            .iter()
            .any(|argument| argument.kind == ArgumentKind::Named)
    {
        return Ok(DefinitionParse {
            candidate: None,
            failure: None,
        });
    }
    if let [argument] = call.arguments.as_slice()
        && argument.kind == ArgumentKind::Named
        && argument.name.as_deref() != Some(parameter.name.as_str())
    {
        return Ok(DefinitionParse {
            candidate: None,
            failure: None,
        });
    }
    if call.arguments.is_empty() && !parameter.optional {
        return Ok(DefinitionParse {
            candidate: None,
            failure: None,
        });
    }

    let supplied_name = call.arguments.first().and_then(|argument| {
        (argument.kind == ArgumentKind::Named)
            .then(|| argument.name.clone())
            .flatten()
    });
    // Skript parses all outer arguments of a one-parameter plural Function as
    // one Expression list. Keeping the commas here is what makes `(1,2),3`
    // a nested list (invalid) while allowing both `1,2` and `(1,2)`.
    let values = call
        .arguments
        .first()
        .zip(call.arguments.last())
        .map(|(first, last)| vec![TextRange::new(first.value.start, last.value.end)])
        .unwrap_or_default();
    build_candidate(
        session,
        call,
        definition,
        vec![MappedArgument {
            supplied_name,
            values,
        }],
        depth,
    )
}

#[derive(Debug)]
struct MappedArgument {
    supplied_name: Option<String>,
    values: Vec<TextRange>,
}

fn map_exact_arguments(
    parameters: &[FunctionParameterDefinition],
    arguments: &[ParsedArgument],
) -> Option<Vec<MappedArgument>> {
    let has_names = arguments
        .iter()
        .any(|argument| argument.kind == ArgumentKind::Named);
    let mut mapped = (0..parameters.len())
        .map(|_| MappedArgument {
            supplied_name: None,
            values: Vec::new(),
        })
        .collect::<Vec<_>>();
    if !has_names {
        for (index, argument) in arguments.iter().enumerate() {
            mapped[index].values.push(argument.value);
        }
        return required_parameters_are_present(parameters, &mapped).then_some(mapped);
    }

    let parameter_indexes = parameters
        .iter()
        .enumerate()
        .map(|(index, parameter)| (parameter.name.as_str(), index))
        .collect::<BTreeMap<_, _>>();
    for argument in arguments {
        let Some(name) = argument.name.as_deref() else {
            continue;
        };
        if argument.kind == ArgumentKind::Named
            && let Some(index) = parameter_indexes.get(name).copied()
        {
            mapped[index].supplied_name = Some(name.to_owned());
            mapped[index].values.push(argument.value);
        }
    }

    let mut cursor = 0usize;
    for (argument_index, argument) in arguments.iter().enumerate() {
        if argument.kind == ArgumentKind::Named
            && let Some(index) = argument
                .name
                .as_deref()
                .and_then(|name| parameter_indexes.get(name))
                .copied()
        {
            cursor = cursor.max(index.saturating_add(1));
            continue;
        }

        let next_named = arguments[argument_index + 1..].iter().find_map(|next| {
            (next.kind == ArgumentKind::Named)
                .then(|| {
                    next.name
                        .as_deref()
                        .and_then(|name| parameter_indexes.get(name))
                        .copied()
                })
                .flatten()
        });
        let end = next_named.unwrap_or(parameters.len());
        let slot = (cursor..end).find(|index| mapped[*index].values.is_empty())?;
        mapped[slot]
            .values
            .push(if argument.kind == ArgumentKind::Named {
                argument.raw
            } else {
                argument.value
            });
        cursor = slot.saturating_add(1);
    }

    required_parameters_are_present(parameters, &mapped).then_some(mapped)
}

fn required_parameters_are_present(
    parameters: &[FunctionParameterDefinition],
    mapped: &[MappedArgument],
) -> bool {
    parameters
        .iter()
        .zip(mapped)
        .all(|(parameter, argument)| parameter.optional || !argument.values.is_empty())
}

fn build_candidate<E: ExpressionParseEnvironment>(
    session: &mut ExpressionSession<'_, E>,
    call: &CallSyntax,
    definition: &FunctionDefinition,
    mapped: Vec<MappedArgument>,
    depth: usize,
) -> Result<DefinitionParse, ExpressionParseError> {
    let mut children = Vec::new();
    let mut arguments = Vec::with_capacity(definition.parameters.len());
    let mut failure = None;
    for (parameter, mapped) in definition.parameters.iter().zip(mapped) {
        let child_start = children.len();
        for value in mapped.values {
            let parsed = parse_parameter_value(session, value, parameter, depth + 1)?;
            let parameter_span = session.map_range(value)?;
            let parameter_failure = parsed.failure.map(|trace| {
                trace.with_parent(crate::FailureFrame {
                    kind: crate::MatchSyntaxKind::Expression,
                    definition_id: definition.definition_id.clone(),
                    registration_id: definition.registration_id.clone(),
                    pattern_index: 0,
                    pattern: definition.signature_key(),
                    element_path: Vec::new(),
                    pattern_span: None,
                    input_span: parameter_span,
                    role: crate::FailureFrameRole::TypeExpressionCapture,
                })
            });
            let Some(mut nodes) = parsed.nodes else {
                if parameter_failure
                    .as_ref()
                    .is_some_and(FailureTrace::conversion_unknown)
                {
                    // Check the remaining arguments for independent failures.
                    failure = choose_failure_trace(failure, parameter_failure);
                    continue;
                }
                return Ok(DefinitionParse {
                    candidate: None,
                    failure: parameter_failure,
                });
            };
            children.append(&mut nodes);
        }
        let child_count = children.len() - child_start;
        arguments.push(FunctionArgument {
            parameter_name: parameter.name.clone(),
            supplied_name: mapped.supplied_name,
            child_start,
            child_count,
            omitted: child_count == 0,
        });
    }

    if failure.is_some() {
        return Ok(DefinitionParse {
            candidate: None,
            failure,
        });
    }
    let mut metadata = definition.metadata.clone();
    metadata.insert("function.name".to_owned(), definition.name.clone());
    metadata.insert("function.signature".to_owned(), definition.signature_key());
    metadata.insert(
        "function.definition-id".to_owned(),
        definition.definition_id.clone(),
    );
    metadata.insert(
        "function.registration-id".to_owned(),
        definition.registration_id.clone(),
    );
    Ok(DefinitionParse {
        candidate: Some(ExpressionCandidate {
            node: ExpressionNode {
                effects: None,
                kind: ExpressionNodeKind::NativeFunction {
                    parser_id: definition.parser_id.clone(),
                },
                function: Some(FunctionCall {
                    name: definition.name.clone(),
                    definition_id: definition.definition_id.clone(),
                    registration_id: definition.registration_id.clone(),
                    arguments,
                }),
                span: session.map_range(call.range)?,
                return_type: definition.return_type.clone(),
                possible_return_types: definition.return_type.iter().cloned().collect(),
                possible_return_types_state: if definition.return_type.is_some() {
                    syntaxes::PossibleReturnTypesState::Complete
                } else {
                    syntaxes::PossibleReturnTypesState::Unresolved
                },
                multiplicity: definition
                    .return_type
                    .as_ref()
                    .map(|_| definition.return_multiplicity()),
                captures: Vec::new(),
                tags: Vec::new(),
                mark: 0,
                children,
                routed_captures: Vec::new(),
                public_data: Vec::new(),
                metadata,
            },
            expected_alternative: None,
        }),
        failure: None,
    })
}

fn parse_parameter_value<E: ExpressionParseEnvironment>(
    session: &mut ExpressionSession<'_, E>,
    range: TextRange,
    parameter: &FunctionParameterDefinition,
    depth: usize,
) -> Result<ParameterParse, ExpressionParseError> {
    if range.is_empty() {
        return Ok(ParameterParse {
            nodes: None,
            failure: None,
        });
    }
    let expected = [ExpressionExpectedType {
        class_name: parameter.parameter_type.clone(),
        plural: !parameter.single,
    }];
    let mut parsed = session.parse_argument(range, &expected, depth)?;
    let Some(node) = (!parsed.candidates.is_empty()).then(|| parsed.candidates.remove(0).node)
    else {
        if let Some(trace) = uncertain_argument(
            session,
            range,
            &expected,
            parsed.failure.as_ref(),
            depth,
            true,
        )? {
            return Ok(ParameterParse {
                nodes: None,
                failure: Some(trace),
            });
        }
        let failure = parsed.failure.or_else(|| {
            let expected = session
                .catalog()
                .types()
                .find(|value| value.original_class == parameter.parameter_type)
                .map_or_else(
                    || parameter.parameter_type.as_str().to_owned(),
                    |value| value.code_name.as_str().to_owned(),
                );
            session.map_range(range).ok().map(|span| {
                FailureTrace::leaf(PatternFailure {
                    span,
                    reasons: vec![PatternFailureReason::TypeExpression {
                        expected: vec![expected],
                    }],
                })
            })
        });
        return Ok(ParameterParse {
            nodes: None,
            failure,
        });
    };
    session.select_expression(&node)?;
    if parameter.single {
        return Ok(ParameterParse {
            nodes: Some(vec![node]),
            failure: None,
        });
    }
    Ok(ParameterParse {
        nodes: flatten_function_list(node),
        failure: None,
    })
}

fn conversion_unknown(trace: &FailureTrace) -> Option<FailureTrace> {
    let cause = &trace.root_cause().failure;
    let [PatternFailureReason::TypeMismatch { expected, actual }] = cause.reasons.as_slice() else {
        return None;
    };
    Some(FailureTrace::leaf(PatternFailure {
        span: cause.span.clone(),
        reasons: vec![PatternFailureReason::ConversionUnknown {
            expected: expected.clone(),
            actual: actual.clone(),
            list: false,
        }],
    }))
}

pub(crate) fn uncertain_argument<E: ExpressionParseEnvironment>(
    session: &mut ExpressionSession<'_, E>,
    range: TextRange,
    expected: &[ExpressionExpectedType],
    failure: Option<&FailureTrace>,
    depth: usize,
    allow_list: bool,
) -> Result<Option<FailureTrace>, ExpressionParseError> {
    if session.catalog().conversion_known()
        || session.probing_argument
        || expected.len() != 1
        || expected[0].class_name.as_str() == "java.lang.Object"
    {
        return Ok(None);
    }
    if let Some(trace) = failure {
        if trace.conversion_unknown() || trace.has_semantic_diagnostics() {
            return Ok(None);
        }
        if trace.root_cause().failure.span.local_range == range
            && let [
                PatternFailureReason::TypeMismatch {
                    expected: target, ..
                },
            ] = trace.root_cause().failure.reasons.as_slice()
            && target.len() == 1
            && target[0] == expected[0].class_name.as_str()
        {
            return Ok(conversion_unknown(trace));
        }
    }

    // Type parsers can be filtered out before producing a leaf. Probe only
    // the failed argument, retaining its cardinality. No provisional binding,
    // guest state or expression receipt can escape the recovery scope.
    let broad = [ExpressionExpectedType {
        class_name: ClassName("java.lang.Object".into()),
        plural: expected[0].plural,
    }];
    for candidate in session.probe_argument(range, &broad, depth)? {
        let mut node = candidate.node;
        while matches!(node.kind, ExpressionNodeKind::Grouped) && node.children.len() == 1 {
            node = node.children.remove(0);
        }
        // The union of a list's types may include a direct match even though
        // another element still needs conversion. Keep the element's own span.
        if !allow_list && is_expression_list(&node) {
            continue;
        }
        let elements = if expected[0].plural {
            let Some(nodes) = flatten_function_list(node) else {
                continue;
            };
            nodes
        } else if is_expression_list(&node) {
            node.children
        } else {
            vec![node]
        };
        for element in elements {
            if let Some(trace) = session.type_mismatch_trace(
                element.span,
                element.return_type.as_ref(),
                &element.possible_return_types,
                element.possible_return_types_state,
                expected,
            ) {
                return Ok(conversion_unknown(&trace));
            }
        }
    }
    Ok(None)
}

fn flatten_function_list(mut node: ExpressionNode) -> Option<Vec<ExpressionNode>> {
    if !is_expression_list(&node) {
        return Some(vec![node]);
    }
    while matches!(node.kind, ExpressionNodeKind::Grouped) && node.children.len() == 1 {
        node = node.children.remove(0);
    }
    match node.kind {
        ExpressionNodeKind::List {
            conjunction: crate::ExpressionListConjunction::And,
        } if node.children.iter().any(is_expression_list) => None,
        ExpressionNodeKind::List {
            conjunction: crate::ExpressionListConjunction::And,
        } => Some(node.children),
        ExpressionNodeKind::List {
            conjunction: crate::ExpressionListConjunction::Or,
        } => None,
        _ => Some(vec![node]),
    }
}

pub(crate) fn is_expression_list(node: &ExpressionNode) -> bool {
    matches!(node.kind, ExpressionNodeKind::List { .. })
        || (matches!(node.kind, ExpressionNodeKind::Grouped)
            && node.children.len() == 1
            && is_expression_list(&node.children[0]))
}

fn parse_call_syntax(
    input: &str,
    range: TextRange,
    candidate_ends: &[usize],
    policy: crate::FunctionVersionPolicy,
) -> Option<CallSyntax> {
    let mut cursor = range.start;
    let first = input.get(cursor..range.end)?.chars().next()?;
    if first != '_' && !first.is_alphabetic() {
        return None;
    }
    cursor += first.len_utf8();
    while cursor < range.end {
        let ch = input.get(cursor..range.end)?.chars().next()?;
        if ch != '_' && !ch.is_alphabetic() && !ch.is_numeric() {
            break;
        }
        cursor += ch.len_utf8();
    }
    if input.get(cursor..range.end)?.chars().next()? != '(' {
        return None;
    }
    let close = find_parenthesis_end(input, cursor + '('.len_utf8(), range.end)?;
    let end = close + ')'.len_utf8();
    if !candidate_ends.contains(&end) {
        return None;
    }
    let name = input.get(range.start..cursor)?.to_owned();
    let argument_range = TextRange::new(cursor + '('.len_utf8(), close);
    Some(CallSyntax {
        name,
        arguments: split_arguments(input, argument_range, policy)?,
        range: TextRange::new(range.start, end),
    })
}

fn split_arguments(
    input: &str,
    range: TextRange,
    policy: crate::FunctionVersionPolicy,
) -> Option<Vec<ParsedArgument>> {
    if range.is_empty() {
        return Some(Vec::new());
    }
    let mut parts = Vec::new();
    let mut start = range.start;
    let mut cursor = range.start;
    let mut depth = 0usize;
    while cursor < range.end {
        let ch = input.get(cursor..range.end)?.chars().next()?;
        match ch {
            '"' => {
                cursor = find_quote_end(input, cursor + ch.len_utf8(), range.end)? + ch.len_utf8();
                continue;
            }
            '{' => {
                cursor =
                    find_variable_end(input, cursor + ch.len_utf8(), range.end)? + '}'.len_utf8();
                continue;
            }
            '(' => depth = depth.saturating_add(1),
            ')' if depth > 0 => depth -= 1,
            ',' if depth == 0 => {
                if let Some(argument) =
                    parsed_argument(input, TextRange::new(start, cursor), policy)
                {
                    parts.push(argument);
                }
                start = cursor + ch.len_utf8();
            }
            _ => {}
        }
        cursor += ch.len_utf8();
    }
    if let Some(argument) = parsed_argument(input, TextRange::new(start, range.end), policy) {
        parts.push(argument);
    }
    Some(parts)
}

fn parsed_argument(
    input: &str,
    range: TextRange,
    policy: crate::FunctionVersionPolicy,
) -> Option<ParsedArgument> {
    let text = range.slice(input)?;
    let local = java_trim_range(text);
    if local.is_empty() {
        return None;
    }
    let trimmed = TextRange::new(range.start + local.start, range.start + local.end);
    let value = trimmed.slice(input)?;
    let named_end = if !policy.allow_named_arguments {
        None
    } else if policy.wide_named_argument_names {
        value.find(':').filter(|end| {
            *end > 0
                && !value[..*end]
                    .chars()
                    .any(|character| matches!(character, ':' | '(' | ')' | '{' | '}' | '"' | ','))
        })
    } else {
        let mut end = 0usize;
        for character in value.chars() {
            if character != '_' && !character.is_ascii_alphanumeric() {
                break;
            }
            end += character.len_utf8();
        }
        (end > 0 && value.get(end..).is_some_and(|tail| tail.starts_with(':'))).then_some(end)
    };
    if let Some(cursor) = named_end {
        let raw_value = TextRange::new(trimmed.start + cursor + 1, trimmed.end);
        let raw_text = raw_value.slice(input)?;
        let local_value = java_trim_range(raw_text);
        if !local_value.is_empty() {
            return Some(ParsedArgument {
                kind: ArgumentKind::Named,
                name: Some(value[..cursor].trim().to_owned()),
                value: TextRange::new(
                    raw_value.start + local_value.start,
                    raw_value.start + local_value.end,
                ),
                raw: trimmed,
            });
        }
    }
    Some(ParsedArgument {
        kind: ArgumentKind::Unnamed,
        name: None,
        value: trimmed,
        raw: trimmed,
    })
}

fn duplicate_named_argument(arguments: &[ParsedArgument]) -> bool {
    let mut names = HashSet::new();
    arguments.iter().any(|argument| {
        argument.kind == ArgumentKind::Named
            && argument
                .name
                .as_ref()
                .is_some_and(|name| !names.insert(name))
    })
}

fn component_type(class_name: &ClassName) -> ClassName {
    ClassName(
        class_name
            .as_str()
            .strip_suffix("[]")
            .unwrap_or(class_name.as_str())
            .to_owned(),
    )
}

fn environment_error(message: String) -> ExpressionParseError {
    ExpressionParseError::Environment { message }
}
