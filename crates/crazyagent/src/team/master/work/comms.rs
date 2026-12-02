use crate::app_plugins::{Off, comms_switches};
use crate::engine::EngineError;
use crate::sdk_comms::COMMS_PLUGIN;
use crate::team::{bound_text, tool};

/// The reason an agent reads while the engine never loaded its plugin list.
const NOT_LOADED: &str =
    "the engine could not read its plugin list, so messages are paused until it starts again";

/// The reason an agent reads while the owner has turned comms off.
const OWNER_OFF: &str = "the owner turned the comms plugin off in Settings";

/// The reason an agent reads when the comms plugin failed its call.
const FAILED: &str = "the comms plugin failed this call";

/// The reason an agent reads when a comms call is refused for the plugin, not for the
/// message: the plugin list never loaded, the owner turned comms off, or the plugin
/// failed its call. Inputs: the refusal and why comms reads as off. Output: the reason,
/// none for any other refusal.
pub(crate) fn comms_cause(problem: &EngineError, off: Off) -> Option<&'static str> {
    match (problem.0.as_str(), off) {
        ("plugin_call_refused", Off::NotLoaded) => Some(NOT_LOADED),
        ("plugin_call_refused", Off::Owner) => Some(OWNER_OFF),
        ("plugin_call_refused" | "plugin_call_invalid", _) => Some(FAILED),
        _ => None,
    }
}

/// The reason for a comms refusal, read against the switches this call used. Input: the
/// refusal. Output: the reason, none for a refusal of the message itself.
fn reason(problem: &EngineError) -> Option<&'static str> {
    comms_cause(problem, comms_switches().cause(COMMS_PLUGIN))
}

/// A comms read the tool can answer without: its value, or the reason comms refused it,
/// while any other error still fails the call. Input: the result. Output: the value or
/// the reason, or the error.
pub(super) fn read<T>(
    result: Result<T, EngineError>,
) -> Result<Result<T, &'static str>, EngineError> {
    match result {
        Ok(value) => Ok(Ok(value)),
        Err(problem) => match reason(&problem) {
            Some(why) => Ok(Err(why)),
            None => Err(problem),
        },
    }
}

/// A side effect a tool call reports when comms refused it: the reason, none once it was
/// done or refused for the message itself, while a store failure still fails the call.
/// Input: the result. Output: the reason, or the store failure.
pub(super) fn skipped<T>(
    result: Result<T, EngineError>,
) -> Result<Option<&'static str>, EngineError> {
    match result {
        Ok(_) => Ok(None),
        Err(problem) => match reason(&problem) {
            Some(why) => Ok(Some(why)),
            None => quiet(Err::<(), _>(problem)).map(|()| None),
        },
    }
}

/// The sentence for a send or reply that was refused: the comms reason, or the
/// coordination refusal as before. Input: the refusal. Output: the refusal sentence, or
/// a store failure.
pub(super) fn not_sent(problem: EngineError) -> Result<(String, bool), EngineError> {
    match reason(&problem) {
        Some(why) => Ok((format!("Not sent: {why}."), true)),
        None => refused("Not sent", problem),
    }
}

/// Turns a coordination refusal into the sentence the agent reads, while a store failure
/// stays a failure. Takes what was not done and the error. Returns the refusal.
pub(super) fn refused(what: &str, problem: EngineError) -> Result<(String, bool), EngineError> {
    if stored_failure(&problem) {
        return Err(problem);
    }
    let code = problem.0.as_str();
    let why = match code {
        "coord_text_invalid" => "give plain text within the size limit".to_owned(),
        "coord_claim_invalid" => "each claim is a relative file, folder/, glob, module:<name> or domain:<name>, never absolute or with ..".to_owned(),
        "coord_claims_too_many" => "give at most 32 claims".to_owned(),
        "coord_claims_full" => "this project holds more claims than one overlap check reads; they free up as the owner accepts or discards finished change sets, or as work no agent is on is released".to_owned(),
        "coord_agent_claims_full" => format!("you hold {} claims, the most one agent may; finish or release work you are not on, and have your finished change sets accepted or discarded, before you start more", crate::coord::AGENT_CLAIMS_MAX),
        "coord_agent_stopped" => "that agent is stopped".to_owned(),
        "coord_agent_unknown" => "no agent of this project is that one".to_owned(),
        "coord_work_unknown" => "no work of this project has that number".to_owned(),
        "coord_work_stale" => format!("the work changed meanwhile; read {}() for its version and try again", tool::INSPECT_WORK_TOOL),
        "coord_transfer_invalid" => "that does not apply to work in its state".to_owned(),
        "coord_transfer_refused" => "only the work's owner, its lead, the master or the owner may do that".to_owned(),
        "coord_work_review_ready" => "that work already waits for review; it can only be completed or closed now".to_owned(),
        "coord_message_self" => "that would reach you yourself".to_owned(),
        "coord_recipient_invalid" => "that recipient takes no messages".to_owned(),
        "coord_message_unknown" => "no message of this project has that number".to_owned(),
        "coord_question_for_owner" => "a question for me is the owner's to answer; pass it on with your own question instead".to_owned(),
        "coord_reply_not_addressed" => "you answer only messages sent to you".to_owned(),
        "coord_reply_invalid" => "only a question or work for you takes a reply; a note takes none, so to answer one send kind note with to naming its sender, or the agent the note names".to_owned(),
        "coord_question_forward_invalid" => "you pass on only questions sent to you in this project".to_owned(),
        "coord_question_severity_lowered" => "a question passed on keeps its severity or a higher one".to_owned(),
        "coord_question_from_agent" => "only an agent of the team asks a question".to_owned(),
        "coord_master_absent" => "no master runs in this project to take it".to_owned(),
        "coord_key_invalid" => "the key is up to 128 letters, digits, '-', '_', '.' or ':'".to_owned(),
        other => format!("the coordination layer refused it ({})", bound_text(other, 80)),
    };
    Ok((format!("{what}: {why}."), true))
}

/// Says whether an error is a store failure rather than a refusal of the call.
pub(super) fn stored_failure(problem: &EngineError) -> bool {
    problem.0.starts_with("coord_state_unavailable")
        || problem.0.starts_with("team_state_unavailable")
}

/// Keeps a side effect's refusal from failing the call it follows, while a store failure
/// still does. Takes the result. Returns Ok, or the store failure.
pub(super) fn quiet<T>(result: Result<T, EngineError>) -> Result<(), EngineError> {
    match result {
        Ok(_) => Ok(()),
        Err(problem) if stored_failure(&problem) => Err(problem),
        Err(_) => Ok(()),
    }
}
