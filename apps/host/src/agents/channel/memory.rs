use std::time::{Duration, Instant};

use sdk::Refusal;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::agents::desk::Desk;

pub(crate) const REMEMBER_TOOL: &str = "remember";
pub(crate) const RECALL_TOOL: &str = "recall";

/// The most memory calls of one run in a minute, and the most notes it suggests in all.
pub(super) const CALLS_PER_MINUTE: u32 = 20;
pub(super) const PROPOSALS_MAX: u32 = 32;
const MINUTE: Duration = Duration::from_secs(60);

/// What a call with a note that cannot be kept is told.
pub(crate) const NOTE_INVALID: &str =
    "Not saved: give one note of up to 2000 bytes with no hidden characters.";
/// What a search that cannot be run is told.
pub(crate) const SEARCH_INVALID: &str =
    "Not searched: give up to 100 bytes with no hidden characters.";
/// What a note past the lists' room is told.
pub(crate) const NOTES_FULL: &str = "Not saved: there is no room for more notes.";
/// What a run past its notes is told.
pub(crate) const NOTES_LAST: &str = "Not saved: this run has suggested its last note.";
/// What a call past the minute's bound is told.
pub(crate) const TOO_OFTEN: &str = "Not done: too many memory calls. Wait a minute.";
/// What a call is told when the notes cannot be reached.
pub(crate) const UNAVAILABLE: &str = "Not done: memory is not available.";

/// One memory call, its arguments read. Neither names an agent, a project or a state.
#[derive(Debug)]
pub(crate) enum Call {
    Remember { text: String, everywhere: bool },
    Recall { query: String },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Remember {
    text: String,
    for_every_project: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Recall {
    query: Option<String>,
}

/// The `tools/list` entries of the two tools.
pub(super) fn listings() -> [Value; 2] {
    let tool = |name: &str, description: &str, properties: Value, required: &[&str]| {
        json!({
            "name": name,
            "description": description,
            "inputSchema": {
                "type": "object",
                "properties": properties,
                "required": required,
                "additionalProperties": false,
            },
        })
    };
    [
        tool(
            REMEMBER_TOOL,
            "Suggest a note for later agents working on this project.",
            json!({ "text": {"type": "string"}, "for_every_project": {"type": "boolean"} }),
            &["text"],
        ),
        tool(
            RECALL_TOOL,
            "Search the approved notes for this project.",
            json!({ "query": {"type": "string"} }),
            &[],
        ),
    ]
}

/// The call a tool's name and arguments make. Output: none for another tool, else the call
/// or the words it is refused with.
pub(super) fn call(name: &str, arguments: &Value) -> Option<Result<Call, &'static str>> {
    let object = arguments.is_object();
    match name {
        REMEMBER_TOOL => Some(match Remember::deserialize(arguments) {
            Ok(read) if object => Ok(Call::Remember {
                text: read.text,
                everywhere: read.for_every_project.unwrap_or_default(),
            }),
            _ => Err(NOTE_INVALID),
        }),
        RECALL_TOOL if arguments.is_null() => Some(Ok(Call::Recall {
            query: String::new(),
        })),
        RECALL_TOOL => Some(match Recall::deserialize(arguments) {
            Ok(read) if object => Ok(Call::Recall {
                query: read.query.unwrap_or_default(),
            }),
            _ => Err(SEARCH_INVALID),
        }),
        _ => None,
    }
}

/// What one run has spent of its memory calls.
pub(super) struct Budget {
    since: Instant,
    calls: u32,
    proposed: u32,
}

impl Budget {
    pub(super) fn new(now: Instant) -> Self {
        Self {
            since: now,
            calls: 0,
            proposed: 0,
        }
    }

    /// Counts one call. Inputs: the call and the time. Output: Ok, or the words it is
    /// refused with.
    pub(super) fn take(&mut self, call: &Call, now: Instant) -> Result<(), &'static str> {
        if now.duration_since(self.since) >= MINUTE {
            (self.since, self.calls) = (now, 0);
        }
        if self.calls >= CALLS_PER_MINUTE {
            return Err(TOO_OFTEN);
        }
        self.calls += 1;
        if matches!(call, Call::Remember { .. }) {
            if self.proposed >= PROPOSALS_MAX {
                return Err(NOTES_LAST);
            }
            self.proposed += 1;
        }
        Ok(())
    }
}

/// Carries out one call for the agent the host names. Inputs: the desk, the agent's project,
/// the agent as the owner knows it and the call. Output: the result as data, or the words
/// the call is refused with.
pub(super) fn run(
    desk: &dyn Desk,
    project: &str,
    from: &str,
    call: &Call,
) -> Result<Value, &'static str> {
    match call {
        Call::Remember { text, everywhere } => {
            let kept =
                desk.remember(project, from, *everywhere, text)
                    .map_err(|refusal| match code(&refusal) {
                        "memory_note_blank" | "memory_note_too_long" | "memory_note_hidden" => {
                            NOTE_INVALID
                        }
                        "memory_full" | "memory_waiting_full" => NOTES_FULL,
                        _ => UNAVAILABLE,
                    })?;
            let status = if kept.waiting { "waiting" } else { "saved" };
            let place = if kept.everywhere {
                "every project"
            } else {
                "this project"
            };
            Ok(json!({ "status": status, "for": place }))
        }
        Call::Recall { query } => {
            let found = desk
                .recall(project, query)
                .map_err(|refusal| match code(&refusal) {
                    "memory_search_long" | "memory_note_hidden" => SEARCH_INVALID,
                    _ => UNAVAILABLE,
                })?;
            let notes: Vec<_> = found
                .notes
                .into_iter()
                .map(|note| json!({ "text": note.text, "read_by_owner": note.read_by_owner }))
                .collect();
            Ok(json!({ "notes": notes, "left_out": found.left_out }))
        }
    }
}

fn code(refusal: &Refusal) -> &str {
    match refusal {
        Refusal::Rejected { code } => code,
        _ => "",
    }
}
