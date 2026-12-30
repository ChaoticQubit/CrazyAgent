//! What a launch gives an agent beyond its words and instructions, gathered from plugins.
//! These types never cross the wire.

use alloc::string::String;
use alloc::vec::Vec;

use crate::text::plain;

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

const MATCHER_BYTES_MAX: usize = 256;
const COMMAND_BYTES_MAX: usize = 4096;
/// The most seconds a hook may ask for.
const SECONDS_MAX: u32 = 600;
/// What Claude Code fills in inside a command before it runs, so the command would not run as
/// it is shown.
const FILLED_IN: [&str; 2] = ["CLAUDE_PLUGIN_DATA", "${user_config"];

/// Why a hook may not run. Inputs: its event, matcher, command and seconds. Output: a word for
/// what is wrong and the name it is about, the event or a variable; none when it may run.
pub fn hook_fault<'a>(
    event: &'a str,
    matcher: Option<&str>,
    command: &str,
    timeout: Option<u32>,
) -> Option<(&'static str, &'a str)> {
    let long =
        command.len() > COMMAND_BYTES_MAX || matcher.is_some_and(|m| m.len() > MATCHER_BYTES_MAX);
    let faults = [
        ("event", !hook_event(event)),
        (
            "timeout",
            timeout.is_some_and(|seconds| !(1..=SECONDS_MAX).contains(&seconds)),
        ),
        ("no_command", command.trim().is_empty()),
        ("long", long),
        ("hidden", !plain(command) || !matcher.is_none_or(plain)),
    ];
    let fault = faults.iter().find(|(_, wrong)| *wrong);
    let filled = || FILLED_IN.iter().find(|word| command.contains(**word));
    fault
        .map(|(what, _)| (*what, event))
        .or_else(|| filled().map(|word| ("variable", *word)))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hook_may_run_only_as_it_can_be_shown() {
        let long = "x".repeat(COMMAND_BYTES_MAX + 1);
        let wide = "x".repeat(MATCHER_BYTES_MAX + 1);
        let marked = alloc::format!("true {}", "\u{320}".repeat(9));
        for (event, matcher, command, seconds, fault) in [
            ("Stop", None, "true", None, None),
            ("Stop", Some("Bash|Edit"), "true", Some(600), None),
            ("Sotp", None, "true", None, Some(("event", "Sotp"))),
            ("Stop", None, "true", Some(0), Some(("timeout", "Stop"))),
            ("Stop", None, "true", Some(601), Some(("timeout", "Stop"))),
            ("Stop", None, " ", None, Some(("no_command", "Stop"))),
            ("Stop", None, &long, None, Some(("long", "Stop"))),
            ("Stop", Some(&*wide), "true", None, Some(("long", "Stop"))),
            ("Stop", None, "a\nb", None, Some(("hidden", "Stop"))),
            ("Stop", None, &marked, None, Some(("hidden", "Stop"))),
            (
                "Stop",
                Some("\u{202e}"),
                "true",
                None,
                Some(("hidden", "Stop")),
            ),
            (
                "Stop",
                None,
                "${user_config.x}",
                None,
                Some(("variable", "${user_config")),
            ),
        ] {
            assert_eq!(
                hook_fault(event, matcher, command, seconds),
                fault,
                "{command:?}"
            );
        }
    }
}
