//! The `-c` settings that give Codex the launch's hooks and trust exactly those. A hook set
//! this way is its own layer, which a project's settings can neither replace nor switch off.

use std::collections::BTreeMap;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::super::briefed::toml_text;

/// Each event Codex has, with the label its trust key uses.
const EVENTS: [(&str, &str); 12] = [
    ("PreToolUse", "pre_tool_use"),
    ("PermissionRequest", "permission_request"),
    ("PostToolUse", "post_tool_use"),
    ("PreCompact", "pre_compact"),
    ("PostCompact", "post_compact"),
    ("SessionStart", "session_start"),
    ("SessionEnd", "session_end"),
    ("UserPromptSubmit", "user_prompt_submit"),
    ("SubagentStart", "subagent_start"),
    ("SubagentStop", "subagent_stop"),
    ("Stop", "stop"),
    ("Interrupt", "interrupt"),
];

/// What Codex calls the file a `-c` setting comes from.
const SOURCE: &str = "/<session-flags>/config.toml";

/// One hook as Codex runs it.
pub(super) struct CodexHook {
    event: &'static str,
    label: &'static str,
    matcher: Option<String>,
    command: String,
    timeout: u32,
}

/// One hook in Codex's shape: the matcher an event takes none of is dropped, and the timeout
/// is Codex's default or bound where the hook has none or too long a one. Inputs: the event,
/// matcher, command and timeout. Output: it, or none for an event Codex has not.
pub(super) fn hook(
    event: &str,
    matcher: Option<&str>,
    command: String,
    timeout: Option<u32>,
) -> Option<CodexHook> {
    let &(event, label) = EVENTS.iter().find(|(name, _)| *name == event)?;
    let matcher = match event {
        "UserPromptSubmit" | "Stop" | "Interrupt" => None,
        _ => matcher.map(str::to_owned),
    };
    let timeout = match event {
        "SessionEnd" | "Interrupt" => timeout.unwrap_or(1).clamp(1, 3),
        _ => timeout.unwrap_or(600).max(1),
    };
    Some(CodexHook {
        event,
        label,
        matcher,
        command,
        timeout,
    })
}

/// The hash Codex trusts a hook by: SHA-256 of the compact JSON, keys sorted, of its event,
/// matcher and command handler.
fn trusted(hook: &CodexHook) -> String {
    let handler = BTreeMap::from([
        ("async", json!(false)),
        ("command", json!(hook.command)),
        ("timeout", json!(hook.timeout)),
        ("type", json!("command")),
    ]);
    let mut identity: BTreeMap<&str, Value> = BTreeMap::from([
        ("event_name", json!(hook.label)),
        ("hooks", json!([handler])),
    ]);
    if let Some(matcher) = &hook.matcher {
        identity.insert("matcher", json!(matcher));
    }
    let digest = Sha256::digest(json!(identity).to_string().as_bytes());
    let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("sha256:{hex}")
}

/// The settings that add the hooks. Input: the hooks. Output: the `-c` values: hooks switched
/// on, one list per event and the trust of each hook; empty for no hook.
pub(super) fn settings(hooks: &[CodexHook]) -> Vec<String> {
    if hooks.is_empty() {
        return Vec::new();
    }
    let mut events: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    let mut state = Vec::with_capacity(hooks.len());
    for hook in hooks {
        let groups = events.entry(hook.event).or_default();
        let key = format!("{SOURCE}:{}:{}:0", hook.label, groups.len());
        state.push(format!(
            "{} = {{ trusted_hash = {} }}",
            toml_text(&key),
            toml_text(&trusted(hook))
        ));
        let matcher = hook.matcher.as_ref().map_or(String::new(), |matcher| {
            format!("matcher = {}, ", toml_text(matcher))
        });
        groups.push(format!(
            "{{ {matcher}hooks = [{{ type = \"command\", command = {}, timeout = {} }}] }}",
            toml_text(&hook.command),
            hook.timeout
        ));
    }
    std::iter::once("features.hooks=true".to_owned())
        .chain(
            events
                .into_iter()
                .map(|(event, groups)| format!("hooks.{event}=[{}]", groups.join(", "))),
        )
        .chain(std::iter::once(format!(
            "hooks.state={{ {} }}",
            state.join(", ")
        )))
        .collect()
}
