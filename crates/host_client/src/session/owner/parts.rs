use serde_json::{Map, Value, json};

/// The rows of one sheet, each a plain label and a value, and whether the call holds anything
/// that no row names.
#[derive(Default)]
pub(super) struct Sheet {
    pub(super) rows: Vec<(&'static str, String)>,
    pub(super) unnamed: bool,
}

impl Sheet {
    pub(super) fn say(&mut self, label: &'static str, words: impl Into<String>) {
        self.rows.push((label, words.into()));
    }

    /// Shows a value of an unexpected shape as sent, and notes that it has no row of its own.
    fn unread(&mut self, label: &'static str, value: &Value) {
        self.say(label, raw(value));
        self.unnamed = true;
    }

    /// Notes any key of a record that is not one of `known`.
    fn known(&mut self, record: &Map<String, Value>, known: &[&str]) {
        self.unnamed |= record.keys().any(|key| !known.contains(&key.as_str()));
    }
}

/// The words for each value of one setting.
type Choices = &'static [(&'static str, &'static str)];

const ACCESS: Choices = &[
    ("sandboxed", "Sandboxed"),
    ("own_branch", "Own branch"),
    ("full", "Full access"),
];
const NETWORK: Choices = &[
    ("open", "Open"),
    ("https", "Port 443 only"),
    ("none", "None"),
];
const TOOL_CACHE: Choices = &[
    ("shared", "Shared by agents with the same access"),
    ("per_agent", "One per agent"),
];
const HOME_CACHES: Choices = &[
    ("keep", "Keep"),
    ("clear_when_raised", "Clear when access is raised"),
    ("clear_every_launch", "Clear every launch"),
];
const AGENT_FILES: Choices = &[
    ("allow_all", "Allow all changes"),
    ("no_delete_or_rename", "No delete or rename"),
    ("read_only", "Read only"),
];
const APPLY: Choices = &[
    ("when_idle", "When the agent is idle"),
    ("next_start", "At its next start"),
];
const SHARED_SCOPE: Choices = &[
    ("all", "All local folders"),
    ("chosen", "Chosen folders"),
    ("none", "None"),
];
const SHARED_ACCESS: Choices = &[("read_only", "Read-only"), ("read_write", "Read-write")];
const TOOLCHAINS: Choices = &[("rust", "Rust"), ("node", "Node.js"), ("python", "Python")];
const LANDING: Choices = &[("squash", "Squash"), ("merge", "Merge commit")];
const SOCKETS: Choices = &[
    (
        "tcp_only",
        "TCP only, names looked up over TCP (recommended)",
    ),
    ("refuse", "Do not start limited-network agents"),
    ("tcp_ports", "TCP ports only"),
];
const SUPERVISOR: Choices = &[("on", "On (recommended)"), ("off", "Off")];
const STRICT: Choices = &[("off", "Off"), ("on", "On")];

const TOOLS: Choices = &[("claude", "Claude Code"), ("codex", "Codex")];

/// A value as sent: a text as it is, anything else as JSON.
fn raw(value: &Value) -> String {
    value
        .as_str()
        .map_or_else(|| value.to_string(), str::to_owned)
}

/// The words for one choice, the value as sent when it is none of them.
fn choice(value: &Value, choices: Choices) -> String {
    let named = choices.iter().find(|(key, _)| value.as_str() == Some(*key));
    named.map_or_else(|| raw(value), |(_, words)| (*words).to_owned())
}

/// One row for each entry of a list, or one saying it is empty.
pub(super) fn list(sheet: &mut Sheet, label: &'static str, value: &Value) {
    let Some(items) = value.as_array() else {
        sheet.unread(label, value);
        return;
    };
    if items.is_empty() {
        sheet.say(label, "None");
    }
    for item in items {
        match item.as_str() {
            Some(text) => sheet.say(label, text),
            None => sheet.unread(label, item),
        }
    }
}

fn toolchains(sheet: &mut Sheet, value: &Value) {
    const LABEL: &str = "Toolchains agents may use";
    let Some(entries) = value.as_array() else {
        sheet.unread(LABEL, value);
        return;
    };
    if entries.is_empty() {
        sheet.say(LABEL, "Whichever the project uses");
    }
    for entry in entries {
        let (Some(record), Some(allowed)) = (entry.as_object(), entry["allowed"].as_bool()) else {
            sheet.unread(LABEL, entry);
            continue;
        };
        sheet.known(record, &["toolchain", "allowed"]);
        let word = if allowed { "allowed" } else { "not allowed" };
        let name = choice(&entry["toolchain"], TOOLCHAINS);
        sheet.say(LABEL, format!("{name}: {word}"));
    }
}

fn grants(sheet: &mut Sheet, value: &Value) {
    const LABEL: &str = "Saved permissions";
    let Some(entries) = value.as_array() else {
        sheet.unread(LABEL, value);
        return;
    };
    if entries.is_empty() {
        sheet.say(LABEL, "None");
    }
    for entry in entries {
        let Some(record) = entry.as_object() else {
            sheet.unread(LABEL, entry);
            continue;
        };
        match (entry["kind"].as_str(), &entry["path"], &entry["port"]) {
            (Some("socket"), Value::String(path), _) => {
                sheet.known(record, &["kind", "path"]);
                sheet.say(LABEL, format!("Socket {path}"));
            }
            (Some("port"), _, Value::Number(port)) => {
                sheet.known(record, &["kind", "port"]);
                sheet.say(LABEL, format!("Port {port} on this computer"));
            }
            (Some("temp_folder"), ..) => {
                sheet.known(record, &["kind"]);
                sheet.say(LABEL, "Your temp folder");
            }
            _ => sheet.unread(LABEL, entry),
        }
    }
}

fn shared_folders(sheet: &mut Sheet, value: &Value) {
    let Some(record) = value.as_object() else {
        sheet.unread("Shared project folders", value);
        return;
    };
    sheet.known(record, &["scope", "access", "chosen", "secrets"]);
    let or = |key: &str, default: Value| record.get(key).cloned().unwrap_or(default);
    let scope = or("scope", json!("all"));
    sheet.say("Shared project folders", choice(&scope, SHARED_SCOPE));
    let access = or("access", json!("read_only"));
    sheet.say("Shared folders access", choice(&access, SHARED_ACCESS));
    list(sheet, "Chosen folders", &or("chosen", json!([])));
    list(
        sheet,
        "Secret files agents may read",
        &or("secrets", json!([])),
    );
}

/// Every part of a project's policy as rows, in the words of the project settings page. A part
/// the text leaves out shows the value the engine gives it. Inputs: the sheet and the policy
/// field, a JSON text or null.
pub(super) fn policy(sheet: &mut Sheet, value: &Value) {
    const LABEL: &str = "Access rules";
    let held = match value {
        Value::Null => return sheet.say(LABEL, "The app's default"),
        Value::String(text) => serde_json::from_str::<Value>(text).ok(),
        _ => None,
    };
    let Some(Value::Object(policy)) = held else {
        return sheet.unread(LABEL, value);
    };
    sheet.known(
        &policy,
        &[
            "access",
            "network",
            "toolchains",
            "ide_git_hooks",
            "tool_cache",
            "home_caches",
            "ide_agent_files",
            "apply_changes",
            "grants",
            "shared_folders",
        ],
    );
    let or = |key: &str, default: Value| policy.get(key).cloned().unwrap_or(default);
    if let Some(access) = policy.get("access") {
        sheet.say("Access", choice(access, ACCESS));
    }
    let network = or("network", json!("open"));
    sheet.say("Network", choice(&network, NETWORK));
    if let Some(held) = policy.get("toolchains") {
        toolchains(sheet, held);
    }
    match or("ide_git_hooks", json!(false)) {
        Value::Bool(on) => sheet.say(
            "IDE git runs the project's hooks",
            if on { "On" } else { "Off" },
        ),
        other => sheet.unread("IDE git runs the project's hooks", &other),
    }
    for (key, label, default, choices) in [
        (
            "tool_cache",
            "Tool cache for uv and pnpm",
            "shared",
            TOOL_CACHE,
        ),
        (
            "home_caches",
            "Tool caches in agent homes",
            "clear_when_raised",
            HOME_CACHES,
        ),
        (
            "ide_agent_files",
            "IDE changes in agent folders",
            "allow_all",
            AGENT_FILES,
        ),
        ("apply_changes", "Apply access changes", "when_idle", APPLY),
    ] {
        sheet.say(label, choice(&or(key, json!(default)), choices));
    }
    grants(sheet, &or("grants", json!([])));
    shared_folders(sheet, &or("shared_folders", json!({})));
}

/// Where accepted agent work goes, one row for the branch and one for the way it lands.
pub(super) fn landing(sheet: &mut Sheet, value: &Value) {
    let Some(record) = value.as_object() else {
        return sheet.unread("Landing", value);
    };
    sheet.known(record, &["branch", "mode"]);
    match value["branch"].as_str() {
        None | Some("") => sheet.say("Land on", "The branch each agent started from"),
        Some(branch) => sheet.say("Land on", branch),
    }
    sheet.say("Landing", choice(&value["mode"], LANDING));
}

/// The sandbox settings, one row each in the words of their settings page.
pub(super) fn sandbox(sheet: &mut Sheet, value: &Value) {
    let Some(record) = value.as_object() else {
        return sheet.unread("Settings", value);
    };
    let parts = [
        ("linux_sockets", "Linux limited-network sockets", SOCKETS),
        ("linux_supervisor", "Linux call supervisor", SUPERVISOR),
        (
            "linux_strict",
            "Refuse agents without the full Linux sandbox",
            STRICT,
        ),
    ];
    sheet.known(record, &parts.map(|(key, ..)| key));
    for (key, label, choices) in parts {
        if let Some(held) = record.get(key) {
            sheet.say(label, choice(held, choices));
        }
    }
}

/// What the app adds in front of every hook's command.
const HOOK_VARIABLES: &str = "CLAUDE_PLUGIN_ROOT, to the app's copy of the plugin's folder. In Codex also CLAUDE_PROJECT_DIR, to the folder the command starts in.";

/// The events whose matcher Claude Code uses and Codex does not.
const CODEX_UNMATCHED: [&str; 1] = ["Interrupt"];

/// Every hook of a list, one row each for its event, what it matches and whether Codex heeds
/// that, its command as written and its time, then the variables the app sets for them.
/// Inputs: the sheet, the label of a hook that cannot be read and the list.
pub(super) fn hooks(sheet: &mut Sheet, label: &'static str, value: &Value) {
    let Some(entries) = value.as_array() else {
        return sheet.unread(label, value);
    };
    for entry in entries {
        let (Some(record), Some(event), Some(command)) = (
            entry.as_object(),
            entry["event"].as_str(),
            entry["command"].as_str(),
        ) else {
            sheet.unread(label, entry);
            continue;
        };
        sheet.known(record, &["event", "matcher", "command", "timeout"]);
        sheet.say("When", event);
        if !entry["matcher"].is_null() {
            sheet.say("Matching", raw(&entry["matcher"]));
            if CODEX_UNMATCHED.contains(&event) {
                sheet.say(
                    "In Codex",
                    format!("Runs on every {event}. Codex ignores what it matches."),
                );
            }
        }
        sheet.say("Runs", command);
        if !entry["timeout"].is_null() {
            sheet.say("Seconds it may take", raw(&entry["timeout"]));
        }
    }
    if !entries.is_empty() {
        sheet.say("Set before each command", HOOK_VARIABLES);
    }
}

/// Every skill of a list, one row each for its name, the tool and folder it is copied from, the
/// place a link leads to, why it will not be copied and its description. Inputs: the sheet, the
/// label of a skill that cannot be read and the list.
pub(super) fn skills(sheet: &mut Sheet, label: &'static str, value: &Value) {
    let Some(entries) = value.as_array() else {
        return sheet.unread(label, value);
    };
    for entry in entries {
        let texts = ["name", "tool", "folder", "description"].map(|key| entry[key].as_str());
        let (Some(record), [Some(name), Some(tool), Some(folder), Some(says)]) =
            (entry.as_object(), texts)
        else {
            sheet.unread(label, entry);
            continue;
        };
        sheet.known(
            record,
            &[
                "tool",
                "folder",
                "name",
                "description",
                "digest",
                "place",
                "problem",
            ],
        );
        let tool = choice(&json!(tool), TOOLS);
        sheet.say(label, name);
        sheet.say("From", format!("{tool}, folder {folder}"));
        if let Some(place) = entry["place"].as_str() {
            sheet.say("Reached by a link to", place);
        }
        if entry["digest"].is_null() {
            sheet.say(
                "Will not be imported",
                super::skills::why(&entry["problem"]),
            );
        }
        sheet.say("Description", says);
    }
}

/// The rows for a change too large to show. Input: the read of its first page. Output: the
/// rows, none when the read does not hold what they need.
pub(super) fn large(read: &Value) -> Option<Vec<(&'static str, String)>> {
    let large = &read["large"];
    let branch = large["branch"].as_str()?;
    let mut rows = vec![
        ("Goes to the branch", branch.to_owned()),
        (super::words::FILES, read["total"].as_u64()?.to_string()),
    ];
    let kinds = [
        ("Links", "Link", "links", "first_links"),
        ("Programs", "Program", "programs", "first_programs"),
        ("Submodules", "Submodule", "submodules", "first_submodules"),
    ];
    for (many, one, count, first) in kinds {
        let count = large[count].as_u64()?;
        let first = large[first].as_array()?;
        let named = u64::try_from(first.len()).ok()?;
        let words = match count {
            0 => "None".to_owned(),
            _ if named < count => format!("{count}, of which {named} are named here"),
            _ => count.to_string(),
        };
        rows.push((many, words));
        for item in first {
            let words = match (item.as_str(), &item["leads_to"]) {
                (Some(path), _) => path.to_owned(),
                (None, Value::String(to)) => format!("{} leads to {to}", item["path"].as_str()?),
                _ => format!(
                    "{}, and where it leads could not be read",
                    item["path"].as_str()?
                ),
            };
            rows.push((one, words));
        }
    }
    Some(rows)
}
