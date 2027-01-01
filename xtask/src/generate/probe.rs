//! Build the packaged guest's test inputs from an isolated catalog. The
//! deployed snapshot is read only and contains no test registrations.
use super::*;
use syntaxes::{CatalogParts, ClassName, DefinitionId, Pattern, RegistrationId, Syntax};

pub(crate) fn write(snapshot: &Path, out: &Path) -> Result<()> {
    let snapshot = ssg::load(snapshot)?;
    let source = snapshot.catalog();
    let expression = source.expressions().next().context("missing expression")?;
    let effect = source.effects().next().context("missing effect")?;
    for (file, kind, patterns) in [
        (
            "word_inputs.rs",
            "Expression",
            &["probe <.+>", "check <.+>", "other <.+>"][..],
        ),
        (
            "short_inputs.rs",
            "Expression",
            &["probe <.+>", "other <.+>"][..],
        ),
        ("effect_inputs.rs", "Effect", &["probe effect <.+>"][..]),
    ] {
        let class = format!("example.route.Word{kind}");
        let mut row = if kind == "Expression" {
            Syntax::Expression(expression.clone())
        } else {
            Syntax::Effect(effect.clone())
        };
        let common = match &mut row {
            Syntax::Expression(e) => &mut e.common,
            Syntax::Effect(e) => &mut e.common,
            _ => unreachable!(),
        };
        common.element_class = ClassName(class.clone());
        common.addon.name = "Example".into();
        common.addon.version = "1.0".into();
        common.definition_id = DefinitionId(format!("example:{kind}"));
        common.registration_id = RegistrationId(format!("example:{kind}:0"));
        common.patterns = patterns
            .iter()
            .map(|pattern| Pattern {
                source: (*pattern).into(),
                parsed: syntax_pattern_parser::syntax::parse(pattern, source.plural_rules())
                    .unwrap(),
            })
            .collect();
        let catalog = Catalog::new(CatalogParts {
            syntaxes: vec![row],
            aliases: source.aliases().clone(),
            plural_rules: source.plural_rules().clone(),
            classes: vec![],
            converters: vec![],
            comparators: vec![],
            operators: vec![],
            operations: Default::default(),
            differences: vec![],
            properties: vec![],
            event_values: vec![],
            language: Default::default(),
        });
        let spec = Spec {
            name: "Word".into(),
            provider: "Example".into(),
            class,
            kind: kind.into(),
            fields: BTreeMap::from([("word".into(), "regex".into())]),
            patterns: patterns
                .iter()
                .enumerate()
                .map(|(index, pattern)| Mapping {
                    index,
                    action: "read".into(),
                    roles: vec!["word".into()],
                    sources: vec![(*pattern).into()],
                    version: (index == 0).then(|| "1.0".into()),
                })
                .collect(),
        };
        fs::write(out.join(file), generate(&spec, &[&catalog])?)?;
    }
    Ok(())
}
