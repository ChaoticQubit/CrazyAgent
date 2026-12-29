//! Starts an MCP command server once in an agent's sandbox over an empty folder, asks it for
//! its tools and ends it with everything it started.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::Ordering;
use std::thread::sleep;
use std::time::{Duration, Instant};

use crazyagent_plugin_mcp::Listing;
use kernel_processes::exec::{Owner, RunId, Runs};
use kernel_sandbox::policy::AgentNetwork;
use kernel_security::secret::SecretString;
use serde_json::{Value, json};

use super::{SEQ, bundle, reach};
use crate::layout::{Checkout, HostLayout, agent_sandbox_running};
use crate::project_policy::LaunchPaths;
use crate::sdk_exec::{run_key, torn_down};
use crate::sdk_folders::make_folder;

/// How long one check may take from the server's start.
pub(crate) const CHECK_TIME: Duration = Duration::from_secs(10);
const LINE_BYTES_MAX: usize = 1024 * 1024;
const OUTPUT_BYTES_MAX: u64 = 4 * 1024 * 1024;
const PAGES_MAX: u64 = 8;
/// The request ids: the handshake's, then one for each page.
const GREETING: u64 = 1;
const FIRST_PAGE: u64 = 2;
const TOOLS_MAX: usize = 100;
const TOOL_BYTES_MAX: usize = 128;
/// The places in one line a reply is looked for, since a server's other output shares it.
const STARTS_MAX: usize = 4;
const WAIT: Duration = Duration::from_millis(20);
const SYSTEM_PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin";

const SILENT: &str = "it did not answer in time";
const EXITED: &str = "it stopped before it answered";
const FLOODED: &str = "it sent more than a check reads";
const UNREADABLE: &str = "its answer was not a list of tools";
const REFUSED: &str = "it refused the request";
const GONE: &str = "its program is gone";
const HIDDEN: &str = "the check's sandbox can't read its program's folder";
const UNSTARTED: &str = "its program can't be started";
const UNCONFINED: &str = "the sandbox for the check could not be set up";

/// The server one check starts: its program, its arguments, the saved values it is given and
/// the network it may reach.
pub(crate) struct Start {
    pub(crate) program: PathBuf,
    pub(crate) args: Vec<String>,
    pub(crate) keys: Vec<(String, SecretString)>,
    pub(crate) network: AgentNetwork,
}

/// The files of one check, removed when this is dropped. The empty project it runs over is
/// outside the host's own folder, which no sandbox may hold a project in.
struct Folder {
    folder: PathBuf,
    profile: PathBuf,
    project: PathBuf,
}

impl Drop for Folder {
    fn drop(&mut self) {
        torn_down(&self.folder, &self.profile);
        if let Err(error) = fs::remove_dir_all(&self.project)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            eprintln!("server_check_folder_left kind={:?}", error.kind());
        }
    }
}

impl Folder {
    /// The empty copy of the empty project the server is started in.
    fn work(&self) -> PathBuf {
        self.project
            .join(kernel_common::names::CRAZYAGENT_DIRECTORY)
            .join("worktrees")
            .join("check")
    }

    /// An empty run folder under a key no run holds, which the next start sweeps if this
    /// host dies.
    fn new(layout: &HostLayout) -> Result<(Self, u64), &'static str> {
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let key = run_key(std::process::id(), seq);
        let folder = layout.agents().join(&key);
        let profile = layout.profiles().join(format!("exec-{key}.sb"));
        let temp = fs::canonicalize(std::env::temp_dir()).map_err(|_| UNCONFINED)?;
        let project = temp.join(format!("crazyagent-check-{key}"));
        if folder.exists() || profile.exists() || project.exists() {
            return Err(UNCONFINED);
        }
        let made = Self {
            folder,
            profile,
            project,
        };
        let work = made.work();
        let parts = work.ancestors().take_while(|part| *part != made.project);
        let mut parts: Vec<PathBuf> = parts.map(Path::to_path_buf).collect();
        parts.extend([made.project.clone(), made.folder.clone()]);
        parts.reverse();
        parts.extend([
            made.folder.join("home"),
            made.folder.join("tmp"),
            work.join(".git"),
        ]);
        for part in parts {
            make_folder(&part).map_err(|_| UNCONFINED)?;
        }
        Ok((made, seq))
    }
}

/// Checks one server. Inputs: the host's layout, the server and the time it has. Output: the
/// names of its tools, the first [`TOOLS_MAX`] of a longer list, or why the check failed, as
/// the end of a sentence.
pub(crate) fn check(
    layout: &HostLayout,
    start: &Start,
    limit: Duration,
) -> Result<Listing, &'static str> {
    if !start.program.is_file() {
        return Err(GONE);
    }
    let (files, seq) = Folder::new(layout)?;
    let root = files.project.clone();
    let work = files.work();
    let home = files.folder.join("home");
    let tmp = files.folder.join("tmp");
    let run = i64::try_from(seq).unwrap_or(i64::MAX);
    let reach = reach::reach(start.network, run, &[]).map_err(|_| UNCONFINED)?;
    let paths =
        LaunchPaths::for_check().starting(std::iter::once(start.program.as_path()), [&root, &work]);
    let installed = agent_sandbox_running(
        layout,
        &root,
        &work,
        &home,
        &tmp,
        reach.network,
        &files.profile,
        None,
        &paths,
        Checkout::Own,
        None,
        None,
    )
    .map_err(|error| {
        eprintln!("server_check_sandbox_refused {error}");
        UNCONFINED
    })?;
    let folder = start.program.parent().ok_or(UNSTARTED)?;
    if !bundle::opens(&installed, [&root, &work], folder) {
        return Err(HIDDEN);
    }
    let mut server = Command::new(&start.program);
    let mut path = folder.as_os_str().to_owned();
    path.push(":");
    path.push(SYSTEM_PATH);
    server
        .args(&start.args)
        .current_dir(&work)
        .env("PATH", path)
        .env("HOME", &home)
        .env("TMPDIR", &tmp);
    if let Some(proxy) = &reach.proxy {
        for (name, value) in kernel_sandbox::model_proxy::variables(proxy.port()) {
            server.env(name, value);
        }
    }
    for (name, value) in &start.keys {
        server.env(name, value.expose());
    }
    let mut command = installed.wrap(&server).map_err(|_| UNSTARTED)?;
    let runs = Runs::default();
    let owner = Owner(1);
    let run = runs
        .start(owner, &mut command, installed.launcher(), true)
        .map_err(|_| UNSTARTED)?;
    let mut talk = Talk {
        runs: &runs,
        owner,
        run,
        from: 0,
        unread: Vec::new(),
        deadline: Instant::now() + limit,
    };
    let found = talk.tools();
    if runs.stop(owner, run).is_err() {
        eprintln!("server_check_stop_unconfirmed");
    }
    let tools = found?;
    let named_a_key = |tool: &String| {
        let mut keys = start.keys.iter();
        keys.any(|(_, value)| tool.contains(value.expose()))
    };
    if tools.tools.iter().any(named_a_key) {
        return Err(UNREADABLE);
    }
    Ok(tools)
}

/// One entry of a tool list, of which only the name is read.
#[derive(serde::Deserialize)]
struct Listed {
    name: String,
}

/// The exchange with one started server, under the check's deadline and output bound.
struct Talk<'r> {
    runs: &'r Runs,
    owner: Owner,
    run: RunId,
    from: u64,
    unread: Vec<u8>,
    deadline: Instant,
}

impl Talk<'_> {
    /// The tools the server lists, a page at a time, until the most that are kept or read.
    fn tools(&mut self) -> Result<Listing, &'static str> {
        self.greet()?;
        let mut found = Vec::new();
        let mut after = None;
        for page in 0..PAGES_MAX {
            let (names, next) = self.page(FIRST_PAGE + page, after)?;
            found.extend(names);
            after = next;
            if after.is_none() || found.len() >= TOOLS_MAX {
                break;
            }
        }
        let cut = after.is_some() || found.len() > TOOLS_MAX;
        found.truncate(TOOLS_MAX);
        Ok(Listing { tools: found, cut })
    }

    /// The handshake the protocol asks for before any other request.
    fn greet(&mut self) -> Result<(), &'static str> {
        let client = json!({"name": "crazyagent", "version": env!("CARGO_PKG_VERSION")});
        let params =
            json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": client});
        self.request(GREETING, "initialize", params)?;
        self.say(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
    }

    /// One page of the list: its names, and where the next page starts when there is one.
    fn page(
        &mut self,
        id: u64,
        after: Option<Value>,
    ) -> Result<(Vec<String>, Option<Value>), &'static str> {
        let params = after.map_or_else(|| json!({}), |cursor| json!({ "cursor": cursor }));
        let mut result = self.request(id, "tools/list", params)?;
        let next = result.get_mut("nextCursor").map(Value::take);
        let listed = result.get_mut("tools").map(Value::take).unwrap_or_default();
        let listed: Vec<Listed> = serde_json::from_value(listed).map_err(|_| UNREADABLE)?;
        let names = listed.into_iter().map(|tool| shown(tool.name));
        Ok((
            names.collect::<Result<_, _>>()?,
            next.filter(Value::is_string),
        ))
    }

    fn request(&mut self, id: u64, method: &str, params: Value) -> Result<Value, &'static str> {
        self.say(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))?;
        self.answer(id)
    }

    fn say(&self, message: &Value) -> Result<(), &'static str> {
        let mut line = message.to_string().into_bytes();
        line.push(b'\n');
        self.runs
            .write(self.owner, self.run, &line)
            .map_err(|_| EXITED)
    }

    /// The result of the reply to one request, every other line skipped.
    fn answer(&mut self, id: u64) -> Result<Value, &'static str> {
        loop {
            let line = self.line()?;
            let Some(reply) = reply_to(&line, id) else {
                continue;
            };
            if reply.get("error").is_some() {
                return Err(REFUSED);
            }
            let result = reply.get("result").filter(|result| result.is_object());
            return result.cloned().ok_or(UNREADABLE);
        }
    }

    fn line(&mut self) -> Result<Vec<u8>, &'static str> {
        loop {
            if Instant::now() >= self.deadline {
                return Err(SILENT);
            }
            if let Some(end) = self.unread.iter().position(|&byte| byte == b'\n') {
                return Ok(self.unread.drain(..=end).collect());
            }
            if self.unread.len() > LINE_BYTES_MAX {
                return Err(FLOODED);
            }
            let read = self
                .runs
                .read(self.owner, self.run, self.from)
                .map_err(|_| EXITED)?;
            if read.dropped > 0 || read.next > OUTPUT_BYTES_MAX {
                return Err(FLOODED);
            }
            self.from = read.next;
            if read.data.is_empty() {
                if read.ended {
                    return Err(EXITED);
                }
                sleep(WAIT);
            }
            self.unread.extend_from_slice(&read.data);
        }
    }
}

/// The reply with an id in one line of output, which may hold other text before it.
fn reply_to(line: &[u8], id: u64) -> Option<Value> {
    let starts = line.windows(2).enumerate();
    let starts = starts.filter(|(_, pair)| *pair == b"{\"").take(STARTS_MAX);
    for (at, _) in starts {
        let mut values = serde_json::Deserializer::from_slice(&line[at..]).into_iter::<Value>();
        let Some(Ok(value)) = values.next() else {
            continue;
        };
        if value.get("method").is_none() && value.get("id").and_then(Value::as_u64) == Some(id) {
            return Some(value);
        }
    }
    None
}

/// A tool's name, taken only when it is one line of visible text short enough to switch.
fn shown(name: String) -> Result<String, &'static str> {
    let visible = !name.contains(char::is_control) && !ui::hidden_text(&name);
    match name.len() {
        1..=TOOL_BYTES_MAX if visible => Ok(name),
        _ => Err(UNREADABLE),
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests;
