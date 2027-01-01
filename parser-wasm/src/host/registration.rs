//! Resolve declarations before exposing a component or indexing its subscriptions.
use super::*;
use crate::bindings::nlaocs::skript_parser_addon::types::{
    BindingPlan, BindingRule, RegisteredSyntaxHandler as Declaration,
    RegisteredSyntaxHandlerTarget as Target,
};

/// Snapshot of published static registrations. Exclusion reasons apply to the
/// explicit binding plan. Dynamic handlers resolve separately at parse time.
#[derive(Debug)]
pub struct RegistrationReport {
    pub active: Vec<WitRegisteredHandlerBinding>,
    pub excluded: BTreeMap<String, String>,
}

impl ParserHost {
    pub fn registration_report(&self, component_id: &str) -> Option<RegistrationReport> {
        let entry = self.components.iter().find(|entry| {
            !entry.unloaded && !entry.disabled && entry.manifest.component_id == component_id
        })?;
        Some(RegistrationReport {
            active: entry
                .registered_handler_bindings
                .iter()
                .filter(|b| !b.registration_ids.is_empty())
                .cloned()
                .collect(),
            excluded: entry.excluded_handlers.clone(),
        })
    }
}

/// The restart check on the effective manifest cannot see removed subscriptions.
pub(super) fn restart_identity(manifest: &ComponentManifest) -> Option<String> {
    (manifest.binding_plan.is_some()
        && component_promises(
            &manifest.capabilities,
            crate::CAPABILITY_EPOCH_CANCELLATION_RESTART_SAFE,
        ))
    .then(|| format!("{manifest:?}"))
}

/// Match the same provider, kind and selector during validation and resolution.
pub(super) fn matches_target(
    syntax: &Syntax,
    kind: SyntaxKind,
    target: &Target,
    core: bool,
) -> bool {
    if syntax.kind() != catalog_syntax_kind(kind) {
        return false;
    }
    // An exact registration identifies its provider already. Core can name a
    // foreign expression root explicitly, but must not discover one by class.
    if core && !matches!(target, Target::Registration(_)) && !syntax_is_owned_by_skript(syntax) {
        return false;
    }
    match target {
        Target::Inputs(family) => syntax.common().is_some_and(|row| {
            row.addon.name == family.provider && row.element_class.as_str() == family.element_class
        }),
        Target::Definition(id) => syntax.definition_id().as_str() == id,
        Target::Registration(id) => syntax.registration_id().as_str() == id,
        Target::ClassSuffix(suffix) => suffix_matches(syntax, kind, suffix, core),
        Target::ParserClass(name) => {
            syntax_parser_class(syntax).is_some_and(|c| c.as_str() == name)
        }
        Target::SuperClass(name) => syntax_super_class(syntax).is_some_and(|c| c.as_str() == name),
        Target::DynamicHandler(_) => false,
    }
}

pub(super) fn accepts_pattern(
    entry: &ComponentEntry,
    id: &str,
    handler: &Declaration,
    index: Option<u64>,
    source: Option<&str>,
) -> bool {
    let [Target::Inputs(family)] = handler.targets.as_slice() else {
        return true;
    };
    let version = if family.patterns.iter().any(|p| p.provider_version.is_some()) {
        let Some(catalog) = entry.store.data().catalog.as_deref() else {
            return false;
        };
        let Some(row) = catalog
            .syntax_by_registration_id(id)
            .into_iter()
            .next()
            .and_then(|s| s.common())
        else {
            return false;
        };
        Some(row.addon.version.as_str())
    } else {
        None
    };
    pattern_matches(handler, index, source, version)
}

fn pattern_matches(
    handler: &Declaration,
    index: Option<u64>,
    source: Option<&str>,
    version: Option<&str>,
) -> bool {
    match handler.targets.as_slice() {
        [Target::Inputs(family)] => family.patterns.iter().any(|p| {
            Some(p.index) == index
                && Some(p.source.as_str()) == source
                && p.provider_version
                    .as_deref()
                    .is_none_or(|v| Some(v) == version)
        }),
        _ => true,
    }
}

fn eligible(syntax: &Syntax, handler: &Declaration, rule: &BindingRule) -> bool {
    let Some(common) = syntax.common() else {
        return false;
    };
    rule.provider
        .as_ref()
        .is_none_or(|name| common.addon.name.eq_ignore_ascii_case(name))
        && rule
            .provider_version
            .as_ref()
            .is_none_or(|v| common.addon.version == *v)
        && common.patterns.iter().enumerate().any(|(index, pattern)| {
            pattern_matches(
                handler,
                Some(index as u64),
                Some(&pattern.source),
                Some(&common.addon.version),
            ) && (handler.pattern_indices.is_empty()
                || handler.pattern_indices.contains(&(index as u64)))
                && (handler.pattern_sources.is_empty()
                    || handler.pattern_sources.contains(&pattern.source))
        })
}

fn select(
    handler: &Declaration,
    rule: &BindingRule,
    catalog: Option<&Catalog>,
    core: bool,
) -> Result<WitRegisteredHandlerBinding, String> {
    if rule.duplicate {
        return Err("duplicate binding key (conflicting declarations)".into());
    }
    let catalog = catalog.ok_or("no syntax catalog")?;
    let mut binding = WitRegisteredHandlerBinding {
        handler_id: handler.handler_id.clone(),
        definition_ids: Vec::new(),
        registration_ids: Vec::new(),
    };
    let mut suffixes: BTreeMap<&str, BTreeSet<(&str, &str)>> = BTreeMap::new();
    for row in catalog.syntaxes() {
        if row.kind() != catalog_syntax_kind(handler.kind) || !eligible(row, handler, rule) {
            continue;
        }
        let mut matched = false;
        for target in &handler.targets {
            if matches_target(row, handler.kind, target, core) {
                matched = true;
                if let Target::ClassSuffix(suffix) = target {
                    suffixes.entry(suffix).or_default().insert((
                        row.definition_id().as_str(),
                        row.common().unwrap().addon.name.as_str(),
                    ));
                }
            }
        }
        if !matched {
            continue;
        }
        let registration = row.registration_id().as_str();
        if catalog.syntax_by_registration_id(registration).len() != 1 {
            return Err(format!("ambiguous registration {registration}"));
        }
        let definition = row.definition_id().as_str();
        if !binding.definition_ids.iter().any(|id| id == definition) {
            binding.definition_ids.push(definition.to_owned());
        }
        binding.registration_ids.push(registration.to_owned());
    }
    for (suffix, candidates) in suffixes {
        if candidates
            .iter()
            .map(|(id, _)| id)
            .collect::<BTreeSet<_>>()
            .len()
            > 1
        {
            return Err(format!("ambiguous suffix {suffix}: {candidates:?}"));
        }
    }
    if matches!(handler.targets.as_slice(), [Target::Inputs(_)]) && binding.definition_ids.len() > 1
    {
        return Err(format!(
            "ambiguous input definitions: {:?}",
            binding.definition_ids
        ));
    }
    if binding.registration_ids.is_empty() {
        return Err(format!(
            "missing matching registration for {:?} ({:?}, {:?})",
            handler.targets, rule.provider, rule.provider_version
        ));
    }
    Ok(binding)
}

fn invalid(message: impl Into<String>) -> HostError {
    HostError::InvalidManifest {
        message: message.into(),
    }
}

pub(super) fn resolve(
    handlers: &[Declaration],
    plan: &BindingPlan,
    catalog: Option<&Catalog>,
    component_id: &str,
) -> Result<RegistrationReport, HostError> {
    let mut rules = BTreeMap::new();
    for rule in &plan.rules {
        if rules.insert(rule.handler_id.as_str(), rule).is_some()
            || rule.provider.as_ref().is_some_and(|p| p.trim().is_empty())
            || rule
                .provider_version
                .as_ref()
                .is_some_and(|v| rule.provider.is_none() || v.trim().is_empty())
        {
            return Err(invalid(format!("invalid binding rule {}", rule.handler_id)));
        }
    }
    if handlers.len() != rules.len() {
        return Err(invalid("binding rules must cover the declared handlers"));
    }
    let mut active = Vec::new();
    let mut excluded = BTreeMap::new();
    for handler in handlers {
        let key = &handler.handler_id;
        let Some(rule) = rules.get(key.as_str()) else {
            return Err(invalid(format!("missing binding rule for {key}")));
        };
        if !matches!(
            (handler.kind, handler.phase),
            (SyntaxKind::Effect, HookPhase::Effect)
                | (SyntaxKind::Expression, HookPhase::Expression)
        ) || handler
            .targets
            .iter()
            .any(|target| matches!(target, Target::DynamicHandler(_)))
        {
            return Err(invalid(format!(
                "{key} must target a static effect or expression"
            )));
        }
        match select(
            handler,
            rule,
            catalog,
            component_id == CORE_LIBRARY_COMPONENT_ID,
        ) {
            Ok(binding) => active.push(binding),
            Err(reason) => {
                excluded.insert(key.clone(), reason);
            }
        }
    }
    // Propagate each loss once along the edges of the indivisible groups.
    let mut membership: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (i, group) in plan.groups.iter().enumerate() {
        if group.len() < 2 || group.iter().collect::<BTreeSet<_>>().len() != group.len() {
            return Err(invalid("binding group must contain distinct keys"));
        }
        for key in group {
            if !rules.contains_key(key.as_str()) {
                return Err(invalid(format!("unknown binding group member {key}")));
            }
            membership.entry(key.as_str()).or_default().push(i);
        }
    }
    let mut pending: Vec<_> = excluded.keys().cloned().collect();
    let mut visited = BTreeSet::new();
    while let Some(missing) = pending.pop() {
        for &index in membership.get(missing.as_str()).into_iter().flatten() {
            if !visited.insert(index) {
                continue;
            }
            let group = &plan.groups[index];
            for key in group {
                if !excluded.contains_key(key) {
                    excluded.insert(key.clone(), format!("group {index} lost {missing}"));
                    pending.push(key.clone());
                }
            }
        }
    }
    if let Some(key) = excluded.keys().find(|key| rules[key.as_str()].required) {
        return Err(HostError::InitializationRejected {
            component_id: component_id.to_owned(),
            message: format!("required binding {key} unavailable: {excluded:?}"),
        });
    }
    active.retain(|binding| !excluded.contains_key(&binding.handler_id));
    Ok(RegistrationReport { active, excluded })
}

/// Validation runs on the complete manifest before any optional handlers are
/// dropped. The resulting manifest and profile are private until initialization succeeds.
pub(super) fn prepare(
    manifest: &mut ComponentManifest,
    catalog: Option<&Catalog>,
    capabilities: &[Capability],
) -> Result<RegistrationReport, HostError> {
    validate_manifest(manifest, capabilities)?;
    if let Some(catalog) = catalog {
        validate_manifest_catalog_bindings(manifest, catalog)?;
    }
    let Some(plan) = manifest.binding_plan.as_ref() else {
        // Aggregate hooks still own their subscription. A generated handler
        // inside one must use the same selection rules as a dedicated hook.
        let mut active = resolve_registered_handler_bindings(manifest, catalog);
        let mut excluded = BTreeMap::new();
        for (handler, binding) in manifest.registered_syntax_handlers.iter().zip(&mut active) {
            let [Target::Inputs(family)] = handler.targets.as_slice() else {
                continue;
            };
            // Aggregate hooks can ask whether a registration is active, but
            // cannot distinguish versions of an individual pattern inside it.
            if family.patterns.iter().any(|p| p.provider_version.is_some()) {
                return Err(invalid(format!(
                    "{} needs a dedicated subscription for versioned input patterns",
                    handler.handler_id
                )));
            }
            let rule = BindingRule {
                handler_id: handler.handler_id.clone(),
                provider: None,
                provider_version: None,
                required: false,
                duplicate: false,
            };
            match select(
                handler,
                &rule,
                catalog,
                manifest.component_id == CORE_LIBRARY_COMPONENT_ID,
            ) {
                Ok(selected) => *binding = selected,
                Err(reason) => {
                    excluded.insert(handler.handler_id.clone(), reason);
                }
            }
        }
        active.retain(|entry| !excluded.contains_key(&entry.handler_id));
        manifest
            .registered_syntax_handlers
            .retain(|h| !excluded.contains_key(&h.handler_id));
        return Ok(RegistrationReport { active, excluded });
    };
    for handler in &manifest.registered_syntax_handlers {
        if !manifest.subscriptions.iter().any(|s| {
            s.id == handler.handler_id
                && s.phase == handler.phase
                && s.mode == HookMode::Transform
                && selector_is_empty(&s.selector)
                && matches!(s.target, HookTarget::SyntaxKind(kind) if kind == handler.kind)
                && s.capability_id
                    == if handler.kind == SyntaxKind::Expression {
                        CAPABILITY_EXPRESSION_PARSER
                    } else {
                        CAPABILITY_EFFECT_PARSER
                    }
        }) {
            return Err(invalid(format!(
                "missing dedicated subscription for {}",
                handler.handler_id
            )));
        }
    }
    let report = resolve(
        &manifest.registered_syntax_handlers,
        plan,
        catalog,
        &manifest.component_id,
    )?;
    manifest
        .registered_syntax_handlers
        .retain(|h| !report.excluded.contains_key(&h.handler_id));
    manifest
        .subscriptions
        .retain(|s| !report.excluded.contains_key(&s.id));
    validate_manifest(manifest, capabilities)?;
    Ok(report)
}

/// Dedicated SDK subscriptions only run on their own selected candidates.
/// Unrelated subscriptions, including aggregate parsers, keep their old scope.
pub(super) fn accepts(entry: &ComponentEntry, id: &str, payload: &HookPayload) -> bool {
    if entry.manifest.binding_plan.is_none() {
        return true;
    }
    let Some(h) = entry
        .manifest
        .registered_syntax_handlers
        .iter()
        .find(|h| h.handler_id == id)
    else {
        return true;
    };
    let (definition, registration) = match payload {
        HookPayload::Effect(value) if h.kind == SyntaxKind::Effect => {
            let Some(c) = &value.candidate else {
                return false;
            };
            (&c.definition_id, &c.registration_id)
        }
        HookPayload::RegisteredExpression(value) if h.kind == SyntaxKind::Expression => {
            (&value.definition_id, &value.registration_id)
        }
        _ => return false,
    };
    if !registered_handler_target_matches(entry, h, definition, registration, None) {
        return false;
    }
    if !accepts_pattern(
        entry,
        registration,
        h,
        payload_pattern_index(payload),
        payload_pattern_source(payload),
    ) {
        return false;
    }
    let tags = payload_tags(payload).unwrap_or_default();
    (h.pattern_indices.is_empty()
        || payload_pattern_index(payload).is_some_and(|index| h.pattern_indices.contains(&index)))
        && (h.pattern_sources.is_empty()
            || payload_pattern_source(payload)
                .is_some_and(|source| h.pattern_sources.iter().any(|s| s == source)))
        && (h.marks.is_empty() || payload_mark(payload).is_some_and(|mark| h.marks.contains(&mark)))
        && h.required_tags.iter().all(|t| tags.contains(&t.as_str()))
        && h.forbidden_tags.iter().all(|t| !tags.contains(&t.as_str()))
}
