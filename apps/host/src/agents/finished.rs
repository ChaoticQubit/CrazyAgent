use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Instant;

use sdk::Refusal;
use sdk::generated::agents::{CleanupMode, CleanupSettings};
use serde_json::{Value, json};

use super::activity::{self, Told};
use super::aside::late::Since;
use super::land::ignored::ignored_since;
use super::land::links;
use super::land::steps::at;
use super::records::{Record, Removal, State};
use super::turn::Turn;
use super::{
    AgentCaps, Held, aside, briefed, discarded_git, failed, git, kept, now_ms, rejected, typing,
};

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
    /// was written to since. What an ended host had begun to delete goes too. Every agent can be
    /// looked at meanwhile. Once the removals have taken `check_within` together, the other copies
    /// wait for the next call. Input: the turn.
    pub(super) fn expire(&self, held: &mut Turn<'_>) {
        let settings = Self::cleanup_settings(held);
        let by_days = settings.mode == CleanupMode::AfterDays;
        let before = now_ms().saturating_sub(u64::from(settings.days) * DAY_MS);
        let over = |record: &&Record| {
            let expired = by_days
                && record.state == State::Accepted
                && !record.copy_changed
                && record.removal == Removal::None
                && record.accepted_at_ms <= before
                && Self::worktree(record).exists();
            record.removal == Removal::Going || expired
        };
        let over: Vec<Record> = held.records.all().filter(over).cloned().collect();
        let began = Instant::now();
        for record in over {
            if began.elapsed() >= self.check_within {
                break;
            }
            let id = &record.id;
            if record.removal == Removal::Going {
                let since = Since::moment(record.removal_ms);
                let removed = self.deleted(held, &record, Some(since));
                if let Err(code) = self.disk_told(&record, removed) {
                    eprintln!("agents_cleanup_failed id={id} code={code}");
                }
                continue;
            }
            let git = self.git(&record.root);
            let landed = record.kept.as_ref().ok_or("agents_changes_lost");
            let tree = held.apart(|| landed.and_then(|commit| git.tree_of(commit)));
            match tree {
                Ok(tree) => self.clean_up(held, record, &tree),
                Err(code) => eprintln!("agents_cleanup_failed id={id} code={code}"),
            }
        }
    }

    /// Removes the copy of an accepted agent unless it was written to since, files git ignores
    /// included, holds a repository or files git does not look at, or cannot all be looked at
    /// within `check_within`. Such a copy, and one that could not be removed, stays until the owner
    /// removes it: it is not looked at again, and Activity says once that it stays and why. Where
    /// git cannot start at all the copy waits for the next call. Every agent can be looked at while
    /// the copy is looked at and removed.
    /// Inputs: the turn, the agent's record and the tree of its files as accepted.
    pub(super) fn clean_up(&self, held: &mut Turn<'_>, record: Record, accepted: &str) {
        let git = self.git(&record.root);
        let since = Since::moment(now_ms());
        let same = held.apart(|| {
            at("copy looked");
            git.within(self.check_within, || {
                let (_, tree) = Self::agent_snapshot(&git, &record)?;
                Ok(tree == accepted
                    && !ignored_since(&git, &record, record.accepted_at_ms)
                    && !links::holds_apart(&git, &record, accepted))
            })
        });
        let done = same.and_then(|same| match same {
            true => self
                .remove_landed(held, &record, Some(since))
                .map(|()| None),
            false => Ok(Some(Told::CopyStays)),
        });
        let told = match done {
            Ok(None) => {
                return held.apart(|| kept::forget(self.layout.state_root(), &record.id));
            }
            Ok(Some(told)) => told,
            Err(code) => {
                eprintln!("agents_cleanup_failed id={} code={code}", record.id);
                match (code, same) {
                    (code, _) if git::unstarted(code) => return,
                    (aside::HOLDS_DISK, _) => Told::CopyHoldsDisk,
                    (_, Ok(_)) => Told::CopyUnremoved,
                    (_, Err(_)) => Told::CopyStays,
                }
            }
        };
        if Self::worktree(&record).exists() {
            activity::tell(self.layout.state_root(), &record, told, now_ms());
            Self::only_by_owner(held, &record.id);
        }
    }

    /// Removes the copy of a closed agent and what is kept beside it, as the owner asked, while
    /// every agent can be looked at. Of a discarded agent whose copy did not go, what is left of the
    /// copy goes alone, so that a restore still gives everything back. Input: the agent's id.
    pub(super) fn removed(&self, id: &str) -> Result<(), Refusal> {
        let (mut held, still) = self.change_of(id)?;
        let record = Self::record(&held, id)?;
        if !matches!(record.state, State::Accepted | State::Discarded) {
            return Err(rejected("agents_still_open"));
        }
        drop(still);
        let removed = self.remove_landed(&mut held, &record, None);
        self.disk_told(&record, removed).map_err(failed)?;
        if record.state == State::Discarded && record.removal != Removal::None {
            return Ok(());
        }
        held.apart(|| {
            at("copy gone");
            discarded_git::forget(&record, &self.leaving).map_err(failed)?;
            kept::forget(self.layout.state_root(), id);
            briefed::forget(self.layout.state_root(), id);
            let _ = fs::remove_file(typing::note_file(self.layout.state_root(), id));
            Ok(())
        })
    }

    /// Removes the copy of a closed agent and sets a git folder of its own aside, which a
    /// restore gives back. That is noted before the copy goes, so that the next host goes on where
    /// this one stops. Inputs: the turn, the agent's record and since when what is written into the
    /// copy keeps it, as [`AgentCaps::deleted`] takes it. Output: done or why the copy stays.
    fn remove_landed(
        &self,
        held: &mut Turn<'_>,
        record: &Record,
        since: Option<Since>,
    ) -> Result<(), &'static str> {
        let copy = Self::worktree(record);
        if record.own_branch {
            held.apart(|| match record.state {
                State::Discarded => discarded_git::keep_left(record, &copy, &self.leaving),
                _ => discarded_git::keep(record, &copy, &self.leaving),
            })?;
        }
        Self::noted_removal(held, &record.id, Removal::Going);
        let removed = self.deleted(held, record, since);
        let left = held.records.get(&record.id);
        let whole = left.is_none_or(|of| of.removal == Removal::None);
        if record.own_branch && removed.is_err() && whole && copy.exists() {
            held.apart(|| discarded_git::back_if_missing(record, &copy));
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
        held: &mut Turn<'_>,
        root: &Path,
        name: &str,
    ) -> Result<Vec<PathBuf>, Refusal> {
        let place = self.left_over(held, root).remove(name);
        let place = place.ok_or_else(|| rejected("agents_leftover_unknown"))?;
        let [copies, _] = aside::places(root);
        if !place.starts_with(&copies) {
            return Ok(vec![place]);
        }
        held.apart(|| {
            at("copy goes");
            let copy = self.leaving.set_aside(&place, &copies, name, None);
            let copy = copy.map_err(|_| failed(aside::UNREMOVED))?;
            let admin = root.join(".git/worktrees").join(name);
            let admin = self.leaving.set_admin_aside(root, &admin, name);
            let admin = admin.map_err(failed)?;
            Ok(copy.into_iter().chain(admin).collect())
        })
    }
}
