use kernel_storage::questions::{Kind, NewQuestion, OPTIONS_MAX};
use serde::Deserialize;
use serde_json::{Value, json};

use super::memory;
use crate::agents::desk::Outcome;

/// The MCP server the tool is served by.
pub(crate) const SERVER_NAME: &str = "crazyagent-team";

/// The tool an agent asks the owner with.
pub(crate) const ASK_TOOL: &str = "ask";

/// The MCP protocol versions the server speaks.
const PROTOCOL_VERSIONS: [&str; 4] = ["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"];

/// The most bytes of a request id the server echoes.
const ID_BYTES_MAX: usize = 128;

/// What a call with arguments the question store would refuse is told.
pub(crate) const ASK_INVALID: &str = "Not asked: give one plain question of up to 2048 bytes with no hidden characters. For kind single or multi give 2 to 6 distinct one-line options of up to 200 bytes and one of them as recommended; for kind text give no options. Context may be up to 4096 bytes.";
/// What a second call is told while one waits.
pub(crate) const ASK_WAITING: &str = "Not asked: a question of yours is already waiting for the owner. Ask one question per call and wait for its answer before the next one.";
/// What a call past the run's bounds is told.
pub(crate) const ASKS_FULL: &str = "Not asked: too many questions are waiting for the owner, or this run has asked its last one. Say what you need in your reply.";

/// How an agent asks the owner, for its instructions.
pub(crate) const ASK_RULE: &str = "\n## Asking the owner\n\nAsk the owner a question only with the `ask` tool of the `crazyagent-team` MCP server, never in your reply text and never with your harness's own question tools. Ask one question per call and wait for its answer before the next one. Set `kind` to `single` (the owner picks one) or `multi` (the owner picks any), with 2 to 6 choices in `options` and one of them in `recommended`; use `text` with no options only when no short list of answers fits. Put what the owner needs to know in `context`. Answer what you can from the code and the project's documents first. The owner's answer or dismissal comes to you once, as the result of that call.\n";

/// What one request of the harness needs done.
#[derive(Debug)]
pub(super) enum Step {
    /// Write this back.
    Reply(Value),
    /// Log this question and hold the call until it settles.
    Ask(Value, Box<NewQuestion>),
    /// Carry out this memory call and reply to the call with this id.
    Memory(Value, memory::Call),
    /// The harness gave the call with this id up.
    Cancel(Value),
    Nothing,
}

/// Reads one request. Inputs: the line's object, the project the host has for this run, the
/// key a question is stored under and whether the run may ask. Output: what to do. No field
/// of the request names the agent or the project.
pub(super) fn step(request: &Value, project: &str, key: String, asks: bool) -> Step {
    let method = request.get("method").and_then(Value::as_str);
    let Some(id) = request.get("id") else {
        return match method {
            Some("notifications/cancelled") => Step::Cancel(request["params"]["requestId"].clone()),
            _ => Step::Nothing,
        };
    };
    let plain = id.is_number() || id.as_str().is_some_and(|id| id.len() <= ID_BYTES_MAX);
    let (Some(method), true) = (method, plain) else {
        return Step::Nothing;
    };
    let params = &request["params"];
    let result = match method {
        "initialize" => initialized(params),
        "ping" => json!({}),
        "tools/list" => {
            let ask = asks.then(ask_listing).into_iter();
            json!({ "tools": ask.chain(memory::listings()).collect::<Vec<_>>() })
        }
        "tools/call" if asks && params["name"] == ASK_TOOL => {
            return match question(&params["arguments"], project, key) {
                Some(new) => Step::Ask(id.clone(), Box::new(new)),
                None => Step::Reply(refused(id, ASK_INVALID)),
            };
        }
        "tools/call" => {
            let name = params["name"].as_str().unwrap_or_default();
            return match memory::call(name, &params["arguments"]) {
                Some(Ok(call)) => Step::Memory(id.clone(), call),
                Some(Err(words)) => Step::Reply(refused(id, words)),
                None => Step::Reply(failure(id, -32602, "unknown tool")),
            };
        }
        _ => return Step::Reply(failure(id, -32601, "method not found")),
    };
    Step::Reply(answer(id, result))
}

fn initialized(params: &Value) -> Value {
    let asked = params["protocolVersion"].as_str();
    let version = asked
        .filter(|asked| PROTOCOL_VERSIONS.contains(asked))
        .unwrap_or(PROTOCOL_VERSIONS[PROTOCOL_VERSIONS.len() - 1]);
    json!({
        "protocolVersion": version,
        "capabilities": { "tools": {} },
        "serverInfo": { "name": SERVER_NAME, "version": env!("CARGO_PKG_VERSION") },
    })
}

/// The `tools/list` entry of the `ask` tool.
fn ask_listing() -> Value {
    json!({
        "name": ASK_TOOL,
        "description": "Ask the owner a question and log it in the project's questions. This is the only way to ask the owner anything, grill-me questions included: one question at a time, with the answer you recommend. Prefer single or multi with a recommended option; use text only when no short list of answers fits. The tool waits and replies with the owner's answer or dismissal.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "question": {"type": "string", "description": "One plain question for the owner."},
                "kind": {"type": "string", "enum": ["single", "multi", "text"], "description": "single: the owner picks one option. multi: the owner picks any. text: only when the answer is genuinely free text. single and multi need 2 to 6 options and one recommended option; the owner can always add a comment."},
                "options": {"type": "array", "items": {"type": "string"}, "maxItems": OPTIONS_MAX, "description": "2 to 6 short one-line answers the owner can pick from, for kind single or multi."},
                "recommended": {"type": "string", "description": "The answer you recommend: one of the options, or a short answer for kind text."},
                "context": {"type": "string", "description": "What the owner needs to know to answer."},
            },
            "required": ["question"],
            "additionalProperties": false,
        },
    })
}

/// The arguments an `ask` call may carry, each with the type it must have.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Asked {
    question: String,
    kind: Option<String>,
    options: Option<Vec<String>>,
    recommended: Option<String>,
    context: Option<String>,
}

/// The question an `ask` call carries. Inputs: its arguments, the run's project and the key.
/// Output: the question, or none for an unknown key or a value of the wrong type. The store
/// checks the texts and their sizes.
fn question(arguments: &Value, project: &str, key: String) -> Option<NewQuestion> {
    if !arguments.is_object() {
        return None;
    }
    let asked = Asked::deserialize(arguments).ok()?;
    let options = asked.options.unwrap_or_default();
    let kind = match asked.kind.as_deref() {
        Some("single") => Kind::Single,
        Some("multi") => Kind::Multi,
        Some("text") => Kind::Text,
        Some(_) => return None,
        None if options.is_empty() => Kind::Text,
        None => Kind::Single,
    };
    (options.len() <= OPTIONS_MAX).then(|| NewQuestion {
        project: project.to_owned(),
        key,
        question: asked.question,
        kind,
        options,
        recommended: asked.recommended,
        context: asked.context,
    })
}

fn answer(id: &Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn failure(id: &Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

/// A call's refusal. Inputs: the call's id and the words. Output: the reply.
pub(super) fn refused(id: &Value, words: &str) -> Value {
    answer(
        id,
        json!({ "content": [{ "type": "text", "text": words }], "isError": true }),
    )
}

/// The result of a settled call: the owner's answer as a JSON string's value, never as text
/// of the host's own. Inputs: the call's id, the question's number and how it stands, none
/// for a run that ends. Output: the reply.
pub(super) fn settled(id: &Value, question: u64, outcome: Option<Outcome>) -> Value {
    let data = match outcome {
        Some(Outcome::Answered(words)) => {
            json!({ "question": question, "status": "answered", "answer": words })
        }
        Some(Outcome::Dismissed) => json!({ "question": question, "status": "dismissed" }),
        Some(Outcome::Waiting) | None => json!({ "question": question, "status": "closed" }),
    };
    said(id, &data)
}

/// A call's result: the value as a JSON string, never as text of the host's own. Inputs: the
/// call's id and the value. Output: the reply.
pub(super) fn said(id: &Value, data: &Value) -> Value {
    answer(
        id,
        json!({ "content": [{ "type": "text", "text": data.to_string() }], "isError": false }),
    )
}

#[cfg(test)]
mod tests;
