# Parser WASM ABI

ABI **32 / WIT 0.50** adds readonly, source-bound macro declarations and lazy
unavailable-binding queries on an invocation-scoped Tree lease. A typed Tree
macro result reports unevaluated dependencies without pretending they are known
values. Host, Core and all addons must be rebuilt together; ABI31 / WIT0.49
Components are incompatible. Capture schemas and the 20M per-call fuel budget
are unchanged. See [macro dependencies](docs/macro-dependencies.md).

ABI **31 / WIT 0.49** adds the `semantic-transfer` guest export and optional
`parser.semantic-transfer` v1 capability for current, complete public type bounds.
Read results, source writeback/poststate, binding effects and destination storage
remain separate. Rebuild host, Core and all addons together; ABI 30 components
are incompatible. An addon without the capability still implements the export
and returns `None`. See [semantic transfers](../docs/semantic-transfers.md).

ABI **30 / WIT 0.48** added bounded owner-private source preparation and generic
nested JSON paging (`catalog-data` v5). Host, Core and every addon must be rebuilt
together; older versions are rejected. See [the lifecycle and limits](../docs/source-preparation.md).

ABI 29 / WIT 0.47 added component-bound immutable addon inputs through
`addon-data`; see [the input and editing-proposal guide](../docs/addon-inputs.md).
Host, CoreLibrary and all addons must be rebuilt together.

ABI 28 / WIT 0.46 added conditional `incremental-body-handler-subscriptions`
alongside the explicit `incremental-body-subscriptions` manifest field and
`parser.incremental-structure-body` v1 promise. Rebuild all components
together; older WIT layouts and ABI versions are incompatible. An empty list
opts out. Every active provider must certify body-local routing, and every
reached request, including losing or negative attempts, must be listed.

The host reuses portable Trigger bodies with
unchanged source geometry, current context, readonly State dependencies and a
closed private receipt graph. Nested Section owners additionally require their
real enter-time proposals, complete preorder/parent/attempt matching, and current
consumed-resource coverage before data-only preparations can be replayed. No old
opaque resource or State delta is adopted. Function lookup, AdditionalParse
attempts, unknown resources and mutations remain cold. Headers,
declaration registration, ExitBody and final source/forest proof still run.
Body replay retains the current prefix's State read dependencies and adds only
the certified body's adopted reads. Changed prefix record identities are allowed
only in namespaces disjoint from every body observation, including negative and
rejected reads. Namespace identity includes scope, visibility and owner; current
namespace sets, values and permissions are still checked. Dependency imports
from pre-body savepoints, including later-created deferred work and restored
snapshots, stay cold; bounded origin history survives rejection and rollback.
Aggregate registered-expression subscriptions can opt in for an individually
audited handler set. All handlers targeting the current registration must be
listed, even when their pattern/tag/mark selectors do not match. The declaration
certifies the entire invocation, including common pre/post and fallback code;
empty, unknown and unlisted routes stay cold. Core initially declares only
ExprEntities, ExprSets and SimpleLiteral through this common contract. Conditional
ExprEntity is also audited for the whole invocation, including capture routing,
the common pipeline and Reject paths. This does not certify a Reject in isolation.
Reuse currently requires unique static Catalog identity; a component declaring
an Expression DynamicHandler route stays cold. This contract
does not promise a speedup for arbitrary scripts. `HookCall.origin` distinguishes
current execution and verified reuse; the retained semantic trace is not a
physical guest-call counter.

[日本語](README.ja.md)

The `parser.default-expression` capability adds typed omitted-capture providers
to the existing subscription, selector, metadata and transaction contract.
See the [DefaultExpression addon guide](../docs/default-expressions.md).

`parser-wasm` hosts CoreLibrary and parser addons using Wasmtime.
It re-exports the ABI model from `skript-addon-sdk`.

It does not parse Skript patterns or `.sk` source. It transports typed parser
data, orders hook calls, enforces limits, and makes accepted component side
effects transactional.

## Feature Modes

The default `host` feature enables Wasmtime, persistence, URL handling, and the
`syntaxes` integration used by the LSP:

```toml
parser-wasm = { path = "../parser-wasm" }
```

Build guests with [skript-addon-sdk](../skript-addon-sdk/). The host uses the same WIT, ABI and capability checks.

## WIT Contract

The WIT package is `nlaocs:skript-parser-addon@0.52.0`. Its
`parser-addon` world imports host services and exports guest implementations.
This WIT package version is separate from the Rust crate and component
versions: both workspace crates currently declare `0.1.0`, and CoreLibrary
uses its crate version (`CARGO_PKG_VERSION`) as `component-version`.

Guest exports:

- `addon`: static manifest and host-profile negotiation
- `semantic-transfer`: bounded data-only transfer of current complete type bounds
- `hooks`: parser-stage observation, transformation, and override
- `text-macro`: edits over virtual UTF-8 source text
- `tree-macro`: targeted edits over the indentation-based lossless RawTree
- `ast-macro`: replacement of the parsed AST arena

Host imports:

- `addon-data`: component/binary-pinned immutable inputs, schema and identity bindings
- `catalog-data`: complete read-only SSG documents, ID lookups, type relations,
  and Skript-compatible hierarchy distances
- `state-store`: scoped key/value storage with compare-and-swap and prefix scan
- `tree-data`: invocation-scoped immutable Tree views with bounded queries
- `dynamic-syntax-registry`: add, override, and remove syntax definitions

Parser payloads are WIT records and variants. Provider-owned, versioned JSON may
appear in semantic metadata and operation parameters; `catalog-data` also returns
opaque SSG source bytes. Tree macro inputs use an
invocation-scoped reference and target header; `tree-data` reads the immutable
view. Generated trees and AST values use non-recursive node-ID arenas.

## Compatibility

Every manifest exposes a component ID and component version for diagnostics.

The package version identifies the WIT shape. Text edit anchors changed the
package from 0.1.0 to 0.2.0; the lossless RawTree and targeted TreeEdit model
changed it to 0.3.0; typed pattern-matching scopes, paths, status, and spans
changed it to 0.4.0; Expression leaf requests and candidates changed it to
0.5.0; typed Effect lifecycle candidates and failures changed it to 0.6.0;
post-match registered Expression resolution changed it to 0.7.0; declaring
the registered Expression classes handled by a component changed it to 0.8.0;
generic registered syntax handlers, semantic Condition/Effect captures, and
the Section lifecycle changed it to 0.9.0; registered property axis metadata
changed it to 0.10.0; finite type-literal candidates changed it to 0.11.0;
structured literal metadata changed it to 0.12.0; SSG supplier metadata in
Expression type options changed it to 0.13.0; runtime profiles and open parser
result graphs changed it to 0.15.0; host-token references from leaf candidates
to parsed child roots changed it to 0.16.0; explicit child node kinds and parser
IDs changed it to 0.17.0; SSG-ID hook targets, PatternRef routing, declarative
selectors, and `NotApplicable` changed it to 0.18.0; the Structure lifecycle,
EntryValidator results, Structure-scoped context, and body RawTree changed it
to 0.19.0 together with complete read-only SSG source access and host-owned
type-relation queries. A Skript-compatible common Java type query changed it
to 0.20.0; typed dynamic Structure registration changed it to 0.21.0;
multiple targets for each registered semantic handler, including dynamic
  handler matching, changed it to 0.22.0. Generic semantic payloads and complete
  SSG-backed contracts changed it through 0.24.0; the host-owned hierarchy
  distance query changed it to 0.25.0; exact declared Java method probes changed
  experiment catalog access changed it to 0.27.0; public schema-versioned
  Expression data and editable semantic envelopes changed it to 0.28.0;
  provider-controlled Expression leaf timing, complete active-Type metadata,
  and parser-class targets changed it to 0.30.0; structured unresolved Type
  parser results changed it to 0.30.0; runtime Type parser registration
  metadata changed it to 0.31.0; host-indexed runtime Type pattern matching
  changed it to 0.33.0; the read-only structured Section scope stack changed it
  to 0.33.0; hygienic AST macros changed it to 0.34.0; typed default providers,
  capture presence, implicit summaries, and indexed ClassInfo lookup changed it
  to 0.35.0; typed DefaultExpression descriptors changed it to 0.36.0; and SSG
  runtime snapshot capabilities changed it to 0.37.0; host-indexed exact alias
  and BlockData lookups changed it to 0.38.0; structured Function leaf calls changed
  it to 0.39.0; Function bindings on final AST and additional-parse nodes changed
  it to 0.40.0. Native omission provenance and the opt-in incremental
  subscription manifest changed it to 0.41.0; explicit header-local Structure
  handler promises changed it to 0.42.0; invocation-scoped immutable Tree access
changed it to 0.43.0. Bounded source preparation changed it to 0.48.0;
the semantic-transfer export changed it to 0.49.0. Unavailable macro dependencies changed it to 0.50.0. Static binding plans changed it to 0.51.0. Indexed expression and effect captures changed it to 0.52.0. The manifest's current `abi` value is 34.0 and
  is a runtime handshake that requires an exact
  `major.minor` match.

Every parse context exposes a read-only Section stack from the outermost scope
to the innermost. Frames distinguish the catalog addon from the owner WASM
component of a dynamic registration. Capture summaries preserve syntax
identity, return contracts, public schema data, and addon metadata; replacement
payloads that alter the parser-owned stack are rejected.

Function leaf providers set `expression-leaf-candidate.function` to a typed
`function-call`: name, definition/registration IDs, and declaration-ordered
arguments. Each argument owns a contiguous range in the candidate's existing
host-token/root-ID child references; supplied names and omitted parameters are
retained. All children must have exactly one owner and lie within the Function's
source range. Missing Function data, invalid ranges, or data on another leaf kind
is invalid hook output and rolls back the provider's state. Other leaf kinds set
`function` to `none`. Native consumers use the same `FunctionCall` representation.
This WIT/ABI change requires rebuilding CoreLibrary and external components.
Components built for WIT 0.40.0 fail during instantiation with an unresolved
`@0.40.0` host import, before their manifest can be read. A component using the
current WIT with an ABI 22.0 manifest is instead rejected by the ABI handshake,
which reports the required ABI 34.0. Rebuild against the current WIT and SDK;
changing only the manifest version is insufficient.

### WIT 0.41: omission provenance and explicit reuse contracts

`default-expression-info.omission` carries an optional native
`pattern-omission` with kind `skipped-option`, `unselected-choice`, or
`hook-bypassed`, plus its registration-pattern byte span. This is immutable
provenance for the implicit child, distinct from its zero-width source anchor
and requested capture span; hooks cannot rewrite it. See the
[DefaultExpression guide](../docs/default-expressions.md) for the conservative
editor projection and unavailable stored literal values.

The manifest now includes `incremental-local-subscriptions`. An empty list
disables reuse; listed subscriptions additionally require
`parser.incremental-local-syntax` v1 and its deterministic, data-only contract.
The host validates current input/context and observed State dependencies before
reusing a response. Matching, macros, ownership, function lookup and transactions
still run against current source; no old AST or State delta is transplanted.
`parser.project-stable-semantics` v1 separately promises independence from
mutable cross-document state and hidden guest history.
`parser.epoch-cancellation-restart-safe` v1 separately permits discarding
the entire guest Store after an observed epoch cancellation. Losing guest memory,
globals and caches, followed by deterministic manifest/initialization with the
same HostProfile, must preserve future semantics. Initialization permits immutable
Catalog queries only: any StateStore/dynamic call attempt is rejected, including
ignored errors. No external initialization effects or hidden persistent semantic
history may be required. Before the next invocation the host drops the trapped
Store, recreates it under the same quotas, validates every manifest field and
resolved handler binding, and initializes once. Host StateStore and registries
remain intact; the cancelled parse is never retried. Genuine recovery failure
disables the component; cancellation during recovery leaves restart pending.
Without this opt-in, cancellation waits for normal guest return; fuel and ordinary
deadlines remain enforced. None of these opt-ins implies another.

Final `ast-node.function` and `parse-result-node.function` retain the same call
binding. Its child ranges index that node's `children` array, not arena IDs.
Grouped wrappers carry no binding; the Function child owns it. Successful Function
nodes require call data. Partial/failed Function results may omit unresolved call
data, while supplied data is always validated. AST macros must replace each
Function child with exactly one node, or replace the whole Function with a valid
binding. Document JSON exposes the call under each node's `function` field.

Capabilities use stable string IDs and independent integer versions instead of
a closed enum. This allows a newer component to describe a capability to an
older host without failing while lifting its manifest.

- A missing or older required capability rejects initialization.
- A missing or older optional capability is ignored.
- Duplicate or blank capability IDs are invalid.
- Both the host and guest use the same negotiation rule. The host validates the
  component manifest, then the guest validates the host profile in
  `addon.initialize`.

The host advertises and executes Text, Tree, and AST macros. CoreLibrary's
manifest requires `parser.hooks`, the five syntax-parser capabilities, Tree
macros, and `parser.state-store`; it optionally consumes
`parser.dynamic-syntax` version 1 and `parser.catalog-data` version 4. It does not require
Text or AST macros.

`addon.initialize` also receives a `RuntimeProfile` built from the loaded SSG
manifest. It includes snapshot/server/Skript/Minecraft/Java versions, language,
enabled plugins in load order, and the manifest's syntax API, syntax-kind, and
alias capabilities. `ParserHost::new` calls
`HostConfig::inherit_catalog_runtime` before validation: when
`syntax_catalog` contains an SSG-backed source, missing profile fields,
including the Skript version and snapshot identity, are filled from that
source. Callers do not need to duplicate those values. A default configuration
with neither a source Catalog nor an explicit Skript version is rejected by
CoreLibrary initialization; explicitly supplied snapshot identity must still
match the source Catalog. Explicitly supplied snapshot capabilities must also
match the source Catalog, so callers cannot accidentally enable or suppress
legacy fallbacks with a contradictory profile. Components may use the profile to select semantics
whose Java class or parse mark changed between releases without treating one
Skript release as the implicit default. CoreLibrary also uses the capability
block to add legacy top-level syntax only when its static Structure handlers
are absent.

## Open Parser Requests

Capture parsers use string IDs instead of a closed enum. Built-in routes use
`host.expression`, `host.condition`, and `host.effect`; addon manifests may
subscribe to their own `parser(...)` target. A hook returns one or more
`parse-request` records and is invoked again with matching `parse-result`
graphs after the host completes them. Graph nodes carry semantic summaries,
children, mapped spans, diagnostics, metadata, and opaque versioned addon
attachments. Expression summaries may also carry schema-versioned public data;
each node keeps its own list. Each completed result receives a host-owned token. Expression
leaf candidates may reference a token and root ID to adopt that parsed
Expression as a native child AST without reparsing or relying on metadata keys.
Each continuation receives the results accumulated by all preceding rounds, so
later requests may depend on more than one earlier parse without losing state.

Nested work is bounded by round, request, result-node, call, and recursion
quotas. Repeated active request keys produce a typed cycle failure. Writes made
by a request are committed only with the accepting outer candidate; rejection,
trap, cancellation, or invalid output rolls the complete continuation back.

## Expression Parsing

`ParserHost::parse_expression_in_parse` freezes the document's dynamic syntax
registry and runs `skript-parser` with one transactional WASM environment.
Expression subscriptions target `ParseStage` in the `Expression` phase with
`Transform` mode and the `parser.expression` capability. Their typed payload
contains the complete virtual source, remaining range and mapped span, expected
Java types and plurality, legal split points, literal/expression flags, time
state, depth, matching finite type-literal options, and accumulated leaf candidates. The host
builds the finite literal index once from SSG type metadata and aliases, then sends only options
matching the current legal split points to avoid copying the complete registry into WASM.

CoreLibrary and addons may append Variable, Literal, Function, or Custom leaf
candidates and attach host-parsed child roots returned by the open parser
protocol. After a registered Expression and its typed children match,
the host sends a second payload containing parse tags, children, generic parsed
captures, known return types, and applicable property metadata, including
supported component axes.
CoreLibrary or an addon may resolve
the effective Java return type and multiplicity, or reject the candidate.
Components give each semantic handler a stable handler ID and declare one or
more targets in `registered-syntax-handlers`. Each target is a `definition`,
`registration`, `parser-class`, `class-suffix`, `super-class`, or
`dynamic-handler` target. A generated expression or effect may instead use one
`inputs` target. It selects one definition by provider and full class and
restricts the accepted (index, source) pairs, optionally by provider version.
Versioned pairs require a binding plan with dedicated subscriptions.
A filtered handler cannot be a registration-wide expression root.
`parser-class` is valid only for `kind: Type` and
matches the exact parser class exported by SSG. Targets use OR
semantics, so one handler can cover multiple static registrations and dynamic
definitions. The host resolves static definition, registration, and class-suffix
targets against the loaded catalog once and sends the resulting definition and
registration IDs in `HostProfile`. A `dynamic-handler` target instead matches
the opaque handler ID declared by a dynamic syntax definition at parse time;
it is not a catalog lookup and can still provide capture parsers and named
context requirements for that dynamic candidate. Runtime semantic selection
never depends on the Java class suffix.

Handlers may also declare `kind: Type`. Resolved Definition, Registration,
parser-class, class-suffix, and super-class bindings opt their Types into
type-specific `Expression`-phase dispatch. Finite snapshot literals also opt in
their owning Type without requiring a component handler. The host first filters
by expected return-type compatibility, then preserves direct assignability ahead
of converter-only candidates and orders each group by `typeParseOrder`.
The payload's `active-type` identifies the exact SSG Type and includes its source
record, addon, parser class, parse order, and `before`/`after` relations. Components
subscribe to the Type target and handle only the active registrations they own.
Returning a Literal is still correct: the Type parser interprets the text, while
the Literal represents its parsed value. Each Type invocation receives an isolated
candidate list. Its State/effects remain deferred until native selection, without
discarding candidates produced by another Type.
If a Type cannot decide without runtime or registry data, a component can return a
structured unresolved result with a reason and optional provider ID. When an exact
parser-backed Type has no applicable provider response, the host produces the same
result with its Type registration ID. A provider reports `type-parser-outcome:
no-match` when it is responsible but rejects this input, or `handled` when it
supplies candidates or an explicit unresolved result. Unrelated hooks return
`NotApplicable`. This distinction uses the executed response, not the presence of
`registered-syntax-handlers`, so direct Type subscriptions work identically.
Type handlers can request the existing `expression.type-options.all` context requirement
when a composite Type needs metadata from other Types, such as EntityData supplier
values. Runtime registered Type patterns are parsed and indexed once when the
catalog is loaded. A component queries `catalog-data.registered-type-pattern-match`
with a Type registration ID and input, and receives only the first matching
registration's indexes, source code name, value class, represented class, tags,
and mark. This avoids copying and reparsing hundreds of patterns for every leaf
hook while leaving the Type-specific interpretation in the component.
This routing does not execute the Java parser or derive a grammar from `usage`.
Only SSG Type registrations with `hasParser: true` enter this parser route.
Types without a runtime parser are not accepted by guessing from their usage or
display name.

Each leaf candidate declares `before-registered` or `after-registered` timing.
The native parser uses that field instead of recognizing CoreLibrary parser IDs.
This lets a third-party parser reproduce an early parser such as VariableString,
while ordinary Type literals remain behind registered Expressions.

A handler can narrow a target with `pattern-indices`, exact `pattern-sources`,
required or forbidden parse tags, and aggregate ParseMark values. Predicates
inside one list use OR semantics, while non-empty predicate groups combine
with AND. This models Java `init` branches without hard-coding a syntax in the
host. Capture parser options `context.event-classes` (semicolon-separated Java
classes) and `context.value.<key>` temporarily override the nested host parser
context; the outer context is restored before the candidate continues or
fails. For `host.expression`, `context.value-from-child.<key>` can derive a
value from an earlier typed Expression capture using selectors such as
`0.return-type`, `0.possible-return-types`, `0.multiplicity`, or
`0.metadata.<key>`. `host.expression` also accepts `parse.mode` (`all`,
`expressions-only`, or `literals-only`), `expression.expected-types`, and
`expression.time-state`.
The additive `parser.expression-root-selection` v1 capability permits the
`expression.root-handler` option. It resolves an unfiltered static Expression
handler from the requesting component's manifest and current Catalog, then
limits only the native root candidates to that registration family. Receiver,
argument and other recursive children retain ordinary resolution and separate
memo identities. Bare leaves, grouping/list wrappers and Functions cannot
satisfy the restricted root. Registration/pattern order, native transactions,
overrides, type validation and cancellation remain unchanged. Missing,
ambiguous, foreign, dynamic-only or per-pattern-filtered bindings fail closed.
An identity-replacing dynamic registration is outside this static family unless
explicitly selected by a future contract; v1 never substitutes it by name.
This selects syntax; it grants no semantic, runtime or storage certificate.
Components using it must require the capability; older hosts reject them at
initialization. This capability uses existing record layouts in WIT 0.50 / ABI 32.
The additive `parser.native-expression-inputs` v1 capability and the registered
Expression context requirement `expression.native-inputs` provide an ownerless,
immutable `host.expression.native-inputs.v1` metadata entry for the current call.
Its JSON object contains version 1 and captures with `captureIndex`, a root
header and `directChildren`. Headers preserve native kind, AND/OR conjunction,
mapped span, declared return type alternatives/completeness and multiplicity.
This is a read-only native AST view, never runtime value, purity or storage proof.
The view is omitted when it exceeds 64 captures, 64 total direct children,
64 types per header, 512 bytes per type name, 32 origins per span, or 64 KiB of
encoded JSON. No partial child prefix is returned. Consumers must remain
conservative without a complete supported view. Transforms cannot alter, remove
or counterfeit the reserved ownerless entry. Only handlers explicitly requesting
the context cause this projection, and they must require the capability.

`parser.condition` v2 permits an explicit regex capture binding to
`host.expression`, including existing context, expected type, time, flags
and root-handler restrictions. The selected child is attached once within the
Condition candidate savepoint; rejection, failed required captures and cancellation
roll back before another registration. Its binding is an identity association,
not a type-guard or runtime-truth certificate. Condition handlers requesting this
route must require v2; v1 handlers without the route retain their contract.
Both capabilities use the existing WIT 0.49 / ABI 31 record layouts; hosts lacking
the required capabilities reject initialization.


Capture indexes count every pattern capture in source order, including typed
`%type%` captures before a regex `<.+>` capture.
A handler may also request named
host context; `expression.type-options.all` supplies every SSG Type option for
constructs such as `ExprParse` without teaching the host that Java class name.
Each registered child also carries its native node kind and optional parser ID,
so a component can distinguish a parsed literal from a variable or function
without guessing from source text.
The native parser considers an
otherwise incompatible dynamic registration only when an enabled component
declares it, avoiding broad unresolved registrations during every type search.
The host validates immutable request fields, UTF-8 ranges, parser
IDs, return type/multiplicity, and metadata before the native parser ranks the
results with registered static and dynamic expressions. Each leaf dispatch
detaches its State/effects onto the candidates and restores its savepoint,
including when multiple Types successfully recognize the same input. Only
the selected Expression subtree applies that work; rejected, incompatible,
and losing candidates cannot leak writes or diagnostics. Shared work is applied
once per branch, and backtracking restores both the overlay and its receipts.
Every recursive matcher invocation owns a nested
candidate frame, so child selection cannot overwrite its parent's selected
state. No-match and parser failure restore the entry StateStore savepoint. The
parse-overlay revision is part of native memo keys and is itself restored by
candidate rollback.

### Public semantic data

Expression semantic payloads carry `public-data` (`public_data` in the native
Rust model) separately from owner-protected `metadata`. Each record has a
unique `schema-id`, a `schema-version` of at least `1`, and a `json` string
whose value must be a JSON object. The host validates only this envelope. It
does not validate addon-specific fields inside the object; the addon that
defines a schema interprets them. In particular, the host does not check
VariableData semantic consistency. An editor or addon must keep a name
template, its `childIndex` references, and the node's return type and
multiplicity consistent; changing a list shape requires changing the standard
multiplicity field as well, because the host does not derive it from JSON.

Public data is node-local. A list belongs to its originating Expression node,
and `childIndex` in a schema refers to that node's own `children`. It does not
refer to an enclosing Effect capture list or a `Grouped` wrapper's child list.
The native grouped wrapper therefore keeps `public_data` empty while the
original child retains its records. Reports and CLI output show each node's
own list and do not flatten data across node identities. Variable name text
also preserves source spelling, including escaped `%%`; it is not an evaluated
runtime key. Editing that source-name data changes semantic interpretation but
does not rewrite the original source text.

An `observe` hook can read these records. Any `Transform` or `Override` hook
that is allowed to run for the current candidate may replace or remove them,
and the caller order applies: a later hook sees the earlier hook's accepted
replacement. The schema ID is a public contract, not an owner marker. Public
data describes parse-time semantics, not runtime variable values or entries in
the shared `StateStore`. Variable type tracking and server-side variable
value mutation are not implemented. Editing it does not rewrite input source or spans,
does not edit sibling, parent, or child nodes retroactively, and does not
perform a whole-AST transformation.

For example, an existing `hooks::Guest::invoke` can transform a CoreLibrary
variable leaf in the Expression payload with the WIT fields already exposed by
this crate:

```rust,ignore
use exports::nlaocs::skript_parser_addon::hooks;
use nlaocs::skript_parser_addon::types::{
    AddonError, DynamicMultiplicity, HookDecision, HookEffects, HookInvocation,
    HookOutput, HookPayload,
};

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
enum VariableScope {
    Local,
    Global,
}

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum VariableNamePart {
    Text { text: String },
    Expression {
        #[serde(rename = "childIndex")]
        child_index: u32,
    },
}

#[derive(serde::Deserialize, serde::Serialize)]
struct VariableData {
    scope: VariableScope,
    name: Vec<VariableNamePart>,
}

impl hooks::Guest for MyAddon {
    fn invoke(input: HookInvocation) -> Result<HookOutput, AddonError> {
        let not_applicable = || HookOutput {
            decision: HookDecision::NotApplicable,
            replacement: None,
            effects: HookEffects {
                diagnostics: Vec::new(),
                context_updates: Vec::new(),
                parse_requests: Vec::new(),
                parse_results: Vec::new(),
            },
        };
        let HookPayload::Expression(mut payload) = input.payload else {
            return Ok(not_applicable());
        };
        let Some(candidate) = payload.candidates.iter_mut().find(|candidate| {
            candidate.public_data.iter().any(|record| {
                record.schema_id == "nlaocs.skript.variable" && record.schema_version == 1
            }) && candidate.multiplicity == Some(DynamicMultiplicity::Single)
        }) else {
            return Ok(not_applicable());
        };

        {
            let Some(record) = candidate.public_data.iter_mut().find(|record| {
                record.schema_id == "nlaocs.skript.variable" && record.schema_version == 1
            }) else {
                return Ok(not_applicable());
            };
            let Ok(mut data) = serde_json::from_str::<VariableData>(&record.json) else {
                return Ok(not_applicable());
            };
            for part in &mut data.name {
                if let VariableNamePart::Text { text } = part {
                    *text = text.replace("price", "money");
                }
            }
            let Ok(json) = serde_json::to_string(&data) else {
                return Ok(not_applicable());
            };
            record.json = json;
        }
        candidate.return_type = Some("java.lang.String".to_owned());
        candidate.multiplicity = Some(DynamicMultiplicity::Single);

        Ok(HookOutput {
            decision: HookDecision::ContinueProcessing,
            replacement: Some(HookPayload::Expression(payload)),
            effects: HookEffects {
                diagnostics: Vec::new(),
                context_updates: Vec::new(),
                parse_requests: Vec::new(),
                parse_results: Vec::new(),
            },
        })
    }
}
```

This intentionally edits an `Expression` leaf candidate: its mutable
type fields are `return_type` and `multiplicity`. `possible_return_types` is not
a leaf-candidate field; it belongs to the later registered-Expression
semantic payload.

The variable schema used by CoreLibrary is `nlaocs.skript.variable` version
`1`. Its JSON shape is:

```json
{"scope":"local","name":[{"kind":"text","text":"money"},{"kind":"expression","childIndex":0}]}
```

`scope` is `local` or `global`. `name` is a source-name template; expression
parts point to existing children of the same semantic node, and do not repeat
their return type or multiplicity.

## Effect Parsing

`ParserHost::parse_effect_in_parse` takes a lossless `RawNodeKind::Simple`
node and matches its exact `code_span`, excluding indentation and trailing
comments. A complete native Function statement resolves before EffectSection and
Effect registrations, using the shared argument/signature resolver and retaining
the existing Function/FunctionCall AST shape. Void calls remain invalid as value
expressions; statement results never populate additional-parse Expression adoption
roots. `host.effect` additional requests and routed captures use this same native
Effect entry. Static SSG Effects and frozen dynamic registrations share the same
resolved ordering. `%type%` captures re-enter the recursive Expression session,
so selected Effect and child Expression state use one transaction hierarchy.

Effect subscriptions declare `parser.effect` and run in the `Effect` phase.
The host sends a category-level `SyntaxKind::Effect` hook before native
matching. Exact pattern/registration semantic hooks run during candidate
matching; the outer after dispatch is reserved for unknown or near-match
diagnostics. Skript-compatible matching tries catalog `EffectSection`
registrations before ordinary Effects. A selected ordinary Effect keeps an
`Effect` syntax-kind target, while a selected one-line EffectSection keeps a
`Section` syntax-kind target but still uses the `Effect` phase. The WIT
`effect-candidate` exposes stable effect identity and captures; the host-side
dispatch target retains the `Section` kind, while the WIT pattern reference
itself carries definition/registration identity and pattern index. A guest can
distinguish the EffectSection through catalog lookup rather than an extra WIT
candidate flag. The typed payload retains definition and
registration IDs, element class, pattern index, capture spans, parse tags, XOR
marks, parsed Condition or nested Effect captures, dynamic handler metadata,
alternatives, and the farthest failure. A replacement may update only the
selected handler and metadata; immutable registration identity, captures,
alternatives, and spans are validated by the host.

Unknown, rejected, invalid-output, and failed Effect pipelines restore their
entry StateStore savepoint. The returned unknown node keeps its exact source,
mapped span, and farthest failure. Reject diagnostics remain observable even
though the rejecting hook's state is rolled back.

## Condition and Section Parsing

Condition capture records carry their static registration-pattern `capture-index`,
which may be sparse when a regex branch is skipped.
`condition-candidate.expression-bindings` maps that exact ID to
`children[expression-index]`; the host rejects changes to either ID or association.
Native parsing records each binding at resolution time. Final AST and borrowed
capture views share this association. Missing, duplicate, or out-of-range bindings
never fall back to expression order.

`ParserHost::parse_condition_in_parse` applies Skript's registration-order
Condition matching, including repeated removal of complete outer parentheses.
It shares the recursive Expression session, so Condition patterns may contain
typed Expressions and can themselves be semantic regex captures of registered
Expressions, Effects, or Sections.

`ParserHost::parse_section_in_parse` consumes a lossless
`RawNodeKind::Section`. Its header is matched against normal Sections,
EffectSections, SectionExpressions, and frozen dynamic Sections. The selected
candidate preserves those three metadata flags. Before and after recursively
parsing its child Sections and Effects, the host dispatches the exact
registration in the `Section` phase with `parser.section`. A block-form
EffectSection therefore follows this Section lifecycle; a one-line
`RawNodeKind::Simple` EffectSection follows the Effect path above and retains
its `Section` syntax kind while using the `Effect` phase. Enter-phase context
updates apply only to the Section body and its descendants. Unknown or
multiply claimed body nodes remain in the partial tree with diagnostics.

Every parse-context includes a read-only `section-stack`, ordered outermost to
innermost. Frames expose parser-owned scope/parent IDs, complete syntax and
addon identity, implementation class, Section flags, captures, and metadata.
The host rejects a replacement payload that mutates this stack; addons may use
normal context values or StateStore for their own data, but cannot forge native
control-flow ancestry.

CoreLibrary declares semantic handlers including Skript's conditional, filter,
loop, while, and error-catching Sections, `ExprWhether`, `ExprTernary`,
`EffChange`, `EffDoIf`, `EffSecShoot`, and `EffSecSpawn`. Addons can use the
same manifest declarations for their own raw, Condition, or nested Effect
captures.

### Dynamic Structure registration

`dynamic-syntax-registry` can register a Structure with the same parser-facing
metadata as a static SSG Structure. `structure-node-type` selects `simple`,
`section`, or `both`; `structure-body-mode` selects `none`, `raw`, `entries`,
or `trigger`; and `entry-validator` describes the complete declarative
`EntryData` tree.

These fields are Structure-only. The host rejects them on every other syntax
kind. A `Simple` Structure may only use `none`, an `Entries` body requires an
entry validator, and a validator may only be paired with `entries`. Omitting
the optional fields preserves the existing dynamic defaults: `both` for the
node type, and `raw` or `entries` according to whether a validator is present.

The Component Model cannot represent recursive records directly, so the
validator is transported as a flat `entry-data` list. Root entries use a
missing `parent-entry-index`; nested entries point to their container's
zero-based index. `nested-validator-present` distinguishes an empty nested
validator from no nested validator. The host validates indices, cycles,
reachability, duplicate keys, and field combinations before registration.

`default-value` is an optional JSON document, not a stringified shortcut. It
preserves JSON `null`, arrays, objects, numbers, booleans, and strings without
the ABI interpreting the value. The native parser converts it to its lossless
`serde_json::Value` representation. This keeps Structure-specific defaults
available to the parser while leaving the WIT layer format-neutral.

Dynamic Structure candidates are filtered by their declared node type before
header matching. Their declared body mode and validator are then used by the
normal body parser, so dynamic registrations follow the same candidate and
EntryValidator path as static Structures.

## Structure Parsing

`ParserHost::parse_structures_in_parse` parses every top-level RawTree root in
two passes. Native Rust owns Structure ordering, `NodeType`, declarative
`EntryValidator` execution, body traversal, and transaction boundaries. The
WIT `structure-payload` exposes stable definition/registration IDs, captures,
parsed entries, Structure-scoped context, and a read-only subtree rooted at the
candidate. Immutable fields are validated after each hook before another addon
can observe the payload.

The `parser.structure` capability dispatches exact registration hooks at
`enter-body` and `exit-body`. Enter hooks may reject a candidate, update the
body context, select `none`, `raw`, `entries`, or `trigger`, and attach owned
metadata. Context updates are composed in hook order and become visible to the
next addon. CoreLibrary implements Skript's `StructEvent`, `StructFunction`,
and `StructCommand` through this same public ABI; addon-specific Structure
semantics require no native parser changes.

The `parser.structure` capability version 2 adds the owned metadata contract
`structure.entry-body-modes.v1`. Its JSON value is a list such as
`[{"path":["trigger"],"mode":"trigger"}]`; modes are `trigger` or `conditions`.
One component owns the complete declaration. Each path must resolve through
the selected static or dynamic EntryValidator to a Section entry; an existing
Trigger entry can repeat its declared Trigger mode. Other paths, duplicate
declarations, unknown modes, and changes after enter-body are rejected. Raw
SectionEntryData remains raw unless its semantic owner declares a body mode.
CoreLibrary requires version 2 so an older host cannot silently skip this contract.

`DocumentParseResult::editor_ast` supplies a separate read-only view of native
children retained after entry-validation errors. Rejected headers are absent,
canonical AST macro input is unchanged, and semantic exit rejections or extension
faults do not qualify for this recovery path.

## Text Macros

A Text macro subscribes to `ParseStage` during `Preprocess` with `Transform`
mode. Matching subscriptions run in deterministic priority order and receive
the current virtual UTF-8 source.

Each output contains byte-range edits. The host sorts edits, rejects overlap,
invalid UTF-8 boundaries, ambiguous insertions, and invalid anchors, then
applies the complete output atomically. Replacement text maps to its replaced
call-site by default; an optional `anchor` maps generated text to an explicit
zero-width location. Sequential macro outputs compose the SourceMap and append
parent-linked Text entries to the ExpansionGraph. Multi-edit outputs and
replacements spanning several earlier mappings preserve every origin and form
an expansion DAG rather than discarding all but the first call-site.

Diagnostics in effects, rejections, and addon errors, and parse-request spans
are interpreted against the macro's input virtual source. The host ignores
guest-provided origins and rebuilds both primary and related spans from its
current MappedSource. This maps effects from later macros through every earlier
expansion to the original document. An invalid diagnostic or parse-request byte
range makes that call invalid and rolls back its text and state changes.

A whole-pipeline rejection marks every call as unaccepted, clears call
expansion IDs, and removes diagnostic expansion references that are absent
from the restored source graph. Context updates and parse requests are
discarded with the rejected transformation. A rejection diagnostic's
`virtual-range` still identifies the rejecting macro's input snapshot, while
its rebuilt origins identify locations in the original document; consumers
should use those origins for editor diagnostics. Returned metadata therefore
cannot refer to an expansion that was rolled back.

Every call receives a StateStore invocation transaction. Addon errors, traps,
invalid edits, and rejected pipelines discard the corresponding text and state
changes. Successful calls expose their read/write set so future incremental
parsing can track state dependencies.

`HostConfig` limits expansion count, generated replacement bytes, and total
virtual source bytes. Exceeding a pipeline-wide quota restores the original
source and StateStore savepoint.

## Tree Macros

A Tree macro subscribes to `ParseStage` during the `Tree` phase with
`Transform` mode. The host walks the lossless RawTree in pre-order. Every call
receives a constant-sized target header, an invocation-scoped immutable tree
reference, and generated-node depth. The read-only `tree-data` import supplies
ordered root/child pages, node text/details, selected mapped spans, indentation,
and diagnostics on demand. Raw lines, trivia, invalid reasons and all source
origins remain available through these bounded reads.

References are bound to the active component call, document revision and tree
generation. Edits create a new generation; old references also expire after
failure, cancellation or rollback. Native snapshots share immutable storage
instead of cloning the complete tree for each invocation.

Root and child pages contain at most 128 constant-sized headers; unrelated
node text is not materialized. Diagnostic pages may return a smaller nonempty
prefix with a continuation cursor to fit the conservative 64 KiB response
bound. A call may
perform at most 4096 queries and receive 8 MiB under conservative wire-size
accounting. A single summary/detail larger than 64 KiB returns an explicit
byte-quota error; text/detail chunking is not provided. This is distinct from
the larger document source limit. Missing nodes, stale/unavailable references,
cancellation and quota failures are separate results and must not be treated as
successful unchanged macros.

A `TreeEdit` targets the current node implicitly. It can replace that node with
zero, one, or many generated nodes, replace only a Section body, or attach the
original Section children to a generated Section before or after its generated
children. Generated fragments use local IDs; the host validates uniqueness,
reachability, acyclicity, node kinds, text, and child relationships, then owns
allocation of final RawNode IDs, ExpansionIds, call-site spans, and
SyntaxContextIds.

Generated roots and generated Section children re-enter the same Tree macro
stage. Structural nesting and macro re-entry are limited independently:
`max_raw_tree_depth` defaults to 256, while
`max_tree_macro_expansion_depth` defaults to 64. Total node, hook-call, and
output-byte quotas provide separate pipeline bounds. The host also detects
direct and indirect cycles using macro identity, input origin, and subtree
content. A cycle preserves the current node and produces a component failure
plus a `tree-macro-cycle` diagnostic.

Each candidate runs in a StateStore invocation transaction. TreeEdit
validation and state adoption are atomic: addon errors, traps, invalid edits,
and cycles preserve the current node and roll back that candidate's writes. A
typed rejection or a pipeline quota error restores the original tree, source
provenance, and parse StateStore savepoint. Successful edits append Tree
entries to the ExpansionGraph, so recursively generated nodes retain complete
call-site backtraces. After each accepted edit, the complete active RawTree is
projected in preorder into a new region of the mapped virtual-source arena.
Every RawNode therefore points at the exact active text, including coherent
Section header and body ranges, while generated text still maps back to the
macro call-site. Earlier projections remain addressable for provenance and are
not treated as active RawTree nodes.

## Pattern Matching Hooks

`ParserHost::match_patterns_in_parse` runs the native matcher with the same
parse transaction used by other parser stages. `MatchingPayload` exposes the
input and optional pattern, definition and registration IDs, pattern index,
nested element/branch path, pattern-source range, local input range,
editor-facing mapped span, scope, timing, status, and failure reason.

Matching hooks run before and after definition, registration, pattern, and
element scopes. A handled override must return `matched` or `failed`; a matched
element may consume a validated prefix, while broad definition, registration,
and pattern matches must consume the complete trimmed input. Identity and
provenance fields are immutable across hook replacement.

Each syntax candidate starts from the same parse StateStore savepoint. Failed
candidates and non-selected alternatives are rolled back. Only writes made by
the selected candidate remain in the parse transaction. Its diagnostics and
call trace are restored with that candidate, not accumulated from losing
alternatives. Rejection diagnostics can instead be promoted from the final
failure trace when no candidate is selected.
## Hook rules

A subscription selects a target, phase, signed priority, and mode.

- `observe` reads a payload but must not replace it.
- `transform` may return a replacement payload for later hooks.
- `override` handles the target instead of its normal implementation.

Targets may address a parse stage, a parser ID, a syntax kind, a definition ID,
a registration ID, or an exact `registrationId + patternIndex` pair. A
declarative selector can further test the current pattern, mark, tags, parsed
captures, effective return type, multiplicity, and metadata. Selector
predicates are ANDed. Return-type selectors use `exact`, `assignable`, or
`convertible` relations. A missing catalog relation is reported internally as
`Unknown`, rather than `NoMatch`, so WASM still receives the invocation and can
make the final applicability decision.

`NotApplicable` means that the hook did not claim the current payload. Its
replacement, effects, StateStore writes, and dynamic syntax changes are
discarded before the next hook runs. `ContinueProcessing` keeps accepted
changes and continues, `Handled` accepts and stops the chain, and `Reject`
returns diagnostics while rolling back the rejecting call.

Manifest `catalog-annotations` attach owner-tracked metadata to a definition,
registration, or exact pattern. The host applies them before selector
evaluation. Later hooks may read another component's metadata but cannot alter
or remove it; metadata written by a hook is stamped with that hook's component
ID.

When metadata enters the native AST, an owned key is represented as
`component-id/key`; converting it back to WIT restores the structured owner.
`/` is therefore reserved as the namespace separator in component IDs.

The host validates mode-specific behavior, payload variants, subscriptions, and
capabilities when components are registered. Runtime limits and trap handling
belong to the Wasmtime host implementation.

Subscription ordering is deterministic:

1. parser, exact pattern, registration, definition, syntax-kind, then
   parse-stage target specificity
2. signed subscription priority
3. component load order
4. declaration order inside the component manifest

A handled override stops later matching hooks. Addon errors are reported as
component failures. Traps, timeouts, fuel exhaustion, and resource-limit
violations disable the component.

## SSG Catalog Data

When the host has an SSG-backed `Catalog`, it advertises
`parser.catalog-data`. Every hook may then read the complete retained snapshot
through the `catalog-data` import without copying all JSON into every payload.

- `source` identifies the format, schema version, generator snapshot ID, and an
  exact `source-digest` covering every retained filename and byte. The digest
  also changes when only an unknown Manifest field changes.
- `documents` pages through every source file, including `Manifest.json`.
  `read-document` reads exact retained bytes by range, so files larger than a
  single host response remain fully reachable.
- `resolve-alias` returns one normalized global Skript alias target without
  transferring or decoding the complete registry inside the component.
- `block-data-status` reports whether the server-specific Bukkit BlockData
  registry was collected, while `block-data` returns one exact namespaced ID.
  The host parses and caches `BlockData.json` once, so components never transfer
  or decode the full registry for each Type parser call.
- `records-by-registration-id` and `records-by-definition-id` return every
  matching top-level JSON object's document/index reference in pages.
  `read-record` reads each referenced object by range. Duplicate IDs are
  intentionally preserved and must be resolved by the addon.
- `class-known`, `is-class-assignable`, `hierarchy-distance`, and `can-convert` use the host's
  normalized class and converter indexes, so components can distinguish an
  incompatible relation from missing source data without rebuilding Java relationships.
  `class-known = false` only means that the snapshot did not capture the class;
  it does not prove that the runtime classpath lacks it.
  The relation queries return `compatible`, `incompatible`, or `unknown`; they
  never encode a missing class as a definitive incompatibility. Hierarchy
  distance follows Skript's concrete-superclass comparator after assignability.
- `declared-method-exists` replays `Class.getDeclaredMethod` for a captured class.
  `Some(false)` is definitive when schema 5 method metadata is present, while
  `None` preserves older snapshots and uncaptured classes as unresolved.
- `class-lineage` (catalog-data v6) returns the complete declared ancestor
  closure, including the queried class. Missing ancestors, cycles, more than
  128 classes or more than 16 KiB of names return `none`. This is not a list of
  all runtime implementations. It is an additive import: old addons work with
  the new host, while a component importing it requires the new host.
- SSG schema 5 also retains `Language.json`; schema 3 and 4 snapshots have no
  retained Language entries. `catalog-data::language-value` performs an exact,
  case-sensitive key lookup and returns `none` for a missing key or an older
  snapshot. `language-pattern-matches` uses the retained regex when present and
  otherwise the caller's fallback, anchors the match to the complete input, and
  compiles the regex outside the guest fuel budget.

Unknown fields remain available in the raw JSON. Indexed record bytes are
valid JSON but do not preserve whitespace or object-key order. Each chunk or
page is bounded by `HostConfig::max_catalog_response_bytes`, which defaults to
32 MiB; pagination and range reads still make the complete source reachable.
The view represents the immutable SSG source snapshot; dynamic syntax and
transactional runtime facts remain available through their dedicated APIs.
`ssg::load` is the trusted construction path. A host embedding a manually
constructed `CatalogSource` is responsible for validating its bytes first.
When both are present, `RuntimeProfile` schema/snapshot identity must match the
source Catalog or host construction fails.

A guest can use a candidate's stable ID to recover fields that are not part of
the typed hook payload:

```rust,ignore
fn read_record(record: &types::CatalogRecordRef) -> anyhow::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut offset = 0;
    while offset < record.byte_length {
        let chunk = catalog_data::read_record(
            &record.source_digest,
            &record.snapshot_id,
            &record.document,
            record.index,
            offset,
            u32::MAX,
        )?.expect("an immutable Catalog record must remain available");
        if chunk.offset != offset || chunk.total_length != record.byte_length {
            anyhow::bail!("Catalog record changed while it was being read");
        }
        if chunk.bytes.is_empty() {
            anyhow::bail!("Catalog record read made no progress");
        }
        bytes.extend_from_slice(&chunk.bytes);
        offset = offset.checked_add(chunk.bytes.len() as u64)
            .ok_or_else(|| anyhow::anyhow!("Catalog record offset overflowed"))?;
    }
    anyhow::ensure!(offset == record.byte_length, "Catalog record exceeded its descriptor");
    Ok(bytes)
}

let mut offset = 0;
loop {
    let page = catalog_data::records_by_registration_id(
        &candidate.registration_id,
        offset,
        64,
    )?;
    for record in &page.items {
        if record.document != "Expressions.json" {
            continue;
        }
        let expression: serde_json::Value = serde_json::from_slice(&read_record(record)?)?;
        let accepted = &expression["acceptedChangers"];
        // Inspect addon/version fields too. IDs are search keys, not unique row keys.
    }
    let Some(next) = page.next_offset else { break };
    offset = next;
}
```

`catalog-record-ref` is bound to both its exact `source-digest` and generator
`snapshot-id`. Passing it to a host that retained different bytes is rejected
instead of reading a coincidentally matching document/index pair.

For Expression source records, an accepted changer name ending in `[]` means
that the changer accepts multiple values of the element class. It does not
name a Java array class. For example, `java.lang.String[]` means "multiple
`java.lang.String` values are accepted". The source record's
`acceptedChangersState` must also be checked: `unresolved` means SSG could not
prove the contract and an addon must not treat a missing mode as unsupported.

Type and literal options carry their exact `Types.json` source record;
structured supplier literals also carry their nested literal index. Registered
Expression children expose their stable definition/registration
IDs and pattern index. Their metadata can carry an open semantic role such as
`target-type`. Property options additionally carry their exact source record,
payload indexes, match reason, type code/element classes, SSG Property registration ID,
Property owner/handler, related-type handler/provider,
`acceptedChangers`, resolution state, and `requiresSourceExpressionChange`
flag. Distinct registrations and handlers are not collapsed merely because
their input Java class matches. This lets a semantic addon reproduce Skript's
runtime checks without matching Java class-name suffixes or hard-coding pattern
indexes. When multiple registrations match, an earlier hook may write
`selected-property-option-indices`; the host validates those indexes and the
CoreLibrary evaluates only the selected options. Any other SSG field remains
reachable through the raw source API.

An addon may publish the effective changer contract of a parsed Expression as
owned metadata with key `change-contract`. The envelope is versioned and bound
to the Expression registration/parser identity that owns it:

```json
{"schemaVersion":1,"subjectId":"expression:addon:registration","contract":{"state":"resolved","modes":{"SET":[{"className":"java.lang.String","multiple":false}]}}}
{"schemaVersion":1,"subjectId":"expression:addon:registration","contract":{"state":"unresolved"}}
```

The CoreLibrary uses the same contract for Property Expressions and EffChange.
Other addons may publish it for their own Expressions. If multiple providers
publish conflicting contracts, CoreLibrary reports the relation as unknown
instead of selecting one silently. A contract with the wrong schema or subject
identity is rejected rather than being attached to another Expression.

## StateStore

StateStore is a host import available to hooks and macro calls.

| Scope | Lifetime |
| --- | --- |
| `invocation` | One component call |
| `parse` | One parse transaction |
| `document` | Committed document revisions |
| `project` | Documents and addons in one project |
| `persistent-project` | Project state stored across LSP restarts |

Namespaces are private to one component or shared through an explicit schema
declaration. Shared declarations specify schema ID, schema version, readers,
and writers. Values use a declared raw, CBOR, or JSON encoding, but the host
does not interpret their bytes.

Each component call receives an invocation overlay. Rejected, trapped, or
invalid calls roll it back. Accepted calls merge into the parse overlay. A
parse commits only when its document revision is still current and no project
revision conflict occurred. Persistent project state uses `redb` below the OS
application data directory, partitioned by canonical project URI.

## Dynamic Syntax

When `HostConfig::syntax_catalog` contains an SSG-backed
`Arc<syntaxes::Catalog>`, the host advertises `parser.dynamic-syntax`.
Components may then:

- register new syntax with namespaced component/local IDs
- override static syntax by definition ID or registration ID
- add ordering constraints against static or dynamic syntax
- remove their own dynamic entries

Updates are allowed during component initialization and Document/Preprocess
prepass. The registry freezes before later parser phases. Its immutable
snapshot combines static and dynamic candidates in deterministic topological
order. Rejection and host failure roll dynamic updates back alongside
StateStore updates. Unloading a component removes its entries from future
snapshots without mutating already frozen document snapshots.

The host advertises version 2 of this capability. It preserves the Catalog's
static subsequence within each kind when resolving dynamic before/after anchors.
Contradictory attempts to reverse that static order are typed priority cycles.
Guests relying on family-relative insertion must require v2; an older v1 host
rejects them before dispatch. WIT 0.49 / ABI31 layouts are unchanged, and
existing v1 guests remain accepted unless their constraints contradict that
static-order invariant.

The capability is intentionally unavailable when no Catalog is connected.

## AST Macros And Hygiene

After native Structure parsing, the host projects the selected syntax into a
data-only `AstTree` and walks its nodes in deterministic preorder. AST macro
subscriptions may target the parse stage, syntax kind, definition,
registration, or pattern. A replacement with zero roots deletes a list item,
one root replaces it, and multiple roots splice into list positions. A capture
that owns exactly one node accepts exactly one replacement root.

The host owns node IDs, graph references, source spans, syntax references, and
metadata namespaces. It validates and canonicalizes every addon fragment before
adopting it. Generated nodes receive a fresh expansion `SyntaxContextId`; an
explicit call-site node inherits the replaced node's context. A definition-site
node keeps that resolution intent, while the expansion's component and hook
identify its defining addon. `preserved` is accepted only for an unchanged node
identity from the target subtree. Each accepted replacement registers an AST
expansion in the same provenance graph used by Text and Tree macros.

An invalid fragment, addon error, or trap rolls back that invocation and keeps
the original node. A typed rejection or fatal host quota rolls back the complete
AST stage. Recursion depth, tree depth, call count, node count, and output size
are bounded by `HostConfig`. State written by syntax parsing before the AST
stage is not undone merely because a later macro deletes its projected node;
cancelling the document still rolls back the complete parse transaction.

## Native Host API

The main entry points are:

- `ParserHost::new`: instantiate the mandatory CoreLibrary
- `parse_document`: run Text macro, RawTree, Tree macro, two-pass Structure
  parsing, and AST macro expansion as one atomic document revision
- `load_addon` and `unload_addon`: manage component lifecycles
- `begin_parse`: create a multi-phase parse transaction
- `dispatch_in_parse`: invoke matching hook subscriptions
- `expand_text_in_parse`: run Text macros in an existing parse transaction
- `expand_text`: convenience API for a one-pipeline parse transaction
- `expand_tree_in_parse`: recursively run Tree macros in an existing parse transaction
- `expand_tree`: convenience API for a one-tree-pipeline parse transaction
- `expand_ast_in_parse`: run hygienic AST macros in an existing parse transaction
- `expand_ast`: convenience API for a one-AST-pipeline parse transaction
- `dynamic_syntax_snapshot`: freeze and retrieve ranked syntax candidates
- `match_patterns_in_parse`: match ranked candidates with transactional WASM hooks
- `parse_expression_in_parse`: parse a typed recursive Expression
- `parse_condition_in_parse`: parse a Condition in registration order
- `parse_effect_in_parse`: parse one simple RawTree node as an Effect
- `parse_section_in_parse`: parse one Section and recursively claim its body
- `parse_structures_in_parse`: parse all top-level Structures and their selected bodies
- `dispatch`: convenience API for a one-dispatch transaction

`parse_document` is the normal entry point for an editor or server. It derives
version-sensitive RawTree behavior from the SSG runtime profile, preserves
unknown syntax in a recovery-oriented `StructureDocument`, commits accepted
StateStore writes only after the complete pipeline, and rolls back
document-scoped dynamic syntax on cancellation or fatal failure.
`DocumentParseResult::ast` is the canonical, post-macro data tree. It retains
selected syntax summaries, metadata, and schema-versioned public data without
interpreting addon-owned schemas. `DocumentParseResult::syntax` remains the
native recovery trace and is not rewritten by AST macros. A future Rust
semantic database can consume the neutral AST; StateStore remains addon state
and cache rather than the canonical LSP symbol database.

Cancellation is cooperative at phase boundaries and inside native syntax
matching. The document token is shared with recursive AdditionalParse sessions;
candidate, matcher-state, regex-boundary, and guest-call probes return a typed
`Cancelled` error and roll back the document. An executing regex or guest call
still returns under its own quotas. RawTree construction, preparation, and AST
projection retain their stage-boundary checks. See
[native cancellation](../docs/native-cancellation.md) for scope and memo rules.

`HostConfig` controls call fuel, epoch timeout, Wasmtime memory/table/instance
limits, dispatch, Text, Tree, and AST macro quotas, StateStore configuration,
and the optional syntax Catalog.

## Source Layout

| Path | Responsibility |
| --- | --- |
| `../skript-addon-sdk/wit/` | Component Model package, world, records, variants, and host imports |
| `src/bindings.rs` | Wasmtime bindings generated from WIT |
| `src/host.rs` | component lifecycle, subscriptions, dispatch, limits, and dynamic syntax bridge |
| `src/host/document.rs` | atomic single-document pipeline, cancellation, and canonical AST result |
| `src/host/ast_tree.rs` | projection from native recovery syntax into the data-only AST |
| `src/host/ast_macro.rs` | AST subscription dispatch, validation, hygiene, provenance, and replacement |
| `src/state/mod.rs` | namespace registry and in-memory transactional StateStore |
| `src/state/persistent.rs` | `redb` persistent-project backend |
| `tests/contract.rs` | host and guest binding contract |
| `tests/host.rs` | CoreLibrary lifecycle and Wasmtime behavior |
| `tests/state.rs` | scopes, permissions, conflicts, quotas, and persistence |
| `tests/dynamic_syntax.rs` | real WASM dynamic registration against an SSG fixture |
| `tests/text_macro.rs` | ordered real-WASM expansion, diagnostic mapping, rollback, quotas, and traps |
| `tests/tree_macro.rs` | real-WASM node/body edits, recursive provenance, cycles, rollback, quotas, and traps |
| `tests/ast_macro.rs` | real-WASM 0/1/N replacement, hygiene, provenance, rollback, cycles, and quotas |
| `tests/document.rs` | end-to-end modern/legacy parsing, Tree-generated syntax and diagnostics, recovery, cancellation, and stale revisions |
| `tests/pattern_match.rs` | real-WASM element override and selected-candidate StateStore rollback |
| `tests/structure.rs` | real CoreLibrary Structure lifecycle, Event capture, EntryValidator, and unknown addon entries |

## Testing

Build embedded components before integration tests:

```sh
cargo run -p xtask --locked -- build-core-library
cargo run -p xtask --locked -- build-test-components
cargo test -p parser-wasm --locked
```

The complete workspace check also verifies that host-only dependencies are not
accidentally required by guest components.

### Header-local Structure Enter reuse

ABI 24 / WIT 0.42 adds `incremental-header-handlers` and the independent optional
`parser.incremental-structure-header` v1 promise. It does not widen the existing
local-syntax v1 contract. Listed registered handlers promise header-line-local,
position-independent (or provider-defined header-relative) opaque metadata and
context values; current context, immutable Catalog/runtime, ordered handler and
dynamic bindings, component availability, and observed State reads remain inputs.
The host normalizes only typed node/context IDs, exact header ranges and immutable
source echoes. Typed Function declarations are rebound to the current source and
registered in the current native registry, including duplicate validation. No old
AST, state delta, receipt or function registration is transplanted.

V1 deliberately misses on State mutation attempts, diagnostics, AdditionalParse,
attachments/parsed captures, expansion or nonexact/cross-line mapping, and section
stack context. Cache publication still requires a committed fault-free parse.
Core currently opts in its Function header owner; command registration writes
Parse state and therefore misses by the shared runtime rule. Native matching and
current Structure payload construction still run; header hit counts and observed
header preparation latency must be reported separately. Guest components built
against ABI 23 / WIT 0.41 must be rebuilt.

### Document outline metadata

Accepted Structure/Section providers may emit owned metadata with key
`skript.semantic.document-symbol` and this JSON schema:

```json
{"version":1,"name":"greet","kind":12,"detail":"function greet()","selection":{"start":9,"end":14}}
```

`kind` is a standard LSP SymbolKind (1–26). Selection offsets are nonempty,
header-relative UTF-8 byte offsets, not UTF-16 columns. The native parser supplies
the full RawTree extent and parentage. Consumers must validate the exact current
metadata entry's host-stamped accepted owner, sealed source/forest identity,
exact SourceMap projection, range containment and AST/RawTree
ancestry. Conflicting records, unknown versions, generated or mixed origins and
unadopted candidates make no outline claim. Providers must withhold the record
when header semantics are unresolved. Missing metadata is supported and yields
no symbol; there is no source-text fallback or WIT/ABI change.

Core emits Function name selections, Command/Event header selections and
Namespace headers for its other supported structures. Ordinary executable
sections and entry values do not become declarations just because they indent.
The LSP returns hierarchical DocumentSymbol results when the client supports
them, otherwise flat SymbolInformation, with legacy SymbolKind fallback.

Outline records use the existing data-only `metadata_owner` witness. A child
expression from another provider therefore does not erase an unchanged authored
declaration. This grants no type, effect or runtime guarantee; semantic consumers
retain their stronger provider proofs. Post-seal AST/source changes and unadopted
owners remain rejected. A macro-generated or mixed-origin extent still needs
valid original geometry; display ownership never authorizes source edits. The
initial-analysis wait is unchanged.

### Retained code edits and editor geometry

WIT 0.44.0 / ABI 26.0 adds the generic EditCode Tree operation. It keeps the current native node kind, children and syntax context, preserving untouched source slices and recording replacement provenance. Offsets address byte-identical decoded code; anchors, empty/overlapping ranges, line breaks and ambiguous decoded/physical offsets are rejected. No-op edits produce no expansion. Later providers observe the edited snapshot; the current provider is not restarted. ReplaceNode retains its generated-source context and re-entry behavior.

Outline ranges use native original extents bound to the full original document, with an exact authenticated header/selection and unique current owner. An expanded body does not make an unchanged header disappear. These display extents do not authorize source edits or prove body type facts.

### Semantic receipt scope for private State

Accepted writes to an owning component's Private Invocation/Parse namespace keep
their host receipt, issuer and State dependencies. Their direct reach is local;
they do not by themselves add a document-global semantic writer. Private owners
are resolved from the actual host caller, and private namespaces cannot grant
other components access. Shared or longer-lived writes, unknown ownership, and
successful writes mixed with a caught State API error remain conservative global
dependencies. Context, extra parsing and dynamic registration effects retain
their existing global treatment.

A host-validated Observe hook cannot replace the payload or change parser control.
When its only writes are the proven private Invocation/Parse writes above, its
receipt and State dependencies remain recorded, but the hook does not become a
semantic modifier of the current payload. This preserves independent Core header
and binding facts without certifying any observer-provided facts. Actual modifying
hooks, even from the same component, remain semantic writers. Unknown/unattached
reach recovers all receipt participants through the closed host ancestry, including
past private observers; it never grants adoption or reuse authority.

Local State reach is not a purity, type or incremental-reuse certificate. Actual
node transformations and ancestor/subtree writers, unattached retained receipts,
the unique semantic issuer check and native source/revision validation all remain
in force. Editing proposal ownership cannot grant semantic type authority. This
host-side distinction uses the WIT 0.49 / ABI 31 StateStore contract (its layout is unchanged from 0.47 / 29);
addons require no new declaration or opt-in.

Successful Structure Exit returns validated metadata to the final candidate. The
Rust `StructureExitDecision::Accept` carries metadata; unchanged environments
preserve the incoming map. Rejection and cancellation do not adopt it. This
keeps accepted Exit receipts attached without relaxing truly unattached writers.

## Sealed value facts

`parser.semantic-value-facts` v1 composes selected parent facts from current
native-sealed expression inputs. It preserves the advertised expression type,
separates value/absence/storage guarantees from evaluation effects, and leaves
whole-node issuer checks unchanged. It uses the ABI 31 metadata layout (unchanged from ABI 29);
a producer requiring it is rejected by an older host. See the
[value-fact contract](../docs/wasm-value-facts.md) for schemas, bounds and limits.


The independent optional capability `parser.semantic-entry-facts` v1 binds
selected Structure entry metadata to its accepted current header. Later body
writers do not retroactively erase these facts; foreign header/ancestor/global
effects still deny them. It grants no whole-body issuer or purity certificate.
See [accepted header entry facts](../docs/wasm-value-facts.md#accepted-header-entry-facts)
for the producer promise, exact-source/receipt checks, bounds and cache limits.

## Project header declarations (opt-in v1)

`parser.document-declarations` v1 runs a bounded, read-only native RawTree view
before the document registry freezes. It requires project-stable-semantics v2,
ParseStage/Document/Transform, an empty selector and an explicit required v1
capability. Header discovery allows diagnostics, private Parse state and dynamic
registrations; it cannot replace source, change context, request nested parsing
or return terminal Handled. An ordinary provider receives one invocation-owned
`native.tree-view.v1` option. Missing or old providers do not gain new authority.

Required `parser.project-declarations` v1 extends only that carrier. WIT 0.49 /
ABI31 layouts remain unchanged; an older host rejects the new requirement. The
native coordinator supplies `DocumentParserConfig.declarations` with the actual
source set, monotone batch epoch and prior immutable `DeclarationExports`. Call
`synchronize_declaration_sources` before lending cached project results, and
revalidate them with `declaration_exports_are_current`. A default config has a
document-only domain with unknown external membership. `DeclarationInputs::for_document(uri)`
retains a truthful current-file editing URI without granting project membership;
the native request still supplies the document identity and actual source bytes.
Single-file and multi-file project results both require current, complete header
collection and successful import materialization; otherwise the frontend falls
back to document-only analysis.

An opted-in hook also receives `native.project-declarations.v1`, an exact JSON
object containing `version:1`, `project`, `complete` and `declarations`. Each
descriptor has a fresh opaque decimal `reference`, the complete native dynamic
`definition`, and `origin` (`uri`, `namespace`, `key`). Imports are bounded and
source/provider-owned; a reference alone grants no access outside this hook.

A dynamic registration publishes one of these metadata drafts:

- `parser.project-export.v1`: version, original tree reference, decimal root ID,
  namespace, exact key, visibility (`document` or `project`) and callable flag.
  The host supplies source identity and original header position. Export-only
  headers remain available for other files without entering local ranking.
- `parser.project-import.v1`: version and fresh decimal reference. The full
  supplied signature must match the native descriptor, including its canonical
  source-qualified local ID. An import is never re-exported. Foreign ASTs,
  getters, scopes and receipts are not imported.

These drafts are accepted only from the current dedicated declaration invocation
and tree lease. Owner fields cannot name another component. V1 export ordering
may reference current static catalog entries, not foreign dynamic lifetimes.
Headers are deterministic functions of their own source, catalog and prepared
immutable addon inputs; incoming imports resolve uses rather than silently
changing exported header semantics.

An additional `parser.project-conflicts` v1 opt-in receives a separate
`native.project-conflicts.v1` sidecar, preserving the declarations-v1 shape.
An own export may supply `projectConflictKey`; the host retains same-provider
namespace/key occupancy from private and noncallable headers without callable
patterns, bodies, values or import tokens. Public imports and private conflict
records share 256 items and 64 KiB of encoded options. Overflow withdraws both
complete lists; it never certifies truncated absence. Current source/provider/
membership/lifetime fences and body invalidation include the keys. See
[conflict-only keys](docs/project-conflicts.md) for the owner-bound contract.

Completeness is an unchanged Parser echo with one trailing
`parser.project-completeness.v1` option (`{"version":1,"complete":true|false}`).
Only ContinueProcessing can report it. The host charges the full output before
consuming the status, validates every actual sent field, and stages the report
in the same registration transaction. Other replacements remain forbidden.
Missing, skipped, failed or rejected hooks do not establish an empty namespace;
all expected opted-in hooks must report complete.

Bounds are 512 sources per view, 64 KiB encoded import option, 256 KiB staged
prototype data, 1,024 staged allocations and the existing 256 dynamic items per
component/document. Overflow withdraws imports without truncation. The normal
20M per-call fuel and other host limits remain enforced. `complete()` describes
own header collection; `imports_complete()` separately reports whether foreign
inputs were materialized. `import_bytes()` is a nonsemantic resource observation.
Only settled complete inputs may publish a project result/body cache.

Any changed/partial source view or source release revokes old consumer input
fences. Same-stamp recreation cannot revive them; identical reparses within one
batch converge without per-attempt tokens in semantic fingerprints. This first
coordinator recollects headers after a whole project-view change. Body cache
worlds retain actual candidate/override order and signatures, canonicalize
absolute registration counters, and bind incoming prototype source lifetimes.
Providers still need their separate incremental-body contract; declarations alone
do not grant replayability or purity.

`DocumentParseResult.declaration_locations` exposes only current-result native
editing locations. It validates the consumer revision, provider/source lifetimes
and original header identity; frontends must additionally match the original
document URI/digest/identity and an Exact source projection. These locations and
public return bounds are not runtime-class, presence, callback, storage or type
proof certificates. Close returns an open document to saved disk state, rather
than simulating Skript unload.


See [direct entry scope plans v1](docs/structure-entry-plans.md) for the optional
`parser.structure-entry-plans` capability, ownership, lifetime and bounded context contract.
