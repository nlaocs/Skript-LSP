//! From the workspace root, after `cargo run -p xtask --locked -- build-core-library`:
//! ```text
//! cargo run --locked -p skript-analysis --example document -- artifacts/core-library.wasm parser-wasm/tests/data/type-parser-versions/skript-2.15.4-storage-domain
//! ```
//! Append one WASM path and optionally a pin path and data path to load an addon.
//! Pass source files and original UTF-8 cursor offsets with `--input FILE BYTE` twice.
use skript_analysis::{Session, read_pin};
use std::{env, error::Error, fs, path::PathBuf};

fn main() -> Result<(), String> {
    // Leave room for nested parser calls on platforms with a small main stack.
    std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(|| run().map_err(|e| e.to_string()))
        .map_err(|e| e.to_string())?
        .join()
        .map_err(|_| "analysis worker panicked".to_owned())?
}
fn run() -> Result<(), Box<dyn Error>> {
    let mut args = env::args_os().skip(1);
    let core = fs::read(args.next().ok_or("missing Core path")?)?;
    let snapshot = ssg::load_for_parsing(PathBuf::from(args.next().ok_or("missing snapshot")?))?;
    let mut paths = Vec::new();
    let mut inputs = Vec::new();
    while let Some(arg) = args.next() {
        if arg == "--input" {
            let input = fs::read_to_string(args.next().ok_or("missing source file")?)?;
            let offset = args
                .next()
                .ok_or("missing byte offset")?
                .to_str()
                .ok_or("invalid offset")?
                .parse::<usize>()?;
            inputs.push((input, offset));
        } else {
            paths.push(PathBuf::from(arg))
        }
    }
    let guest = paths.first().map(fs::read).transpose()?;
    let guests: Vec<_> = guest.as_deref().into_iter().collect();
    let data = match paths.as_slice() {
        [] | [_] => vec![],
        [_, pin, path] => vec![(read_pin(pin)?, path.clone())],
        _ => return Err("expected an addon followed by an optional pin and data file".into()),
    };
    if inputs.is_empty() {
        for source in [
            "on load:\n    bro",
            "on load:\n    set {_total} to 6\n    send {_to} to console",
        ] {
            inputs.push((
                source.to_owned(),
                source.find("} to console").unwrap_or(source.len()),
            ));
        }
    }
    if inputs.len() != 2 {
        return Err("provide two --input pairs".into());
    }
    let mut session =
        Session::new_with_data("file:///demo/", &core, snapshot, &guests, vec![], data)?;
    let uri = "file:///demo/message.sk";
    for (i, (source, byte)) in inputs.into_iter().enumerate() {
        if i == 0 {
            session.open(uri, 1, source)?
        } else {
            session.update(uri, 2, source)?
        }
        let pending = session.compute(uri)?;
        let analysis = session.publish(pending).ok_or("stale result")?;
        println!("Version {} at byte {byte}", analysis.version());
        for problem in analysis.diagnostics() {
            println!(
                "{:?} {} {:?} {}",
                problem.severity, problem.code, problem.ranges, problem.message
            );
        }
        let choices = analysis
            .suggestions_at(byte, false)
            .ok_or("invalid cursor")?;
        for syntax in choices.syntax {
            println!(
                "syntax {} {} {:?} -> {:?}",
                syntax.label, syntax.identity, syntax.replace, syntax.insert
            )
        }
        for local in choices.locals {
            println!(
                "local {} {:?} -> {:?}",
                local.label, local.replace, local.insert
            )
        }
        for member in choices.members.items {
            println!(
                "proposal {} {:?} -> {:?}",
                member.identity, member.replace, member.insert
            )
        }
    }
    Ok(())
}
