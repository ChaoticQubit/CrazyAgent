#![no_std]
#![forbid(unsafe_code)]
//! The owner's MCP servers.

extern crate alloc;

mod checks;
mod launch;
mod rules;
mod secrets;
mod servers;
mod tools;

use alloc::string::String;
use alloc::vec::Vec;

use sdk::Refusal;
use sdk::generated::mcp::{Draft, McpChanged, Serve, Server, Tool, ToolState, emit_mcp_changed};
use sdk::generated::storage;
use sdk::launch::{Asked, Bundle};

use crate::servers::{Form, Store};

/// The plugin's server for the `mcp` stem.
pub struct Mcp;

/// The served provider the host's generated `served()` names for the `mcp` stem.
pub static MCP: Mcp = Mcp;

/// What the plugin's `launch` gives one agent. Inputs: the host bound to this plugin and
/// the launch. Output: the approved servers, or the store's refusal.
pub fn launch(host: &dyn sdk::Host, asked: &Asked<'_>) -> Result<Bundle, Refusal> {
    launch::given(&Live(host), asked)
}

/// Whether no agent is given a port of this computer, as an address is judged when saved.
pub fn port_kept(port: u16) -> bool {
    rules::port_kept(port)
}

/// Whether a server can be saved at this address with keys, which every launch then sends
/// there and nowhere else.
pub fn takes_keys(url: &str) -> bool {
    rules::form(None, Some(url)).is_ok() && rules::keyed(url).is_ok()
}

/// Records that a key's value was stored. Inputs: the host bound to this plugin, the server
/// and the name the value is stored under. The caller tells the screens.
pub fn key_stored(host: &dyn sdk::Host, id: &str, kept: &str) -> Result<(), Refusal> {
    secrets::stored(&mut Live(host), id, kept)
}

/// Every saved key of a server reached by address: the server, its address and the name the
/// value is stored under. Input: the host bound to this plugin.
pub fn addressed(host: &dyn sdk::Host) -> Result<Vec<(String, String, String)>, Refusal> {
    secrets::addressed(&Live(host))
}

/// Records whether a saved value is too short to be sent to an address. Inputs: the host bound
/// to this plugin, the server, the name the value is stored under and the finding. Output:
/// whether that changed. The caller tells the screens.
pub fn key_measured(
    host: &dyn sdk::Host,
    id: &str,
    kept: &str,
    short: bool,
) -> Result<bool, Refusal> {
    secrets::measured(&mut Live(host), id, kept, short)
}

/// Every name a server's values may be stored under, each with whether it is saved.
pub fn kept(host: &dyn sdk::Host, id: &str) -> Vec<(String, bool)> {
    secrets::kept(&Live(host), id)
}

/// A server waiting to be started once, as the owner approved it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Taken {
    pub runs: Vec<String>,
    /// Each key's name and the name its value is stored under, none when not saved.
    pub keys: Vec<(String, Option<String>)>,
    /// The number this check alone has.
    pub check: u64,
    /// The one project the server is for, none for every project.
    pub project: Option<String>,
}

/// The tools one check found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Listing {
    pub tools: Vec<String>,
    /// Whether the server has more tools than these.
    pub cut: bool,
}

/// The command server waiting to be started for its check. Inputs: the host bound to this
/// plugin and the server. Output: it, none when no check of it is waiting, or the store's
/// refusal.
pub fn taken(host: &dyn sdk::Host, id: &str) -> Result<Option<Taken>, Refusal> {
    checks::taken(&Live(host), id)
}

/// Records what a check found. Inputs: the host bound to this plugin, the server, the check's
/// number and the tools or the reason the check failed. The caller tells the screens.
pub fn checked(
    host: &dyn sdk::Host,
    id: &str,
    check: u64,
    found: Result<Listing, String>,
) -> Result<(), Refusal> {
    checks::finish(&mut Live(host), id, check, found)
}

/// Ends every check a stopped host left running. Input: the host bound to this plugin.
pub fn abandon_checks(host: &dyn sdk::Host) -> Result<(), Refusal> {
    checks::abandon(&mut Live(host))
}

struct Live<'a>(&'a dyn sdk::Host);

impl Store for Live<'_> {
    fn get(&self, key: &str) -> Result<Option<Vec<u8>>, Refusal> {
        storage::get(self.0, key.into())
    }

    fn put(&mut self, key: &str, value: Vec<u8>) -> Result<(), Refusal> {
        storage::put(self.0, key.into(), value)
    }

    fn remove(&mut self, key: &str) -> Result<(), Refusal> {
        storage::remove(self.0, key.into()).map(drop)
    }

    fn keys(&self) -> Result<Vec<String>, Refusal> {
        let mut all = Vec::new();
        let mut after = None;
        loop {
            let page = storage::keys(self.0, after)?;
            after = page.keys.last().cloned();
            all.extend(page.keys);
            if !page.more || after.is_none() {
                return Ok(all);
            }
        }
    }
}

/// Tells the screens a server changed, once the change is stored.
fn told(host: &dyn sdk::Host, done: Result<(), Refusal>) -> Result<(), Refusal> {
    done?;
    emit_mcp_changed(host, &McpChanged { changed: true })
}

impl Serve for Mcp {
    /// Serves mcp.servers.
    fn servers(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        project: Option<String>,
    ) -> Result<Vec<Server>, Refusal> {
        servers::list(&Live(host), project.as_deref())
    }

    /// Serves mcp.add.
    fn add(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        id: String,
        project: Option<String>,
        draft: Draft,
    ) -> Result<(), Refusal> {
        told(host, servers::add(&mut Live(host), &id, project, draft))
    }

    /// Serves mcp.change.
    fn change(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        id: String,
        draft: Draft,
        version: u64,
    ) -> Result<(), Refusal> {
        told(host, servers::change(&mut Live(host), &id, draft, version))
    }

    /// Serves mcp.remove.
    fn remove(&self, host: &dyn sdk::Host, _: &'static str, id: String) -> Result<(), Refusal> {
        let removed = servers::remove(&mut Live(host), &id);
        told(
            host,
            removed.and_then(|()| tools::forget(&mut Live(host), &id)),
        )
    }

    /// Serves mcp.set_on.
    fn set_on(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        id: String,
        project: Option<String>,
        on: bool,
    ) -> Result<(), Refusal> {
        told(
            host,
            servers::set_on(&mut Live(host), &id, project.as_deref(), on),
        )
    }

    /// Serves mcp.approve.
    fn approve(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        id: String,
        runs: Option<Vec<String>>,
        url: Option<String>,
        keys: Vec<String>,
        project: Option<String>,
        version: u64,
    ) -> Result<(), Refusal> {
        let shown = Form { runs, url, keys };
        told(
            host,
            servers::approve(&mut Live(host), &id, shown, project.as_deref(), version),
        )
    }

    /// Serves mcp.tools.
    fn tools(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        project: Option<String>,
    ) -> Result<Vec<Tool>, Refusal> {
        tools::list(&Live(host), project.as_deref())
    }
    /// Serves mcp.switch_tool.
    fn switch_tool(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        server: String,
        project: Option<String>,
        tool: String,
        state: ToolState,
    ) -> Result<(), Refusal> {
        let done = tools::switch(&mut Live(host), &server, project.as_deref(), &tool, state);
        told(host, done)
    }
    /// Serves mcp.restore_tools.
    fn restore_tools(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        server: String,
        project: Option<String>,
    ) -> Result<(), Refusal> {
        let done = tools::restore(&mut Live(host), &server, project.as_deref());
        told(host, done)
    }
    /// Serves mcp.check. The host starts the server once the mark is stored.
    fn check(&self, host: &dyn sdk::Host, _: &'static str, id: String) -> Result<(), Refusal> {
        told(host, checks::begin(&mut Live(host), &id))
    }
    /// Serves mcp.save_secret. The value is the owner's paste, which the plugin never reads.
    fn save_secret(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        id: String,
        name: String,
        reaches: String,
    ) -> Result<(), Refusal> {
        let kept = secrets::begin(&mut Live(host), &id, &name, &reaches)?;
        sdk::secrets::put_from_owner(host, kept).map(drop)
    }

    /// Serves mcp.forget_secret.
    fn forget_secret(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        id: String,
        name: String,
    ) -> Result<(), Refusal> {
        told(host, secrets::forget(&mut Live(host), &id, &name))
    }
}
