use alloc::string::String;
use sdk::Refusal;

/// The most bytes of a task or a message, the provider's bound.
const TASK_BYTES_MAX: usize = 32 * 1024;
const ID_BYTES_MAX: usize = 64;
const PROJECT_BYTES_MAX: usize = 128;
const AGENT_PREFIX: &str = "ag-";

fn refuse(held: bool, code: &str) -> Result<(), Refusal> {
    if held {
        return Ok(());
    }
    Err(Refusal::Rejected {
        code: String::from(code),
    })
}

fn word(value: &str, max: usize) -> bool {
    !value.is_empty()
        && value.len() <= max
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

fn prose(value: &str, max: usize) -> bool {
    !value.trim().is_empty() && value.len() <= max && !value.contains('\0')
}

/// An agent's id, or a leftover copy's name, which is the id it was made under.
pub fn agent(id: &str) -> Result<(), Refusal> {
    refuse(
        id.starts_with(AGENT_PREFIX) && word(id, ID_BYTES_MAX),
        "agents_unknown",
    )
}

pub fn project(id: &str) -> Result<(), Refusal> {
    refuse(
        !id.is_empty() && id.len() <= PROJECT_BYTES_MAX && !id.chars().any(char::is_control),
        "agents_project_unknown",
    )
}

pub fn harness(id: &str) -> Result<(), Refusal> {
    refuse(word(id, ID_BYTES_MAX), "agents_harness_unserved")
}

pub fn task(text: &str) -> Result<(), Refusal> {
    refuse(prose(text, TASK_BYTES_MAX), "agents_task_invalid")
}

pub fn message(text: &str) -> Result<(), Refusal> {
    refuse(prose(text, TASK_BYTES_MAX), "agents_message_invalid")
}

pub fn commit_message(text: &str) -> Result<(), Refusal> {
    refuse(prose(text, TASK_BYTES_MAX), "agents_commit_message_invalid")
}

pub fn days(days: u16) -> Result<(), Refusal> {
    refuse((1..=365).contains(&days), "agents_cleanup_days_invalid")
}
