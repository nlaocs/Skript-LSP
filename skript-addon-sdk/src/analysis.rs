//! Staged child queries for registered syntax callbacks.
//!
//! The host owns the invocation and ordered answers. Each entry runs just
//! one callback. No guest stack, pointer or future survives a return to the
//! host. Read known captures directly from the payload. Request a child only
//! when its result is needed. Construct the final output in the last callback.
//!
//! Only a resumed callback can read an answer:
//!
//! ```
//! use skript_addon_sdk::{analysis::Resume, wit::ParseResult};
//! fn read<'a>(stage: &'a Resume<'_>) -> &'a ParseResult { stage.child() }
//! ```
//!
//! ```compile_fail
//! use skript_addon_sdk::analysis::Start;
//! fn early(stage: Start<'_>) { let _ = stage.child(); }
//! ```
//!
//! ```compile_fail
//! use skript_addon_sdk::{analysis::Resume, wit::ParseResult};
//! fn escape(stage: Resume<'_>) -> &'static ParseResult { stage.child() }
//! ```
use crate::wit::{
    AddonError, AddonErrorKind, HookDecision, HookEffects, HookInvocation, HookOutput, MappedSpan,
    MetadataEntry, ParseRequest, ParseResult,
};

/// The first entry. No dynamic child has been requested yet.
pub struct Start<'a>(&'a HookInvocation);

/// A single return from the host with a new answer.
pub struct Resume<'a> {
    start: Start<'a>,
    child: &'a ParseResult,
}

impl Resume<'_> {
    /// Read the most recent answer, including failures and partial results.
    /// Reading the answer again does not call the parser.
    pub fn child(&self) -> &ParseResult {
        self.child
    }
}

impl<'a> std::ops::Deref for Resume<'a> {
    type Target = Start<'a>;

    fn deref(&self) -> &Self::Target {
        &self.start
    }
}

impl Start<'_> {
    /// Original input, context, fixed captures and all answers so far.
    pub fn input(&self) -> &HookInvocation {
        self.0
    }

    /// Ask for a single child at its original mapped location.
    pub fn query(
        &self,
        parser: &str,
        text: &str,
        span: MappedSpan,
        options: Vec<MetadataEntry>,
    ) -> Step {
        self.request(ParseRequest {
            request_id: 0,
            parser_id: parser.into(),
            input: text.into(),
            span,
            expected_types: Vec::new(),
            options,
        })
    }

    /// Ask with explicit expected types. The SDK assigns the request ID.
    pub fn request(&self, mut request: ParseRequest) -> Step {
        request.request_id = self.0.parse_results.len() as u64 + 1;
        Step(Action::Query(request))
    }
}

/// An owned request or a terminal hook output.
pub struct Step(Action);

enum Action {
    Query(ParseRequest),
    Finish(HookOutput),
}

impl Step {
    pub fn finish(output: HookOutput) -> Self {
        Self(Action::Finish(output))
    }
}

pub type Continuation = fn(Resume<'_>) -> Result<Step, AddonError>;

/// Use one continuation per possible query. Any callback can finish early.
/// A callback receives the original invocation, never a borrowed value from
/// a previous entry. The host validates ownership before dispatching again.
pub fn run(
    input: HookInvocation,
    start: fn(Start<'_>) -> Result<Step, AddonError>,
    continuations: &[Continuation],
) -> Result<HookOutput, AddonError> {
    let invalid = |message: &str| AddonError {
        kind: AddonErrorKind::InvalidPayload,
        message: message.into(),
        diagnostics: Vec::new(),
    };
    let stage = Start(&input);
    let completed = input.parse_results.len();
    let step = match input.parse_results.last() {
        None => start(stage)?,
        Some(child) => {
            let resume = continuations
                .get(completed - 1)
                .ok_or_else(|| invalid("unexpected child response"))?;
            if child.request_id != completed as u64 || child.host_token == 0 {
                return Err(invalid("child response is out of sequence"));
            }
            resume(Resume {
                start: stage,
                child,
            })?
        }
    };
    match step.0 {
        Action::Finish(output) if output.effects.parse_requests.is_empty() => Ok(output),
        Action::Finish(_) => Err(invalid("a terminal output cannot request children")),
        Action::Query(_) if completed >= continuations.len() => {
            Err(invalid("missing continuation for child query"))
        }
        Action::Query(request) => Ok(HookOutput {
            decision: HookDecision::ContinueProcessing,
            replacement: None,
            effects: HookEffects {
                diagnostics: Vec::new(),
                context_updates: Vec::new(),
                parse_requests: vec![request],
                parse_results: Vec::new(),
            },
        }),
    }
}
