//! Shared synthetic catalog for isolated expression and session trials.
use syntaxes::{
    Catalog, CatalogParts, ClassName, DefinitionId, Multiplicity, Pattern,
    PossibleReturnTypesState, RegistrationId, ResolutionState, ReturnTypeState, Syntax,
};

pub const CASES: [&str; 36] = [
    "Native",
    "Required",
    "Optional",
    "AbsentRequired",
    "AbsentOptional",
    "Decline",
    "Unclaimed",
    "Corrupt",
    "Explicit",
    "ExplicitAbsent",
    "Dynamic",
    "ExplicitError",
    "ExplicitWarning",
    "ExplicitInfo",
    "ExplicitHint",
    "ExplicitBoth",
    "OptionalError",
    "OptionalWarning",
    "OptionalInfo",
    "OptionalHint",
    "OptionalBoth",
    "DeclineBoth",
    "SyncWord",
    "Ask",
    "DropWord",
    "TrapParent",
    "Twice",
    "CorruptChild",
    "TrapChild",
    "Look",
    "Pair",
    "DropPair",
    "Cycle",
    "Indirect",
    "Replay",
    "Fallback",
];
pub fn registration(key: &str) -> String {
    format!("expression:example:{key}:word:0")
}

pub fn catalog(source: &Catalog) -> Catalog {
    let mut syntaxes = source.syntaxes().to_vec();
    let template = source
        .expressions()
        .find(|row| {
            row.common
                .element_class
                .as_str()
                .ends_with(".ExprRandomNumber")
        })
        .unwrap();
    for (i, name) in CASES.into_iter().enumerate() {
        let mut row = template.clone();
        let c = &mut row.common;
        c.addon.name = "Example".into();
        c.element_class = ClassName(format!("example.probe.{name}"));
        c.registration_order = source.expressions().count() + i;
        c.definition_id = DefinitionId(format!("expression:example:{name}"));
        c.registration_id = RegistrationId(registration(name));
        c.patterns = vec![Pattern {
            source: "probe <.+>".into(),
            parsed: syntax_pattern_parser::syntax::parse("probe <.+>", source.plural_rules())
                .unwrap(),
        }];
        let ty = ClassName("java.lang.Number".into());
        row.return_type = Some(ty.clone());
        row.return_type_state = ReturnTypeState::Static;
        row.possible_return_types = vec![ty];
        row.possible_return_types_state = PossibleReturnTypesState::Complete;
        row.return_type_multiplicity = Some(Multiplicity::Single);
        row.return_type_multiplicity_state = ResolutionState::Resolved;
        row.return_type_multiplicity_source = None;
        syntaxes.push(Syntax::Expression(row));
    }
    Catalog::new(CatalogParts {
        syntaxes,
        converters: source.converters().to_vec(),
        comparators: source.comparators().to_vec(),
        event_values: source.event_values().to_vec(),
        properties: source.properties().to_vec(),
        operators: source.operators().to_vec(),
        operations: source.operations().clone(),
        differences: source.differences().to_vec(),
        classes: source.classes().to_vec(),
        aliases: source.aliases().clone(),
        plural_rules: source.plural_rules().clone(),
        language: source
            .language_entries()
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect(),
    })
    .with_unchecked_source(source.source().unwrap().clone())
}
