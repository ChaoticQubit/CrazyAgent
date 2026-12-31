//! How an agent is started: on an account of its project's pool, in a copy of the project of
//! its own.

use std::path::PathBuf;
use std::sync::atomic::Ordering;

use crazyagent_plugin_harnesses::spec::harness as known_harness;
use kernel_processes::exec::Size;
use kernel_sandbox::policy::AgentAccess;
use landing::Verb;
use sdk::Refusal;
use sdk::generated::agents::Agent;
use sdk::launch::Role;

use super::git::Git;
use super::records::{Record, State};
use super::turn::Turn;
use super::writer::Writer;
use super::{AgentCaps, Picked, SEQ, TASK_BYTES_MAX, failed, now_ms, own_branch, rejected};

/// What a start was asked for: the project, its folder, the harness and the task.
pub(super) struct Asked {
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
        if task.trim().is_empty() || task.len() > TASK_BYTES_MAX || task.contains('\0') {
            return Err(rejected("agents_task_invalid"));
        }
        let spec = known_harness(&harness).map_err(rejected)?;
        let _waiting = self.warmed(&project, None);
        let root = self.project_root(&project)?;
        let mut held = self.held_to_start()?;
        self.reap(&mut held)?;
        let picked = held
            .apart(|| self.accounts.pick(spec.id, &project, &task))
            .map_err(failed)?;
        let started = self.started(
            &mut held,
            Asked {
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

    /// Starts the harness of an agent that is neither accepted nor discarded again. Input:
    /// its id. Output: nothing, or the refusal.
    pub(super) fn start_again(&self, held: &mut Turn<'_>, id: &str) -> Result<(), Refusal> {
        let record = Self::record(held, id)?;
        if matches!(record.state, State::Accepted | State::Discarded) {
            return Err(rejected("agents_already_closed"));
        }
        if record.is_session() {
            return Err(rejected("agents_terminal_only"));
        }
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
        Self::put(held, record)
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
        held.apart(|| git.worktrees_folder()).map_err(failed)?;
        let chosen = Self::landing_of(held, &project)?.branch;
        let (base, target) = held.apart(|| Self::begins_at(&git, chosen))?;
        let now = now_ms();
        let id = format!("ag-{now}-{}", SEQ.fetch_add(1, Ordering::Relaxed));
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
        let launched = made.and_then(|()| self.launch(held, &mut record, picked, screen));
        if let Err(refusal) = launched {
            if held.records.get(&record.id).is_some() {
                self.abandon(held, &record);
            }
            return Err(refusal);
        }
        record.state = State::Running;
        Self::put(held, record.clone())?;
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
