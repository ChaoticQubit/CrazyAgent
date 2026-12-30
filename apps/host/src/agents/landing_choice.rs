//! Where accepted work lands: the branch and the kind of commit, chosen per project.

use std::collections::BTreeMap;
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::Path;

use landing::{Lease, Verb};
use sdk::Refusal;
use sdk::generated::agents::{Landing, LandingMode};
use serde::{Deserialize, Serialize};

use super::git::Git;
use super::land::update::holds;
use super::own_branch;
use super::records::Record;
use super::{AgentCaps, Held, failed, rejected};

const LANDING_FILE: &str = "landing";
const PROJECTS_MAX: usize = 4_096;

#[derive(Deserialize, Serialize)]
struct Saved {
    branch: Option<String>,
    merge: bool,
}

/// Every project's saved choice. Output: them, none when no choice was ever saved, or
/// `agents_landing_unreadable`, which leaves the file as it is.
fn saved(held: &Held) -> Result<BTreeMap<String, Saved>, Refusal> {
    let unreadable = || failed("agents_landing_unreadable");
    match fs::read(held.records.folder().join(LANDING_FILE)) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| unreadable()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(_) => Err(unreadable()),
    }
}

/// Puts the choices in place through a temporary file and a rename, so a write that stops
/// part way leaves the old file.
fn replace(folder: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let next = folder.join("landing.next");
    let mut file = fs::File::create(&next)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    fs::rename(&next, folder.join(LANDING_FILE))
}

impl AgentCaps {
    /// The saved choice of a project; 2.4.4's default, a squash commit on the branch the
    /// agent started from, when none is saved. Refused when the saved choices cannot be read.
    pub(super) fn landing_of(held: &Held, project: &str) -> Result<Landing, Refusal> {
        let found = saved(held)?.remove(project);
        let merge = found.as_ref().is_some_and(|choice| choice.merge);
        Ok(Landing {
            branch: found.and_then(|choice| choice.branch),
            mode: if merge {
                LandingMode::Merge
            } else {
                LandingMode::Squash
            },
        })
    }

    /// Saves a project's choice. A named branch must be a local branch of the project that
    /// is no agent's own; no branch, or an empty name, keeps the default.
    pub(super) fn keep_landing(
        held: &Held,
        git: &Git<'_>,
        project: String,
        landing: Landing,
    ) -> Result<(), Refusal> {
        let branch = landing.branch.filter(|name| !name.is_empty());
        if let Some(name) = &branch {
            let found = git.run(&Verb::BranchCommit {
                branch: name.clone(),
            });
            if name.starts_with("agent/") || !found.is_ok_and(|ran| ran.code == 0) {
                return Err(rejected("agents_landing_branch_invalid"));
            }
        }
        let mut all = saved(held)?;
        let merge = landing.mode == LandingMode::Merge;
        all.insert(project, Saved { branch, merge });
        if all.len() > PROJECTS_MAX {
            return Err(rejected("agents_landing_branch_invalid"));
        }
        let bytes = serde_json::to_vec(&all).map_err(|_| failed("agents_record_write_failed"))?;
        replace(held.records.folder(), &bytes).map_err(|_| failed("agents_record_write_failed"))
    }

    /// Unpacks the agent's commits into a quarantine the host wrote and has git check every
    /// object strictly, so a malformed one never reaches the project's store.
    fn checked(
        git: &Git<'_>,
        record: &Record,
        worktree: &Path,
        quarantine: &Path,
        file: &Path,
    ) -> Result<(), &'static str> {
        own_branch::quarantine(quarantine, &record.root)?;
        own_branch::cut_short(quarantine, &record.root)?;
        let lease = Lease {
            gitdir: quarantine.to_path_buf(),
            path: worktree.to_path_buf(),
        };
        git.output(&Verb::Unbundle {
            lease: Some(lease.clone()),
            file: file.to_path_buf(),
        })?;
        let held = fs::read_dir(quarantine.join("objects/pack"))
            .map_err(|_| "agents_own_branch_failed")?;
        let mut packs = 0;
        for entry in held {
            let pack = entry.map_err(|_| "agents_own_branch_failed")?.path();
            if pack.extension().is_none_or(|end| end != "pack") {
                continue;
            }
            git.output(&Verb::CheckPack {
                lease: lease.clone(),
                index: quarantine.join("checked.idx"),
                pack,
            })?;
            packs += 1;
        }
        if packs == 1 {
            Ok(())
        } else {
            Err("agents_own_branch_failed")
        }
    }

    /// The agent's last commit, brought into the project's repository first when the agent
    /// keeps its commits in a git folder of its own. Output: the commit, and its tree when
    /// that is known.
    fn agent_head(
        git: &Git<'_>,
        record: &Record,
        started: &str,
    ) -> Result<(String, Option<String>), &'static str> {
        if !record.own_branch {
            if let Some(tip) = git.branch_tip(&record.branch) {
                return Ok((tip.commit, Some(tip.tree)));
            }
            let branch = record.branch.clone();
            return Ok((git.id(&Verb::BranchCommit { branch })?, None));
        }
        let worktree = Self::worktree(record);
        let head = own_branch::head(&worktree, &record.branch)?;
        if head == started {
            return Ok((head, None));
        }
        let admin = Self::lease(record).gitdir;
        let (folder, file) = (admin.join("import.git"), admin.join("import.bundle"));
        let brought = own_branch::staging(&folder, &record.root, &worktree, &record.branch, &head)
            .and_then(|()| {
                git.output(&Verb::Bundle {
                    lease: Lease {
                        gitdir: folder.clone(),
                        path: worktree.clone(),
                    },
                    file: file.clone(),
                    base: started.to_owned(),
                    branch: record.branch.clone(),
                })
            })
            .and_then(|_| Self::checked(git, record, &worktree, &admin.join("check.git"), &file))
            .and_then(|()| {
                git.output(&Verb::Unbundle {
                    lease: None,
                    file: file.clone(),
                })
            });
        let cleared = (fs::remove_dir_all(&folder), fs::remove_file(&file));
        let checked = admin.join("check.git");
        let cleared = (
            cleared,
            fs::symlink_metadata(&checked).is_err() || fs::remove_dir_all(&checked).is_ok(),
        );
        brought?;
        if cleared.0.0.is_err() || cleared.0.1.is_err() || !cleared.1 {
            return Err("agents_own_branch_failed");
        }
        Ok((head, None))
    }

    /// The agent's own last commit, and the commit a merge commit takes as its second parent:
    /// that one, or one over it holding what the agent left uncommitted. Refused unless both
    /// the agent's commit and the target descend from where the agent started, and the target
    /// holds what updates brought into the agent's commits, so no history the owner's diff left
    /// out comes in.
    pub(super) fn own_commits(
        git: &Git<'_>,
        record: &Record,
        old: &str,
        tree: String,
    ) -> Result<(String, String), &'static str> {
        let started = record.started_from.as_ref().unwrap_or(&record.base);
        let (head, known) = Self::agent_head(git, record, started)?;
        for newer in [head.as_str(), old] {
            if newer == started {
                continue;
            }
            let ran = git.run(&Verb::IsAncestor {
                older: started.clone(),
                newer: newer.to_owned(),
            })?;
            if ran.code != 0 {
                return Err("agents_merge_needs_shared_history");
            }
        }
        let updated = record.brought.iter().chain([&record.base]);
        for commit in updated.filter(|commit| *commit != started) {
            if !holds(git, commit, old)? && holds(git, commit, &head)? {
                return Err("agents_merge_needs_shared_history");
            }
        }
        let committed = known.map_or_else(|| git.tree_of(&head), Ok)?;
        if committed == tree {
            return Ok((head.clone(), head));
        }
        let kept = git.id(&Verb::Commit {
            tree,
            parents: vec![head.clone()],
            identity: git.owner_identity()?,
            message: super::land::subject(&record.task),
        })?;
        Ok((head, kept))
    }
}
