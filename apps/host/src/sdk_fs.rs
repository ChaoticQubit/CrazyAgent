use kernel_storage::fs_home::{home, ticket::Tickets, watch};
use rusqlite::Connection;
use sdk::Refusal;
use sdk::generated::fs::{self, HomeFolders};

/// The most folder names one page carries, the SDK's bound on one list.
const PAGE_MAX: usize = sdk::LIST_ITEMS_MAX;

/// The most folder names one snapshot holds, the kernel watch's own cap.
const FOLDERS_MAX: usize = watch::FOLDERS_MAX;

/// The `fs.watch_home` provider of one read over the 2.5 state: the saved home it reads at
/// call time, served from the host's live watch when that watch covers the saved home, else
/// from a scan. It never waits and refuses both moves.
pub struct FsCaps<'a> {
    state: &'a Connection,
    watch: Option<&'a watch::HomeWatch>,
    #[expect(dead_code)]
    tickets: &'a Tickets,
}

impl<'a> FsCaps<'a> {
    /// A provider over one state connection, the host's watch slot and the move tickets.
    /// Inputs: the connection that holds the saved home, the host's live watch, if any, of
    /// any folder, and the table of held move tickets. Output: the provider.
    pub fn new(
        state: &'a Connection,
        watch: Option<&'a watch::HomeWatch>,
        tickets: &'a Tickets,
    ) -> Self {
        Self {
            state,
            watch,
            tickets,
        }
    }

    /// The saved home's folders as this call sees them. Input: whether to rescan a live
    /// watch first. Output: the generation, the sorted names and readability, with
    /// generation 0 for a scan, or `fs_home_failed` / `fs_home_unset`.
    fn snapshot(&self, fresh: bool) -> Result<(u64, Vec<String>, bool), Refusal> {
        let saved = home::home(self.state)
            .map_err(|_| Refusal::Failed {
                code: "fs_home_failed".to_owned(),
            })?
            .ok_or_else(|| Refusal::Failed {
                code: "fs_home_unset".to_owned(),
            })?;
        match self.watch.filter(|live| live.home() == saved) {
            Some(live) => {
                if fresh {
                    live.refresh();
                }
                let (generation, folders) = live.folders();
                Ok((generation, folders, live.watching()))
            }
            None => match watch::scan(&saved) {
                Ok(folders) => Ok((0, folders, true)),
                Err(_) => Ok((0, Vec::new(), false)),
            },
        }
    }
}

impl fs::Provide for FsCaps<'_> {
    /// Serves one page of the saved home's top-level folders in name order, from one
    /// snapshot that is rescanned only for the first page. Inputs: the caller, the name the
    /// page starts after (none for the first page) and the page size, 1 to `PAGE_MAX`.
    /// Output: the page, `fs_watch_invalid` for another size, or the snapshot's refusal.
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

    /// Refuses every project move: this provider serves only `fs.watch_home`. Inputs: the
    /// caller, the project and the folder name, all unused. Output: `fs_scope`.
    fn move_project(&self, _: &'static str, _: String, _: String) -> Result<fs::Moved, Refusal> {
        Err(Refusal::Rejected {
            code: "fs_scope".to_owned(),
        })
    }

    /// Refuses every home move: this provider serves only `fs.watch_home`. Inputs: the
    /// caller and the pick, both unused. Output: `fs_scope`.
    fn move_home(&self, _: &'static str, _: fs::Pick) -> Result<fs::HomeMoved, Refusal> {
        Err(Refusal::Rejected {
            code: "fs_scope".to_owned(),
        })
    }
}

#[cfg(test)]
mod move_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod watch_home_tests;
