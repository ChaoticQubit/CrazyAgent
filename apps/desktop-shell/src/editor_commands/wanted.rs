//! What the page asks of a project's open editor, and what it is told back.

use host_client::session::Phase;
use serde_json::{Value, json};

use super::{Action, named, refusal};
use crate::terminals::{editor_plan_of, is_digest};

/// The longest path of a file to show.
const PATH_BYTES_MAX: usize = 4096;

/// Whether a path of the page may be asked about; the host checks where it leads.
fn plain_path(path: &str) -> bool {
    !path.is_empty() && path.len() <= PATH_BYTES_MAX && !path.chars().any(char::is_control)
}

/// The host's request for an action of the open editor, none for any other action.
///
/// # Errors
///
/// `editor_command_invalid` for a digest of the wrong shape, `editor_path_invalid` for a path
/// or an agent's name that is not plain.
pub(super) fn request(action: &Action, project: &str) -> Result<Option<(Phase, Value)>, String> {
    let body = match action {
        Action::Page => {
            let body = json!({ "do": "page", "project": project });
            return Ok(Some((Phase::Render, body)));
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
/// that it ran, that the file is shown or whether the Changes page is asked for.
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
            Ok(json!({ "changes": wanted }))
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
