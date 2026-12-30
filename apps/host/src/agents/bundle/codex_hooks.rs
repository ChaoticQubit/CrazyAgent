//! The `-c` settings that give Codex the launch's hooks and trust exactly those. A hook set
//! this way is its own layer, which a project's settings and the agent's own home can neither
//! replace nor switch off.

use std::collections::BTreeMap;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::super::briefed::toml_text;

/// One event Codex has: the label its trust key uses, whether it takes a matcher and whether
/// its hooks get only a few seconds, as the two that end a run do.
struct Event {
    name: &'static str,
    label: &'static str,
    matched: bool,
    brief: bool,
}

impl Event {
    const fn new(name: &'static str, label: &'static str, matched: bool, brief: bool) -> Self {
        Self {
            name,
            label,
            matched,
            brief,
        }
    }
}

const EVENTS: [Event; 12] = [
    Event::new("PreToolUse", "pre_tool_use", true, false),
    Event::new("PermissionRequest", "permission_request", true, false),
    Event::new("PostToolUse", "post_tool_use", true, false),
    Event::new("PreCompact", "pre_compact", true, false),
    Event::new("PostCompact", "post_compact", true, false),
    Event::new("SessionStart", "session_start", true, false),
    Event::new("SessionEnd", "session_end", true, true),
    Event::new("UserPromptSubmit", "user_prompt_submit", false, false),
    Event::new("SubagentStart", "subagent_start", true, false),
    Event::new("SubagentStop", "subagent_stop", true, false),
    Event::new("Stop", "stop", false, false),
    Event::new("Interrupt", "interrupt", false, true),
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
    let known = EVENTS.iter().find(|known| known.name == event)?;
    let (unset, longest) = if known.brief { (1, 3) } else { (600, u32::MAX) };
    Some(CodexHook {
        event: known.name,
        label: known.label,
        matcher: matcher.filter(|_| known.matched).map(str::to_owned),
        command,
        timeout: timeout.unwrap_or(unset).clamp(1, longest),
    })
}

/// Whether Codex uses a hook's matcher on an event.
pub(super) fn takes_matcher(event: &str) -> bool {
    EVENTS
        .iter()
        .any(|known| known.name == event && known.matched)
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

/// The keys Codex lists the hooks by: their event and place in its list, in order.
pub(super) fn keys(hooks: &[CodexHook]) -> Vec<String> {
    let mut placed: BTreeMap<&str, usize> = BTreeMap::new();
    let mut keys = Vec::with_capacity(hooks.len());
    for hook in hooks {
        let at = placed.entry(hook.label).or_default();
        keys.push(format!("{SOURCE}:{}:{at}:0", hook.label));
        *at += 1;
    }
    keys
}

/// The settings that add the hooks. Input: the hooks. Output: the `-c` values: hooks switched
/// on, one list per event and each hook trusted and on; empty for no hook.
pub(super) fn settings(hooks: &[CodexHook]) -> Vec<String> {
    if hooks.is_empty() {
        return Vec::new();
    }
    let mut events: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    let mut state = Vec::with_capacity(hooks.len());
    for (hook, key) in hooks.iter().zip(keys(hooks)) {
        let groups = events.entry(hook.event).or_default();
        state.push(format!(
            "{} = {{ enabled = true, trusted_hash = {} }}",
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
