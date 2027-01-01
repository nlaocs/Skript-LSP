# xtask

[日本語](README.ja.md)

`xtask` contains repository build operations that are easier to express in
Rust than in platform-specific shell scripts. It is a developer and CI utility,
not a runtime dependency of the LSP.

## Commands

### build-core-library

```sh
cargo run -p xtask --locked -- build-core-library
```

Builds the mandatory [`core-library`](../core-library/) guest and writes:

```text
artifacts/core-library.wasm
artifacts/core-library.sha256
```

Both the LSP and REPL embed the component through `bundled-core`. It checks
the component and local build inputs against the generated hashes. Rerun the
command above after changing those inputs or interrupting a build.

### build-test-components

```sh
cargo run -p xtask --locked -- build-test-components
```

Builds test-only guest components, currently:

```text
artifacts/catalog-data-addon.wasm
artifacts/dynamic-syntax-addon.wasm
artifacts/effect-addon.wasm
artifacts/expression-data-addon-a.wasm
artifacts/expression-data-addon-b.wasm
artifacts/matching-addon.wasm
artifacts/function-addon.wasm
artifacts/type-parser-addon.wasm
artifacts/text-macro-addon.wasm
artifacts/tree-macro-addon.wasm
artifacts/ast-macro-addon.wasm
```

Parser host integration tests embed these artifacts.

## Component Build Pipeline

Both commands use the same `ComponentSpec` pipeline:

1. run Cargo for `wasm32-unknown-unknown`
2. use the optimized `core-library` workspace profile
3. respect `CARGO_TARGET_DIR`: use `core-library-component` for CoreLibrary and
   `test-components` for the group of nine test packages; build the two
   expression-data variants sequentially in the shared
   `expression-data-addon-component` directory
4. read the raw core Wasm module
5. use `wit-component::ComponentEncoder` to embed component metadata
6. validate the encoded Component
7. check the exact export set and component types against the embedded parser-addon world
8. replace the artifact atomically from a temporary file in the same directory

CoreLibrary generation invalidates the previous hashes before compilation.
After successful encoding it publishes the new hashes first. The component
is usable only when both hashes match the current files.

The expected exports are:

- `addon`
- `semantic-transfer`
- `hooks`
- `text-macro`
- `tree-macro`
- `ast-macro`

Build failure, missing metadata, an invalid component, or a different export
set fails the task before an artifact is published.

## Prerequisites

Install the guest target once:

```sh
rustup target add wasm32-unknown-unknown
```

Generated artifacts are intentionally ignored by Git. CI rebuilds them before
running workspace tests.

The Catalog Data fixture is built as `artifacts/catalog-data-addon.wasm` and
calls the complete SSG source/query import from inside the guest component.

## Adding a Test Component

When another real guest fixture is needed:

1. add its crate to the workspace
2. depend on [skript-addon-sdk](../skript-addon-sdk/)
3. use its guest bindings and export macro
4. add a `ComponentSpec` with package, module, artifact, and display names
5. include it in the appropriate build command
6. add integration coverage that embeds the artifact
7. keep the CI build step before `cargo test`

Do not bypass `component::validate`. Native guest tests alone cannot prove that
the produced file is a valid Component with the expected world exports.

## Testing

```sh
cargo test -p xtask --locked
cargo run -p xtask --locked -- build-core-library
cargo run -p xtask --locked -- build-test-components
```

The build commands themselves are the important integration checks. The full
workspace test verifies that every consumer can embed and instantiate their
outputs.

## Reuse build artifacts

Use one existing `CARGO_TARGET_DIR` for each platform and toolchain environment.
Reuse that directory across revisions and working directories; do not create a new
target directory for each validation run. Keep the component subdirectories that
`xtask` derives from that target. Respect Cargo file locks and any environment
build guard, and do not remove artifacts used by a running server. Keep the
currently installed executable and a verified rollback copy before replacing it.

## External guests

Build the native tool once and copy the executable to the author's machine.
It embeds the resolved [SDK WIT](../skript-addon-sdk/wit/). See the
[standalone example](../skript-addon-sdk/) for the project and release settings.

```sh
xtask componentize input.wasm output.wasm
xtask check-component output.wasm
```

The first command wraps a raw module and replaces the destination after
validation. The second checks an existing component. Unused imports can be
omitted. An unknown required import or a changed function signature fails.

To test the packaged SDK, use Python 3.12+ and an unused directory outside
this checkout. The script creates fresh normal and renamed Cargo projects,
checks dependency resolution, and builds incompatible fixtures separately.
Use the same directory for the host test. Adjust the executable suffix and
target paths for your platform and Cargo configuration.

```sh
cargo run --locked -p xtask -- build-core-library
cargo package --locked -p skript-addon-sdk
export SKRIPT_GUEST_DIR="$(mktemp -d)/guests"
python3 xtask/tests/external.py target/package/skript-addon-sdk-0.1.0.crate target/debug/xtask "$SKRIPT_GUEST_DIR"
cargo test --locked -p bundled-core --test external_addon -- --ignored --nocapture
cargo run --locked -p xtask -- build-test-components
cargo test --locked -p parser-wasm --lib registration_host:: -- --ignored --nocapture --test-threads=1
cargo test --locked -p parser-wasm --lib registration_matrix:: -- --nocapture
```

The script also builds [static syntax handlers](tests/fixtures/syntax.rs). The host
tests check actual callbacks and completion routes during catalog replacement,
initialization failure and retry. They require WIT 0.52.0 and ABI 34.0.

The [named input example](tests/fixtures/named.rs) is compiled against both
dependency names. To reproduce the generated Core source, use:

```sh
base=parser-wasm/tests/data/type-parser-versions
cargo run --locked -p xtask -- generate-inputs core-library/src/effects/change.json core-library/src/effects/change.rs "$base/skript-2.15.4" "$base/skript-2.6.4-mc-1.12.2"
cargo test --locked -p parser-wasm --lib -- probe_routes:: regex_inputs:: a_changed_shape --ignored --nocapture --test-threads=1
```

Keep `SKRIPT_GUEST_DIR` set to the directory built by `external.py`.
The script runs `generate-probe-inputs` against the bundled test snapshot
and builds separate provider and parent components. The tests compare
suffix and generated registrations, check that mismatched patterns stay
inactive, and compare diagnostics read by the parent on both parse paths.

For the full document comparison, also set `SKRIPT_CHANGE_CURRENT` and
`SKRIPT_CHANGE_LEGACY` to standard schema 7 snapshots of Skript 2.15.4 and
2.6.4, respectively. Run
`cargo test --locked -p parser-wasm --lib change_inputs:: -- --include-ignored --nocapture --test-threads=1`.
See the [SDK guide](../skript-addon-sdk/README.md#reading-parsed-children)
for field kinds and the distinction between fixed and conditional requests.
