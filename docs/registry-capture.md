# Reading an experimental registry capture

The default snapshot directory remains the input to `ssg::load_for_parsing`. To try generation selection, start SkriptSyntaxGenerator with `-DskriptSyntaxGenerator.captureDirectory=./registry-captures` set before registration, run `skgen` and copy the whole capture root after shutdown, including `.writer` and `CURRENT`. Keep it separate from a default export.

~~~rust
let snapshot = ssg::load_capture("registry-captures")?;
let evidence = snapshot.evidence().unwrap();
println!("direct converters: {}", evidence.converters.state);
println!("unattributed plural rules: {}", evidence.unknown_origins);
println!("last update failed: {}", evidence.update_failed);
~~~

The loader pins one generation under a shared file lock, verifies the selected manifest hash, validates the underlying export and checks its observations before building the catalog. The capture identity covers both the data and the registration histories. The resulting snapshot owns its input. Existing sessions can finish using that snapshot after a later switch.

Pass this snapshot to `skript_analysis::Session::new` or `Session::reconfigure`. The environment retains the original observations in `capture`. Caller reports can weaken the effective acquisition. A failed or partial read cannot establish a negative conversion result. Consult `Catalog::conversion_known()` before treating a missing conversion as evidence of incompatibility. A successful empty observation is conclusive for the direct query only. Older exports with an empty array lack this evidence. Nonempty older tables keep their existing behavior.

## LSP

Use these initialization options with a path relative to the project root or an absolute path.

~~~json
{
  "snapshotPath": "registry-captures",
  "experimentalCapture": true
}
~~~

Check `capabilities.experimental.skriptReloadCapture`. Request `skript/captureStatus` with no parameters for the active snapshot ID, converter state, reason and count, monitoring coverage, number of unknown plural origins, update status and recovery instructions. A missing count and a count of zero have different meanings.

After a new capture, request `skript/reloadCapture` with no parameters. The server verifies the same configured root and initializes a replacement worker synchronously. It keeps the current worker on failure and reports `updateFailed` with the retained ID. On success it cancels old work and recomputes open documents at their existing versions. Wait for the new diagnostics. A locally failed observation can be a valid new generation. If there is no valid selection at startup, initialization fails.

To return to a normal export, restart the server with the default snapshot path and omit the experimental option.

## Verification

Run `cargo test --locked -p ssg --test snapshot` to check selection, digest failures, preserved rows, empty reads and compatibility with earlier exports. Build the matching Core component with `cargo run --locked -p xtask -- build-core-library` before running the analysis and protocol tests.

For a live check, keep a document with a numeric return expression open. Compare the diagnostics with a fresh process on the same generation, first with a complete converter table and then with a failed API read. Restore a complete observation and reload again without editing. Check the returned ID, acquisition state and document version at each step.
