use std::collections::BTreeSet;
use std::sync::TryLockError;

use bus_gateway::Gateway;
use rusqlite::Connection;
use sdk::Refusal;
use sdk_host::{Bound, Providers};

use super::Dispatch;
use crate::gateway::host_refusals;
use crate::sdk_folders;
use crate::sdk_storage::{HostLog, StorageCaps};
use crate::session::STORE_FAILED;

/// The plugin whose records name the kept copies.
const PACKS: &str = "packs";

impl Dispatch {
    /// The ids of the copies the owner's skills and hooks name. Input: the held write
    /// connection, so that no record is added meanwhile. Output: them, or the refusal when any
    /// record cannot be read.
    pub(super) fn held_folders(&self, db: &mut Connection) -> Result<BTreeSet<String>, Refusal> {
        let tx = db.transaction().map_err(|_| Refusal::Failed {
            code: STORE_FAILED.to_owned(),
        })?;
        let log = HostLog::reading(&tx);
        let storage = StorageCaps::new(&log, 0);
        let providers = Providers {
            storage: &storage,
            ..Providers::NONE
        };
        let gateway = Gateway::new(self.grants, host_refusals(), &self.switches);
        crazyagent_plugin_packs::held(&Bound::new(gateway.bind(PACKS), &providers))
    }

    /// Deletes copies left without a record, as a host that stopped between a copy and its
    /// record leaves them: those no skill or hook names, no pick or import of this host holds
    /// and nothing touched for a day. None goes while another call writes or while any record
    /// cannot be read.
    pub(super) fn sweep_folders(&self) {
        let old = sdk_folders::untouched(&self.state_root);
        if old.is_empty() {
            return;
        }
        let mut db = match self.writer.try_lock() {
            Ok(db) => db,
            Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
            Err(TryLockError::WouldBlock) => return,
        };
        let Ok(held) = self.held_folders(&mut db) else {
            eprintln!("host_folders_unswept");
            return;
        };
        let unnamed = sdk_folders::take_out_unnamed(old, &held);
        drop(db);
        for copy in unnamed {
            if copy.delete().is_err() {
                eprintln!("host_folder_left");
            }
        }
    }
}
