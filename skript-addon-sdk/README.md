# Skript addon SDK

A guest depends directly on this crate. The SDK contains the parser WIT package,
its guest bindings and the ABI negotiation shared with the host. No native engine
or checkout is required. The Cargo version, WIT version and runtime ABI are
independent. Build with the default features for WebAssembly.

Create a standalone crate with this manifest, placing the extracted SDK next to it:

```toml
[package]
name = "guest-example"
version = "0.1.0"
edition = "2024"
publish = false

[workspace]

[lib]
crate-type = ["cdylib"]

[dependencies]
sdk = { package = "skript-addon-sdk", path = "../sdk" }

[profile.release]
codegen-units = 1
lto = "thin"
opt-level = "s"
panic = "abort"
strip = "debuginfo"
```

In `src/lib.rs`:

```rust,ignore
struct Example;

impl sdk::Addon for Example {
    const ID: &'static str = "example.external";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    fn capabilities() -> Vec<sdk::CapabilityRequirement> {
        vec![sdk::CapabilityRequirement::required(sdk::CAPABILITY_EFFECT_PARSER, 1)]
    }
}

sdk::export!(Example);
```

With the ordinary dependency name, use `skript-addon-sdk = { path = "../sdk" }`
and replace `sdk::` with `skript_addon_sdk::`. Override `initialize` to inspect
the host profile or decline the host. An optional requirement does not make
a missing capability available. This example declares no subscriptions.
Only request host features that your addon consumes. Some capabilities
also opt into callbacks. For example, declaring `parser.source-preparation`
even as optional requires a working `prepare-source-step` implementation.
Use the full bindings for those callbacks.
Full implementations such as CoreLibrary can implement the traits in
`bindings::exports` directly and use the same export macro.

Use a matching native `xtask` executable (built separately with
`cargo build --locked -p xtask`) on your PATH. From the guest directory:

```sh
rustup target add wasm32-unknown-unknown
cargo generate-lockfile
cargo build --locked --target wasm32-unknown-unknown --release
xtask componentize target/wasm32-unknown-unknown/release/guest_example.wasm guest.wasm
xtask check-component guest.wasm
```

Only use the component after a successful command. Component validation checks
the WIT world. The parser host checks the manifest, ABI and capabilities and
calls the initializer when it loads the component.

## Binding a registered syntax

WIT 0.52.0 carries indexed input captures and pattern pairs. Use matching host and
guest builds (runtime ABI 34.0). Rebuild older components with this SDK.

In the example above, implement `Addon::register` to opt in to a static
effect. The callback receives a normal WIT hook invocation. Its signature is
`fn(wit::HookInvocation) -> Result<wit::HookOutput, wit::AddonError>`.
The capability must be declared by the addon.

```rust,ignore
fn register(bindings: &mut sdk::Bindings) {
    use sdk::wit::{RegisteredSyntaxHandlerTarget::ClassSuffix, SyntaxKind};
    let change = sdk::syntax_handler("change", SyntaxKind::Effect, ClassSuffix(".EffChange".into()));
    bindings.bind(change, check_change);
    bindings.provider("change", "Skript", None);
}
```

For expressions use `SyntaxKind::Expression` with `CAPABILITY_EXPRESSION_PARSER`.
Declare each key once. A repeated key loses all its callbacks. The host checks
the captured provider and optional exact version, kind, targets and pattern
constraints. Targets are alternatives. A class suffix must identify at most
one definition but may select several registrations of that definition.
Use the full guest bindings for dynamic syntax and aggregate subscriptions.

Each key is independent by default. Use `bindings.together(&["change", "random"])`
to enable both or neither. Groups may overlap. Use `bindings.require("change")`
to reject the entire addon if that key is absent after group resolution.
The initialization profile lists only active bindings. The host publishes
subscriptions only after successful initialization. Inspect the host's
`registration_report` for selected IDs and exclusion reasons.

## Reading parsed children

An author gives each slot a role in registration order. For example, one
effect has `["changer", "changed"]` for add and `["changed", "changer"]` for
increase. The declaration names the provider, class, syntax kind and action.
Copy the accepted pattern spellings from the registration into each mapping's
`sources` list. This check also applies on regeneration. Review order and
modifiers before approving new spellings.
The generator reads the actual patterns and type modifiers from each supplied
SSG snapshot. It does not infer roles from Java fields.

With the standalone xtask executable on PATH, run
`xtask generate-inputs change.json src/change.rs SNAPSHOT_A SNAPSHOT_B`.
The declaration in `core-library/src/effects/change.json` is an example.
A guest needs the declaration and snapshots at generation time and only the
SDK as a direct dependency at build time. The generated code expects an
`input_sdk` alias. The following excerpts belong in a guest with the effect
parser capability.

```rust,ignore
use skript_addon_sdk as input_sdk;
include!("change.rs");

// In Addon::register
bindings.bind(Change::handler("change"), handle);

// In the callback, given a borrowed EffectCandidate
let change = Change::read(candidate)?;
let destination = change.changed.parsed;
let original_position = &destination.span;
let delta = change.changer.map(|value| value.parsed);
```

See `xtask/tests/fixtures/named.rs` for a complete callback, including the
decision on incomplete input. Regenerate after changing the declaration or
snapshots. A mapping can require an exact snapshot and runtime provider version with
`version`. The compiled pattern must have one meaning across versions.
At initialization use `bindings.provider` for a runtime version constraint.
The host checks the syntax kind, provider, full class, unambiguous definition
and the pair of pattern index and source. IDs in the generated schema record
provenance. Runtime registration IDs come from the loaded catalog.

* Use `expression` to require a parsed child and `value` to inspect whether a
  typed slot is explicit, default, omitted or null. An optional role such as
  `expression?` is absent when the mapping omits that role entirely.
* Use `regex` for raw text, the mapped span and an optional parsed result.
  A declared parser on an expression's regex runs before its parent. Public
  parsers require the additional parse capability, unique unowned options
  and a single successful root on success. Use explicit requests for forests.
  An optional failed result
  carries its diagnostics. Required failures reject that candidate. A failure
  of the provider itself is a fault.
* The SDK borrows the current payload without making parser requests.
  Check the status on the parsed child. Its summary reports actual types and
  multiplicity when known. The slot records what the registration requested.
  The source and parsed values expire with the callback. For a range only
  known after inspecting the text, issue a parse request with the exact
  mapped subrange and inspect the result on re-entry (see the probe fixture).
