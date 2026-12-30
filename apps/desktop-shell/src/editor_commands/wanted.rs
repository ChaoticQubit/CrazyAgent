//! What the page asks of a project's open editor, and what it is told back.

use host_client::session::Phase;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Action, named, refusal};
use crate::terminals::{editor_plan_of, is_digest};

/// The longest path of a file to show.
const PATH_BYTES_MAX: usize = 4096;

/// The bytes of a question's id.
const QUESTION_BYTES: usize = 32;

/// A command that waits for the owner before it reaches a remote, as the host tells it.
#[derive(Deserialize, Serialize)]
struct Push {
    id: String,
    /// Whether the app hears of it for the first time.
    fresh: bool,
    asked: Asked,
}

/// Which project reaches which remote.
#[derive(Deserialize, Serialize)]
struct Asked {
    project: String,
    server: String,
    address: String,
    /// The push that waits, null for a fetch.
    #[serde(deserialize_with = "Option::deserialize")]
    push: Option<Sending>,
}

/// What a push would send.
#[derive(Deserialize, Serialize)]
struct Sending {
    branch: String,
    commit: String,
    subject: String,
    /// What it changes on the remote, null while nobody can say.
    #[serde(deserialize_with = "Option::deserialize")]
    change: Option<Change>,
}

/// What a push changes on the remote.
#[derive(Deserialize, Serialize)]
struct Change {
    commits: u64,
    new: bool,
    lost: u64,
}

/// Whether a text has the shape of a question's id.
fn is_question(id: &str) -> bool {
    id.len() == QUESTION_BYTES && id.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Whether a path of the page may be asked about; the host checks where it leads.
fn plain_path(path: &str) -> bool {
    !path.is_empty() && path.len() <= PATH_BYTES_MAX && !path.chars().any(char::is_control)
}

/// The host's request for an action of the open editor, none for any other action.
///
/// # Errors
///
/// `editor_command_invalid` for a digest or a question's id of the wrong shape, `editor_path_invalid` for a path
/// or an agent's name that is not plain.
pub(super) fn request(action: &Action, project: &str) -> Result<Option<(Phase, Value)>, String> {
    let body = match action {
        Action::Page => {
            let body = json!({ "do": "page", "project": project });
            return Ok(Some((Phase::Render, body)));
        }
        Action::Push { id, approve } => {
            if !is_question(id) {
                return Err("editor_command_invalid".to_owned());
            }
            json!({ "do": "push", "project": project, "id": id, "approve": approve })
        }
        Action::Plan { version, line } => {
            json!({ "do": "run_plan", "project": project, "version": version, "line": line })
        }
        Action::Run {
            version,
            line,
            digest,
        } => {
            if !is_digest(digest) {
                return Err("editor_command_invalid".to_owned());
            }
            json!({
                "do": "run", "project": project, "version": version, "line": line,
                "digest": digest,
            })
        }
        Action::Reveal { agent, path, line } => {
            let agent_plain = agent.as_deref().is_none_or(|name| named(name).is_ok());
            if !agent_plain || !plain_path(path) {
                return Err("editor_path_invalid".to_owned());
            }
            json!({ "do": "reveal", "project": project, "agent": agent, "path": path, "line": line })
        }
        Action::State | Action::Fetch | Action::Close | Action::Seats => return Ok(None),
    };
    Ok(Some((Phase::Act, body)))
}

/// What the page is told of the host's reply to [`request`]: the plan of a command, or only
/// that it ran, that the file is shown or whether the Changes page is asked for and a command waits for the owner.
///
/// # Errors
///
/// The host's refusal code, or a `*_malformed` code for a reply of the wrong shape.
pub(super) fn answer(action: &Action, reply: &Value) -> Result<Value, String> {
    let malformed = || "editor_reply_malformed".to_owned();
    match action {
        Action::Plan { .. } => {
            serde_json::to_value(editor_plan_of(reply)?).map_err(|_| malformed())
        }
        Action::Page => {
            refusal(reply)?;
            let wanted = reply["changes"].as_bool().ok_or_else(malformed)?;
            let push = Option::<Push>::deserialize(&reply["push"]).map_err(|_| malformed())?;
            let mut told = json!({ "changes": wanted });
            if let Some(push) = push {
                if !is_question(&push.id) {
                    return Err(malformed());
                }
                told["push"] = json!(push);
            }
            Ok(told)
        }
        Action::Push { .. } => {
            refusal(reply)?;
            match reply["answered"] == true {
                true => Ok(json!({ "answered": true })),
                false => Err(malformed()),
            }
        }
        Action::Run { .. } => {
            refusal(reply)?;
            reply["terminal"].as_str().ok_or_else(malformed)?;
            Ok(json!({ "ran": true }))
        }
        Action::Reveal { .. } => {
            refusal(reply)?;
            match reply["shown"] == true {
                true => Ok(json!({ "shown": true })),
                false => Err(malformed()),
            }
        }
        Action::State | Action::Fetch | Action::Close | Action::Seats => Err(malformed()),
    }
}
