#![no_std]
#![forbid(unsafe_code)]
//! The owner's MCP servers.

extern crate alloc;

use alloc::string::String;
use alloc::vec::Vec;

use sdk::Refusal;
use sdk::generated::mcp::{Draft, Serve, Server};

/// The plugin's server for the `mcp` stem.
pub struct Mcp;

/// The served provider the host's generated `served()` names for the `mcp` stem.
pub static MCP: Mcp = Mcp;

/// The answer of a verb that is not served.
fn unserved<T>() -> Result<T, Refusal> {
    Err(Refusal::Rejected {
        code: "mcp_not_ready".into(),
    })
}

impl Serve for Mcp {
    /// Serves mcp.servers.
    fn servers(
        &self,
        _: &dyn sdk::Host,
        _: &'static str,
        _: Option<String>,
    ) -> Result<Vec<Server>, Refusal> {
        unserved()
    }

    /// Serves mcp.add.
    fn add(
        &self,
        _: &dyn sdk::Host,
        _: &'static str,
        _: String,
        _: Option<String>,
        _: Draft,
    ) -> Result<(), Refusal> {
        unserved()
    }

    /// Serves mcp.change.
    fn change(
        &self,
        _: &dyn sdk::Host,
        _: &'static str,
        _: String,
        _: Draft,
        _: u64,
    ) -> Result<(), Refusal> {
        unserved()
    }

    /// Serves mcp.remove.
    fn remove(&self, _: &dyn sdk::Host, _: &'static str, _: String) -> Result<(), Refusal> {
        unserved()
    }

    /// Serves mcp.set_on.
    fn set_on(
        &self,
        _: &dyn sdk::Host,
        _: &'static str,
        _: String,
        _: Option<String>,
        _: bool,
    ) -> Result<(), Refusal> {
        unserved()
    }

    /// Serves mcp.approve.
    fn approve(
        &self,
        _: &dyn sdk::Host,
        _: &'static str,
        _: String,
        _: Option<Vec<String>>,
        _: Option<String>,
        _: Option<String>,
        _: u64,
    ) -> Result<(), Refusal> {
        unserved()
    }
}
