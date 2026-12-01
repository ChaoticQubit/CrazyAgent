use sha2::{Digest, Sha256};
use std::collections::HashMap;

/// The most UI plugin sessions the engine holds open at once.
pub(crate) const SESSIONS_MAX: usize = 32;

/// The random bytes of one session id.
const SESSION_ID_BYTES: usize = 16;

/// The refusal of a call naming a session that is closed or was never opened.
pub(crate) const SESSION_UNKNOWN: &str = "plugin_session_unknown";

/// The refusal of an open while [`SESSIONS_MAX`] sessions are open.
pub(crate) const SESSION_LIMIT: &str = "plugin_session_limit";

/// The refusal of an open when the system has no random bytes to give.
pub(crate) const SESSION_ENTROPY: &str = "plugin_session_entropy_unavailable";

/// The refusal of an open for a plugin this engine build does not bundle, or whose bundle
/// differs from the one built in; a changed bundle needs the owner's approval.
pub(crate) const NOT_BUNDLED: &str = "plugin_ui_not_bundled";

/// One UI plugin bundled with this engine build: its id and its module source as built in.
pub(crate) struct BundledUi {
    pub(crate) plugin: &'static str,
    pub(crate) source: &'static str,
}

/// The UI plugins this engine build trusts, each only with its own built-in bundle.
pub(crate) const BUNDLED_UI: [BundledUi; 0] = [];

const _: () = assert!(SESSIONS_MAX > 0);
const _: () = assert!(SESSION_ID_BYTES >= 16);

/// The open UI plugin sessions: each id, random and held by the client host, names the one
/// plugin it was opened for. A session's plugin is fixed at open; nothing a call carries
/// can change it.
#[derive(Debug, Default)]
pub(crate) struct Sessions {
    open: HashMap<String, &'static str>,
}

impl Sessions {
    /// Opens a session for one plugin. Input: the plugin id, as the grant table names it.
    /// Output: the new session id, `plugin_session_limit` when [`SESSIONS_MAX`] are open,
    /// or `plugin_session_entropy_unavailable`.
    pub(crate) fn open(&mut self, plugin: &'static str) -> Result<String, &'static str> {
        assert!(!plugin.is_empty());
        if self.open.len() >= SESSIONS_MAX {
            return Err(SESSION_LIMIT);
        }
        let mut bytes = [0_u8; SESSION_ID_BYTES];
        getrandom::fill(&mut bytes).map_err(|_| SESSION_ENTROPY)?;
        let id: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
        assert_eq!(id.len(), SESSION_ID_BYTES * 2);
        if self.open.insert(id.clone(), plugin).is_some() {
            return Err(SESSION_ENTROPY);
        }
        assert!(self.open.len() <= SESSIONS_MAX);
        Ok(id)
    }

    /// Opens a session for a bundled UI plugin whose client runs the very bundle built into
    /// the engine. Inputs: the bundled list, the plugin id and the SHA-256 of the bundle the
    /// client runs, lowercase hex. Output: the session id, `plugin_ui_not_bundled` for an
    /// id not in the list or another bundle, or a refusal of [`Sessions::open`].
    pub(crate) fn open_bundled(
        &mut self,
        bundled: &[BundledUi],
        plugin: &str,
        sha256: &str,
    ) -> Result<String, &'static str> {
        let entry = bundled
            .iter()
            .find(|entry| entry.plugin == plugin)
            .ok_or(NOT_BUNDLED)?;
        let built = format!("{:x}", Sha256::digest(entry.source.as_bytes()));
        assert_eq!(built.len(), 64);
        if sha256 != built {
            return Err(NOT_BUNDLED);
        }
        let session = self.open(entry.plugin)?;
        assert_eq!(self.plugin(&session), Ok(entry.plugin));
        Ok(session)
    }

    /// The plugin a session was opened for. Input: the session id. Output: the plugin id,
    /// or `plugin_session_unknown` for a closed or never-opened session.
    pub(crate) fn plugin(&self, session: &str) -> Result<&'static str, &'static str> {
        let plugin = self.open.get(session).copied().ok_or(SESSION_UNKNOWN)?;
        assert!(!plugin.is_empty());
        assert!(self.open.len() <= SESSIONS_MAX);
        Ok(plugin)
    }

    /// Closes a session. Input: the session id. Output: none, or `plugin_session_unknown`
    /// when it was not open.
    pub(crate) fn close(&mut self, session: &str) -> Result<(), &'static str> {
        let before = self.open.len();
        self.open.remove(session).ok_or(SESSION_UNKNOWN)?;
        assert_eq!(self.open.len() + 1, before);
        assert!(!self.open.contains_key(session));
        Ok(())
    }

    /// Closes every session, as when the owner connection that opened them ends.
    /// Output: none.
    pub(crate) fn close_all(&mut self) {
        self.open.clear();
        assert!(self.open.is_empty());
    }
}

#[cfg(test)]
mod tests;
