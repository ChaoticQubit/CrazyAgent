//! The one writer of what a launch gives an agent and of the words that name it.
//! Codex is named them by `-c` words, which a project's `.codex/config.toml` cannot replace.

use std::collections::HashSet;
use std::io::{self, Write};
use std::path::Path;

use kernel_sandbox::grants::reserved_port;
use kernel_sandbox::net::{SandboxNetwork, SandboxRemote};
use kernel_sandbox::policy::AgentNetwork;
use kernel_sandbox::ports::{BRIDGE_PORT_MIN, REMOTES_MAX};
use kernel_sandbox::profile::installed::InstalledSandbox;
use kernel_security::secret::{SecretString, Zeroizing};
use sdk::Refusal;
use sdk::launch::{Bundle, Runs, Server, ToolOff};
use serde_json::{Value, json};

use super::briefed::{WORD_BYTES_MAX, toml_text};
use super::channel::tool::SERVER_NAME;
use super::reach::Reach;
use super::relay::Guarded;

mod codex_hooks;
pub(super) mod codex_skills;
#[cfg(all(test, unix))]
mod codex_skills_tests;
mod guarded;
#[cfg(all(test, unix))]
mod guarded_tests;
#[cfg(all(test, target_os = "macos"))]
mod hooks_tests;
#[cfg(all(test, unix))]
mod import_store_tests;
#[cfg(all(test, unix))]
mod import_tests;
mod keys;
#[cfg(all(test, unix))]
mod keys_tests;
#[cfg(test)]
mod launch_tests;
#[cfg(all(test, unix))]
mod mcp_tests;
#[cfg(all(test, unix))]
mod memory_tests;
mod packs;
#[cfg(all(test, unix))]
mod skills_tests;
#[cfg(test)]
mod tests;

pub(super) use keys::KeyFiles;
use keys::{Keyed, Under};
pub(super) use packs::Packs;

/// The most servers, skills, hooks and switched-off tools one launch is given.
const SERVERS_MAX: usize = 50;
const SKILLS_MAX: usize = 100;
const HOOKS_MAX: usize = 100;
const OFF_MAX: usize = 256;

/// Server names Claude Code keeps for its own and does not load.
const CLAUDE_RESERVED: [&str; 3] = ["workspace", "claude-in-chrome", "computer-use"];

/// What Claude Code reads as the end of a skill's header wherever it stands, and then lists
/// no such skill.
const HEADER_END: &str = "---";

/// What Claude Code replaces with a variable's value in a server's program, arguments and
/// address.
const VARIABLE: &str = "${";

const NAME_BYTES_MAX: usize = 64;
const TOOL_BYTES_MAX: usize = 128;
const COMMAND_BYTES_MAX: usize = 4096;

/// The most instruction sections of one launch and their bytes together: the lists of
/// memories, skills, tools and memory tools a plugin keeps within 13, 8, 3 and a half KB.
const SECTIONS_MAX: usize = 16;
const SECTION_BYTES_MAX: usize = 32 * 1024;

/// Claude Code's flag before the tools an agent may not use.
const CLAUDE_DENIED: &str = "--disallowedTools";

/// The file in a Claude Code agent's home its servers are named from.
const CLAUDE_SERVERS: &str = "crazyagent-mcp.json";

/// The seconds a plugin's server has to start, and one call of it to answer, under Codex.
const START_SECONDS: u64 = 60;
const CALL_SECONDS: u64 = 600;

/// The file in a Codex agent's home its servers' values are read from.
const CODEX_SETTINGS: &str = "config.toml";

/// The word each harness's launch names an empty server list with, after its flag.
const CLAUDE_NONE: [&str; 2] = ["--mcp-config", "{\"mcpServers\":{}}"];
const CODEX_NONE: [&str; 2] = ["-c", "mcp_servers={}"];

/// Joins what each plugin gives. Input: their bundles. Output: one, or the refusal of a
/// launch past a bound, with a name that is malformed, taken, the app's own or one a harness
/// drops, or with text that holds hidden characters, a line break where one line is meant, a
/// variable for Claude Code to fill in or nothing where a harness needs words.
pub(super) fn joined(parts: impl IntoIterator<Item = Bundle>) -> Result<Bundle, Refusal> {
    let mut whole = Bundle::default();
    for part in parts {
        whole.servers.extend(part.servers);
        whole.off.extend(part.off);
        whole.skills.extend(part.skills);
        whole.hooks.extend(part.hooks);
        whole.sections.extend(part.sections);
    }
    let failed = |code: &str| {
        Err(Refusal::Failed {
            code: code.to_owned(),
        })
    };
    let texts: usize = whole
        .sections
        .iter()
        .map(|section| section.title.len() + section.text.len())
        .sum();
    if whole.servers.len() > SERVERS_MAX
        || whole.skills.len() > SKILLS_MAX
        || whole.hooks.len() > HOOKS_MAX
        || whole.off.len() > OFF_MAX
        || whole.sections.len() > SECTIONS_MAX
        || texts > SECTION_BYTES_MAX
        || whole
            .hooks
            .iter()
            .any(|hook| hook.command.len() > COMMAND_BYTES_MAX)
    {
        return failed("agents_bundle_too_large");
    }
    let mut names = HashSet::from([SERVER_NAME]);
    names.extend(CLAUDE_RESERVED);
    let mut skills = HashSet::new();
    if !whole
        .servers
        .iter()
        .all(|server| named(&server.name) && names.insert(&server.name))
        || !whole.skills.iter().all(|skill| {
            named(&skill.name) && !skill.name.contains(HEADER_END) && skills.insert(&skill.name)
        })
        || !whole
            .off
            .iter()
            .all(|off| (1..=TOOL_BYTES_MAX).contains(&off.tool.len()) && one_line(&off.tool))
        || !whole.hooks.iter().all(|hook| {
            (1..=NAME_BYTES_MAX).contains(&hook.event.len())
                && hook.event.bytes().all(|byte| byte.is_ascii_alphabetic())
        })
    {
        return failed("agents_bundle_name_refused");
    }
    let titles = whole.sections.iter().map(|section| section.title.as_str());
    let matchers = whole
        .hooks
        .iter()
        .filter_map(|hook| hook.matcher.as_deref());
    let mut lines = whole.skills.iter().map(|skill| skill.line.as_str());
    let mut run = whole.servers.iter().flat_map(run_words);
    if shown(&whole).any(ui::hidden_text)
        || !titles.chain(matchers).all(one_line)
        || lines.any(|line| line.trim().is_empty() || line.contains(HEADER_END))
        || run.any(|word| word.contains(VARIABLE))
    {
        return failed("agents_bundle_text_refused");
    }
    Ok(whole)
}

/// Whether a text stays on the line it is written on.
fn one_line(text: &str) -> bool {
    !text
        .chars()
        .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
}

/// The words a server is run or reached by: its program and arguments, or its address.
fn run_words(server: &Server) -> Vec<&str> {
    match &server.runs {
        Runs::Command { program, args } => std::iter::once(program)
            .chain(args)
            .map(String::as_str)
            .collect(),
        Runs::Url(url) => vec![url.as_str()],
    }
}

/// Every text of a bundle that is shown or handed on, names already checked aside.
fn shown(bundle: &Bundle) -> impl Iterator<Item = &str> {
    let servers = bundle.servers.iter().flat_map(run_words);
    let off = bundle.off.iter().map(|off| off.tool.as_str());
    let skills = bundle.skills.iter().map(|skill| skill.line.as_str());
    let hooks = bundle
        .hooks
        .iter()
        .flat_map(|hook| std::iter::once(hook.command.as_str()).chain(hook.matcher.as_deref()));
    let sections = bundle
        .sections
        .iter()
        .flat_map(|section| [section.title.as_str(), section.text.as_str()]);
    servers
        .chain(off)
        .chain(skills)
        .chain(hooks)
        .chain(sections)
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
    /// The launch words do not have the place a part is named at.
    Unnamed,
    Unwritten,
    /// A word would be longer than one argument can be.
    TooLong,
    /// The home's path cannot be written into a hook's command.
    HooksPath,
    /// The folder hooks are copied to is not the owner's alone, or cannot be made.
    HooksUnsafe,
    /// An approved hook cannot be copied, or the harness has no event for it.
    HookUnplaced,
    /// A skill folder of the project cannot be read to its end, so its skills cannot all be
    /// switched off.
    ProjectSkills,
}

/// The servers of one launch.
pub(super) struct Servers {
    given: Vec<Entry>,
    /// The saved values of those that are given keys.
    keys: Vec<Keyed>,
    /// Those reached by address whose keys stay with the host.
    guarded: Vec<Guarded>,
    /// The names of those not given, each with why.
    left_out: Vec<(String, &'static str)>,
    /// The tools switched off.
    off: Vec<ToolOff>,
}

impl Servers {
    /// Gathers a launch's servers. Inputs: the ask channel's, when the run has one, the
    /// bundle's, whether it is Codex, and the reader of a saved value by server and the
    /// name it is stored under. Output: them, those whose program is gone or one of whose
    /// keys has no value left out.
    pub(super) fn of(
        channel: Option<Entry>,
        servers: &[Server],
        codex: bool,
        value: impl Fn(&Server, &str) -> Option<SecretString>,
    ) -> Self {
        let mut given: Vec<Entry> = channel.into_iter().collect();
        let mut left_out = Vec::new();
        let mut keys = Vec::new();
        let mut guarded = Vec::new();
        for server in servers {
            let gone = matches!(&server.runs, Runs::Command { program, .. }
                if Path::new(program).is_absolute() && !Path::new(program).is_file());
            if gone {
                left_out.push((server.name.clone(), "its program is gone"));
                continue;
            }
            let values: Option<Vec<_>> = server
                .secrets
                .iter()
                .map(|key| {
                    let kept = key.kept.as_deref()?;
                    Some((key.name.clone(), value(server, kept)?))
                })
                .collect();
            let Some(values) = values else {
                left_out.push((server.name.clone(), "a key it needs is not saved"));
                continue;
            };
            if let (Runs::Url(url), false) = (&server.runs, values.is_empty()) {
                guarded.push(Guarded {
                    name: server.name.clone(),
                    url: url.clone(),
                    keys: values,
                });
                given.push(Entry::of(server));
                continue;
            }
            let filled = |(_, value): &(String, SecretString)| value.expose().contains(VARIABLE);
            if !codex && values.iter().any(filled) {
                let why = "a key of it holds text Claude Code would fill in";
                left_out.push((server.name.clone(), why));
                continue;
            }
            if !values.is_empty() {
                keys.push(Keyed {
                    server: server.name.clone(),
                    under: Under::Variables,
                    values,
                });
            }
            given.push(Entry::of(server));
        }
        Self {
            given,
            keys,
            guarded,
            left_out,
            off: Vec::new(),
        }
    }

    /// Leaves out each command server whose program's folder the run's sandbox opens no
    /// read of. Inputs: the bundle's servers and whether a folder can be read. Output: the
    /// servers left.
    pub(super) fn read_by(mut self, servers: &[Server], reads: impl Fn(&Path) -> bool) -> Self {
        for server in servers {
            let Runs::Command { program, .. } = &server.runs else {
                continue;
            };
            let folder = Path::new(program).parent();
            if folder.is_some_and(&reads) {
                continue;
            }
            let held = self.given.len();
            self.given.retain(|entry| entry.name != server.name);
            if self.given.len() < held {
                let why = "agents can't read its program's folder";
                self.left_out.push((server.name.clone(), why));
            }
        }
        self
    }

    /// The plugins' servers that are given, without the app's own. Input: the bundle's servers.
    /// Output: those of them that are not left out.
    pub(super) fn plugged<'a>(&'a self, servers: &'a [Server]) -> impl Iterator<Item = &'a Server> {
        servers
            .iter()
            .filter(|server| self.given.iter().any(|entry| entry.name == server.name))
    }

    /// The programs of the plugins' command servers that are given. Input: the bundle's
    /// servers. Output: their programs.
    pub(super) fn programs<'a>(&'a self, servers: &'a [Server]) -> impl Iterator<Item = &'a Path> {
        self.plugged(servers)
            .filter_map(|server| match &server.runs {
                Runs::Command { program, .. } => Some(Path::new(program)),
                Runs::Url(_) => None,
            })
    }

    /// Leaves out each server by URL the run's network does not reach, so approving one
    /// opens nothing the project closed: none under None, and else https, or an address of
    /// this computer [`Self::opening`] can open, at port 443 unless the choice is Open.
    /// Input: the project's choice, none for Full access, which bounds no network. Output:
    /// the servers left.
    pub(super) fn reached(mut self, choice: Option<AgentNetwork>) -> Self {
        let Some(choice) = choice else {
            return self;
        };
        let left_out = &mut self.left_out;
        self.given.retain(|entry| {
            let Some(url) = entry.claude.get("url").and_then(Value::as_str) else {
                return true;
            };
            let carried = carries(url, choice);
            if !carried {
                left_out.push((
                    entry.name.clone(),
                    "the project's network choice does not reach its address",
                ));
            }
            carried
        });
        self
    }

    /// Opens a sandbox to the port of each given server on this computer, and has that
    /// address reached without the proxy. A server past the ports a sandbox holds is left
    /// out. Input: the reach of a sandboxed run. Output: the servers left.
    pub(super) fn opening(mut self, reach: &mut Reach) -> Self {
        let SandboxNetwork::Only(remotes) = &mut reach.network else {
            return self;
        };
        let (direct, left_out) = (&mut reach.direct, &mut self.left_out);
        self.given.retain(|entry| {
            let url = entry.claude.get("url").and_then(Value::as_str);
            let Some(port) = url.and_then(local_port) else {
                return true;
            };
            let remote = SandboxRemote::Loopback(port);
            if !remotes.contains(&remote) {
                if remotes.len() >= REMOTES_MAX {
                    let why = "too many ports of this computer are open already";
                    left_out.push((entry.name.clone(), why));
                    return false;
                }
                remotes.push(remote);
            }
            *direct = true;
            true
        });
        self
    }

    /// Switches tools off. Input: the bundle's switches. Output: the servers with them.
    pub(super) fn switched(mut self, off: &[ToolOff]) -> Self {
        self.off = off.to_vec();
        self
    }

    /// The tools switched off on one server.
    fn off_of<'a>(&'a self, server: &'a str) -> impl Iterator<Item = &'a str> {
        self.off
            .iter()
            .filter(move |off| off.server == server)
            .map(|off| off.tool.as_str())
    }

    /// What the owner reads of the launch: server, tool, skill and hook names only. Input:
    /// the skills and hooks. Output: the text, empty when nothing was given.
    pub(super) fn listed(&self, packs: &Packs) -> String {
        let given = self.given.iter().map(|entry| {
            let tools = match entry.tools.is_empty() {
                true => String::new(),
                false => format!(": {}", entry.tools.join(", ")),
            };
            let off: Vec<&str> = self.off_of(&entry.name).collect();
            let off = match off.is_empty() {
                true => String::new(),
                false => format!(" (off: {})", off.join(", ")),
            };
            format!("- {}{tools}{off}\n", entry.name)
        });
        let left = self
            .left_out
            .iter()
            .map(|(name, why)| format!("- {name}: left out, {why}\n"));
        let packs = packs.lines.iter().map(|line| format!("{line}\n"));
        let lines: String = given.chain(left).chain(packs).collect();
        match lines.is_empty() {
            true => lines,
            false => format!("\n## Given at launch\n\n{lines}"),
        }
    }

    /// Names the servers to the harness: Claude Code's word for its empty list becomes the
    /// path of a file only the owner's account reads, and Codex's setting of an empty list
    /// becomes one that holds them. Saved values go to files of the home only the owner's
    /// account reads, never to a word. Inputs: whether it is Codex, the agent's worktree and
    /// home and the launch words. Output: the files that hold values, which go when it is
    /// dropped, or why not; with no server nothing is changed.
    pub(super) fn apply(
        &self,
        codex: bool,
        folder: &Path,
        home: &Path,
        words: &mut Vec<String>,
    ) -> Result<KeyFiles, Unapplied> {
        let mut files = KeyFiles::default();
        if self.given.is_empty() {
            return Ok(files);
        }
        let keyed: Vec<&Keyed> = self
            .keys
            .iter()
            .filter(|keyed| self.given.iter().any(|entry| entry.name == keyed.server))
            .collect();
        let none = if codex { CODEX_NONE } else { CLAUDE_NONE };
        let mut found = (0..words.len().saturating_sub(1)).filter(|&at| words[at..at + 2] == none);
        let (Some(at), None) = (found.next(), found.next()) else {
            return Err(Unapplied::Unnamed);
        };
        if codex {
            let folder = folder.to_str().ok_or(Unapplied::Unwritten)?;
            let setting = self.codex_setting(folder);
            if setting.len() > WORD_BYTES_MAX {
                return Err(Unapplied::TooLong);
            }
            words[at + 1] = setting;
            if !keyed.is_empty() {
                let file = home.join(CODEX_SETTINGS);
                files.0.push(file.clone());
                private(&file, keys::codex_tables(&keyed).as_slice())
                    .map_err(|_| Unapplied::Unwritten)?;
            }
            return Ok(files);
        }
        let file = home.join(CLAUDE_SERVERS);
        if !keyed.is_empty() {
            files.0.push(file.clone());
        }
        private(&file, self.claude_servers(&keyed).as_slice()).map_err(|_| Unapplied::Unwritten)?;
        words[at + 1] = file.to_str().ok_or(Unapplied::Unwritten)?.to_owned();
        let denied: Vec<String> = self
            .given
            .iter()
            .flat_map(|entry| {
                self.off_of(&entry.name)
                    .map(|tool| format!("mcp__{}__{}", entry.name, claude_tool(tool)))
            })
            .collect();
        if !denied.is_empty() {
            let at = words
                .iter()
                .position(|word| word == CLAUDE_DENIED)
                .ok_or(Unapplied::Unnamed)?;
            words.splice(at + 1..at + 1, denied);
        }
        Ok(files)
    }

    /// Claude Code's file of servers. Input: the values of those that have keys. Output: the
    /// text, wiped when dropped.
    fn claude_servers(&self, keyed: &[&Keyed]) -> Zeroizing<Vec<u8>> {
        let entries: Vec<(String, String)> = self
            .given
            .iter()
            .map(|entry| {
                (
                    Value::from(entry.name.as_str()).to_string(),
                    entry.claude.to_string(),
                )
            })
            .collect();
        let room: usize = entries
            .iter()
            .map(|(name, value)| name.len() + value.len() + 2)
            .sum();
        let mut out = Zeroizing::new(Vec::with_capacity(room + keys::room(keyed) + 32));
        out.extend_from_slice(br#"{"mcpServers":{"#);
        for (at, ((name, value), entry)) in entries.iter().zip(&self.given).enumerate() {
            if at > 0 {
                out.push(b',');
            }
            out.extend_from_slice(name.as_bytes());
            out.push(b':');
            match keyed.iter().find(|keyed| keyed.server == entry.name) {
                None => out.extend_from_slice(value.as_bytes()),
                Some(keyed) => {
                    let open = value.strip_suffix('}').expect("a server is an object");
                    out.extend_from_slice(open.as_bytes());
                    keys::claude_member(&mut out, keyed);
                    out.push(b'}');
                }
            }
        }
        out.extend_from_slice(b"}}");
        out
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
                let off: Vec<String> = self.off_of(&entry.name).map(toml_text).collect();
                pairs.push(format!("disabled_tools = [{}]", off.join(", ")));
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

/// Whether a run reads a folder: any folder without a sandbox, else one that resolves to a
/// place under a system folder, a folder the sandbox was given or the project. Judged on
/// macOS only; elsewhere every folder counts as read.
pub(super) fn opens(installed: &InstalledSandbox, project: [&Path; 2], folder: &Path) -> bool {
    if installed.is_unconfined() || !cfg!(target_os = "macos") {
        return true;
    }
    let Ok(real) = kernel_sandbox::paths::canonical(folder) else {
        return false;
    };
    project.iter().any(|root| real.starts_with(root)) || installed.sandbox().reads(&real)
}

/// Whether a sandboxed run reaches a server's address under a network choice.
fn carries(url: &str, choice: AgentNetwork) -> bool {
    let Ok(parsed) = url::Url::parse(url) else {
        return false;
    };
    let port = match choice {
        AgentNetwork::None => false,
        AgentNetwork::Https => parsed.port_or_known_default() == Some(443),
        AgentNetwork::Open => true,
    };
    let this_computer = match parsed.host() {
        Some(url::Host::Domain(name)) => name.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(address)) => address.is_loopback(),
        Some(url::Host::Ipv6(address)) => address.is_loopback(),
        None => return false,
    };
    match this_computer {
        true => port && local_port(url).is_some(),
        false => port && parsed.scheme() == "https",
    }
}

/// The port a sandbox is opened to for an address of this computer: one written as
/// `localhost`, `127.0.0.1` or `::1`. Never a port [`reserved_port`] keeps, none on Windows, whose sandbox reaches nothing on this computer, and on Linux only a port
/// a bridge carries.
fn local_port(url: &str) -> Option<u16> {
    if cfg!(windows) {
        return None;
    }
    let address = url::Url::parse(url).ok()?;
    let here = match address.host()? {
        url::Host::Domain(name) => name.eq_ignore_ascii_case("localhost"),
        url::Host::Ipv4(v4) => v4 == std::net::Ipv4Addr::LOCALHOST,
        url::Host::Ipv6(v6) => v6.is_loopback(),
    };
    let lowest = if cfg!(target_os = "linux") {
        BRIDGE_PORT_MIN
    } else {
        0
    };
    address
        .port_or_known_default()
        .filter(|&port| here && port >= lowest && !reserved_port(port))
}

/// A tool's name as Claude Code writes it in a rule: one `_` for each UTF-16 unit of any
/// other character.
fn claude_tool(tool: &str) -> String {
    tool.chars()
        .flat_map(
            |c| match c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                true => std::iter::repeat_n(c, 1),
                false => std::iter::repeat_n('_', c.len_utf16()),
            },
        )
        .collect()
}

/// Writes a new file that only the owner's account reads, in place of any there.
fn private(file: &Path, text: impl AsRef<[u8]>) -> io::Result<()> {
    if let Err(refused) = std::fs::remove_file(file)
        && refused.kind() != io::ErrorKind::NotFound
    {
        return Err(refused);
    }
    let mut fresh = std::fs::OpenOptions::new();
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut fresh, 0o600);
    let mut made = fresh.create_new(true).write(true).open(file)?;
    made.write_all(text.as_ref())
}
