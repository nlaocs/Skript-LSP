use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

/// Human-readable command usage shared by `--help` and argument errors.
pub const HELP: &str = r#"Skript REPL

Inspect one Skript Effect or a multiline Skript document without executing it.

USAGE:
    skript-repl.exe [OPTIONS] [EFFECT]

ARGS:
    <EFFECT>                 Effect text to parse. Omit it to start the REPL.

OPTIONS:
    -s, --snapshot <PATH>    SSG schema 3..7 directory, or its Manifest.json
        --addon <PATH>       Load a parser WASM component; may be repeated
        --addon-data <PIN> <DATA>
                             Bind a dataset using a trusted JSON pin (repeatable)
        --event <HEADER>     Parse Effects inside this Event context
        --section <HEADER>   Push a Section context; may be repeated
        --json               Emit structured JSON
        --no-color           Disable ANSI colors
        --repl               Start the REPL explicitly
    -h, --help               Print help
    -V, --version            Print version

ENVIRONMENT:
    SKRIPT_REPL_SNAPSHOT
                             Default snapshot path when --snapshot is absent

REPL COMMANDS:
    :help                    Show REPL commands
    :reload                  Reload the SSG snapshot and parser addons
    :event <HEADER>          Select an Event context (`:` is optional)
    :event off               Clear the Event context
    :events                  List available Event registrations
    :section <HEADER>        Push a Section context (`:` is optional)
    :section pop             Pop the innermost Section context
    :section off|clear       Clear all Section contexts
    :context                 Show the active Event and Section contexts
    :json on | :json off     Toggle JSON output
    :submit                  Parse the current multiline document
    :cancel                  Discard the current multiline document
    :quit | :exit            Exit the REPL"#;

/// Output representation selected for one-shot or REPL analysis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputFormat {
    /// Concise tree intended for terminal use.
    Human,
    /// Stable, pretty-printed JSON report.
    Json,
}

/// Execution mode selected from positional arguments and `--repl`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunMode {
    /// Parses exactly one Effect and exits.
    OneShotEffect(String),
    /// Reuses one loaded snapshot and parser host for successive lines.
    Repl,
}

/// Validated runtime options.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliOptions {
    /// Normalized SSG snapshot directory.
    pub snapshot: PathBuf,
    /// Initial output representation.
    pub output: OutputFormat,
    /// Explicitly disables ANSI colors even on a color-capable terminal.
    pub no_color: bool,
    /// Optional parser WASM components loaded in command-line order.
    pub addons: Vec<PathBuf>,
    /// Pairs of authorization and data paths.
    pub addon_data: Vec<(PathBuf, PathBuf)>,
    /// Event header applied before one-shot or REPL parsing.
    pub event: Option<String>,
    /// Section headers pushed from outermost to innermost before parsing.
    pub sections: Vec<String>,
    /// One-shot or interactive execution.
    pub mode: RunMode,
}

/// Top-level action selected before loading a snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliAction {
    /// Load a snapshot and execute the validated command.
    Run(CliOptions),
    /// Print command help.
    Help,
    /// Print the utility version.
    Version,
}

impl CliOptions {
    /// Parses command arguments without reading process globals.
    pub fn parse<I, S>(args: I, default_snapshot: PathBuf) -> Result<CliAction, String>
    where
        I: IntoIterator<Item = S>,
        S: Into<OsString>,
    {
        let mut snapshot = default_snapshot;
        let mut output = OutputFormat::Human;
        let mut no_color = false;
        let mut addons = Vec::new();
        let mut addon_data = Vec::new();
        let mut event = None;
        let mut sections = Vec::new();
        let mut force_repl = false;
        let mut positional = Vec::new();
        let mut values = args.into_iter().map(Into::into).peekable();
        let mut positional_only = false;

        while let Some(value) = values.next() {
            if positional_only {
                positional.push(os_to_string(value)?);
                continue;
            }
            if value == OsStr::new("--") {
                positional_only = true;
                continue;
            }
            if value == OsStr::new("-h") || value == OsStr::new("--help") {
                return Ok(CliAction::Help);
            }
            if value == OsStr::new("-V") || value == OsStr::new("--version") {
                return Ok(CliAction::Version);
            }
            if value == OsStr::new("--json") {
                output = OutputFormat::Json;
                continue;
            }
            if value == OsStr::new("--no-color") {
                no_color = true;
                continue;
            }
            if value == OsStr::new("--repl") {
                force_repl = true;
                continue;
            }
            if value == OsStr::new("--addon-data") {
                let mut path = || {
                    values
                        .next()
                        .map(PathBuf::from)
                        .ok_or("--addon-data requires a pin and a data file")
                };
                addon_data.push((path()?, path()?));
                continue;
            }
            if value == OsStr::new("--addon") {
                addons.push(PathBuf::from(
                    values
                        .next()
                        .ok_or_else(|| "--addon requires a component path".to_owned())?,
                ));
                continue;
            }
            if value == OsStr::new("--event") {
                event =
                    Some(os_to_string(values.next().ok_or_else(|| {
                        "--event requires an Event header".to_owned()
                    })?)?);
                continue;
            }
            if value == OsStr::new("--section") {
                sections.push(os_to_string(
                    values
                        .next()
                        .ok_or_else(|| "--section requires a Section header".to_owned())?,
                )?);
                continue;
            }
            if value == OsStr::new("-s") || value == OsStr::new("--snapshot") {
                snapshot = PathBuf::from(
                    values
                        .next()
                        .ok_or_else(|| "--snapshot requires a path".to_owned())?,
                );
                continue;
            }
            if let Some(encoded) = value
                .to_str()
                .and_then(|text| text.strip_prefix("--snapshot="))
            {
                if encoded.is_empty() {
                    return Err("--snapshot requires a path".to_owned());
                }
                snapshot = PathBuf::from(encoded);
                continue;
            }
            if let Some(encoded) = value
                .to_str()
                .and_then(|text| text.strip_prefix("--addon="))
            {
                if encoded.is_empty() {
                    return Err("--addon requires a component path".to_owned());
                }
                addons.push(PathBuf::from(encoded));
                continue;
            }
            if let Some(encoded) = value
                .to_str()
                .and_then(|text| text.strip_prefix("--event="))
            {
                if encoded.is_empty() {
                    return Err("--event requires an Event header".to_owned());
                }
                event = Some(encoded.to_owned());
                continue;
            }
            if let Some(encoded) = value
                .to_str()
                .and_then(|text| text.strip_prefix("--section="))
            {
                if encoded.is_empty() {
                    return Err("--section requires a Section header".to_owned());
                }
                sections.push(encoded.to_owned());
                continue;
            }
            if value.to_string_lossy().starts_with('-') {
                return Err(format!("unknown option {}", value.to_string_lossy()));
            }
            positional.push(os_to_string(value)?);
        }

        if force_repl && !positional.is_empty() {
            return Err("--repl cannot be combined with an Effect argument".to_owned());
        }
        let mode = if force_repl || positional.is_empty() {
            RunMode::Repl
        } else {
            RunMode::OneShotEffect(positional.join(" "))
        };
        Ok(CliAction::Run(Self {
            snapshot: snapshot_directory(snapshot),
            output,
            no_color,
            addons,
            addon_data,
            event,
            sections,
            mode,
        }))
    }
}

fn os_to_string(value: OsString) -> Result<String, String> {
    value
        .into_string()
        .map_err(|value| format!("argument is not valid UTF-8: {}", value.to_string_lossy()))
}

pub(crate) fn snapshot_directory(path: impl AsRef<Path>) -> PathBuf {
    let path = path.as_ref();
    if path
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("Manifest.json"))
    {
        path.parent().unwrap_or_else(|| Path::new(".")).to_owned()
    } else {
        path.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_unquoted_effect_words_for_convenience() {
        let action =
            CliOptions::parse(["send", "1", "to", "player"], PathBuf::from("snapshot")).unwrap();
        let CliAction::Run(options) = action else {
            panic!("command must run");
        };
        assert_eq!(
            options.mode,
            RunMode::OneShotEffect("send 1 to player".to_owned())
        );
        assert_eq!(options.event, None);
        assert!(options.sections.is_empty());
    }

    #[test]
    fn no_effect_selects_repl_and_manifest_selects_parent() {
        let action = CliOptions::parse(
            ["--snapshot", "generated/Manifest.json", "--json"],
            PathBuf::from("unused"),
        )
        .unwrap();
        let CliAction::Run(options) = action else {
            panic!("command must run");
        };
        assert_eq!(options.mode, RunMode::Repl);
        assert_eq!(options.output, OutputFormat::Json);
        assert_eq!(options.snapshot, PathBuf::from("generated"));
    }

    #[test]
    fn explicit_repl_rejects_effect_text() {
        let error = CliOptions::parse(["--repl", "send 1"], PathBuf::from("snapshot")).unwrap_err();
        assert!(error.contains("cannot be combined"));
    }

    #[test]
    fn accepts_event_context_for_one_shot_and_repl_modes() {
        let action = CliOptions::parse(
            ["--event", "on join:", "send player"],
            PathBuf::from("snapshot"),
        )
        .unwrap();
        let CliAction::Run(options) = action else {
            panic!("command must run");
        };
        assert_eq!(options.event.as_deref(), Some("on join:"));
        assert_eq!(
            options.mode,
            RunMode::OneShotEffect("send player".to_owned())
        );

        let action =
            CliOptions::parse(["--repl", "--event=join"], PathBuf::from("snapshot")).unwrap();
        let CliAction::Run(options) = action else {
            panic!("command must run");
        };
        assert_eq!(options.event.as_deref(), Some("join"));
        assert_eq!(options.mode, RunMode::Repl);
    }

    #[test]
    fn preserves_repeated_section_contexts_in_outermost_order() {
        let action = CliOptions::parse(
            [
                "--section",
                "loop all players:",
                "--section=if loop-player is online",
                "continue",
            ],
            PathBuf::from("snapshot"),
        )
        .unwrap();
        let CliAction::Run(options) = action else {
            panic!("command must run");
        };
        assert_eq!(
            options.sections,
            ["loop all players:", "if loop-player is online"]
        );
        assert_eq!(options.mode, RunMode::OneShotEffect("continue".to_owned()));
    }

    #[test]
    fn preserves_repeated_parser_addons_in_command_line_order() {
        let action = CliOptions::parse(
            ["--addon", "first.wasm", "--addon=second.wasm", "--repl"],
            PathBuf::from("snapshot"),
        )
        .unwrap();
        let CliAction::Run(options) = action else {
            panic!("command must run");
        };
        assert_eq!(
            options.addons,
            [PathBuf::from("first.wasm"), PathBuf::from("second.wasm")]
        );
    }
}
