use std::collections::BTreeSet;
use std::sync::PoisonError;
use std::time::Instant;

use bus_gateway::{Confirmed, Gateway, Switches as _};
use crazyagent_plugin_packs::{Copied, copied, held, recorded};
use rusqlite::{Connection, TransactionBehavior};
use sdk::Refusal;
use sdk::generated::envelope::packs::{ImportSkillsInput, ImportSkillsOutput};
use sdk::generated::packs::{IMPORT_SKILLS, check_import_skills_input, check_import_skills_output};
use sdk::wire::{call_input, call_output};
use sdk_host::{Bound, Providers};

use super::paste::Turn;
use super::{Dispatch, now_ms, reply};
use crate::gateway::host_refusals;
use crate::model_rows::first_pool;
use crate::sdk_emit::HostEmits;
use crate::sdk_folders::{COPYING, FolderCaps};
use crate::sdk_storage::{HostLog, StorageCaps};
use crate::serving;
use crate::session::STORE_FAILED;
use crate::store;

/// The call that copies the owner's own skills and adds them.
pub(super) const IMPORT: &str = "packs.import_skills";

/// The plugin that serves it.
const PACKS: &str = "packs";

fn failed(code: &str) -> Refusal {
    Refusal::Failed {
        code: code.to_owned(),
    }
}

fn unstored(_: rusqlite::Error) -> Refusal {
    failed(STORE_FAILED)
}

/// Refuses an import for a project the owner no longer has; none means every project.
fn project_there(tx: &rusqlite::Transaction<'_>, project: Option<&str>) -> Result<(), Refusal> {
    let Some(project) = project else {
        return Ok(());
    };
    match first_pool::projects(tx)?.iter().any(|id| id == project) {
        true => Ok(()),
        false => Err(failed("packs_project_gone")),
    }
}

impl Dispatch {
    /// Serves a confirmed import of the owner's skills. The skills are copied and checked with
    /// no lock of the store; its write lock is held only while the copies are recorded, once
    /// what the call needs was found to still hold. Inputs: as [`Self::call`]. Output: the
    /// reply, a success only once it is committed.
    pub(super) fn import_skills(
        &self,
        plugin: &'static str,
        input: &[u8],
        confirmed: Option<Confirmed>,
        turn: &Turn,
    ) -> Vec<u8> {
        let mut gateway = Gateway::new(self.grants, host_refusals(), &self.switches);
        if let Some(confirmed) = confirmed {
            gateway = gateway.confirming(confirmed);
        }
        let done = call_input::<ImportSkillsInput>(input).and_then(|input| {
            gateway.bind(plugin).serve(
                &IMPORT_SKILLS,
                input.into_parts(),
                |(project, skills)| check_import_skills_input(project, skills),
                |caller, (project, skills)| {
                    self.project_still_there(project.as_deref())?;
                    let until = Instant::now() + COPYING;
                    let folders =
                        FolderCaps::new(&self.state_root, self.owner_home.as_deref(), until);
                    let providers = Providers {
                        folders: &folders,
                        ..Providers::NONE
                    };
                    let copies = copied(&Bound::new(caller, &providers), &skills);
                    self.add_copies(plugin, project.as_deref(), copies, &folders, turn)
                },
                |_| Ok(()),
            )
        });
        reply(done, true)
    }

    fn project_still_there(&self, project: Option<&str>) -> Result<(), Refusal> {
        let mut db = store::reader(&self.state_root).map_err(|_| failed(STORE_FAILED))?;
        project_there(&db.transaction().map_err(unstored)?, project)
    }

    /// Adds what was copied and takes out each copy no record names, which is deleted once the
    /// write lock is free again. Inputs: the calling plugin, the project, the copies, what
    /// holds them and the call. Output: the output's bytes, committed, or the refusal.
    fn add_copies(
        &self,
        plugin: &'static str,
        project: Option<&str>,
        copies: Vec<Copied>,
        folders: &FolderCaps<'_>,
        turn: &Turn,
    ) -> Result<Vec<u8>, Refusal> {
        turn.lock_store();
        let mut db = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        let done = self.recorded(&mut db, plugin, project, copies);
        let unwanted = match self.held_folders(&mut db) {
            Ok(held) => folders.take_out_but(&held),
            Err(_) => {
                eprintln!("host_import_copies_unswept");
                Vec::new()
            }
        };
        drop(db);
        for copy in unwanted {
            if copy.delete().is_err() {
                eprintln!("host_import_copy_left");
            }
        }
        done
    }

    /// Records the copies in one transaction, none of whose work is on a copy's files.
    fn recorded(
        &self,
        db: &mut Connection,
        plugin: &'static str,
        project: Option<&str>,
        copies: Vec<Copied>,
    ) -> Result<Vec<u8>, Refusal> {
        if !self.switches.is_on(plugin) {
            return Err(failed("plugin_off"));
        }
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(unstored)?;
        project_there(&tx, project)?;
        let output = {
            let log = serving::writing(&tx, &self.serving);
            let at_ms = now_ms();
            let storage = StorageCaps::new(&log, at_ms);
            let providers = Providers {
                storage: &storage,
                ..Providers::NONE
            };
            let emits = HostEmits::bundled(&log, at_ms);
            let gateway =
                Gateway::new(self.grants, host_refusals(), &self.switches).with_emits(&emits);
            let done = gateway.bind_for(PACKS, &IMPORT_SKILLS, |caller| {
                recorded(&Bound::new(caller, &providers), project, copies)
            })?;
            check_import_skills_output(&done)?;
            let output = call_output(Ok(ImportSkillsOutput::from(done)))?;
            log.healthy().map_err(|_| failed(STORE_FAILED))?;
            output
        };
        tx.commit().map_err(unstored)?;
        Ok(output)
    }

    /// The ids of the copies the owner's skills and hooks name. Input: the held write
    /// connection, so that no record is added meanwhile. Output: them, or the refusal when any
    /// record cannot be read.
    fn held_folders(&self, db: &mut Connection) -> Result<BTreeSet<String>, Refusal> {
        let tx = db.transaction().map_err(unstored)?;
        let log = HostLog::reading(&tx);
        let storage = StorageCaps::new(&log, 0);
        let providers = Providers {
            storage: &storage,
            ..Providers::NONE
        };
        let gateway = Gateway::new(self.grants, host_refusals(), &self.switches);
        held(&Bound::new(gateway.bind(PACKS), &providers))
    }
}
