use alloc::string::String;
use sdk::Refusal;

/// The most bytes of a task or a message, what one text value of a call holds.
const TASK_BYTES_MAX: usize = sdk::TEXT_BYTES_MAX;
const ID_BYTES_MAX: usize = 64;
const BRANCH_BYTES_MAX: usize = 255;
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
    let strange =
        value.trim_start_matches(|c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));
    strange.is_empty() && (1..=max).contains(&value.len())
}

fn prose(value: &str, max: usize) -> bool {
    !value.trim().is_empty() && value.len() <= max && !value.contains('\0')
}

/// An agent's id, or a leftover copy's name, which is the id it was made under.
///
/// # Errors
///
/// `agents_unknown` otherwise.
pub fn agent(id: &str) -> Result<(), Refusal> {
    refuse(
        id.starts_with(AGENT_PREFIX) && word(id, ID_BYTES_MAX),
        "agents_unknown",
    )
}

/// A project id: not empty, bounded, with no control character.
///
/// # Errors
///
/// `agents_project_unknown` otherwise.
pub fn project(id: &str) -> Result<(), Refusal> {
    refuse(
        !id.is_empty() && id.len() <= PROJECT_BYTES_MAX && !id.chars().any(char::is_control),
        "agents_project_unknown",
    )
}

/// A branch name as typed: bounded and free of control characters. The kernel decides
/// whether it names a branch.
///
/// # Errors
///
/// `agents_landing_branch_invalid` for a longer name or one with a control character.
pub fn branch(name: &str) -> Result<(), Refusal> {
    refuse(
        name.len() <= BRANCH_BYTES_MAX && !name.chars().any(char::is_control),
        "agents_landing_branch_invalid",
    )
}

/// A harness id: one bounded word.
///
/// # Errors
///
/// `agents_harness_unserved` otherwise.
pub fn harness(id: &str) -> Result<(), Refusal> {
    refuse(word(id, ID_BYTES_MAX), "agents_harness_unserved")
}

/// A first task: text with something in it, within one text value and with no NUL.
///
/// # Errors
///
/// `agents_task_invalid` otherwise.
pub fn task(text: &str) -> Result<(), Refusal> {
    refuse(prose(text, TASK_BYTES_MAX), "agents_task_invalid")
}

/// A message to a running agent, held to the same bounds as a task.
///
/// # Errors
///
/// `agents_message_invalid` otherwise.
pub fn message(text: &str) -> Result<(), Refusal> {
    refuse(prose(text, TASK_BYTES_MAX), "agents_message_invalid")
}

/// The message of the commit of your own files, held to the same bounds as a task.
///
/// # Errors
///
/// `agents_commit_message_invalid` otherwise.
pub fn commit_message(text: &str) -> Result<(), Refusal> {
    refuse(prose(text, TASK_BYTES_MAX), "agents_commit_message_invalid")
}

/// The days a finished agent keeps its copy: 1 to 365.
///
/// # Errors
///
/// `agents_cleanup_days_invalid` otherwise.
pub fn days(days: u16) -> Result<(), Refusal> {
    refuse((1..=365).contains(&days), "agents_cleanup_days_invalid")
}

/// The tree a diff was read at: the object id the diff gave.
///
/// # Errors
///
/// `agents_changes_moved` otherwise.
pub fn tree(id: &str) -> Result<(), Refusal> {
    refuse(
        (40..=ID_BYTES_MAX).contains(&id.len()) && id.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "agents_changes_moved",
    )
}

/// The tree a discard goes by: one as [`tree`] takes it, or nothing for changes that could not be
/// shown.
///
/// # Errors
///
/// `agents_changes_moved` otherwise.
pub fn tree_or_none(id: &str) -> Result<(), Refusal> {
    if id.is_empty() { Ok(()) } else { tree(id) }
}

#[cfg(test)]
mod bounds_tests {
    use super::word;

    #[test]
    fn a_word_is_ascii_within_the_bytes_given() {
        assert!(word("aZ9-_", 5));
        for value in ["", "abcdef", "a.b", "a b", "é"] {
            assert!(!word(value, 5), "{value:?}");
        }
    }
}
