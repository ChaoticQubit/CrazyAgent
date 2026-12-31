use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Instant;

use sdk::Refusal;
use sdk::generated::agents::{CleanupMode, CleanupSettings};
use serde_json::{Value, json};

use super::activity::{self, Told};
use super::land::ignored::ignored_since;
use super::records::{Record, State};
use super::{AgentCaps, Held, aside, discarded_git, failed, git, kept, now_ms, rejected};

/// The file of the cleanup choice, beside the records and never read as one.
const CLEANUP_FILE: &str = "cleanup.settings";

/// The bounds of the days a copy is kept, as 2.4.4 bounds them.
const DAYS_MIN: u16 = 1;
const DAYS_MAX: u16 = 365;

const DAY_MS: u64 = 24 * 60 * 60 * 1000;

/// What every agent's folder name starts with.
pub(super) const PREFIX: &str = "ag-";

/// The most leftovers one call lists.
const LEFTOVERS_MAX: usize = 256;

impl AgentCaps {
    /// The saved choice; after one day when none is saved. One that cannot be read removes no
    /// copy.
    pub(super) fn cleanup_settings(held: &Held) -> CleanupSettings {
        let saved = match fs::read(held.records.folder().join(CLEANUP_FILE)) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or(Value::Null),
            Err(error) if error.kind() == ErrorKind::NotFound => json!({ "mode": "after_days" }),
            Err(_) => Value::Null,
        };
        let mode = match saved["mode"].as_str() {
            Some("once_landed") => CleanupMode::OnceLanded,
            Some("after_days") => CleanupMode::AfterDays,
            _ => CleanupMode::Manual,
        };
        let days = saved["days"]
            .as_u64()
            .and_then(|days| u16::try_from(days).ok())
            .filter(|days| (DAYS_MIN..=DAYS_MAX).contains(days))
            .unwrap_or(DAYS_MIN);
        CleanupSettings { mode, days }
    }

    pub(super) fn save_cleanup_settings(
        held: &Held,
        settings: CleanupSettings,
    ) -> Result<(), Refusal> {
        if !(DAYS_MIN..=DAYS_MAX).contains(&settings.days) {
            return Err(rejected("agents_cleanup_days_invalid"));
        }
        let mode = match settings.mode {
            CleanupMode::AfterDays => "after_days",
            CleanupMode::OnceLanded => "once_landed",
            CleanupMode::Manual => "manual",
        };
        let bytes = json!({ "mode": mode, "days": settings.days }).to_string();
        fs::write(held.records.folder().join(CLEANUP_FILE), bytes)
            .map_err(|_| failed("agents_record_write_failed"))
    }

    /// Removes the copies of agents accepted longer ago than the chosen days. Only accepted
    /// agents lose a copy without being asked; unaccepted work stays, and so does a copy that
    /// was written to since. Once the removals have taken `check_within` together, the other
    /// copies wait for the next call.
    pub(super) fn expire(&self, held: &mut Held) {
        let settings = Self::cleanup_settings(held);
        if settings.mode != CleanupMode::AfterDays {
            return;
        }
        let before = now_ms().saturating_sub(u64::from(settings.days) * DAY_MS);
        let over = |record: &&Record| {
            record.state == State::Accepted
                && !record.copy_changed
                && record.accepted_at_ms <= before
                && Self::worktree(record).exists()
        };
        let over: Vec<Record> = held.records.all().filter(over).cloned().collect();
        let began = Instant::now();
        for record in over {
            if began.elapsed() >= self.check_within {
                break;
            }
            let git = self.git(&record.root);
            let landed = record.kept.as_ref().ok_or("agents_changes_lost");
            match landed.and_then(|commit| git.tree_of(commit)) {
                Ok(tree) => self.clean_up(held, record, &tree),
                Err(code) => eprintln!("agents_cleanup_failed id={} code={code}", record.id),
            }
        }
    }

    /// Removes the copy of an accepted agent unless it was written to since, files git ignores
    /// included, or cannot all be looked at within `check_within`. Such a copy, and one that
    /// could not be removed, stays whole until the owner removes it: it is not looked at again,
    /// and Activity says once that it stays and why. Where git cannot start at all the copy
    /// waits for the next call.
    /// Inputs: what is held, the agent's record and the tree of its files as accepted.
    pub(super) fn clean_up(&self, held: &mut Held, mut record: Record, accepted: &str) {
        let root = record.root.clone();
        let git = self.git(&root);
        let same: Result<bool, &'static str> = git.within(self.check_within, || {
            let (_, tree) = Self::agent_snapshot(&git, &record)?;
            Ok(tree == accepted && !ignored_since(&git, &record, record.accepted_at_ms))
        });
        let logged = |code: &str| eprintln!("agents_cleanup_failed id={} code={code}", record.id);
        let told = match same {
            Ok(false) => Told::CopyStays,
            Ok(true) => match self.remove_landed(&record).inspect_err(|code| logged(code)) {
                Ok(()) => return kept::forget(self.layout.state_root(), &record.id),
                Err(code) if git::unstarted(code) => return,
                Err(aside::HOLDS_DISK) => Told::CopyHoldsDisk,
                Err(_) => Told::CopyUnremoved,
            },
            Err(code) => {
                logged(code);
                if git::unstarted(code) {
                    return;
                }
                Told::CopyStays
            }
        };
        if !Self::worktree(&record).exists() {
            return;
        }
        activity::tell(self.layout.state_root(), &record, told, now_ms());
        record.copy_changed = true;
        if Self::put(held, record.clone()).is_err() {
            held.records.hold(record);
        }
    }

    /// Removes the copy of an accepted agent and sets a git folder of its own aside, which a
    /// restore after an undo gives back. Input: the record. Output: done, or why the copy stays.
    fn remove_landed(&self, record: &Record) -> Result<(), &'static str> {
        if !record.own_branch {
            return self.copy_out(record);
        }
        let copy = Self::worktree(record);
        discarded_git::keep(record, &copy, &self.leaving)?;
        let removed = self.copy_out(record);
        if removed.is_err() && copy.exists() {
            discarded_git::back_if_missing(record, &copy);
        }
        removed
    }

    /// The folders of agents in a project that no record names, and what was set aside of a
    /// discarded agent's git folder, those being deleted left out. Output: where each is, by its
    /// name.
    fn left_over(&self, held: &Held, root: &Path) -> BTreeMap<String, PathBuf> {
        let [copies, discarded] = aside::places(root);
        let real = |folder: &PathBuf| {
            kernel_sandbox::paths::canonical(folder).is_ok_and(|real| real == *folder)
        };
        let unrecorded = |entry: fs::DirEntry| {
            entry.file_type().ok().filter(fs::FileType::is_dir)?;
            let name = entry.file_name().into_string().ok()?;
            let place = entry.path();
            let of_agent = match place.starts_with(&discarded) {
                true => aside::is_aside(name.as_ref()),
                false => name.starts_with(PREFIX) && held.records.get(&name).is_none(),
            };
            (of_agent && !self.leaving.holds(&place)).then_some((name, place))
        };
        let folders = [&discarded, &copies]
            .into_iter()
            .filter(|place| real(place));
        let entries = folders.filter_map(|place| fs::read_dir(place).ok());
        entries
            .flatten()
            .flatten()
            .filter_map(unrecorded)
            .take(LEFTOVERS_MAX)
            .collect()
    }

    /// The names of what [`Self::left_over`] finds.
    pub(super) fn orphans(&self, held: &Held, root: &Path) -> Vec<String> {
        self.left_over(held, root).into_keys().collect()
    }

    /// Sets one leftover and its admin folder aside, to be deleted while no agent is held. The
    /// name must be one [`Self::orphans`] lists now, so a caller's text is never a path of its
    /// own. Output: where they are now.
    pub(super) fn removed_orphan(
        &self,
        held: &Held,
        root: &Path,
        name: &str,
    ) -> Result<Vec<PathBuf>, Refusal> {
        let place = self.left_over(held, root).remove(name);
        let place = place.ok_or_else(|| rejected("agents_leftover_unknown"))?;
        let [copies, _] = aside::places(root);
        if !place.starts_with(&copies) {
            return Ok(vec![place]);
        }
        let copy = self.leaving.set_aside(&place, &copies, name);
        let copy = copy.map_err(|_| failed(aside::UNREMOVED))?;
        let admin = root.join(".git/worktrees").join(name);
        let admin = self.leaving.set_admin_aside(root, &admin, name);
        let admin = admin.map_err(failed)?;
        Ok(copy.into_iter().chain(admin).collect())
    }
}
