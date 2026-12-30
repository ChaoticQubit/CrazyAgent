//! What a launch gives an agent beyond its words and instructions, gathered from plugins.
//! These types never cross the wire.

use alloc::string::String;
use alloc::vec::Vec;

/// Who an agent is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Agent,
    Workflow,
}

/// The launch a contribution is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Asked<'a> {
    pub project: &'a str,
    pub harness: &'a str,
    pub role: Role,
}

/// How a server is reached.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Runs {
    Command { program: String, args: Vec<String> },
    Url(String),
}

/// A key of a server: the variable a command is given it in or the header an address is
/// sent it in, and the name its value is stored under, none when the owner has not saved it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key {
    pub name: String,
    pub kept: Option<String>,
}

/// An MCP server. `secrets` holds names only, never a value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Server {
    pub id: String,
    pub name: String,
    pub runs: Runs,
    pub secrets: Vec<Key>,
}

/// A tool switched off on one server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolOff {
    pub server: String,
    pub tool: String,
}

/// A folder in the host's own store, never a path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderId(pub String);

/// A skill, by its name, its one line and its stored folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skill {
    pub name: String,
    pub line: String,
    pub folder: FolderId,
}

/// A command the harness runs on an event, from its stored folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hook {
    pub event: String,
    pub matcher: Option<String>,
    pub command: String,
    pub timeout: Option<u32>,
    pub folder: FolderId,
}

/// Each event Claude Code 2.1.358 runs a hook on, whether Codex 0.180.0 has it too and whether
/// Claude Code uses a matcher there. Both ignore a hook on any other.
pub const HOOK_EVENTS: [(&str, bool, bool); 35] = [
    ("ConfigChange", false, true),
    ("CwdChanged", false, false),
    ("DirectoryAdded", false, true),
    ("Elicitation", false, true),
    ("ElicitationResult", false, true),
    ("FileChanged", false, true),
    ("InstructionsLoaded", false, true),
    ("Interrupt", true, true),
    ("MessageDisplay", false, false),
    ("Notification", false, true),
    ("PermissionDenied", false, true),
    ("PermissionRequest", true, true),
    ("PostCompact", true, true),
    ("PostModelSwitch", false, true),
    ("PostToolBatch", false, false),
    ("PostToolUse", true, true),
    ("PostToolUseFailure", false, true),
    ("PreCompact", true, true),
    ("PreModelSwitch", false, true),
    ("PreSkillShellCommand", false, true),
    ("PreToolUse", true, true),
    ("SessionEnd", true, true),
    ("SessionStart", true, true),
    ("Setup", false, true),
    ("Stop", true, false),
    ("StopFailure", false, true),
    ("SubagentStart", true, true),
    ("SubagentStop", true, true),
    ("TaskCompleted", false, false),
    ("TaskCreated", false, false),
    ("TeammateIdle", false, false),
    ("UserPromptExpansion", false, true),
    ("UserPromptSubmit", true, false),
    ("WorktreeCreate", false, false),
    ("WorktreeRemove", false, false),
];

/// Whether some harness runs a hook on an event.
pub fn hook_event(event: &str) -> bool {
    HOOK_EVENTS.iter().any(|(known, _, _)| *known == event)
}

/// Whether Claude Code uses a hook's matcher on an event; on the others it ignores one.
pub fn takes_matcher(event: &str) -> bool {
    HOOK_EVENTS
        .iter()
        .any(|(known, _, matched)| *known == event && *matched)
}

/// Whether a harness runs a hook on an event. Inputs: the harness's id and the event.
pub fn runs_hook(harness: &str, event: &str) -> bool {
    let known = HOOK_EVENTS.iter().find(|(known, _, _)| *known == event);
    known.is_some_and(|(_, codex, _)| match harness {
        "claude-code" => true,
        "codex" => *codex,
        _ => false,
    })
}

/// A part added to the end of an agent's instructions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    pub title: String,
    pub text: String,
}

/// Everything plugins give one launch.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Bundle {
    pub servers: Vec<Server>,
    pub off: Vec<ToolOff>,
    pub skills: Vec<Skill>,
    pub hooks: Vec<Hook>,
    pub sections: Vec<Section>,
}
