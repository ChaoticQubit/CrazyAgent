use std::collections::BTreeSet;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;
use std::time::Instant;

use sdk::Refusal;
use sdk::generated::agents::{CleanupMode, CleanupSettings};
use serde_json::{Value, json};

use super::activity::{self, Told};
use super::hold::Hold;
use super::land::ignored::ignored_since;
use super::land::removal::{Apart, REMOVING};
use super::land::steps::at;
use super::land::{links, remove_real_folder};
use super::reads::{Changing, READING};
use super::records::{Record, Removal, State};
use super::{AgentCaps, Held, briefed, discarded_git, failed, git, kept, now_ms, rejected, typing};

/// The file of the cleanup choice, beside the records and never read as one.
const CLEANUP_FILE: &str = "cleanup.settings";

/// The bounds of the days a copy is kept, as 2.4.4 bounds them.
const DAYS_MIN: u16 = 1;
const DAYS_MAX: u16 = 365;

const DAY_MS: u64 = 24 * 60 * 60 * 1000;

/// What every agent's folder name starts with.
const PREFIX: &str = "ag-";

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
    /// was written to since. What an ended host had begun to delete goes too. Every other agent goes
    /// on meanwhile. Once the removals have taken `check_within` together, the other copies wait for
    /// the next call. Input: the hold on all agents. Output: it, taken anew.
    pub(super) fn expire<'a>(&'a self, mut held: Hold<'a>) -> Hold<'a> {
        let settings = Self::cleanup_settings(&held);
        let by_days = settings.mode == CleanupMode::AfterDays;
        let before = now_ms().saturating_sub(u64::from(settings.days) * DAY_MS);
        let over = |held: &Held, record: &Record| {
            let expired = by_days
                && record.state == State::Accepted
                && !record.copy_changed
                && record.removal == Removal::None
                && record.accepted_at_ms <= before
                && Self::worktree(record).exists();
            let goes = record.removal == Removal::Going || expired;
            goes && !held.apart.contains_key(&record.id)
        };
        let all = held.records.all().filter(|record| over(&held, record));
        let ids: Vec<String> = all.map(|record| record.id.clone()).collect();
        let began = Instant::now();
        for id in ids {
            if began.elapsed() >= self.check_within {
                break;
            }
            let record = held.records.get(&id);
            let Some(record) = record.filter(|record| over(&held, record)).cloned() else {
                continue;
            };
            if record.removal == Removal::Going {
                let apart = Apart::new(self, &mut held, &id, REMOVING);
                drop(held);
                let (now, removed) = self.deleted(apart, &record);
                held = now;
                if let Err(code) = removed {
                    eprintln!("agents_cleanup_failed id={id} code={code}");
                }
                continue;
            }
            let git = self.git(&record.root);
            let landed = record.kept.as_ref().ok_or("agents_changes_lost");
            match landed.and_then(|commit| git.tree_of(commit)) {
                Ok(tree) => held = self.clean_up(held, None, record, &tree),
                Err(code) => eprintln!("agents_cleanup_failed id={} code={code}", record.id),
            }
        }
        held
    }

    /// Removes the copy of an accepted agent unless it was written to since, files git ignores
    /// included, holds a repository or files git does not look at, or cannot all be looked at
    /// within `check_within`. Such a copy stays until the owner removes it: it is not looked at
    /// again, and Activity says once that it stays and why. One whose removal failed is not tried
    /// again by itself, and where git cannot start at all the copy waits for the next call. The copy
    /// is looked at and removed while every other agent goes on.
    /// Inputs: the hold on all agents, the leave to change the copy when there is one, the agent's
    /// record and the tree of its files as accepted. Output: the hold, taken anew.
    pub(super) fn clean_up<'a>(
        &'a self,
        mut held: Hold<'a>,
        still: Option<Changing<'_>>,
        record: Record,
        accepted: &str,
    ) -> Hold<'a> {
        let apart = Apart::new(self, &mut held, &record.id, READING);
        drop(held);
        drop(still);
        at("copy looked");
        let git = self.git(&record.root);
        let same = git.within(self.check_within, || {
            let (_, tree) = Self::agent_snapshot(&git, &record)?;
            Ok(tree == accepted
                && !ignored_since(&git, &record, record.accepted_at_ms)
                && !links::holds_apart(&git, &record, accepted))
        });
        if matches!(same, Ok(true)) {
            let (held, removed) = self.remove_landed(apart, &record);
            match removed {
                Ok(()) => kept::forget(self.layout.state_root(), &record.id),
                Err(code) => eprintln!("agents_cleanup_failed id={} code={code}", record.id),
            }
            return held;
        }
        let mut held = apart.over();
        if let Err(code) = same {
            eprintln!("agents_cleanup_failed id={} code={code}", record.id);
        }
        match same {
            Ok(true) => {}
            Err(code) if git::unstarted(code) => {}
            Err(_) if !Self::worktree(&record).exists() => {}
            Ok(false) | Err(_) => {
                activity::tell(self.layout.state_root(), &record, Told::CopyStays, now_ms());
                Self::only_by_owner(&mut held, &record.id);
            }
        }
        held
    }

    /// Removes the copy of a closed agent and what is kept beside it, as the owner asked, while every
    /// other agent goes on. Input: the agent's id.
    pub(super) fn removed(&self, id: &str) -> Result<(), Refusal> {
        let still = self.reads.changing(Some(id))?;
        let mut held = self.held();
        Self::not_apart(&held, id)?;
        let record = Self::record(&held, id)?;
        if !matches!(record.state, State::Accepted | State::Discarded) {
            return Err(rejected("agents_still_open"));
        }
        let apart = Apart::new(self, &mut held, id, REMOVING);
        drop(held);
        drop(still);
        let (mut held, removed) = self.remove_landed(apart, &record);
        removed.map_err(failed)?;
        let _apart = Apart::new(self, &mut held, id, REMOVING);
        drop(held);
        at("copy gone");
        discarded_git::forget(&record).map_err(failed)?;
        kept::forget(self.layout.state_root(), &record.id);
        let _ = std::fs::remove_file(briefed::kept_file(self.layout.state_root(), &record.id));
        let _ = std::fs::remove_file(typing::note_file(self.layout.state_root(), &record.id));
        Ok(())
    }

    /// Removes the copy of a closed agent and sets a git folder of its own aside, which a
    /// restore gives back. Inputs: what keeps the agent apart and its record. Output:
    /// the hold on all agents, and done or why the copy stays.
    fn remove_landed<'a>(
        &'a self,
        apart: Apart<'a>,
        record: &Record,
    ) -> (Hold<'a>, Result<(), &'static str>) {
        let copy = Self::worktree(record);
        if record.own_branch
            && let Err(code) = discarded_git::keep(record, &copy)
        {
            return (apart.over(), Err(code));
        }
        let mut held = self.held();
        apart.removing(&mut held);
        Self::noted_removal(&mut held, &record.id, Removal::Going);
        drop(held);
        let (held, removed) = self.deleted(apart, record);
        let left = held.records.get(&record.id);
        let whole = left.is_none_or(|of| of.removal == Removal::None);
        if record.own_branch && removed.is_err() && whole && copy.exists() {
            discarded_git::back_if_missing(record, &copy);
        }
        (held, removed)
    }

    /// The agent folders of a project that no record names.
    pub(super) fn orphans(held: &Held, root: &Path) -> Vec<String> {
        let folder = root
            .join(kernel_common::names::CRAZYAGENT_DIRECTORY)
            .join("worktrees");
        let in_place = kernel_sandbox::paths::canonical(&folder).is_ok_and(|real| real == folder);
        let unrecorded = |entry: fs::DirEntry| {
            entry.file_type().ok().filter(fs::FileType::is_dir)?;
            let name = entry.file_name().into_string().ok()?;
            (name.starts_with(PREFIX) && held.records.get(&name).is_none()).then_some(name)
        };
        let sorted: BTreeSet<String> = in_place
            .then(|| fs::read_dir(&folder).ok())
            .flatten()
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(unrecorded)
            .take(LEFTOVERS_MAX)
            .collect();
        sorted.into_iter().collect()
    }

    /// Removes one leftover while every agent goes on. The name must be one [`Self::orphans`] lists
    /// now, so a caller's text is never a path of its own.
    pub(super) fn removed_orphan(&self, root: &Path, name: &str) -> Result<(), Refusal> {
        let mut held = self.held();
        Self::not_apart(&held, name)?;
        if !Self::orphans(&held, root).iter().any(|have| have == name) {
            return Err(rejected("agents_leftover_unknown"));
        }
        let _apart = Apart::new(self, &mut held, name, REMOVING);
        drop(held);
        at("copy goes");
        let folders = [
            root.join(kernel_common::names::CRAZYAGENT_DIRECTORY)
                .join("worktrees")
                .join(name),
            root.join(".git/worktrees").join(name),
        ];
        for folder in folders {
            remove_real_folder(&folder).map_err(failed)?;
        }
        Ok(())
    }
}
