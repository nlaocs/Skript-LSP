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
