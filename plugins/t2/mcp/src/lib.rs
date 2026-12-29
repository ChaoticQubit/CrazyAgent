#![no_std]
#![forbid(unsafe_code)]
//! The owner's MCP servers.

extern crate alloc;

mod launch;
mod rules;
mod servers;

use alloc::string::String;
use alloc::vec::Vec;

use sdk::Refusal;
use sdk::generated::mcp::{Draft, McpChanged, Serve, Server, emit_mcp_changed};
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
        told(host, servers::remove(&mut Live(host), &id))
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
}
