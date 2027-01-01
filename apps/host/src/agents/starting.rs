//! How an agent is started: on an account of its project's pool, in a copy of the project of
//! its own.

use std::path::PathBuf;
use std::sync::atomic::Ordering;

use crazyagent_plugin_harnesses::spec::{Harness, harness as known_harness};
use kernel_processes::exec::Size;
use kernel_sandbox::policy::AgentAccess;
use landing::Verb;
use sdk::Refusal;
use sdk::generated::agents::Agent;
use sdk::launch::Role;

use super::git::Git;
use super::records::{Record, Removal, State};
use super::turn::Turn;
use super::writer::Writer;
use super::{AgentCaps, Held, Picked, SEQ, TASK_BYTES_MAX, failed, now_ms, own_branch, rejected};

/// What a new agent is known by from before its start: an id no other agent of this host
/// has, and the time the id holds.
#[derive(Clone)]
pub(super) struct Born {
    pub(super) id: String,
    pub(super) at_ms: u64,
}

impl Born {
    pub(super) fn now() -> Self {
        let at_ms = now_ms();
        let id = format!("ag-{at_ms}-{}", SEQ.fetch_add(1, Ordering::Relaxed));
        Self { id, at_ms }
    }
}

/// What a start was asked for: the project, its folder, the harness and the task.
pub(super) struct Asked {
    pub(super) born: Born,
    pub(super) project: String,
    pub(super) root: PathBuf,
    pub(super) harness: String,
    pub(super) task: String,
    pub(super) role: Role,
    pub(super) session: bool,
}

impl AgentCaps {
    /// Starts a new agent on an account of the project's pool. Inputs: the project, the
    /// harness, the task and, for a run on a terminal, its size. Output: the agent, or the
    /// refusal, with nothing left behind.
    pub(super) fn start_new(
        &self,
        project: String,
        harness: String,
        task: String,
        screen: Option<Size>,
        role: Role,
    ) -> Result<Agent, Refusal> {
        self.start_as(Born::now(), project, harness, task, screen, role)
    }

    /// [`Self::start_new`] of an agent already known by an id.
    pub(super) fn start_as(
        &self,
        born: Born,
        project: String,
        harness: String,
        task: String,
        screen: Option<Size>,
        role: Role,
    ) -> Result<Agent, Refusal> {
        let spec = Self::askable(&harness, &task)?;
        let _waiting = self.warmed(&project, Some(&born.id));
        let root = self.project_root(&project)?;
        #[cfg(test)]
        self.at(super::pending::Moment::Turn);
        let mut held = self.held_to_start()?;
        self.reap(&mut held)?;
        Self::wanted(&held, &born.id)?;
        let picked = held
            .apart(|| self.accounts.pick(spec.id, &project, &task))
            .map_err(failed)?;
        let started = self.started(
            &mut held,
            Asked {
                born,
                project,
                root,
                harness,
                task,
                role,
                session: false,
            },
            &picked,
            screen,
        );
        if started.is_err() {
            self.accounts.release(picked.id);
        }
        started
    }

    /// What a start needs of its harness and task. Inputs: both. Output: the harness, or the
    /// refusal.
    pub(super) fn askable(harness: &str, task: &str) -> Result<&'static Harness, Refusal> {
        if task.trim().is_empty() || task.len() > TASK_BYTES_MAX || task.contains('\0') {
            return Err(rejected("agents_task_invalid"));
        }
        known_harness(harness).map_err(rejected)
    }

    /// Refuses a start the owner has stopped. Inputs: what is held and the agent's id.
    fn wanted(held: &Held, id: &str) -> Result<(), Refusal> {
        match held.starts.stopped(id) {
            true => Err(failed("agents_start_stopped")),
            false => Ok(()),
        }
    }

    /// Ends the run of an agent the owner stopped while it launched. The start that fails
    /// gives the account back, so the run lets go of it first.
    fn still_wanted(&self, held: &mut Turn<'_>, id: &str) -> Result<(), Refusal> {
        Self::wanted(held, id).or_else(|stopped| {
            if let Some(live) = held.live.get_mut(id) {
                live.account = None;
            }
            self.halt(held, id).and(Err(stopped))
        })
    }

    /// Saves the record of a run that has just started. A run whose record cannot be saved
    /// is ended, since nothing would show it. Its account is then the caller's to give back.
    pub(super) fn keep_run(&self, held: &mut Turn<'_>, record: Record) -> Result<(), Refusal> {
        #[cfg(test)]
        self.at(super::pending::Moment::Launched);
        let id = record.id.clone();
        Self::put(held, record).or_else(|unsaved| {
            if let Some(live) = held.live.get_mut(&id) {
                live.account = None;
            }
            self.halt_for(held, &id, None).and(Err(unsaved))
        })
    }

    /// Starts the harness of an agent that is neither accepted nor discarded again. Input:
    /// its id. Output: nothing, or the refusal; where this computer can hold no agent the run it
    /// has goes on.
    pub(super) fn start_again(&self, held: &mut Turn<'_>, id: &str) -> Result<(), Refusal> {
        let record = Self::record(held, id)?;
        if matches!(record.state, State::Accepted | State::Discarded) {
            return Err(rejected("agents_already_closed"));
        }
        if record.is_session() {
            return Err(rejected("agents_terminal_only"));
        }
        held.apart(|| self.holds_agents(&record.project, &record.root))?;
        self.halt_for(held, id, None)?;
        let picked = held
            .apart(|| {
                self.accounts
                    .pick(&record.harness, &record.project, &record.task)
            })
            .map_err(failed)?;
        let mut record = Self::record(held, id)?;
        record.account = picked.id;
        record.terminal = false;
        record.started_ms = now_ms();
        if let Err(refusal) = self.launch(held, &mut record, &picked, None) {
            self.accounts.release(picked.id);
            return Err(refusal);
        }
        record.state = State::Running;
        self.keep_run(held, record)
            .inspect_err(|_| self.accounts.release(picked.id))?;
        held.starts.launched(id);
        Ok(())
    }

    /// The rest of a start once an account is picked: record, worktree, harness. What is held
    /// is let go of while git and the harness are waited for.
    pub(super) fn started(
        &self,
        held: &mut Turn<'_>,
        asked: Asked,
        picked: &Picked,
        screen: Option<Size>,
    ) -> Result<Agent, Refusal> {
        let Asked {
            born: Born { id, at_ms: now },
            project,
            root,
            harness,
            task,
            role,
            session,
        } = asked;
        let paths = self.projects.launch_paths(&project)?;
        let access = paths.policy().access;
        let git = self.git(&root);
        Self::room(held, &root)?;
        held.apart(|| self.holds_agents(&project, &root))?;
        held.apart(|| git.worktrees_folder()).map_err(failed)?;
        let chosen = Self::landing_of(held, &project)?.branch;
        let (base, target) = held.apart(|| Self::begins_at(&git, chosen))?;
        let mut record = Record {
            branch: format!("agent/{id}"),
            id,
            project,
            root: root.clone(),
            harness,
            task,
            state: State::Stopped,
            base: base.clone(),
            target,
            account: picked.id,
            terminal: screen.is_some(),
            started_ms: now,
            kept: None,
            kept_head: None,
            accepted: None,
            accepted_at_ms: 0,
            copy_changed: false,
            removal: Removal::None,
            removal_ms: 0,
            read_ms: 0,
            landed_on: None,
            started_from: Some(base),
            brought: Vec::new(),
            session: Some(session),
            own_branch: access != AgentAccess::Sandboxed,
            writer: Writer::of_new(access),
        };
        held.making.insert(record.id.clone());
        let made = self.made_copy(held, &git, &mut record, role);
        held.making.remove(&record.id);
        let launched = made
            .and_then(|()| Self::wanted(held, &record.id))
            .and_then(|()| self.launch(held, &mut record, picked, screen))
            .and_then(|()| self.still_wanted(held, &record.id));
        if let Err(refusal) = launched {
            if held.records.get(&record.id).is_some() {
                self.abandon(held, &record);
            }
            return Err(refusal);
        }
        record.state = State::Running;
        self.keep_run(held, record.clone())?;
        held.starts.launched(&record.id);
        Ok(Self::view(&record))
    }
    /// The commit a new agent begins at and the branch its work is for. Inputs: the project's
    /// git and the branch the owner chose, if any.
    fn begins_at(git: &Git<'_>, chosen: Option<String>) -> Result<(String, String), Refusal> {
        let Some(branch) = chosen else {
            let head = git.id(&Verb::Head);
            return Ok((
                head.map_err(|_| failed("agents_project_no_commit"))?,
                git.current_branch().map_err(failed)?,
            ));
        };
        let tip = Verb::BranchCommit {
            branch: branch.clone(),
        };
        let gone = |_| failed("agents_landing_branch_gone");
        Ok((git.id(&tip).map_err(gone)?, branch))
    }

    /// Records a new agent and makes its copy of the project. Inputs: what is held, the
    /// project's git, the record and the role it runs in.
    fn made_copy(
        &self,
        held: &mut Turn<'_>,
        git: &Git<'_>,
        record: &mut Record,
        role: Role,
    ) -> Result<(), Refusal> {
        Self::put(held, record.clone())?;
        if role == Role::Workflow {
            held.records
                .note_workflow(&record.id)
                .map_err(|_| failed("agents_record_write_failed"))?;
        }
        let worktree = Self::worktree(record);
        held.apart(|| Self::checkout(git, record, &worktree))
            .map_err(failed)?;
        self.owe_graph(&held.records, record);
        if record.own_branch {
            let gitdir = Self::lease(record).gitdir;
            held.apart(|| {
                own_branch::give(
                    &record.root,
                    &worktree,
                    &gitdir,
                    &record.branch,
                    &record.base,
                )
            })
            .map_err(failed)?;
        }
        Ok(())
    }
}
