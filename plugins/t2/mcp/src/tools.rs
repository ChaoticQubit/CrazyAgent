use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use sdk::Refusal;
use sdk::generated::mcp::{Tool, ToolState};
use sdk::json::{self, Json};
use sdk::launch::ToolOff;

use crate::rules::refused;
use crate::servers::{Record, Store, record, records};

/// Where each server's switches are stored, before its name.
const KEY: &str = "switch.";
/// The most switches stored, all servers and projects together, which is also the most tools
/// one launch can be told are off.
const SWITCHES_MAX: usize = 256;
const TOOL_BYTES_MAX: usize = 128;
const PROJECT_BYTES_MAX: usize = 256;

/// The app's own tools, each under the name of the server that serves it.
const BUILTIN: [(&str, &str); 1] = [("crazyagent-team", "ask")];

/// The refusal of a stored switch list that does not read back.
const UNREADABLE: &str = "mcp_switches_unreadable";

/// One stored switch: a tool, for one project or for every project, on or off.
struct Switch {
    project: Option<String>,
    tool: String,
    on: bool,
}

fn builtin(server: &str) -> bool {
    BUILTIN.iter().any(|(name, _)| *name == server)
}

fn switch_of(value: &Json) -> Option<Switch> {
    let project = value.field("project")?;
    Some(Switch {
        project: match project.is_null() {
            true => None,
            false => Some(String::from(project.as_text()?)),
        },
        tool: String::from(value.field("tool")?.as_text()?),
        on: value.field("on")?.as_bool()?,
    })
}

fn switches(store: &dyn Store, server: &str) -> Result<Vec<Switch>, Refusal> {
    let Some(bytes) = store.get(&format!("{KEY}{server}"))? else {
        return Ok(Vec::new());
    };
    let value = json::read(&bytes).map_err(|_| refused(UNREADABLE))?;
    let items = value.items().ok_or_else(|| refused(UNREADABLE))?;
    let read: Option<Vec<Switch>> = items.map(switch_of).collect();
    read.ok_or_else(|| refused(UNREADABLE))
}

/// Whether a refusal is that of an unreadable switch list.
fn unreadable(refusal: &Refusal) -> bool {
    matches!(refusal, Refusal::Rejected { code } if code == UNREADABLE)
}

fn save(store: &mut dyn Store, server: &str, switches: &[Switch]) -> Result<(), Refusal> {
    let key = format!("{KEY}{server}");
    if switches.is_empty() {
        return store.remove(&key);
    }
    let list = Json::list(switches.iter().map(|switch| {
        let project = switch.project.as_deref();
        Json::object([
            ("project", project.map_or_else(Json::null, Json::text)),
            ("tool", Json::text(&switch.tool)),
            ("on", Json::bool(switch.on)),
        ])
    }));
    store.put(&key, list.write())
}

/// Whether a tool is on where a project's switch, if any, wins over the app-wide one.
fn on(switches: &[Switch], project: &str, tool: &str) -> bool {
    let at = |scope: Option<&str>| {
        let mut all = switches.iter();
        all.find(|switch| switch.tool == tool && switch.project.as_deref() == scope)
    };
    at(Some(project))
        .or_else(|| at(None))
        .is_none_or(|switch| switch.on)
}

/// The tools a launch is told are off. Inputs: the store, the servers the launch is given and
/// its project. Output: each switched-off tool of those servers and of the app's own.
pub(crate) fn off<'a>(
    store: &dyn Store,
    servers: impl Iterator<Item = &'a str>,
    project: &str,
) -> Result<Vec<ToolOff>, Refusal> {
    let mut found = Vec::new();
    for server in servers.chain(BUILTIN.iter().map(|(server, _)| *server)) {
        let stored = switches(store, server)?;
        let mut tools: Vec<&str> = stored.iter().map(|switch| switch.tool.as_str()).collect();
        tools.sort_unstable();
        tools.dedup();
        let off = tools.into_iter().filter(|tool| !on(&stored, project, tool));
        found.extend(off.map(|tool| ToolOff {
            server: String::from(server),
            tool: String::from(tool),
        }));
    }
    Ok(found)
}

/// The tools of one server a screen offers: those its last check listed, the app's own for
/// its server, and any that already has a switch.
fn offered(server: &str, record: Option<&Record>, stored: &[Switch]) -> Vec<String> {
    let checked = record.and_then(|record| record.check.as_ref());
    let mut names: Vec<String> = checked.map_or_else(Vec::new, |check| check.tools.clone());
    let own = BUILTIN.iter().filter(|(name, _)| *name == server);
    names.extend(own.map(|(_, tool)| String::from(*tool)));
    names.extend(stored.iter().map(|switch| switch.tool.clone()));
    let mut seen = Vec::new();
    names.retain(|name| {
        let new = !seen.contains(name);
        seen.push(name.clone());
        new
    });
    names
}

/// Every tool a screen can switch. Input: the project looked at, none for the app's settings.
/// Output: the app's own tools and those of each server the project has, each with its
/// app-wide switch and the project's own. A server whose stored switches do not read back
/// has one row with an empty tool name instead.
pub(crate) fn list(store: &dyn Store, project: Option<&str>) -> Result<Vec<Tool>, Refusal> {
    let records = records(store)?;
    let own = BUILTIN
        .iter()
        .map(|(server, _)| (String::from(*server), None));
    let shown = records
        .iter()
        .filter(|(_, record)| project.is_none_or(|here| record.project_is(here)));
    let shown = shown.map(|(id, record)| (id.clone(), Some(record)));
    let mut tools = Vec::new();
    for (server, record) in own.chain(shown) {
        let stored = match switches(store, &server) {
            Ok(stored) => stored,
            Err(refusal) if unreadable(&refusal) => {
                tools.push(Tool {
                    server,
                    name: String::new(),
                    on: true,
                    here: None,
                });
                continue;
            }
            Err(refusal) => return Err(refusal),
        };
        for name in offered(&server, record, &stored) {
            let at = |scope: Option<&str>| {
                let mut all = stored.iter();
                let found =
                    all.find(|switch| switch.tool == name && switch.project.as_deref() == scope);
                found.map(|switch| switch.on)
            };
            tools.push(Tool {
                server: server.clone(),
                on: at(None).unwrap_or(true),
                here: project.and_then(|here| at(Some(here))),
                name,
            });
        }
    }
    Ok(tools)
}

fn known(store: &dyn Store, server: &str) -> Result<(), Refusal> {
    match builtin(server) {
        true => Ok(()),
        false => record(store, server).map(drop),
    }
}

/// Switches one tool. Inputs: the store, the server, the project, none for every project, the
/// tool and its state, where inherit drops the switch of that scope. Output: Ok, or the
/// refusal of a server or tool that is not one, or of a switch past the most kept.
pub(crate) fn switch(
    store: &mut dyn Store,
    server: &str,
    project: Option<&str>,
    tool: &str,
    state: ToolState,
) -> Result<(), Refusal> {
    known(store, server)?;
    if tool.is_empty() || tool.len() > TOOL_BYTES_MAX || tool.chars().any(char::is_control) {
        return Err(refused("mcp_tool_invalid"));
    }
    if project.is_some_and(|id| id.is_empty() || id.len() > PROJECT_BYTES_MAX) {
        return Err(refused("mcp_project_invalid"));
    }
    let mut stored = switches(store, server)?;
    let had = stored.len();
    stored.retain(|switch| switch.tool != tool || switch.project.as_deref() != project);
    let replaced = had - stored.len();
    let on = match state {
        ToolState::On => Some(true),
        ToolState::Off => Some(false),
        ToolState::Inherit => None,
    };
    if let Some(on) = on.filter(|on| project.is_some() || !on) {
        let mut all = 0;
        for key in store.keys()? {
            if let Some(other) = key.strip_prefix(KEY) {
                all += match switches(store, other) {
                    Ok(others) => others.len(),
                    Err(refusal) if unreadable(&refusal) => 0,
                    Err(refusal) => return Err(refusal),
                };
            }
        }
        if all.saturating_sub(replaced) >= SWITCHES_MAX {
            return Err(refused("mcp_tool_limit"));
        }
        stored.push(Switch {
            project: project.map(String::from),
            tool: String::from(tool),
            on,
        });
    }
    save(store, server, &stored)
}

/// Drops every switch of one server in one scope, or the whole list when it does not read
/// back. Inputs: the store, the server and the project, none for the app-wide switches.
pub(crate) fn restore(
    store: &mut dyn Store,
    server: &str,
    project: Option<&str>,
) -> Result<(), Refusal> {
    known(store, server)?;
    let mut stored = match switches(store, server) {
        Ok(stored) => stored,
        Err(refusal) if unreadable(&refusal) => return forget(store, server),
        Err(refusal) => return Err(refusal),
    };
    stored.retain(|switch| switch.project.as_deref() != project);
    save(store, server, &stored)
}

/// Drops the switches of a server that was removed.
pub(crate) fn forget(store: &mut dyn Store, server: &str) -> Result<(), Refusal> {
    store.remove(&format!("{KEY}{server}"))
}

#[cfg(test)]
mod tests;
