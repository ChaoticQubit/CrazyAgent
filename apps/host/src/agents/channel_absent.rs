use std::io;
use std::path::PathBuf;
use std::sync::Arc;

use super::bundle::Entry;
use super::desk::Desk;

/// No run may ask where the sandbox cannot grant one socket alone: none is ever opened.
pub(super) enum Channel {}

impl Channel {
    /// Refuses. Output: the error.
    pub(super) fn open(_: Arc<dyn Desk>, _: &str, _: &str, _: &str, _: bool) -> io::Result<Self> {
        Err(io::ErrorKind::Unsupported.into())
    }

    pub(super) fn socket(&self) -> PathBuf {
        match *self {}
    }

    pub(super) fn token(&self) -> &str {
        match *self {}
    }

    pub(super) fn server(&self) -> Entry {
        match *self {}
    }
}

impl Drop for Channel {
    fn drop(&mut self) {
        match *self {}
    }
}

pub(super) mod tool {
    /// Never added to a launch here, as no channel opens.
    pub(in super::super) const ASK_RULE: &str = "";

    /// The one tool a switch can name, here as where a channel opens.
    pub(in super::super) const ASK_TOOL: &str = "ask";

    /// The name no other server takes, here as where a channel opens.
    pub(in super::super) const SERVER_NAME: &str = "crazyagent-team";
}
