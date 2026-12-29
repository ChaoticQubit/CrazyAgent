//! The one writer of the servers a launch gives an agent and of the words that name them.
//! Codex is named them by `-c` words, which a project's `.codex/config.toml` cannot replace.

use std::collections::HashSet;
use std::io::{self, Write};
use std::path::Path;

use sdk::Refusal;
use sdk::launch::{Bundle, Runs, Server};
use serde_json::{Map, Value, json};

use super::briefed::toml_text;
use super::channel::tool::SERVER_NAME;

#[cfg(test)]
mod tests;

/// The most servers, skills, hooks and switched-off tools one launch is given.
const SERVERS_MAX: usize = 50;
const SKILLS_MAX: usize = 100;
const HOOKS_MAX: usize = 100;
const OFF_MAX: usize = 256;

const NAME_BYTES_MAX: usize = 64;

/// The file in a Claude Code agent's home its servers are named from.
const CLAUDE_SERVERS: &str = "crazyagent-mcp.json";

/// The seconds a plugin's server has to start, and one call of it to answer, under Codex.
const START_SECONDS: u64 = 60;
const CALL_SECONDS: u64 = 600;

/// The word each harness's launch names an empty server list with, after its flag.
const CLAUDE_NONE: [&str; 2] = ["--mcp-config", "{\"mcpServers\":{}}"];
const CODEX_NONE: [&str; 2] = ["-c", "mcp_servers={}"];

/// Joins what each plugin gives. Input: their bundles. Output: one, or the refusal of a
/// launch past a bound, or with a server name that is malformed, taken or the app's own.
pub(super) fn joined(parts: impl IntoIterator<Item = Bundle>) -> Result<Bundle, Refusal> {
    let mut whole = Bundle::default();
    for part in parts {
        whole.servers.extend(part.servers);
        whole.off.extend(part.off);
        whole.skills.extend(part.skills);
        whole.hooks.extend(part.hooks);
        whole.sections.extend(part.sections);
    }
    let failed = |code: &str| Refusal::Failed {
        code: code.to_owned(),
    };
    if whole.servers.len() > SERVERS_MAX
        || whole.skills.len() > SKILLS_MAX
        || whole.hooks.len() > HOOKS_MAX
        || whole.off.len() > OFF_MAX
    {
        return Err(failed("agents_bundle_too_large"));
    }
    let mut names = HashSet::from([SERVER_NAME]);
    if !whole
        .servers
        .iter()
        .all(|server| named(&server.name) && names.insert(&server.name))
    {
        return Err(failed("agents_bundle_name_refused"));
    }
    Ok(whole)
}

/// Whether a server name is safe as a JSON key, a TOML key and part of a tool name.
fn named(name: &str) -> bool {
    (1..=NAME_BYTES_MAX).contains(&name.len())
        && !name.starts_with('-')
        && name
            .bytes()
            .all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_'))
}

/// One server as each harness reads it.
pub(super) struct Entry {
    pub(super) name: String,
    /// The tools the host knows it has.
    pub(super) tools: Vec<String>,
    /// Its value under Claude Code's `mcpServers`.
    pub(super) claude: Value,
    /// The `key = value` lines of its Codex `mcp_servers` table.
    pub(super) codex: String,
}

impl Entry {
    fn of(server: &Server) -> Self {
        let (claude, codex) = match &server.runs {
            Runs::Command { program, args } => {
                let words: Vec<String> = args.iter().map(|arg| toml_text(arg)).collect();
                (
                    json!({ "command": program, "args": args }),
                    format!(
                        "command = {}\nargs = [{}]\nenv_vars = []\n",
                        toml_text(program),
                        words.join(", ")
                    ),
                )
            }
            Runs::Url(url) => (
                json!({ "type": "http", "url": url }),
                format!("url = {}\n", toml_text(url)),
            ),
        };
        Self {
            name: server.name.clone(),
            tools: Vec::new(),
            claude,
            codex: format!(
                "{codex}startup_timeout_sec = {START_SECONDS}\ntool_timeout_sec = {CALL_SECONDS}\n"
            ),
        }
    }
}

/// Why the servers were not put in a launch.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Unapplied {
    /// The launch words do not name one empty server list.
    Unnamed,
    Unwritten,
}

/// The servers of one launch.
pub(super) struct Servers {
    given: Vec<Entry>,
    /// The names of those whose keys the host cannot hand over.
    left_out: Vec<String>,
}

impl Servers {
    /// Gathers a launch's servers. Inputs: the ask channel's, when the run has one, and the
    /// bundle's. Output: them, those that need a saved key left out.
    pub(super) fn of(channel: Option<Entry>, servers: &[Server]) -> Self {
        let (keyed, plain): (Vec<&Server>, Vec<&Server>) = servers
            .iter()
            .partition(|server| !server.secrets.is_empty());
        Self {
            given: channel
                .into_iter()
                .chain(plain.into_iter().map(Entry::of))
                .collect(),
            left_out: keyed.iter().map(|server| server.name.clone()).collect(),
        }
    }

    /// What the owner reads of them: server and tool names only. Output: the text, empty
    /// for no server.
    pub(super) fn listed(&self) -> String {
        let given = self.given.iter().map(|entry| match entry.tools.is_empty() {
            true => format!("- {}\n", entry.name),
            false => format!("- {}: {}\n", entry.name, entry.tools.join(", ")),
        });
        let left = self
            .left_out
            .iter()
            .map(|name| format!("- {name}: left out, its keys cannot be handed over yet\n"));
        let lines: String = given.chain(left).collect();
        match lines.is_empty() {
            true => lines,
            false => format!("\n## Given at launch\n\n{lines}"),
        }
    }

    /// Names the servers to the harness: Claude Code's word for its empty list becomes the
    /// path of a file only the owner's account reads, and Codex's setting of an empty list
    /// becomes one that holds them. Inputs: whether it is Codex, the agent's worktree and
    /// home and the launch words. Output: nothing, with no server nothing is changed, or why
    /// not.
    pub(super) fn apply(
        &self,
        codex: bool,
        folder: &Path,
        home: &Path,
        words: &mut [String],
    ) -> Result<(), Unapplied> {
        if self.given.is_empty() {
            return Ok(());
        }
        let none = if codex { CODEX_NONE } else { CLAUDE_NONE };
        let mut found = (0..words.len().saturating_sub(1)).filter(|&at| words[at..at + 2] == none);
        let (Some(at), None) = (found.next(), found.next()) else {
            return Err(Unapplied::Unnamed);
        };
        if codex {
            let folder = folder.to_str().ok_or(Unapplied::Unwritten)?;
            words[at + 1] = self.codex_setting(folder);
            return Ok(());
        }
        let file = home.join(CLAUDE_SERVERS);
        let servers: Map<String, Value> = self
            .given
            .iter()
            .map(|entry| (entry.name.clone(), entry.claude.clone()))
            .collect();
        private(&file, &json!({ "mcpServers": servers }).to_string())
            .map_err(|_| Unapplied::Unwritten)?;
        words[at + 1] = file.to_str().ok_or(Unapplied::Unwritten)?.to_owned();
        Ok(())
    }

    /// The `mcp_servers` setting that holds every server, each with the keys a project could
    /// otherwise set for it: that it is on, where it runs and which of its tools it has.
    fn codex_setting(&self, folder: &str) -> String {
        let tables: Vec<String> = self
            .given
            .iter()
            .map(|entry| {
                let mut pairs: Vec<String> = entry.codex.lines().map(str::to_owned).collect();
                pairs.push("enabled = true".to_owned());
                if entry.claude.get("url").is_none() {
                    pairs.push(format!("cwd = {}", toml_text(folder)));
                }
                pairs.push("disabled_tools = []".to_owned());
                if !entry.tools.is_empty() {
                    let tools: Vec<String> =
                        entry.tools.iter().map(|tool| toml_text(tool)).collect();
                    pairs.push(format!("enabled_tools = [{}]", tools.join(", ")));
                }
                format!("{} = {{ {} }}", entry.name, pairs.join(", "))
            })
            .collect();
        format!("mcp_servers={{ {} }}", tables.join(", "))
    }
}

/// Writes a new file that only the owner's account reads, in place of any there.
fn private(file: &Path, text: &str) -> io::Result<()> {
    match std::fs::remove_file(file) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(file)?.write_all(text.as_bytes())
}
