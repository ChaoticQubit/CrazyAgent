use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use crazyagent_plugin_harnesses::launch::{Account, GitIdentity, Launch, build};
use crazyagent_plugin_harnesses::spec::harness as known_harness;
use kernel_exec_cap::{ClaudeAccount, Harness, HarnessValues};
use kernel_processes::exec::{Owner, RunId, Runs, WRITE_BYTES_MAX};
use kernel_processes::finding::Places;
use kernel_sandbox::net::{SandboxNetwork, SandboxRemote};
use kernel_sandbox::profile::installed::InstalledSandbox;
use landing::Verb;
use sdk::Refusal;
use sdk::generated::agents::{
    self, Accepted, Agent, AgentList, AgentOutput, BranchList, ChangeList, CleanupSettings,
    LeftoverList,
};

use crate::layout::{HostLayout, agent_sandbox_running};
use crate::project_policy::LaunchPaths;
use crate::sdk_exec::{ExecCaps, Leaves, run_key, torn_down};

mod finished;
mod git;
pub(crate) mod host;
mod land;
mod records;
#[cfg(test)]
mod tests;

use git::Git;
use records::{Record, Records, State};

/// The most bytes of a task.
pub const TASK_BYTES_MAX: usize = 32 * 1024;

/// The most agents running at once.
pub const RUNNING_MAX: usize = 8;

/// The most agents one list answers.
const LIST_MAX: usize = 256;

/// The folder of the agent records under the host's state folder.
const RECORDS_FOLDER: &str = "agent-records";

/// The object id of the empty tree in a SHA-1 and a SHA-256 repository.
const EMPTY_TREES: [&str; 2] = [
    "4b825dc642cb6eb9a060e54bf8d69288fbee4904",
    "6ef19b41225c5369f1c104d45d8d85efa9b057b53b14b4b9b939dd74decc5321",
];

/// The endpoint a harness with its own sign-in or key and no address of its own reaches.
const CLAUDE_ENDPOINT: &str = "https://api.anthropic.com";

/// The number of the next run this process makes, for its folder and profile names.
pub(crate) static SEQ: AtomicU64 = AtomicU64::new(1 << 32);

/// Where the owner's projects are. The host answers from its own store, never from a
/// caller's text.
pub trait Projects: Send + Sync {
    /// The folder of a project. Input: the project id. Output: the folder, when known.
    fn root(&self, project: &str) -> Option<PathBuf>;

    /// The project's saved read and hidden folders, as `project_policy::launch_paths`
    /// answers them. Input: the project id. Output: them, or the refusal, on which no agent
    /// starts.
    fn launch_paths(&self, project: &str) -> Result<LaunchPaths, Refusal>;
}

/// The account one agent runs as.
pub struct Picked {
    /// The account's number, given back on release.
    pub id: u64,
    pub account: Account,
    pub model: Option<String>,
}

/// The owner's model accounts.
pub trait Accounts: Send + Sync {
    /// Picks an account for one agent. Inputs: the harness, the project and the task.
    /// Output: the account, or a refusal code.
    fn pick(&self, harness: &str, project: &str, task: &str) -> Result<Picked, &'static str>;

    /// Gives an account back when its agent stops. Input: the account's number.
    fn release(&self, account: u64);
}

/// One started harness: its run, its files, the sandbox it runs in and the account it
/// still holds.
struct Live {
    account: Option<u64>,
    run: RunId,
    leaves: Leaves,
    _installed: InstalledSandbox,
}

/// What the provider holds between calls.
struct Held {
    records: Records,
    live: HashMap<String, Live>,
    owners: u64,
    closing: bool,
}

/// The `agents` provider: it gives each agent a git worktree of its project on a branch of
/// its own, runs the harness in the host's agent sandbox confined to that worktree, and
/// keeps a record of it across restarts.
pub struct AgentCaps {
    layout: HostLayout,
    exec: ExecCaps,
    runs: Runs,
    projects: Box<dyn Projects>,
    accounts: Box<dyn Accounts>,
    held: Mutex<Held>,
}

impl AgentCaps {
    /// A provider over a prepared layout, the places programs are found in, the projects and
    /// the accounts. Output: the provider, or the error reading its records.
    pub(crate) fn new(
        layout: HostLayout,
        places: Places,
        projects: Box<dyn Projects>,
        accounts: Box<dyn Accounts>,
    ) -> io::Result<Self> {
        let records = Records::open(&layout.state_root().join(RECORDS_FOLDER))?;
        Ok(Self {
            exec: ExecCaps::new(layout.clone(), places),
            layout,
            runs: Runs::default(),
            projects,
            accounts,
            held: Mutex::new(Held {
                records,
                live: HashMap::new(),
                owners: 0,
                closing: false,
            }),
        })
    }

    fn held(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn git<'a>(&'a self, root: &'a Path) -> Git<'a> {
        Git {
            layout: &self.layout,
            exec: &self.exec,
            runs: &self.runs,
            root,
        }
    }

    /// The folder of an agent's worktree. Input: the record. Output: the folder.
    fn worktree(record: &Record) -> PathBuf {
        record
            .root
            .join(kernel_common::names::CRAZYAGENT_DIRECTORY)
            .join("worktrees")
            .join(&record.id)
    }

    /// The project's folder with every link followed. Input: the id. Output: the folder.
    fn project_root(&self, project: &str) -> Result<PathBuf, Refusal> {
        let root = self
            .projects
            .root(project)
            .ok_or_else(|| rejected("agents_project_unknown"))?;
        kernel_sandbox::paths::canonical(&root).map_err(|_| failed("agents_project_missing"))
    }

    /// Adds the agent's branch and worktree at the project's head and writes its files.
    fn checkout(&self, record: &Record, worktree: &Path) -> Result<(), &'static str> {
        let git = self.git(&record.root);
        git.run(&Verb::Add {
            branch: record.branch.clone(),
            path: worktree.to_path_buf(),
            commit: record.base.clone(),
        })?
        .ok()?;
        let lease = Self::lease(record);
        git.no_programs(&lease)?;
        let empty = EMPTY_TREES[usize::from(record.base.len() != 40)];
        git.run(&Verb::SwitchFiles {
            lease: Some(lease),
            from: empty.to_owned(),
            to: record.base.clone(),
        })?
        .ok()?;
        Ok(())
    }

    /// The lease of an agent's worktree, from the host's record alone. Output: the lease.
    fn lease(record: &Record) -> landing::Lease {
        landing::Lease {
            gitdir: record.root.join(".git/worktrees").join(&record.id),
            path: Self::worktree(record),
        }
    }

    /// Starts the harness of an agent in its sandbox and sends it its task.
    fn launch(&self, held: &mut Held, record: &Record, picked: &Picked) -> Result<(), Refusal> {
        if held.closing {
            return Err(failed("agents_host_stopping"));
        }
        let spec = known_harness(&record.harness).map_err(rejected)?;
        if spec.id != "claude-code" {
            return Err(rejected("agents_harness_unserved"));
        }
        if held
            .live
            .values()
            .filter(|live| live.account.is_some())
            .count()
            >= RUNNING_MAX
        {
            return Err(failed("agents_running_full"));
        }
        let name = spec.programs.first().expect("a harness names a program");
        let (program, first) = self.exec.found(name).map_err(failed)?;
        let program = std::fs::canonicalize(program)
            .map_err(|_| failed("agents_program_unreadable"))?
            .into_os_string();
        let start = std::iter::once(program)
            .chain(first)
            .map(|word| word.into_string())
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| failed("agents_program_path_not_text"))?;
        held.owners += 1;
        let owner = Owner(held.owners);
        let key = run_key(std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed));
        let leaves = self.exec.reserve(&key, owner).map_err(failed)?;
        match self.spawn(record, picked, start, &leaves) {
            Ok((run, installed)) => {
                held.live.insert(
                    record.id.clone(),
                    Live {
                        account: Some(picked.id),
                        run,
                        leaves,
                        _installed: installed,
                    },
                );
                Ok(())
            }
            Err(refusal) => {
                torn_down(&leaves.folder, &leaves.profile);
                Err(refusal)
            }
        }
    }

    fn spawn(
        &self,
        record: &Record,
        picked: &Picked,
        start: Vec<String>,
        leaves: &Leaves,
    ) -> Result<(RunId, InstalledSandbox), Refusal> {
        let text = |path: &Path| {
            path.to_str()
                .map(str::to_owned)
                .ok_or_else(|| failed("agents_path_not_text"))
        };
        let worktree = Self::worktree(record);
        let identity = landing::engine_identity();
        let state = text(self.layout.state_root())?;
        let owner_home = std::env::var("HOME").map_err(|_| failed("agents_home_unset"))?;
        let built = build(&Launch {
            harness: known_harness(&record.harness).map_err(rejected)?,
            start,
            working_dir: text(&worktree)?,
            trust_folders: vec![text(&worktree)?],
            agent_home: text(&leaves.home)?,
            data_root_244: format!("{owner_home}/.crazyagent"),
            owner_home,
            data_root_25: state,
            model: picked.model.clone(),
            tools: true,
            account: picked.account.clone(),
            git_identity: GitIdentity {
                name: identity.name.clone(),
                email: identity.email.clone(),
            },
        })
        .map_err(rejected)?;
        let (account, endpoint) = claude_account(&picked.account, picked.model.as_deref());
        let remote = SandboxRemote::for_endpoint(endpoint.unwrap_or(CLAUDE_ENDPOINT))
            .map_err(|_| rejected("agents_endpoint_refused"))?;
        let (program, words) = built.argv.split_first().expect("a launch has a program");
        let installed = agent_sandbox_running(
            &self.layout,
            &record.root,
            &worktree,
            &leaves.home,
            &leaves.folder.join("tmp"),
            SandboxNetwork::Only(vec![remote]),
            &leaves.profile,
            Some(Path::new(program)),
            &self.projects.launch_paths(&record.project)?,
        )
        .map_err(|error| {
            eprintln!("agents_sandbox_refused {error}");
            failed("agents_sandbox_refused")
        })?;
        let mut command = Command::new(program);
        command.args(words).current_dir(&worktree);
        let values = HarnessValues {
            harness: Harness::Claude(account),
            tools: true,
            identity_name: &identity.name,
            identity_email: &identity.email,
        };
        let confined = kernel_exec_cap::confined_harness(&installed, &worktree, &command, &values)
            .map_err(failed)?;
        let run = kernel_exec_cap::start(&self.runs, leaves.owner, confined).map_err(failed)?;
        if let Err(code) = self.say(leaves.owner, run, &record.task) {
            let _ = self.runs.stop(leaves.owner, run);
            return Err(failed(code));
        }
        Ok((run, installed))
    }

    /// Writes one user message to a harness in its stream-json shape.
    fn say(&self, owner: Owner, run: RunId, text: &str) -> Result<(), &'static str> {
        self.line(
            owner,
            run,
            &serde_json::json!({
                "type": "user",
                "message": { "role": "user", "content": text },
            }),
        )
    }

    /// Writes one JSON line to a harness.
    fn line(
        &self,
        owner: Owner,
        run: RunId,
        value: &serde_json::Value,
    ) -> Result<(), &'static str> {
        let mut line = value.to_string().into_bytes();
        line.push(b'\n');
        for chunk in line.chunks(WRITE_BYTES_MAX) {
            self.runs.write(owner, run, chunk)?;
        }
        Ok(())
    }

    /// A record as the caller sees it.
    fn view(record: &Record) -> Agent {
        Agent {
            id: record.id.clone(),
            project: record.project.clone(),
            harness: record.harness.clone(),
            task: record.task.clone(),
            state: record.state.word().to_owned(),
            branch: record.branch.clone(),
            base: record.base.clone(),
            target: record.target.clone(),
        }
    }

    fn record(held: &Held, id: &str) -> Result<Record, Refusal> {
        held.records
            .get(id)
            .cloned()
            .ok_or_else(|| rejected("agents_unknown"))
    }

    /// Gives back the account of every harness that has ended and records how it ended. Its
    /// output stays readable.
    fn reap(&self, held: &mut Held) -> Result<(), Refusal> {
        let ended: Vec<(String, State)> = held
            .live
            .iter()
            .filter(|(_, live)| live.account.is_some())
            .filter_map(
                |(id, live)| match self.runs.read(live.leaves.owner, live.run, 0) {
                    Ok(read) if !read.ended => None,
                    Ok(read) if read.exit_code == Some(0) => Some((id.clone(), State::Finished)),
                    _ => Some((id.clone(), State::Stopped)),
                },
            )
            .collect();
        for (id, state) in ended {
            if let Some(account) = held.live.get_mut(&id).and_then(|live| live.account.take()) {
                self.accounts.release(account);
            }
            let mut record = Self::record(held, &id)?;
            record.state = state;
            Self::put(held, record)?;
        }
        Ok(())
    }

    /// The ids of the agents whose run has not ended.
    fn unended(&self, held: &mut Held) -> Result<Vec<String>, Refusal> {
        self.reap(held)?;
        let running = held.live.iter().filter(|(_, live)| live.account.is_some());
        Ok(running.map(|(id, _)| id.clone()).collect())
    }

    /// How many agents are running now.
    ///
    /// # Errors
    ///
    /// When the record of an ended agent cannot be written.
    pub(crate) fn running(&self) -> Result<usize, Refusal> {
        Ok(self.unended(&mut self.held())?.len())
    }

    /// Readies the provider for the host to stop: no agent starts afterwards. Input: whether
    /// the owner agreed to stop running agents. Output: nothing, every agent stopped.
    ///
    /// # Errors
    ///
    /// `agents_running`, with nothing changed, when agents run and the owner did not agree.
    pub(crate) fn close(&self, stop_running: bool) -> Result<(), Refusal> {
        let mut held = self.held();
        let running = self.unended(&mut held)?;
        if !running.is_empty() && !stop_running {
            return Err(failed("agents_running"));
        }
        held.closing = true;
        for id in running {
            self.halt(&mut held, &id)?;
        }
        Ok(())
    }

    /// Ends an agent's harness, removes its run files and gives its account back.
    fn halt(&self, held: &mut Held, id: &str) -> Result<(), Refusal> {
        self.reap(held)?;
        if let Some(live) = held.live.remove(id) {
            let _ = self.runs.stop(live.leaves.owner, live.run);
            torn_down(&live.leaves.folder, &live.leaves.profile);
            if let Some(account) = live.account {
                self.accounts.release(account);
            }
        }
        let mut record = Self::record(held, id)?;
        if record.state == State::Running {
            record.state = State::Stopped;
            Self::put(held, record)?;
        }
        Ok(())
    }

    fn put(held: &mut Held, record: Record) -> Result<(), Refusal> {
        held.records
            .put(record)
            .map_err(|_| failed("agents_record_write_failed"))
    }
}

impl agents::Provide for AgentCaps {
    fn start(
        &self,
        _: &'static str,
        project: String,
        harness: String,
        task: String,
    ) -> Result<Agent, Refusal> {
        if task.trim().is_empty() || task.len() > TASK_BYTES_MAX || task.contains('\0') {
            return Err(rejected("agents_task_invalid"));
        }
        let spec = known_harness(&harness).map_err(rejected)?;
        let root = self.project_root(&project)?;
        let mut held = self.held();
        self.reap(&mut held)?;
        let picked = self
            .accounts
            .pick(spec.id, &project, &task)
            .map_err(failed)?;
        let started = self.started(&mut held, project, root, harness, task, &picked);
        if started.is_err() {
            self.accounts.release(picked.id);
        }
        started
    }

    fn list(&self, _: &'static str, project: String) -> Result<AgentList, Refusal> {
        let mut held = self.held();
        self.reap(&mut held)?;
        self.expire(&held);
        let items = held
            .records
            .all()
            .filter(|record| record.project == project)
            .take(LIST_MAX)
            .map(Self::view)
            .collect();
        Ok(AgentList { items })
    }

    fn output(&self, _: &'static str, id: String, from: u64) -> Result<AgentOutput, Refusal> {
        let held = self.held();
        let live = held
            .live
            .get(&id)
            .ok_or_else(|| rejected("agents_not_running"))?;
        let read = self
            .runs
            .read(live.leaves.owner, live.run, from)
            .map_err(failed)?;
        Ok(AgentOutput {
            data: read.data,
            next: read.next,
            ended: read.ended,
            dropped: read.dropped,
        })
    }

    fn send(&self, _: &'static str, id: String, text: String) -> Result<(), Refusal> {
        if text.trim().is_empty() || text.len() > TASK_BYTES_MAX || text.contains('\0') {
            return Err(rejected("agents_message_invalid"));
        }
        let held = self.held();
        let live = held
            .live
            .get(&id)
            .ok_or_else(|| rejected("agents_not_running"))?;
        self.say(live.leaves.owner, live.run, &text).map_err(failed)
    }

    fn stop(&self, _: &'static str, id: String) -> Result<(), Refusal> {
        self.halt(&mut self.held(), &id)
    }

    fn interrupt(&self, _: &'static str, id: String) -> Result<(), Refusal> {
        let held = self.held();
        let live = held
            .live
            .get(&id)
            .ok_or_else(|| rejected("agents_not_running"))?;
        let request = SEQ.fetch_add(1, Ordering::Relaxed);
        self.line(
            live.leaves.owner,
            live.run,
            &serde_json::json!({
                "type": "control_request",
                "request_id": format!("interrupt-{request}"),
                "request": { "subtype": "interrupt" },
            }),
        )
        .map_err(failed)
    }

    fn restart(&self, _: &'static str, id: String) -> Result<(), Refusal> {
        let mut held = self.held();
        let record = Self::record(&held, &id)?;
        if matches!(record.state, State::Accepted | State::Discarded) {
            return Err(rejected("agents_already_closed"));
        }
        self.halt(&mut held, &id)?;
        let picked = self
            .accounts
            .pick(&record.harness, &record.project, &record.task)
            .map_err(failed)?;
        let mut record = Self::record(&held, &id)?;
        record.account = picked.id;
        if let Err(refusal) = self.launch(&mut held, &record, &picked) {
            self.accounts.release(picked.id);
            return Err(refusal);
        }
        record.state = State::Running;
        Self::put(&mut held, record)
    }

    fn changes(&self, _: &'static str, id: String, after: u32) -> Result<ChangeList, Refusal> {
        self.changed(&self.held(), &id, after)
    }

    fn accept(&self, _: &'static str, id: String) -> Result<Accepted, Refusal> {
        self.accepted(&mut self.held(), &id)
    }

    fn discard(&self, _: &'static str, id: String) -> Result<(), Refusal> {
        self.discarded(&mut self.held(), &id)
    }

    fn restore(&self, _: &'static str, id: String) -> Result<(), Refusal> {
        self.restored(&mut self.held(), &id)
    }

    fn undo(&self, _: &'static str, id: String) -> Result<(), Refusal> {
        self.undone(&mut self.held(), &id)
    }

    fn update(&self, _: &'static str, id: String) -> Result<(), Refusal> {
        self.updated(&mut self.held(), &id)
    }

    fn branches(&self, _: &'static str, project: String) -> Result<BranchList, Refusal> {
        let root = self.project_root(&project)?;
        let _held = self.held();
        let out = self.git(&root).output(&Verb::Branches).map_err(failed)?;
        let items = String::from_utf8_lossy(&out)
            .lines()
            .filter_map(|line| line.strip_prefix("refs/heads/"))
            .take(LIST_MAX)
            .map(str::to_owned)
            .collect();
        Ok(BranchList { items })
    }

    fn commit_owner_files(
        &self,
        _: &'static str,
        project: String,
        message: String,
    ) -> Result<Accepted, Refusal> {
        landing::write::message(&message).map_err(rejected)?;
        let root = self.project_root(&project)?;
        let _held = self.held();
        self.owner_committed(&root, message)
    }

    fn finished(&self, _: &'static str, project: String) -> Result<AgentList, Refusal> {
        let mut held = self.held();
        self.reap(&mut held)?;
        self.expire(&held);
        let items = held
            .records
            .all()
            .filter(|record| record.project == project)
            .filter(|record| !matches!(record.state, State::Running | State::Stopped))
            .take(LIST_MAX)
            .map(Self::view)
            .collect();
        Ok(AgentList { items })
    }

    fn remove(&self, _: &'static str, id: String) -> Result<(), Refusal> {
        let held = self.held();
        let record = Self::record(&held, &id)?;
        if !matches!(record.state, State::Accepted | State::Discarded) {
            return Err(rejected("agents_still_open"));
        }
        self.remove_copy(&record).map_err(failed)
    }

    fn cleanup(&self, _: &'static str) -> Result<CleanupSettings, Refusal> {
        Ok(Self::cleanup_settings(&self.held()))
    }

    fn save_cleanup(&self, _: &'static str, settings: CleanupSettings) -> Result<(), Refusal> {
        Self::save_cleanup_settings(&self.held(), settings)
    }

    fn leftovers(&self, _: &'static str, project: String) -> Result<LeftoverList, Refusal> {
        let root = self.project_root(&project)?;
        let items = Self::orphans(&self.held(), &root);
        Ok(LeftoverList { items })
    }

    fn remove_leftover(
        &self,
        _: &'static str,
        project: String,
        name: String,
    ) -> Result<(), Refusal> {
        let root = self.project_root(&project)?;
        self.removed_orphan(&self.held(), &root, &name)
    }
}

impl AgentCaps {
    /// The rest of a start once an account is picked: record, worktree, harness.
    fn started(
        &self,
        held: &mut Held,
        project: String,
        root: PathBuf,
        harness: String,
        task: String,
        picked: &Picked,
    ) -> Result<Agent, Refusal> {
        let git = self.git(&root);
        git.worktrees_folder().map_err(failed)?;
        let base = git.id(&Verb::Head).map_err(failed)?;
        let target = git.current_branch().map_err(failed)?;
        let now = now_ms();
        let id = format!("ag-{now}-{}", SEQ.fetch_add(1, Ordering::Relaxed));
        let mut record = Record {
            branch: format!("agent/{id}"),
            id,
            project,
            root,
            harness,
            task,
            state: State::Stopped,
            base,
            target,
            account: picked.id,
            kept: None,
            accepted: None,
            accepted_at_ms: 0,
        };
        Self::put(held, record.clone())?;
        self.checkout(&record, &Self::worktree(&record))
            .map_err(failed)?;
        self.launch(held, &record, picked)?;
        record.state = State::Running;
        Self::put(held, record.clone())?;
        Ok(Self::view(&record))
    }
}

impl Drop for AgentCaps {
    fn drop(&mut self) {
        let mut held = self.held();
        for (_, live) in held.live.drain() {
            let _ = self.runs.stop(live.leaves.owner, live.run);
            torn_down(&live.leaves.folder, &live.leaves.profile);
        }
    }
}

/// The wall clock in milliseconds since the epoch, 0 before it.
fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
}

/// The kernel's account of a launch's account and the address it reaches, if it names one.
fn claude_account<'a>(
    account: &'a Account,
    model: Option<&'a str>,
) -> (ClaudeAccount<'a>, Option<&'a str>) {
    match account {
        Account::Subscription => (ClaudeAccount::Subscription, None),
        Account::Keyed { base_url, .. } => (
            ClaudeAccount::Keyed {
                key_file: true,
                base_url: base_url.as_deref(),
                model,
            },
            base_url.as_deref(),
        ),
        Account::Endpoint { base_url, key_file } => (
            ClaudeAccount::Keyed {
                key_file: key_file.is_some(),
                base_url: Some(base_url),
                model,
            },
            Some(base_url),
        ),
    }
}

fn rejected(code: &str) -> Refusal {
    Refusal::Rejected {
        code: code.to_owned(),
    }
}

fn failed(code: &str) -> Refusal {
    Refusal::Failed {
        code: code.to_owned(),
    }
}
