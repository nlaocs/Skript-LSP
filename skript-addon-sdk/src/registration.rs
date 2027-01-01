//! Bind a declaration to its implementation before negotiating with the host.
use crate::wit::{
    AddonError, BindingPlan, BindingRule, HookInvocation, HookMode, HookOutput, HookPhase,
    HookSelector, HookSubscription, HookTarget, RegisteredSyntaxHandler,
    RegisteredSyntaxHandlerTarget, SyntaxKind,
};
use std::collections::{BTreeMap, BTreeSet};

/// A hook for one resolved static syntax handler.
pub type Handler = fn(HookInvocation) -> Result<HookOutput, AddonError>;

/// Build a declaration for an effect or expression, without pattern restrictions.
pub fn syntax_handler(
    key: &str,
    kind: SyntaxKind,
    target: RegisteredSyntaxHandlerTarget,
) -> RegisteredSyntaxHandler {
    RegisteredSyntaxHandler {
        handler_id: key.into(),
        kind,
        phase: match kind {
            SyntaxKind::Effect => HookPhase::Effect,
            _ => HookPhase::Expression,
        },
        targets: vec![target],
        pattern_indices: vec![],
        pattern_sources: vec![],
        required_tags: vec![],
        forbidden_tags: vec![],
        marks: vec![],
        capture_parsers: vec![],
        context_requirements: vec![],
    }
}

/// Declarations are collected in author order. The host resolves targets in
/// catalog order, then supplies only the accepted handler IDs at initialization.
pub struct Bindings<F = Handler> {
    declarations: Vec<RegisteredSyntaxHandler>,
    callbacks: BTreeMap<String, F>,
    rules: BTreeMap<String, BindingRule>,
    groups: Vec<Vec<String>>,
}

impl<F> Default for Bindings<F> {
    fn default() -> Self {
        Self {
            declarations: Vec::new(),
            callbacks: BTreeMap::new(),
            rules: BTreeMap::new(),
            groups: Vec::new(),
        }
    }
}

impl<F> Bindings<F> {
    pub fn new() -> Self {
        Self::default()
    }

    fn rule(&mut self, key: &str) -> &mut BindingRule {
        self.rules
            .entry(key.to_owned())
            .or_insert_with(|| BindingRule {
                handler_id: key.to_owned(),
                provider: None,
                provider_version: None,
                required: false,
                duplicate: false,
            })
    }

    /// Repeated keys invalidate all implementations of that key. Neither
    /// declaration order nor function pointer equality resolves a conflict.
    pub fn bind(&mut self, handler: RegisteredSyntaxHandler, callback: F) {
        let key = &handler.handler_id;
        if self.callbacks.remove(key).is_some() || self.rule(key).duplicate {
            self.rule(key).duplicate = true;
            return;
        }
        self.callbacks.insert(key.clone(), callback);
        self.declarations.push(handler);
    }

    /// Restrict the owning addon, optionally to an exact captured version.
    pub fn provider(&mut self, key: &str, name: &str, version: Option<&str>) {
        let rule = self.rule(key);
        rule.provider = Some(name.into());
        rule.provider_version = version.map(str::to_owned);
    }

    /// Fail initialization if the key is unavailable after resolving groups.
    pub fn require(&mut self, key: &str) {
        self.rule(key).required = true;
    }

    /// An indivisible group. Groups may overlap.
    pub fn together(&mut self, keys: &[&str]) {
        self.groups
            .push(keys.iter().map(|s| (*s).to_owned()).collect());
    }

    pub fn declarations(&self) -> Vec<RegisteredSyntaxHandler> {
        self.declarations.clone()
    }

    pub fn plan(&self) -> BindingPlan {
        BindingPlan {
            rules: self.rules.values().cloned().collect(),
            groups: self.groups.clone(),
        }
    }

    /// Consume the draft, retaining only callbacks confirmed by the host.
    pub fn finish(mut self, active: &[&str]) -> ActiveBindings<F> {
        let keys: BTreeSet<_> = active.iter().copied().collect();
        self.callbacks.retain(|key, _| keys.contains(key.as_str()));
        ActiveBindings(self.callbacks)
    }

    /// Resolve callbacks for an aggregate hook in declaration order, using
    /// the initialized host's registration lookup.
    pub fn matching<'a>(
        &'a self,
        mut matches: impl FnMut(&str) -> bool + 'a,
    ) -> impl Iterator<Item = &'a F> + 'a {
        self.declarations.iter().filter_map(move |h| {
            let key = &h.handler_id;
            matches(key).then(|| self.callbacks.get(key)).flatten()
        })
    }

    pub(crate) fn subscriptions(&self) -> Vec<HookSubscription> {
        self.declarations
            .iter()
            .map(|h| HookSubscription {
                id: h.handler_id.clone(),
                target: HookTarget::SyntaxKind(h.kind),
                phase: h.phase,
                priority: 0,
                mode: HookMode::Transform,
                capability_id: match h.kind {
                    SyntaxKind::Effect => crate::CAPABILITY_EFFECT_PARSER,
                    _ => crate::CAPABILITY_EXPRESSION_PARSER,
                }
                .into(),
                selector: HookSelector {
                    pattern_index: None,
                    pattern_source: None,
                    mark: None,
                    tags: vec![],
                    captures: vec![],
                    return_type: None,
                    multiplicity: None,
                    metadata: vec![],
                },
            })
            .collect()
    }
}

/// The dispatch table after the host has selected an entire configuration.
pub struct ActiveBindings<F>(BTreeMap<String, F>);

impl<F> ActiveBindings<F> {
    pub fn callback(&self, key: &str) -> Option<&F> {
        self.0.get(key)
    }
}
