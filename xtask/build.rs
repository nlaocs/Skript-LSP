use std::{env, fs, path::PathBuf};

fn main() {
    // Embed the resolved package so the CLI needs neither a checkout nor a
    // separately installed WIT directory. Watch additions and removals too.
    const WIT: &str = "../skript-addon-sdk/wit";
    println!("cargo::rerun-if-changed={WIT}");
    let mut resolve = wit_parser::Resolve::default();
    let (package, _) = resolve.push_dir(WIT).expect("resolve parser addon WIT");
    let bytes = wit_component::encode(&resolve, package).expect("encode parser addon WIT");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::write(out.join("parser-addon.wasm"), bytes).unwrap();
}
