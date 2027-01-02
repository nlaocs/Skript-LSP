"""Build independent consumers of a packaged SDK with a standalone encoder."""

import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile

TARGET = "wasm32-unknown-unknown"
MANIFEST = """[package]
name = "guest-example"
version = "0.1.0"
edition = "2024"
publish = false

[workspace]

[lib]
crate-type = ["cdylib"]

[dependencies]
{dependency}

[profile.release]
codegen-units = 1
lto = "thin"
opt-level = "s"
panic = "abort"
strip = "debuginfo"
"""

GUEST = """struct Example;

impl sdk::Addon for Example {
    const ID: &'static str = "example.external";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    fn capabilities() -> Vec<sdk::CapabilityRequirement> {
        vec![sdk::CapabilityRequirement::required("parser.effect", 1)]
    }

    fn initialize(profile: &sdk::HostProfile) -> Result<(), String> {
        if !profile.capabilities.iter().any(|c| c.id == "parser.effect" && c.version == 1) {
            return Err("expected effect version one".into());
        }
        Ok(())
    }
}

sdk::export!(Example);
"""


def run(cwd, *args, reject=None):
    result = subprocess.run(args, cwd=cwd, capture_output=True, encoding="utf-8")
    if reject:
        if result.returncode == 0 or reject not in result.stderr:
            raise RuntimeError(f"expected {reject!r}, got {result.stderr}")
        print(result.stderr.strip())
    elif result.returncode:
        raise RuntimeError(f"{args}: {result.stderr}")
    return result.stdout


def inventory(folder):
    return {p.relative_to(folder): p.read_bytes() for p in folder.rglob("*.wit")}


def unpack(archive, folder, expected):
    with tarfile.open(archive) as crate:
        crate.extractall(folder, filter="data")
    sdk, = folder.iterdir()
    sdk = sdk.rename(folder / "sdk")
    actual = inventory(sdk / "wit")
    assert expected and actual == expected
    assert set(inventory(sdk)) == {Path("wit") / p for p in expected}
    print("verified WIT files", len(actual))
    return sdk


def project(folder, dependency):
    guest = folder / "guest"
    (guest / "src").mkdir(parents=True)
    (guest / "Cargo.toml").write_text(MANIFEST.format(dependency=dependency), encoding="utf-8")
    (guest / "src/lib.rs").touch()
    run(guest, "cargo", "generate-lockfile")
    assert (guest / "Cargo.lock").is_file()
    assert not (guest / "target").exists()
    return guest


def check_dependencies(guest, sdk, name):
    tree = run(guest, "cargo", "tree", "--locked", "--target", TARGET, "-e", "normal,build")
    (guest / "tree.txt").write_text(tree, encoding="utf-8")
    meta = json.loads(run(guest, "cargo", "metadata", "--locked", "--format-version=1",
                          "--filter-platform", TARGET))
    assert Path(meta["workspace_root"]) == guest
    assert Path(meta["target_directory"]) == guest / "target"
    packages = {p["id"]: p for p in meta["packages"]}
    root = packages[meta["resolve"]["root"]]
    dep, = root["dependencies"]
    assert dep["kind"] is None and dep["name"] == "skript-addon-sdk"
    assert (dep["rename"] or dep["name"]) == name
    assert Path(dep["path"]) == sdk
    forbidden = {"parser-wasm", "wasmtime", "skript-lsp", "skript-repl",
                 "skript-analysis", "bundled-core", "core-library", "ssg", "xtask"}
    assert not forbidden.intersection(p["name"] for p in packages.values())
    local = {Path(p["manifest_path"]).parent for p in packages.values() if not p["source"]}
    assert local == {guest, sdk}
    print(name, "resolved only local guest and SDK,", len(packages), "packages")


def build(guest, source, tool, output, reject=None):
    (guest / "src/lib.rs").write_text(source, encoding="utf-8")
    run(guest, "cargo", "build", "--locked", "--target", TARGET, "--release")
    module = guest / "target" / TARGET / "release/guest_example.wasm"
    assert not output.exists()
    run(guest, tool, "componentize", module, output, reject=reject)
    if reject:
        assert not output.exists()
        return
    run(guest, tool, "check-component", output)
    print(output.name, hashlib.sha256(output.read_bytes()).hexdigest())


def variants(guest, sdk, tool, out):
    requirement = 'required("parser.effect", 1)'
    for name, replacement in [
        ("missing", 'required("example.absent", 1)'),
        ("newer", 'required("parser.effect", 2)'),
        ("optional", 'optional("parser.effect", 2)'),
    ]:
        build(guest, GUEST.replace(requirement, replacement), tool, out / f"{name}.wasm")
    declined = GUEST.replace("Ok(())", 'Err("fixture declined host".into())')
    build(guest, declined, tool, out / "declined.wasm")

    # Only the isolated test copy advertises an incompatible runtime ABI.
    contract = sdk / "src/contract.rs"
    saved = contract.read_bytes()
    version = b"AbiVersion::new(34, 0)"
    assert saved.count(version) == 1
    try:
        contract.write_bytes(saved.replace(version, b"AbiVersion::new(35, 0)"))
        build(guest, GUEST, tool, out / "abi.wasm")
    finally:
        contract.write_bytes(saved)


def named_guest(guest, tool, out, renamed):
    # Invoke a standalone generator. Only the declaration, snapshots and tool
    # are needed to produce the Rust source, not the Core crate or its WIT.
    root = Path(__file__).resolve().parents[2]
    inputs = root / "parser-wasm/tests/data/type-parser-versions"
    declaration = shutil.copy2(root / "core-library/src/effects/change.json", guest)
    generated = guest / "src/change.rs"
    run(guest, tool, "generate-inputs", declaration, generated,
        inputs / "skript-2.15.4", inputs / "skript-2.6.4-mc-1.12.2")
    assert generated.read_text(encoding="utf-8") == (
        root / "core-library/src/effects/change.rs").read_text(encoding="utf-8")
    source = (Path(__file__).parent / "fixtures/named.rs").read_text(encoding="utf-8")
    if not renamed:
        source = "use skript_addon_sdk as sdk;\n" + source
    build(guest, source, tool, out / ("named-alias.wasm" if renamed else "named.wasm"))


def registered_guests(guest, tool, out):
    fixtures = Path(__file__).parent / "fixtures"
    shutil.copy2(fixtures / "diagnostics.rs", guest / "src")
    def enable(source, name):
        flag = f"const {name}: bool = "
        assert source.count(flag + "false") == 1
        return source.replace(flag + "false", flag + "true")

    selection = (fixtures / "selection.rs").read_text(encoding="utf-8")
    build(guest, selection, tool, out / "selection.wasm")
    build(guest, enable(selection, "PROVIDER"), tool, out / "flags.wasm")
    for name in ("probe", "word", "deadline"):
        source = (fixtures / f"{name}.rs").read_text(encoding="utf-8")
        if name == "deadline":
            build(guest, source, tool, out / "fault.wasm")
            flag = "const MISS_DEADLINE: bool = "
            assert source.count(flag + "true") == 1
            healthy = source.replace(flag + "true", flag + "false")
            build(guest, healthy, tool, out / "healthy.wasm")
            build(guest, enable(healthy, "CHECK_OPERAND"), tool, out / "query.wasm")
        else:
            build(guest, source, tool, out / f"{name}.wasm")
            if name == "word":
                build(guest, enable(source, "RESTART_SAFE"), tool, out / "word-restart.wasm")
    snapshot = Path(__file__).resolve().parents[2] / "parser-wasm/tests/data/type-parser-versions/skript-2.15.4"
    run(guest, tool, "generate-probe-inputs", snapshot, guest / "src")
    template = (fixtures / "route.rs").read_text(encoding="utf-8")
    variant = 'const ROUTE: &str = "inputs";'
    assert template.count(variant) == 1
    for route in ("suffix", "inputs", "short", "warning", "both"):
        source = template.replace(variant, f'const ROUTE: &str = "{route}";')
        build(guest, source, tool, out / f"route-{route}.wasm")
    template = (Path(__file__).parent / "fixtures/syntax.rs").read_text(encoding="utf-8")
    variant = 'const VARIANT: &str = "change";'
    assert template.count(variant) == 1
    for name in ("change", "witness", "refuse", "trap", "pair", "required",
                 "all", "overlap", "duplicate", "conflict"):
        source = template.replace(variant, f'const VARIANT: &str = "{name}";')
        build(guest, source, tool, out / f"{name}.wasm")
    (guest / "src/lib.rs").write_text(GUEST, encoding="utf-8")


def incompatible_worlds(folder, sdk, tool, out):
    # A low-level fixture deliberately uses different WIT. The encoder is fixed.
    guest = project(folder, 'wit-bindgen = "=0.59.0"')
    wit = shutil.copytree(sdk / "wit", guest / "wit")
    source = 'wit_bindgen::generate!({ world: "parser-addon", stubs, generate_unused_types: true });\n'
    addon = wit / "addon.wit"
    saved = addon.read_bytes()
    assert saved.count(b"profile: host-profile") == 1
    addon.write_bytes(saved.replace(b"profile: host-profile", b"profile: string"))
    build(guest, source, tool, out / "wrong-type.wasm", "function parameter `profile`")
    addon.write_bytes(saved)
    world = wit / "world.wit"
    world.write_bytes(world.read_bytes().replace(
        b"import addon-data;", b"import addon-data;\n    import extra-service;"
    ) + b"\ninterface extra-service { ping: func(); }\n")
    source += """#[unsafe(no_mangle)]
pub extern "C" fn require_ping() {
    nlaocs::skript_parser_addon::extra_service::ping();
}
"""
    build(guest, source, tool, out / "extra-import.wasm", "extra-service")


def main(archive, executable, out):
    assert not out.exists(), "use a fresh directory outside the workspace"
    out.mkdir(parents=True)
    tool = shutil.copy2(executable, out)
    expected = inventory(Path(__file__).resolve().parents[2] / "skript-addon-sdk/wit")
    for key in list(os.environ):
        if key in {"CARGO_TARGET_DIR", "CARGO_BUILD_TARGET_DIR", "CARGO_BUILD_BUILD_DIR",
                   "RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS", "CARGO_BUILD_TARGET"}:
            del os.environ[key]
    os.environ.update(RUSTC_WRAPPER="", RUSTC_WORKSPACE_WRAPPER="")
    for name, dependency in [
        ("normal", 'skript-addon-sdk = { path = "../sdk" }'),
        ("renamed", 'sdk = { package = "skript-addon-sdk", path = "../sdk" }'),
    ]:
        folder = out / name
        sdk = unpack(archive, folder, expected)
        guest = project(folder, dependency)
        source = GUEST if name == "renamed" else GUEST.replace("sdk::", "skript_addon_sdk::")
        build(guest, source, tool, out / f"{name}.wasm")
        named_guest(guest, tool, out, name == "renamed")
        check_dependencies(guest, sdk, "sdk" if name == "renamed" else "skript-addon-sdk")
        if name == "renamed":
            variants(guest, sdk, tool, out)
            registered_guests(guest, tool, out)
    incompatible_worlds(out / "incompatible", sdk, tool, out)


if __name__ == "__main__":
    main(*(Path(arg).resolve() for arg in sys.argv[1:]))
