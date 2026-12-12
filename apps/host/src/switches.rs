use std::collections::BTreeSet;

use bus_gateway::Switches;
use kernel_plugin_host::generated::permissions::BUNDLED_GRANTS;
use kernel_plugin_host::registry;
use rusqlite::Connection;

#[cfg(test)]
mod tests;

/// The owner's plugin switches as the host's own store holds them: the bundled plugins the
/// owner turned off, read once from `app_plugin_state` rows keyed `code:<plugin id>`. A
/// plugin with no row is on. A row under a bare plugin id, as the 2.4.4 tables kept them, is
/// never read. A set that could not be read answers every plugin off, as the gateway asks of
/// a source that cannot tell. Only the owner changes a switch; the write path is a later leaf.
#[derive(Debug)]
pub struct HostSwitches {
    off: Option<BTreeSet<String>>,
}

impl HostSwitches {
    /// Reads the off set from the host's store. Input: a connection to it. Output: the
    /// switches; when the table cannot be read, switches that answer every plugin off.
    #[must_use]
    pub fn load(db: &Connection) -> Self {
        match registry::off_code_plugins(db) {
            Ok(off) => Self::from_off(off),
            Err(_) => Self { off: None },
        }
    }

    /// Builds switches from a read off set.
    ///
    /// # Panics
    ///
    /// When a name is not a bundled plugin id: the read keeps only those.
    fn from_off(off: BTreeSet<String>) -> Self {
        for name in &off {
            assert!(
                BUNDLED_GRANTS.iter().any(|grant| grant.plugin == name),
                "an off switch names only a bundled plugin"
            );
        }
        Self { off: Some(off) }
    }
}

impl Switches for HostSwitches {
    fn is_on(&self, plugin: &str) -> bool {
        match &self.off {
            Some(off) => !off.contains(plugin),
            None => false,
        }
    }
}
