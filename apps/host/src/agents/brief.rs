use std::path::Path;

use crazyagent_plugin_context::{GIVEN_BYTES_MAX, changed_block, changed_sections};
use kernel_sandbox::policy::AgentAccess;
use kernel_sandbox::shared_folders::{SharedFolders, context_section};

#[cfg(test)]
mod tests;

const HEADER_TITLE: &str = "# Project context from CrazyAgent\n\n";
const LANDING_RULES: &str = "\n## How your work lands\n\nCrazyAgent lands your work; you never do. Never create, switch or delete a branch, never commit, push or tag, and never write inside `.git`. If the sandbox refuses a command, never retry it outside the sandbox or another way; say in your reply what was refused. Leave your edits as files in your worktree. When your task ends, CrazyAgent turns them into a change set, and the owner accepts it in the project's Changes view onto the branch checked out in the project folder. This rule wins over any other instruction to branch or commit.\n";
/// The most bytes of the app's own instruction set.
pub(super) const SET_BYTES_MAX: usize = 34 * 1024;

/// The most bytes of a project folder named in the set.
const FOLDER_BYTES_MAX: usize = 1024;

/// The most bytes of a project name in the set.
const NAME_BYTES_MAX: usize = 256;

/// The most bytes of the changed sections a follow-up carries.
const CHANGED_BYTES_MAX: usize = 32 * 1024;

/// The app's own instruction set for one agent working alone: the project header, how its
/// work lands, the shared project folders and, when the agent can ask the owner, how it asks.
/// Inputs: the project folder, the project's access level and shared folders choice and the
/// asking rule, empty without the tool. Output: at most
/// [`SET_BYTES_MAX`] bytes of markdown.
pub(super) fn instruction_set(
    root: &Path,
    access: AgentAccess,
    shared: &SharedFolders,
    ask_rule: &str,
) -> String {
    let folder = root.to_string_lossy();
    let name = root
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut set = String::from(HEADER_TITLE);
    set.push_str(&format!(
        "You are working on the project \"{}\".\n",
        clip(&name, NAME_BYTES_MAX)
    ));
    if folder.len() <= FOLDER_BYTES_MAX {
        set.push_str(&format!("Project folder: {folder}\n"));
    }
    set.push_str(LANDING_RULES);
    set.push_str(&context_section(Some(root), access, shared));
    set.push_str(ask_rule);
    assert!(set.len() <= SET_BYTES_MAX);
    set
}

/// The whole text an agent is given: the app's set, then the owner's instructions. Inputs:
/// both, the owner's within the context plugin's bound. Output: the joined text.
pub(super) fn whole(set: &str, owner: &str) -> String {
    assert!(owner.len() <= GIVEN_BYTES_MAX);
    match owner.is_empty() {
        true => set.to_owned(),
        false => format!("{set}\n{owner}"),
    }
}

/// The block a follow-up starts with after the owner edited their instructions. Inputs: the
/// owner's text the agent has and the text now. Output: the block, or none when no section
/// changed.
pub(super) fn edited(started: &str, now: &str) -> Option<String> {
    if changed_sections(started, now, CHANGED_BYTES_MAX).is_empty() {
        return None;
    }
    changed_block(started, now, GIVEN_BYTES_MAX, CHANGED_BYTES_MAX)
}

fn clip(text: &str, max: usize) -> &str {
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}
