use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::engine::EngineError;
use crate::projects_home::HomeWatch;
use crate::protocol::ProjectId;
use crate::sdk_emit::{Append, EngineEmits, TxLog};
use crate::sdk_projects::PROJECTS_PLUGIN;
use crate::sdk_slice::{CallRecord, EngineRefusals};
use bus_gateway::{Gateway, Grants, Switches};
use crazyagent_plugin_projects as projects;
use kernel_storage::fs_home::watch::plain_name;
use rusqlite::{Connection, Transaction};
use sdk::Refusal;
use sdk::generated::fs::{self, HomeFolders};
use sdk_host::{Bound, Providers};

/// The refusal `fs.watch_home` gets when the engine has no saved projects home.
const HOME_UNSET: &str = "fs_home_unset";

/// The most folder names one answer may carry, the kernel watch's own cap.
const FOLDERS_MAX: usize = kernel_storage::fs_home::watch::FOLDERS_MAX;

/// The most folder names one page carries, the SDK's bound on one list.
const PAGE_MAX: usize = sdk::LIST_ITEMS_MAX;

/// A bundled plugin's found-folders entry: what the plugin crate exports for the engine to
/// call with the host bound to it. Input: the host. Output: the home's folders, or the
/// refusal.
pub(crate) type FoundEntry = fn(&dyn sdk::Host) -> Result<HomeFolders, Refusal>;

/// A bundled plugin's move entry: what the plugin crate exports for the engine to call
/// with the host bound to it. Inputs: the host, the project id and the folder name in the
/// home. Output: the moved name, or the refusal.
pub(crate) type MoveEntry = fn(&dyn sdk::Host, String, String) -> Result<fs::Moved, Refusal>;

/// A bundled plugin's home move entry: what the plugin crate exports for the engine to call
/// with the host bound to it. Inputs: the host and the pick of the owner's new home.
/// Output: the folders moved, or the refusal.
pub(crate) type HomeMoveEntry = fn(&dyn sdk::Host, fs::Pick) -> Result<fs::HomeMoved, Refusal>;

/// The one project move the engine lets `fs.move_project` carry out now: the project and
/// the folder its pending move lands in.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Ticket {
    project: String,
    target: PathBuf,
}

/// The most tickets held at once: the engine runs one move at a time, and the bound keeps
/// a leaked guard from growing the list.
const TICKETS_MAX: usize = 64;

/// The tickets of the moves running now, none between moves.
static TICKETS: Mutex<Vec<Ticket>> = Mutex::new(Vec::new());

/// The held tickets, also after a panic poisoned the lock, since each guard only adds or
/// removes its own ticket. Output: the locked list.
fn tickets() -> std::sync::MutexGuard<'static, Vec<Ticket>> {
    TICKETS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Keeps a move's ticket while it lives and removes it when dropped, on every return path
/// and on unwind.
pub(crate) struct TicketHeld(Ticket);

impl Drop for TicketHeld {
    fn drop(&mut self) {
        let mut held = tickets();
        let index = held.iter().position(|ticket| *ticket == self.0);
        assert!(index.is_some(), "a held ticket was lost");
        if let Some(index) = index {
            held.swap_remove(index);
        }
    }
}

/// Lets `fs.move_project` carry out the pending move of `project` into `target` while the
/// returned guard lives. Inputs: the project and its pending target. Output: the guard.
pub(crate) fn hold_ticket(project: &ProjectId, target: &Path) -> TicketHeld {
    let ticket = Ticket {
        project: project.as_str().to_owned(),
        target: target.to_path_buf(),
    };
    let mut held = tickets();
    assert!(held.len() < TICKETS_MAX, "move tickets were never dropped");
    held.push(ticket.clone());
    TicketHeld(ticket)
}

/// Whether a ticket for the move of `project` into `target` is held now. Inputs: the
/// project and the target. Output: the answer.
fn ticket_held(project: &str, target: &Path) -> bool {
    tickets()
        .iter()
        .any(|ticket| ticket.project == project && ticket.target == target)
}

/// The refusal an `fs.move_project` call gets for a code. Inputs: whether the call was
/// refused before any disk work and the code. Output: the refusal.
fn move_refusal(rejected: bool, code: &str) -> Refusal {
    let code = code.to_owned();
    if rejected {
        Refusal::Rejected { code }
    } else {
        Refusal::Failed { code }
    }
}

/// The codes an `fs.move_project` refusal may carry back to the engine.
const MOVE_CODES: [&str; 7] = [
    "fs_scope",
    "fs_link",
    "fs_owner",
    "fs_exists",
    "fs_cross_volume",
    "fs_home_unset",
    "fs_move_failed",
];

/// The codes an `fs.move_home` refusal may carry back to the engine.
const HOME_MOVE_CODES: [&str; 20] = [
    "home_permission_denied",
    "home_icloud_not_downloaded",
    "home_source_not_folder",
    "fs_pick_refused",
    "fs_picks_full",
    "fs_scope",
    "fs_link",
    "fs_owner",
    "fs_home_unset",
    "fs_move_failed",
    "home_move_failed",
    "home_move_partial",
    "home_move_other_drive",
    "home_destination_exists",
    "home_copy_failed",
    "home_copy_unverified",
    "home_copy_entry_swapped",
    "home_copy_names_fold",
    "home_copy_too_large",
    "home_copy_special_file",
];

/// The `fs.move_home` provider over the engine store: it carries out only the home move the
/// engine planned, to the folder of the pick the engine minted for it.
pub(crate) struct HomeCaps<'c> {
    connection: &'c Connection,
    picks: &'c kernel_storage::fs_home::pick::Picks,
    engine_root: &'c Path,
}

impl<'c> HomeCaps<'c> {
    /// A provider reading the pending home move and the saved home from `connection`, the
    /// picks from `picks`, and refusing any target that meets `engine_root`. Inputs: the
    /// connection, the pick table and the engine's data folder. Output: it.
    pub(crate) fn new(
        connection: &'c Connection,
        picks: &'c kernel_storage::fs_home::pick::Picks,
        engine_root: &'c Path,
    ) -> Self {
        Self {
            connection,
            picks,
            engine_root,
        }
    }
}

impl fs::Provide for HomeCaps<'_> {
    fn watch_home(
        &self,
        _: &'static str,
        _: Option<String>,
        _: u16,
    ) -> Result<HomeFolders, Refusal> {
        Err(Refusal::Rejected {
            code: "fs_watch_invalid".to_owned(),
        })
    }

    fn move_project(&self, _: &'static str, _: String, _: String) -> Result<fs::Moved, Refusal> {
        Err(Refusal::Rejected {
            code: "fs_scope".to_owned(),
        })
    }

    /// Moves every folder of the saved home into the folder the pick stands for. Inputs:
    /// the caller and the pick. Output: the folders moved, or the refusal.
    fn move_home(&self, caller: &'static str, target: fs::Pick) -> Result<fs::HomeMoved, Refusal> {
        use kernel_storage::fs_home::pick::PickKind;
        let failed = |code: &str| Refusal::Failed {
            code: code.to_owned(),
        };
        let Ok(Some((exchange, origin, folders))) = pending_home(self.connection) else {
            return Err(failed("fs_move_failed"));
        };
        let path = self
            .picks
            .take(caller, target.kernel_id(), PickKind::HomeTarget, exchange)
            .map_err(|refusal| Refusal::Rejected {
                code: refusal.code().to_owned(),
            })?;
        let from = crate::projects_home::copy_at::hold(&origin).map_err(|e| failed(&e.0))?;
        let to = crate::projects_home::copy_at::hold(&path).map_err(|e| failed(&e.0))?;
        crate::projects_home::copy_at::check_scope(&from, &to, self.engine_root)
            .map_err(|e| failed(&e.0))?;
        crate::projects_home::copy_at::move_folders(
            &from,
            &to,
            &folders,
            exchange,
            &crate::projects_home::Tally::default(),
        )
        .map_err(|e| failed(&e.0))?;
        Ok(fs::HomeMoved {
            folders: u32::try_from(folders.len()).map_err(|_| failed("fs_move_failed"))?,
        })
    }
}

/// The engine's pending home move as the store holds it: its exchange, the old home and the
/// folders to move. Input: the connection. Output: the move, none when there is none, or
/// the store error.
fn pending_home(connection: &Connection) -> rusqlite::Result<Option<(u64, PathBuf, Vec<String>)>> {
    use rusqlite::OptionalExtension;
    let row: Option<(i64, String, String)> = connection
        .query_row(
            "SELECT exchange, origin, folders FROM projects_home_move WHERE singleton = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    Ok(row.and_then(|(exchange, origin, folders)| {
        let exchange = u64::try_from(exchange).ok()?;
        let folders: Vec<String> = serde_json::from_str(&folders).ok()?;
        Some((exchange, PathBuf::from(origin), folders))
    }))
}

/// The `fs.move_project` provider over the engine store: it carries out only the move the
/// engine planned and holds a ticket for.
pub(crate) struct MoveCaps<'c> {
    connection: &'c Connection,
}

impl<'c> MoveCaps<'c> {
    /// A provider reading the pending move and the saved home from `connection`. Input:
    /// the connection. Output: it.
    pub(crate) fn new(connection: &'c Connection) -> Self {
        Self { connection }
    }
}

impl fs::Provide for MoveCaps<'_> {
    fn watch_home(
        &self,
        _: &'static str,
        _: Option<String>,
        _: u16,
    ) -> Result<HomeFolders, Refusal> {
        Err(Refusal::Rejected {
            code: "fs_watch_invalid".to_owned(),
        })
    }

    /// Moves the project's folder into the saved home as `name` when the engine's pending
    /// move of that project lands there and its ticket is held. Inputs: the caller, the
    /// project id and the folder name. Output: the name, or `fs_scope`, `fs_link`,
    /// `fs_owner`, `fs_exists`, `fs_cross_volume`, `fs_home_unset` or `fs_move_failed`.
    fn move_project(
        &self,
        _: &'static str,
        project: String,
        name: String,
    ) -> Result<fs::Moved, Refusal> {
        use kernel_storage::fs_home::move_dir::{MoveRefusal, move_into};
        let home = match crate::projects_home::load(self.connection) {
            Ok(Some(home)) => home,
            Ok(None) => return Err(move_refusal(false, HOME_UNSET)),
            Err(_) => return Err(move_refusal(false, "fs_move_failed")),
        };
        if !plain_name(&name) {
            return Err(move_refusal(true, "fs_scope"));
        }
        let target = home.join(&name);
        let pending = match crate::projects_home::pending(self.connection) {
            Ok(Some(pending)) => pending,
            Ok(None) => return Err(move_refusal(true, "fs_scope")),
            Err(_) => return Err(move_refusal(false, "fs_move_failed")),
        };
        if pending.project.as_str() != project
            || pending.target != target
            || !ticket_held(&project, &target)
        {
            return Err(move_refusal(true, "fs_scope"));
        }
        match move_into(&home, &pending.origin, &name) {
            Ok(()) => Ok(fs::Moved { name }),
            Err(MoveRefusal::Scope) => Err(move_refusal(true, "fs_scope")),
            Err(MoveRefusal::Link) => Err(move_refusal(true, "fs_link")),
            Err(MoveRefusal::Owner) => Err(move_refusal(true, "fs_owner")),
            Err(MoveRefusal::Exists) => Err(move_refusal(true, "fs_exists")),
            Err(MoveRefusal::CrossVolume) => Err(move_refusal(false, "fs_cross_volume")),
            Err(MoveRefusal::Failed(step)) => {
                eprintln!("fs_move_failed step={step}");
                Err(move_refusal(false, "fs_move_failed"))
            }
        }
    }

    /// Refuses every home move: the project move provider serves only `fs.move_project`.
    /// Output: `fs_scope`.
    fn move_home(&self, _: &'static str, _: fs::Pick) -> Result<fs::HomeMoved, Refusal> {
        Err(move_refusal(true, "fs_scope"))
    }
}

/// Moves a project's folder into the home through a plugin entry with a given grant table,
/// plugin switches, refusal sink and provider. Inputs: the entry, the grants, the switches,
/// the sink, the provider, the project and the folder name. Output: Ok once moved, or the
/// refusal code as the engine error, `plugin_call_refused` for a gateway refusal.
pub(crate) fn move_with(
    entry: MoveEntry,
    grants: &Grants,
    switches: &dyn Switches,
    refusals: &EngineRefusals,
    provider: &dyn fs::Provide,
    project: &ProjectId,
    name: &str,
) -> Result<(), EngineError> {
    let record = CallRecord {
        sink: refusals,
        refused: Cell::new(false),
    };
    let gateway = Gateway::new(grants, &record, switches);
    let providers = Providers {
        context_rows: &crate::security_caps::Absent,
        editor: &crate::security_caps::Absent,
        events: &crate::security_caps::Absent,
        fs: provider,
        model_rows: &crate::security_caps::Absent,
        net: &crate::security_caps::Absent,
        process: &crate::sdk_install::InstallCaps::UNREGISTERED,
        project_rows: &crate::security_caps::Absent,
        sandbox: &crate::security_caps::Absent,
        secrets: &crate::security_caps::Absent,
        settings: &crate::security_caps::Absent,
        service: &crate::security_caps::Absent,
        storage: &crate::security_caps::Absent,
        update: &crate::security_caps::Absent,
        workflow_graphs: &crate::security_caps::Absent,
    };
    let host = Bound::new(gateway.bind(PROJECTS_PLUGIN), &providers);
    let result = entry(&host, project.as_str().to_owned(), name.to_owned());
    if record.refused.get() {
        return Err(EngineError("plugin_call_refused".to_owned()));
    }
    match result {
        Ok(moved) if moved.name == name => Ok(()),
        Err(Refusal::Rejected { code } | Refusal::Failed { code })
            if MOVE_CODES.contains(&code.as_str()) =>
        {
            Err(EngineError(code))
        }
        _ => Err(EngineError("plugin_call_invalid".to_owned())),
    }
}

/// Moves the project's folder into the saved home as `name` through the bundled projects
/// plugin and `fs.move_project`, under the ticket of the engine's pending move. Inputs: the
/// connection, the project and the folder name. Output: Ok once moved, or the code.
pub(crate) fn move_project(
    connection: &Connection,
    project: &ProjectId,
    name: &str,
) -> Result<(), EngineError> {
    move_with(
        projects::move_project,
        crate::sdk_slice::bundled_grants(),
        crate::app_plugins::switches(),
        crate::sdk_slice::engine_refusals(),
        &MoveCaps::new(connection),
        project,
        name,
    )
}

/// Moves the saved home's folders to the owner's new home through a plugin entry with a
/// given grant table, plugin switches, refusal sink and provider, the plugin holding only
/// the pick's id. Inputs: the entry, the grants, the switches, the sink, the provider and
/// the pick's id. Output: the folders moved, or the refusal code as the engine error,
/// `plugin_call_refused` for a gateway refusal.
pub(crate) fn home_move_with(
    entry: HomeMoveEntry,
    grants: &Grants,
    switches: &dyn Switches,
    refusals: &EngineRefusals,
    provider: &dyn fs::Provide,
    pick: u64,
) -> Result<u32, EngineError> {
    let record = CallRecord {
        sink: refusals,
        refused: Cell::new(false),
    };
    let gateway = Gateway::new(grants, &record, switches);
    let providers = Providers {
        context_rows: &crate::security_caps::Absent,
        editor: &crate::security_caps::Absent,
        events: &crate::security_caps::Absent,
        fs: provider,
        model_rows: &crate::security_caps::Absent,
        net: &crate::security_caps::Absent,
        process: &crate::sdk_install::InstallCaps::UNREGISTERED,
        project_rows: &crate::security_caps::Absent,
        sandbox: &crate::security_caps::Absent,
        secrets: &crate::security_caps::Absent,
        settings: &crate::security_caps::Absent,
        service: &crate::security_caps::Absent,
        storage: &crate::security_caps::Absent,
        update: &crate::security_caps::Absent,
        workflow_graphs: &crate::security_caps::Absent,
    };
    let host = Bound::new(gateway.bind(PROJECTS_PLUGIN), &providers);
    let result = entry(&host, fs::Pick::from_kernel(pick));
    if record.refused.get() {
        return Err(EngineError("plugin_call_refused".to_owned()));
    }
    match result {
        Ok(moved) => Ok(moved.folders),
        Err(Refusal::Rejected { code } | Refusal::Failed { code })
            if HOME_MOVE_CODES.contains(&code.as_str()) =>
        {
            Err(EngineError(code))
        }
        _ => Err(EngineError("plugin_call_invalid".to_owned())),
    }
}

/// Moves the saved home's folders to the owner's new home through the bundled projects
/// plugin and `fs.move_home`, under the pick the engine minted for this exchange. Inputs:
/// the connection, the engine's data folder and the pick's id. Output: the folders moved,
/// or the code.
pub(crate) fn move_home(
    connection: &Connection,
    engine_root: &Path,
    pick: u64,
) -> Result<u32, EngineError> {
    home_move_with(
        projects::move_home,
        crate::sdk_slice::bundled_grants(),
        crate::app_plugins::switches(),
        crate::sdk_slice::engine_refusals(),
        &HomeCaps::new(
            connection,
            &kernel_storage::fs_home::pick::PICKS,
            engine_root,
        ),
        pick,
    )
}

/// The `fs.watch_home` provider of one owner read on the storage actor: the engine's one
/// watch of the saved home when it runs, else a scan of the saved home. It never waits.
pub(crate) struct FsCaps<'w> {
    watch: Option<&'w HomeWatch>,
    saved: Option<&'w Path>,
}

impl<'w> FsCaps<'w> {
    /// A provider over the engine's watch slot as one read sees it. Inputs: the live watch
    /// of the saved home, if any, and the saved home, if any. Output: it.
    pub(crate) fn new(watch: Option<&'w HomeWatch>, saved: Option<&'w Path>) -> Self {
        assert!(watch.is_none_or(|w| saved == Some(w.home())));
        Self { watch, saved }
    }
}

impl FsCaps<'_> {
    /// The saved home's folders as this call sees them: the live watch's list, rescanned
    /// first when `fresh`, or a scan when no watch runs, readable false when the home cannot
    /// be read. Input: whether to rescan the watch. Output: the snapshot, or `fs_home_unset`
    /// with no saved home.
    fn snapshot(&self, fresh: bool) -> Result<(u64, Vec<String>, bool), Refusal> {
        match (self.watch, self.saved) {
            (Some(watch), _) => {
                if fresh {
                    watch.refresh();
                }
                let (generation, folders) = watch.folders();
                Ok((generation, folders, watch.watching()))
            }
            (None, Some(home)) => {
                let scanned = kernel_storage::fs_home::watch::scan(home);
                let readable = scanned.is_ok();
                Ok((0, scanned.unwrap_or_default(), readable))
            }
            (None, None) => Err(Refusal::Failed {
                code: HOME_UNSET.to_owned(),
            }),
        }
    }
}

impl fs::Provide for FsCaps<'_> {
    /// Serves one page of the saved home's top-level folders in name order: the names past
    /// `after`, at most `limit`, from one snapshot, rescanned only for the first page. Inputs:
    /// the caller, the name the page starts after (none for the first page) and the page
    /// size, 1 to `PAGE_MAX`. Output: the page with its generation and whether more names
    /// follow, `fs_watch_invalid` for another size, or `fs_home_unset` with no saved home.
    fn watch_home(
        &self,
        _: &'static str,
        after: Option<String>,
        limit: u16,
    ) -> Result<HomeFolders, Refusal> {
        if !(1..=PAGE_MAX).contains(&usize::from(limit)) {
            return Err(Refusal::Rejected {
                code: "fs_watch_invalid".to_owned(),
            });
        }
        let (generation, all, readable) = self.snapshot(after.is_none())?;
        assert!(all.len() <= FOLDERS_MAX);
        let start = after.map_or(0, |after| all.partition_point(|name| *name <= after));
        let end = all.len().min(start + usize::from(limit));
        let folders = all[start..end].to_vec();
        assert!(folders.len() <= PAGE_MAX);
        Ok(HomeFolders {
            generation,
            folders,
            more: end < all.len(),
            readable,
        })
    }

    /// Refuses every move: the watch provider serves only `fs.watch_home`, and a project
    /// move goes through the move provider the engine builds for its pending move. Output:
    /// `fs_scope`.
    fn move_project(&self, _: &'static str, _: String, _: String) -> Result<fs::Moved, Refusal> {
        Err(Refusal::Rejected {
            code: "fs_scope".to_owned(),
        })
    }

    /// Refuses every home move: the watch provider serves only `fs.watch_home`. Output:
    /// `fs_scope`.
    fn move_home(&self, _: &'static str, _: fs::Pick) -> Result<fs::HomeMoved, Refusal> {
        Err(Refusal::Rejected {
            code: "fs_scope".to_owned(),
        })
    }
}

/// Reads the saved home's top-level folders through the bundled projects plugin, the
/// generated SDK and the bus gateway's switch and grant checks, on the calling thread.
/// Inputs: the read transaction, the live watch and the saved home. Output: the folder
/// names, none with no saved home, or `plugin_call_refused` / `plugin_call_invalid`.
pub(crate) fn found_folders(
    tx: &Transaction<'_>,
    watch: Option<&HomeWatch>,
    saved: Option<&Path>,
) -> Result<Vec<String>, EngineError> {
    found_with(
        projects::found_folders,
        crate::sdk_slice::bundled_grants(),
        crate::app_plugins::switches(),
        crate::sdk_slice::engine_refusals(),
        tx,
        &FsCaps::new(watch, saved),
    )
}

/// Reads the home's folders through a plugin entry with a given grant table, plugin
/// switches, refusal sink and provider. The plugin's answer is input: a gateway refusal in
/// this call is `plugin_call_refused`, `fs_home_unset` is no folders, and an answer past
/// `FOLDERS_MAX`, out of name order, with a name that is not one plain path part, or any
/// other failure is `plugin_call_invalid`. Inputs: the entry, the
/// grants, the switches, the sink, the transaction and the provider.
pub(crate) fn found_with(
    entry: FoundEntry,
    grants: &Grants,
    switches: &dyn Switches,
    refusals: &EngineRefusals,
    tx: &Transaction<'_>,
    provider: &dyn fs::Provide,
) -> Result<Vec<String>, EngineError> {
    let record = CallRecord {
        sink: refusals,
        refused: Cell::new(false),
    };
    let log = TxLog::new(tx, Append::Read);
    let emits = EngineEmits::new(&log, 0);
    let gateway = Gateway::new(grants, &record, switches).with_emits(&emits);
    let editor = crate::sdk_editor::EditorCaps::unregistered(tx);
    let providers = Providers {
        context_rows: &crate::security_caps::Absent,
        editor: &editor,
        events: &crate::security_caps::Absent,
        fs: provider,
        model_rows: &crate::security_caps::Absent,
        net: &crate::security_caps::Absent,
        process: &crate::sdk_install::InstallCaps::UNREGISTERED,
        message_rows: &crate::security_caps::Absent,
        project_rows: &crate::security_caps::Absent,
        sandbox: &crate::security_caps::Absent,
        secrets: &crate::security_caps::Absent,
        settings: &crate::security_caps::Absent,
        service: &crate::security_caps::Absent,
        storage: &crate::security_caps::Absent,
        update: &crate::security_caps::Absent,
        workflow_graphs: &crate::security_caps::Absent,
    };
    let host = Bound::new(gateway.bind(PROJECTS_PLUGIN), &providers);
    let result = entry(&host);
    if record.refused.get() {
        return Err(EngineError("plugin_call_refused".to_owned()));
    }
    match result {
        Ok(found)
            if found.folders.len() <= FOLDERS_MAX
                && found.folders.iter().all(|name| plain_name(name))
                && found.folders.windows(2).all(|pair| pair[0] < pair[1]) =>
        {
            Ok(found.folders)
        }
        Err(Refusal::Failed { code }) if code == HOME_UNSET => Ok(Vec::new()),
        _ => Err(EngineError("plugin_call_invalid".to_owned())),
    }
}

#[cfg(test)]
mod home_tests;
#[cfg(test)]
mod move_tests;
#[cfg(test)]
mod tests;
