use std::cell::Cell;
use std::path::Path;

use crate::engine::EngineError;
use crate::projects_home::HomeWatch;
use crate::sdk_projects::PROJECTS_PLUGIN;
use crate::sdk_slice::{CallRecord, EngineRefusals};
use bus_gateway::{Gateway, Grants, Switches};
use crazyagent_plugin_projects as projects;
use rusqlite::Transaction;
use sdk::Refusal;
use sdk::generated::fs::{self, HomeFolders};
use sdk_host::{Bound, Providers};

/// The refusal `fs.watch_home` gets when the engine has no saved projects home.
const HOME_UNSET: &str = "fs_home_unset";

/// The most folder names one answer may carry, the kernel watch's own cap.
const FOLDERS_MAX: usize = kernel_storage::fs_home::watch::FOLDERS_MAX;

/// The most folder names one page carries, the SDK's bound on one list.
const PAGE_MAX: usize = sdk::LIST_ITEMS_MAX;

/// The longest folder name a plugin's answer may carry, in bytes.
const NAME_BYTES_MAX: usize = 255;

/// Whether a folder name from a plugin is one plain path part the engine may join to the
/// home: non-empty, at most `NAME_BYTES_MAX` bytes, no `/`, `\` or NUL, not `.` or `..`,
/// no leading dot, and on Windows no `:`, which would start a drive prefix that replaces
/// the home in a join. Input: the name. Output: the answer.
fn plain_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= NAME_BYTES_MAX
        && !name.contains(['/', '\\', '\0'])
        && !name.starts_with('.')
        && (cfg!(not(windows)) || !name.contains(':'))
}

/// A bundled plugin's found-folders entry: what the plugin crate exports for the engine to
/// call with the host bound to it. Input: the host. Output: the home's folders, or the
/// refusal.
pub(crate) type FoundEntry = fn(&dyn sdk::Host) -> Result<HomeFolders, Refusal>;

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
    let gateway = Gateway::new(grants, &record, switches);
    let editor = crate::sdk_editor::EditorCaps::unregistered(tx);
    let providers = Providers {
        editor: &editor,
        fs: provider,
        net: &crate::security_caps::Absent,
        process: &crate::sdk_install::InstallCaps::UNREGISTERED,
        project_rows: &crate::security_caps::Absent,
        sandbox: &crate::security_caps::Absent,
        secrets: &crate::security_caps::Absent,
        settings: &crate::security_caps::Absent,
        service: &crate::security_caps::Absent,
        update: &crate::security_caps::Absent,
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
mod tests;
