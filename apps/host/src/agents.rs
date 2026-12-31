use began::Began;
use std::collections::{BTreeSet, HashMap};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crazyagent_plugin_harnesses::launch::Account;
use crazyagent_plugin_harnesses::spec::harness as known_harness;
use kernel_processes::exec::{
    End, KEPT_BYTES_MAX, Owner, READ_BYTES_MAX, RunId, Runs, Size, WRITE_BYTES_MAX,
};
use kernel_processes::finding::Places;
use kernel_sandbox::model_proxy::ModelProxy;
use kernel_sandbox::policy::AgentAccess;
use kernel_sandbox::profile::installed::InstalledSandbox;
use kernel_security::secret::SecretString;
use landing::Verb;
use sdk::Refusal;
use sdk::generated::agents::{
    self, Accepted, ActivityList, Agent, AgentCounts, AgentList, AgentOutput, BranchList,
    ChangeList, CleanupSettings, Diff, GivenText, Graph, Landing, LeftoverList, SignIn,
};
use sdk::launch::Role;

use crate::layout::HostLayout;
use crate::project_policy::LaunchPaths;
use crate::sdk_exec::{ExecCaps, Leaves, torn_down};
use crate::sdk_install::{STOP_LAPSED, lock_within};
use crate::workflow_graphs::WORKFLOW_PLUGIN;

mod account_home;
pub(crate) mod activity;
mod began;
mod brief;
mod briefed;
mod bundle;
#[cfg(unix)]
mod channel;
#[cfg(not(unix))]
#[path = "agents/channel_absent.rs"]
mod channel;
/// The git folder of an agent's own copy, made anew before the copy runs with more reach
/// than what last could write it: what the host puts in every such folder, and from the old
/// one only the agent's work, each file by its known name and shape.
mod clone_git;
mod codex;
mod codex_folder;
pub(crate) mod desk;
mod diff;
mod discarded_git;
mod editor_message;
mod entries;
mod finished;
mod git;
pub(crate) mod graph;
mod harness_file;
pub(crate) mod host;
mod input_gate;
mod kept;
mod land;
mod landing_choice;
#[cfg(all(test, unix))]
mod landing_choice_tests;
mod launching;
mod live_box;
mod own_branch;
mod page;
pub(crate) mod project_move;
mod reach;
pub(crate) mod reads;
mod records;
mod refusals;
mod relay;
mod repository;
pub(crate) mod server_check;
mod session;
mod sign_in;
pub(crate) use land::below::Below;
pub(crate) mod terminal;
#[cfg(test)]
pub(crate) mod tests;
mod typing;
mod unended;
mod usage;
pub(crate) mod watch;
mod writer;

use crate::project_policy::caches;
use account_home::Credential;
pub(crate) use account_home::{
    STORED_SIGN_IN, SignInRecord, UsageSignIn, sign_in_home, usage_sign_in,
};
use activity::{Event, Stop};
use briefed::Given;
use channel::Channel;
use desk::Desk;
use diff::Read;
use git::Git;
use land::removal::Apart;
use page::{at_work, paged};
use records::{Record, Records, State};
use refusals::{failed, rejected, start_refused, stopped, unstarted};
use writer::{Writer, boot};

/// The most bytes of a task.
pub const TASK_BYTES_MAX: usize = 32 * 1024;

/// The most agents running at once.
pub const RUNNING_MAX: usize = 8;

/// The folder of the agent records under the host's state folder.
const RECORDS_FOLDER: &str = "agent-records";

/// How long a count of the running agents waits for a call that holds them.
const COUNT_WAIT: Duration = Duration::from_secs(1);

/// The object id of the empty tree in a SHA-1 and a SHA-256 repository.
const EMPTY_TREES: [&str; 2] = [
    "4b825dc642cb6eb9a060e54bf8d69288fbee4904",
    "6ef19b41225c5369f1c104d45d8d85efa9b057b53b14b4b9b939dd74decc5321",
];

/// How the host talks to a live harness: Claude Code takes stream-json lines, Codex holds an
/// app-server conversation.
enum Driver {
    Claude,
    Codex(codex::Session),
    /// The harness's own screen on a pseudo-terminal, which only the owner reads and
    /// types into.
    Terminal,
}

/// The number of the next run this process makes, for its folder and profile names.
pub(crate) static SEQ: AtomicU64 = AtomicU64::new(1 << 32);

/// Where the owner's projects are. The host answers from its own store, never from a
/// caller's text.
pub trait Projects: Send + Sync {
    /// The folder of a project. Input: the project id. Output: the folder, when known.
    fn root(&self, project: &str) -> Option<PathBuf>;

    /// Whether the host no longer lists a project. Input: the project id. Output: true only
    /// when that is known, not for a folder that cannot be reached.
    fn removed(&self, project: &str) -> bool {
        self.root(project).is_none()
    }

    /// The project's saved read and hidden folders, as `project_policy::launch_paths`
    /// answers them. Input: the project id. Output: them, or the refusal, on which no agent
    /// starts.
    fn launch_paths(&self, project: &str) -> Result<LaunchPaths, Refusal>;

    /// The ids of every project the host has, or none when they cannot be read or named.
    fn all(&self) -> Option<Vec<String>> {
        None
    }
}

/// The account one agent runs as.
pub struct Picked {
    /// The account's number, given back on release.
    pub id: u64,
    pub account: Account,
    pub model: Option<String>,
    /// The saved key of a keyed account, which only the run's relay ever holds.
    pub key: Option<SavedKey>,
}

/// A saved key and the one address it is sent to.
pub struct SavedKey {
    pub upstream: String,
    pub value: Arc<SecretString>,
}

/// The owner's saved model keys.
pub trait Keys: Send + Sync {
    /// The key of an account, for requests to one host only. Inputs: the account's number
    /// and the host key of the address. Output: the key, or a refusal code, which a host
    /// the owner did not approve the key for gives.
    fn key(&self, account: u64, host: &str) -> Result<SecretString, &'static str>;
}

/// The owner's model accounts.
pub trait Accounts: Send + Sync {
    /// Picks an account for one agent. Inputs: the harness, the project and the task.
    /// Output: the account, or a refusal code.
    fn pick(&self, harness: &str, project: &str, task: &str) -> Result<Picked, &'static str>;

    /// Gives an account back when its agent stops. Input: the account's number.
    fn release(&self, account: u64);

    /// Refuses any account but one that signs in with the harness's maker. Inputs: the
    /// harness id and the account. Output: nothing, or a refusal code.
    fn subscription(&self, harness: &str, account: u64) -> Result<(), &'static str>;

    /// Records whether an account's sign-in with its maker holds. Inputs: the account and
    /// whether it does.
    fn record_sign_in(&self, account: u64, signed_in: bool);
}

/// One started harness: its run, its files, the sandbox it runs in and the account it
/// still holds.
struct Live {
    /// The files of the run that hold server keys, removed when the run ends.
    key_files: Option<bundle::KeyFiles>,
    account: Option<u64>,
    run: RunId,
    /// How far into the run's output its end has been looked for.
    read_to: u64,
    driver: Driver,
    /// Records the run's usage until it ends.
    usage: Option<usage::Follower>,
    /// The copy of the account's sign-in in the agent's home, removed when the run ends.
    credential: Option<Credential>,
    /// What the harness was given, none without a desk.
    given: Option<Given>,
    /// The harness's way to ask the owner, none once its run ends.
    channel: Option<Channel>,
    leaves: Leaves,
    _installed: InstalledSandbox,
    /// Whose conversation the home holds, until it is kept; none without a terminal.
    memory: Option<kept::Kind>,
    /// The access level the run started with.
    began: Began,
    /// When its terminal was last read, or when it started.
    read_at: Instant,
    /// Carries the run's traffic and closes with it.
    _proxy: Option<ModelProxy>,
    /// Holds a keyed account's key and closes with the run.
    _relay: Option<relay::Relay>,
    /// Holds the keys of the run's MCP servers by address, none once the run ends.
    server_relay: Option<relay::ServerRelay>,
}

/// What the provider holds between calls.
struct Held {
    records: Records,
    live: HashMap<String, Live>,
    owners: u64,
    sign_ins: sign_in::SignIns,
    shells: terminal::Shells,
    unended: unended::Unended,
    closing: bool,
    /// The changes a stopped host left whose lock on HEAD could not be looked at yet.
    heads: BTreeSet<String>,
    /// What the last refused discard of an agent could not set aside, by the agent's id.
    unkept: HashMap<String, land::lost::Lost>,
    /// The agents whose copies are read for a discard or deleted while the others go on.
    apart: BTreeSet<String>,
}

/// The `agents` provider: it gives each agent a git worktree of its project on a branch of
/// its own, runs the harness in the host's agent sandbox confined to that worktree, and
/// keeps a record of it across restarts.
pub struct AgentCaps {
    layout: HostLayout,
    exec: Arc<ExecCaps>,
    runs: Arc<Runs>,
    projects: Box<dyn Projects>,
    accounts: Arc<dyn Accounts>,
    search: harness_file::Search,
    desk: Option<Arc<dyn Desk>>,
    held: Mutex<Held>,
    /// The starts preparing a tool cache, none of which holds `held`.
    warming: caches::Warming,
    inputs: input_gate::Gates,
    graphs: graph::Graphs,
    /// How long a started harness has to show its input box before its task stays untyped.
    ready_within: Duration,
    /// How long a call that reads a change waits before it is told that the read goes on.
    answer_within: Duration,
    /// The longest the git runs of the check before a stop take together.
    check_within: Duration,
    /// What the git runs of its projects may take of the computer.
    git_limits: git::Limits,
    reads: Arc<reads::Reads>,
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
        kept::sweep(layout.state_root(), &records);
        let unended = unended::Unended::read(records.folder(), boot());
        let caps = Self {
            search: harness_file::over(&layout, places.clone()),
            exec: Arc::new(ExecCaps::new(layout.clone(), places)),
            layout,
            runs: Arc::new(Runs::contained(kernel_sandbox::profile::warden::contained)),
            projects,
            accounts: accounts.into(),
            desk: None,
            graphs: graph::Graphs::default(),
            warming: caches::Warming::default(),
            ready_within: typing::READY_WITHIN,
            inputs: input_gate::Gates::default(),
            answer_within: reads::ANSWER_WITHIN,
            check_within: land::CHECK_WITHIN,
            git_limits: git::Limits::default(),
            reads: Arc::default(),
            held: Mutex::new(Held {
                records,
                live: HashMap::new(),
                owners: 0,
                sign_ins: sign_in::SignIns::default(),
                shells: terminal::Shells::new(),
                unended,
                closing: false,
                heads: BTreeSet::new(),
                unkept: HashMap::new(),
                apart: BTreeSet::new(),
            }),
        };
        caps.settle_cut_off();
        caps.discard_removed_caches();
        let _ = caps.settled(&mut caps.held(), None);
        Ok(caps)
    }

    /// Searches for a harness file as the page does, over the places of this moment, so a
    /// program installed or a project added since the start counts. Output: the provider.
    pub(crate) fn finding_afresh(mut self) -> Self {
        self.search = harness_file::afresh(&self.layout);
        self
    }

    /// Gives every agent started from here the owner's instructions. Input: the desk that
    /// holds them. Output: the provider.
    pub(crate) fn with_desk(mut self, desk: Arc<dyn Desk>) -> Self {
        if let Err(refusal) = desk.end(None) {
            eprintln!("agents_questions_unclosed {refusal:?}");
        }
        self.desk = Some(desk);
        self
    }

    /// Whether an agent works in a project, one's work there is neither accepted nor discarded, or
    /// one's copy there is being deleted. Input: the project id. Output: true for any.
    pub(crate) fn holds(&self, project: &str) -> bool {
        let held = self.held();
        held.records.all().any(|record| {
            let closed = matches!(record.state, State::Accepted | State::Discarded);
            record.project == project && (!closed || held.apart.contains(&record.id))
        })
    }

    /// Removes the tool caches of the projects the host no longer lists, and finishes any
    /// removal cut short. A project whose folder cannot be named, or a list that cannot be
    /// read, removes no project's caches. A project with a running agent keeps its caches.
    pub(crate) fn discard_removed_caches(&self) {
        let held = self.held();
        let kept = self.projects.all().and_then(|projects| {
            let listed = projects.iter().filter(|id| !self.projects.removed(id));
            let mut kept = listed
                .map(|id| self.projects.root(id))
                .collect::<Option<Vec<_>>>()?;
            let running = held.live.keys().filter_map(|id| held.records.get(id));
            kept.extend(running.map(|record| record.root.clone()));
            Some(kept)
        });
        caches::discard_unlisted(&self.layout, kept.as_deref());
    }

    /// Prepares a project's tool cache for one start before the start takes what is held, so
    /// that a stop is answered meanwhile. The launch reads the project's choices again. Inputs:
    /// the project and the agent starting again, if any. Output: the start's place, which says
    /// whether it was given up.
    fn warmed(&self, project: &str, agent: Option<&str>) -> caches::Waiting<'_> {
        let waiting = self.warming.enter(agent);
        let asked = self.projects.launch_paths(project);
        if let (Ok(root), Ok(paths)) = (self.project_root(project), asked) {
            waiting.prepare(&self.layout, &root, &paths);
        }
        waiting
    }

    fn held(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn git<'a>(&'a self, root: &'a Path) -> Git<'a> {
        let mut git = Git::new(&self.layout, &self.exec, &self.runs, root, git::WAIT_MAX);
        git.limits = self.git_limits;
        git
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
    fn checkout(git: &Git<'_>, record: &Record, worktree: &Path) -> Result<(), &'static str> {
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

    /// Records the account as signed out when its sign-in is gone. Inputs: the account and
    /// what reading its sign-in answered. Output: the answer as a call's.
    fn noted<T>(&self, account: u64, answer: Result<T, &'static str>) -> Result<T, Refusal> {
        if let Err(account_home::MISSING) = answer {
            self.accounts.record_sign_in(account, false);
        }
        answer.map_err(failed)
    }

    /// Replaces a lapsing sign-in copy of a live agent with the account's as it stands.
    fn renewed(&self, held: &mut Held, id: &str) -> Result<(), Refusal> {
        let record = Self::record(held, id)?;
        held.owners += 1;
        let owner = Owner(held.owners);
        let Some(credential) = held
            .live
            .get_mut(id)
            .and_then(|live| live.credential.as_mut())
            .filter(|credential| credential.lapsing())
        else {
            return Ok(());
        };
        let source = sign_in_home(self.layout.state_root(), &record.harness, record.account);
        let codex = record.harness == "codex";
        let replaced = match credential.replace(&source, codex) {
            Err(account_home::EXPIRED) => {
                let (_, cli) = self.cli(&record.harness, record.account)?;
                sign_in::renew(&self.runs, owner, &cli)
                    .and_then(|()| credential.replace(&source, codex))
            }
            replaced => replaced,
        };
        self.noted(record.account, replaced)
    }

    /// Writes one user message to Claude Code in its stream-json shape.
    fn say(&self, owner: Owner, run: RunId, text: &str) -> Result<(), &'static str> {
        write_line(
            &self.runs,
            owner,
            run,
            &serde_json::json!({
                "type": "user",
                "message": { "role": "user", "content": text },
            }),
        )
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
            terminal: record.terminal,
            started_ms: record.started_ms,
            session: record.is_session(),
        }
    }

    fn record(held: &Held, id: &str) -> Result<Record, Refusal> {
        held.records
            .get(id)
            .cloned()
            .ok_or_else(|| rejected("agents_unknown"))
    }

    /// Gives back the account of every harness that has ended and records how it ended, and
    /// how every project shell did. Their output stays readable.
    fn reap(&self, held: &mut Held) -> Result<(), Refusal> {
        self.settle_shells(held);
        let ended: Vec<(String, State)> = held
            .live
            .iter_mut()
            .filter(|(_, live)| live.account.is_some())
            .filter_map(|(id, live)| Some((id.clone(), self.ended(live)?)))
            .collect();
        let mut kept = Ok(());
        for (id, state) in ended {
            let memory = held.live.get_mut(&id).and_then(|live| {
                let kind = live.memory.take()?;
                Some((kind, live.leaves.home.clone()))
            });
            if let Some((kind, home)) = memory {
                self.keep_conversation(held, &id, kind, &home);
            }
            if let Some(live) = held.live.get_mut(&id) {
                live.credential = None;
                live.channel = None;
                live.key_files = None;
                live.server_relay = None;
            }
            if let Some(account) = held.live.get_mut(&id).and_then(|live| live.account.take()) {
                self.accounts.release(account);
            }
            let written = Self::record(held, &id).and_then(|mut record| {
                record.state = state;
                Self::put_stopping(held, record, Some(Stop::Failed))
            });
            kept = kept.and(written);
        }
        kept
    }

    /// How a run ended, read on from where the last look stopped, since one read holds only
    /// part of what a run can have printed. Output: the state, or none while it runs.
    fn ended(&self, live: &mut Live) -> Option<State> {
        for _ in 0..=KEPT_BYTES_MAX / READ_BYTES_MAX {
            let Ok(read) = self.runs.read(live.leaves.owner, live.run, live.read_to) else {
                return Some(State::Stopped);
            };
            live.read_to = read.next;
            if read.ended {
                return Some(match read.exit_code {
                    Some(0) => State::Finished,
                    _ => State::Stopped,
                });
            }
            if read.data.is_empty() {
                break;
            }
        }
        None
    }

    /// The ids of the agents whose run has not ended.
    fn unended(&self, held: &mut Held) -> Result<Vec<String>, Refusal> {
        self.reap(held)?;
        Ok(Self::unfinished(held))
    }

    /// The ids of the agents no look has seen end.
    fn unfinished(held: &Held) -> Vec<String> {
        let running = held.live.iter().filter(|(_, live)| live.account.is_some());
        running.map(|(id, _)| id.clone()).collect()
    }

    /// How many project shells have a process that has not ended.
    fn open_shells(&self, held: &Held) -> usize {
        held.shells
            .values()
            .filter(|shell| self.shell_runs(shell))
            .count()
    }

    fn shell_runs(&self, shell: &terminal::Shell) -> bool {
        let (owner, run) = shell.run;
        self.runs.read(owner, run, 0).is_ok_and(|read| !read.ended)
    }

    /// Keeps how every open project shell that ended by itself did.
    fn settle_shells(&self, held: &mut Held) {
        for (id, shell) in &held.shells {
            let end = self.runs.end(shell.run.0, shell.run.1);
            if end != Ok(End::Open) {
                held.unended.ended(id, end == Ok(End::Whole));
            }
        }
    }

    /// How much work runs now, by kind: agents, project shells and open sign-ins. Output:
    /// none when it cannot be told, as while a landing or a folder move holds the agents.
    pub(crate) fn working(&self) -> Option<[(&'static str, usize); 3]> {
        let mut held = lock_within(&self.held, COUNT_WAIT)?;
        let unended = self.unended(&mut held).ok()?;
        let agents = unended.iter().filter(|id| !held.records.untouched(id));
        Some([
            ("agents", agents.count()),
            ("terminals", self.open_shells(&held)),
            ("sign_ins", held.sign_ins.open()),
        ])
    }

    /// [`Self::working`] in one number.
    #[cfg(test)]
    pub(crate) fn running(&self) -> Option<usize> {
        self.working()
            .map(|kinds| kinds.iter().map(|(_, count)| count).sum())
    }

    /// Readies the provider for the host to stop: no agent, shell or sign-in starts
    /// afterwards. Input: whether the owner agreed to stop running work. Output: nothing,
    /// every agent, shell and sign-in ended.
    ///
    /// # Errors
    ///
    /// `agents_running`, with nothing changed, when work runs and the owner did not agree.
    pub(crate) fn close(&self, stop_running: bool) -> Result<(), Refusal> {
        self.close_if(stop_running, &|| true)
    }

    /// [`Self::close`] for a stop that may no longer be wanted once the agents are free. Inputs:
    /// whether the owner agreed, and whether the stop is still wanted.
    ///
    /// # Errors
    ///
    /// As [`Self::close`], or `host_stop_lapsed`, with nothing changed, for a stop not wanted.
    pub(crate) fn close_if(
        &self,
        stop_running: bool,
        wanted: &dyn Fn() -> bool,
    ) -> Result<(), Refusal> {
        let mut held = self.held();
        let reaped = self.reap(&mut held);
        let running = Self::unfinished(&held);
        let others = self.open_shells(&held) + held.sign_ins.open();
        let work = running.iter().filter(|id| !held.records.untouched(id));
        if !stop_running && work.count() + others > 0 {
            return Err(failed("agents_running"));
        }
        if !wanted() {
            return Err(failed(STOP_LAPSED));
        }
        held.closing = true;
        self.warming.give_up(None);
        held.sign_ins = sign_in::SignIns::default();
        let mut ended = reaped;
        let shells: Vec<String> = held.shells.keys().cloned().collect();
        for id in shells {
            ended = ended.and(self.end_shell(&mut held, &id));
        }
        for id in running {
            ended = ended.and(self.halt_for(&mut held, &id, Some(Stop::Closed)));
        }
        let finished: Vec<String> = held.live.keys().cloned().collect();
        for id in finished {
            ended = ended.and(self.halt_for(&mut held, &id, None));
        }
        held.closing = ended.is_ok();
        ended
    }

    /// Stops a run of the agents' table and takes it off. Inputs: its owner and id. Output:
    /// what is known of everything it started, nothing for a run already gone.
    fn end_run(&self, owner: Owner, run: RunId) -> End {
        let end = self.runs.kill(owner, run).unwrap_or(End::Untold);
        let _ = self.runs.stop(owner, run);
        end
    }

    /// Stops an open project shell and takes it off, keeping what it started as what may
    /// still run unless all of that is confirmed ended. Inputs: what is held and the id of an
    /// open shell. Output: as for [`stopped`].
    fn end_shell(&self, held: &mut Held, id: &str) -> Result<(), Refusal> {
        let shell = held.shells.remove(id).expect("an open shell");
        let end = self.end_run(shell.run.0, shell.run.1);
        held.unended.ended(id, end == End::Whole);
        stopped(end)
    }

    /// Stops an agent as the owner does.
    fn halt(&self, held: &mut Held, id: &str) -> Result<(), Refusal> {
        self.halt_for(held, id, Some(Stop::Owner))
    }

    /// Ends an agent's harness, removes its run files and gives its account back. Inputs:
    /// what is held, the agent and why its run stops, none inside an act with its own row.
    fn halt_for(&self, held: &mut Held, id: &str, stop: Option<Stop>) -> Result<(), Refusal> {
        let reaped = self.reap(held);
        let mut end = End::Whole;
        let live = held.live.remove(id);
        let ran = live.is_some();
        if let Some(live) = live {
            if let Some(usage) = &live.usage {
                usage.collect();
            }
            drop(live.channel);
            end = self.end_run(live.leaves.owner, live.run);
            if let Some(usage) = &live.usage {
                usage.collect();
            }
            if let Some(kind) = live.memory {
                self.keep_conversation(held, id, kind, &live.leaves.home);
            }
            drop(live.credential);
            if end != End::Unconfirmed {
                torn_down(&live.leaves.folder, &live.leaves.profile);
            }
            if let Some(account) = live.account {
                self.accounts.release(account);
            }
        }
        let mut record = Self::record(held, id)?;
        if ran {
            Self::written_by(held, &mut record, |writer| writer.ended(end == End::Whole))?;
        }
        if record.state == State::Running {
            record.state = State::Stopped;
            Self::put_stopping(held, record, stop)?;
        }
        stopped(end).and(reaped)
    }

    fn put(held: &mut Held, record: Record) -> Result<(), Refusal> {
        Self::put_stopping(held, record, None)
    }

    /// Saves what can write an agent's copy from now on, on disk before it answers, and
    /// nothing else of the record given. Inputs: what is held, the agent's record and what
    /// gives the new answer from the last one.
    fn written_by(
        held: &mut Held,
        record: &mut Record,
        next: impl FnOnce(&Writer) -> Writer,
    ) -> Result<(), Refusal> {
        let mut stored = Self::record(held, &record.id)?;
        record.writer = next(&stored.writer);
        if stored.writer != record.writer {
            stored.writer = record.writer.clone();
            held.records
                .put(stored)
                .and_then(|()| std::fs::File::open(held.records.folder())?.sync_all())
                .map_err(|_| failed("agents_record_write_failed"))?;
        }
        Ok(())
    }

    /// Saves a record, then tells the project's activity what changed.
    fn put_stopping(held: &mut Held, record: Record, stop: Option<Stop>) -> Result<(), Refusal> {
        let before = held.records.get(&record.id).cloned();
        held.records
            .put(record.clone())
            .map_err(|_| failed("agents_record_write_failed"))?;
        if let Some(event) = before.and_then(|before| activity::change(&before, &record, stop)) {
            Self::log_activity(held, &record, event);
        }
        Ok(())
    }

    /// Writes a row, unless the agent is an untouched session or a workflow run's.
    fn log_activity(held: &Held, record: &Record, event: Event) {
        if held.records.untouched(&record.id) || held.records.workflow(&record.id) {
            return;
        }
        if let Some(state_root) = held.records.folder().parent() {
            activity::note(state_root, record, event, now_ms());
        }
    }

    /// Saves as stopped every agent an ended host left running, and tells of it once. What
    /// a record that does not say what wrote its copy left running counts as confined.
    fn settle_cut_off(&self) {
        let mut held = self.held();
        for id in held.records.take_cut_off() {
            let Some(mut record) = held.records.get(&id).cloned() else {
                continue;
            };
            if record.writer == Writer::default() {
                record.writer = Writer::default().begun(AgentAccess::default(), boot());
            }
            if held.records.put(record.clone()).is_ok() {
                Self::log_activity(&held, &record, Event::Stopped(Stop::Crashed));
            }
        }
    }

    /// Keeps that the owner typed in a session, whose activity begins with the first time.
    fn typed_in(held: &mut Held, id: &str) -> Result<(), Refusal> {
        let first = held.records.untouched(id);
        held.records
            .set_untouched(id, false)
            .map_err(|_| failed("agents_record_write_failed"))?;
        if first
            && let Some(record) = held.records.get(id)
            && record.state == State::Running
        {
            Self::log_activity(held, record, Event::Started);
        }
        Ok(())
    }

    /// Removes a removed project's activity. Input: the `projects.remove` input envelope. A
    /// project the host still has keeps it.
    pub(crate) fn forget_activity(&self, input: &[u8]) {
        #[derive(serde::Deserialize)]
        struct Removed {
            project: String,
        }
        let Ok(removed) = serde_json::from_slice::<Removed>(input) else {
            return;
        };
        let _held = self.held();
        if self.projects.removed(&removed.project) {
            activity::forget(self.layout.state_root(), &removed.project);
        }
    }
}

impl agents::Provide for AgentCaps {
    fn repository(&self, _: &'static str, project: String) -> Result<agents::Repository, Refusal> {
        self.repository_of(&project)
    }

    fn create_repository(
        &self,
        _: &'static str,
        project: String,
        commit: Vec<String>,
        left_out: Vec<String>,
        digest: String,
    ) -> Result<agents::Accepted, Refusal> {
        self.created_repository(&project, &commit, &left_out, &digest)
    }

    fn start(
        &self,
        caller: &'static str,
        project: String,
        harness: String,
        task: String,
    ) -> Result<Agent, Refusal> {
        let role = match caller {
            WORKFLOW_PLUGIN => Role::Workflow,
            _ => Role::Agent,
        };
        let started = self.start_new(project, harness, task, None, role);
        match caller {
            WORKFLOW_PLUGIN => started,
            _ => started.inspect_err(|refusal| start_refused("agent", refusal)),
        }
    }

    fn open(
        &self,
        _: &'static str,
        project: String,
        harness: String,
        task: String,
    ) -> Result<Agent, Refusal> {
        self.start_new(project, harness, task, Some(typing::SIZE), Role::Agent)
            .inspect_err(|refusal| start_refused("agent", refusal))
    }

    fn counts(&self, _: &'static str) -> Result<AgentCounts, Refusal> {
        let mut held = self.held();
        self.reap(&mut held)?;
        Ok(Self::counted(&held))
    }

    fn list(&self, _: &'static str, project: String, after: u32) -> Result<AgentList, Refusal> {
        let mut held = self.held();
        self.reap(&mut held)?;
        let held = self.expire(held);
        Ok(Self::listed(&held, &project, after, |_| true))
    }

    fn given(&self, _: &'static str, id: String) -> Result<GivenText, Refusal> {
        let held = self.held();
        Self::record(&held, &id)?;
        let kept = match std::fs::read_to_string(briefed::kept_file(self.layout.state_root(), &id))
        {
            Ok(kept) => kept,
            Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
            Err(_) => return Err(failed("agents_given_unreadable")),
        };
        let mut chunks = crazyagent_plugin_context::chunks(&kept);
        let more = chunks.len() > sdk::LIST_ITEMS_MAX;
        chunks.truncate(sdk::LIST_ITEMS_MAX);
        Ok(GivenText {
            chunks,
            more,
            unsent: typing::is_unsent(self.layout.state_root(), &id),
        })
    }

    fn output(&self, _: &'static str, id: String, from: u64) -> Result<AgentOutput, Refusal> {
        let held = self.held();
        let live = held
            .live
            .get(&id)
            .ok_or_else(|| rejected("agents_not_running"))?;
        if matches!(live.driver, Driver::Terminal) {
            return Err(rejected("agents_terminal_only"));
        }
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
        let mut held = self.held();
        if !held.live.contains_key(&id) {
            return Err(rejected("agents_not_running"));
        }
        self.renewed(&mut held, &id)?;
        let project = Self::record(&held, &id)?.project;
        let text = match (
            &self.desk,
            held.live.get_mut(&id).and_then(|live| live.given.as_mut()),
        ) {
            (Some(desk), Some(given)) => {
                given.follow_up(desk.as_ref(), &project, self.layout.state_root(), &id, text)?
            }
            _ => text,
        };
        let live = held
            .live
            .get(&id)
            .ok_or_else(|| rejected("agents_not_running"))?;
        match &live.driver {
            Driver::Claude => self.say(live.leaves.owner, live.run, &text),
            Driver::Codex(session) => session.say(&text),
            Driver::Terminal => return Err(rejected("agents_terminal_only")),
        }
        .map_err(failed)
    }

    fn stop(&self, _: &'static str, id: String) -> Result<(), Refusal> {
        self.warming.give_up(Some(&id));
        self.halt(&mut self.held(), &id)
    }

    fn interrupt(&self, _: &'static str, id: String) -> Result<(), Refusal> {
        let held = self.held();
        let live = held
            .live
            .get(&id)
            .ok_or_else(|| rejected("agents_not_running"))?;
        match &live.driver {
            Driver::Claude => {
                let request = SEQ.fetch_add(1, Ordering::Relaxed);
                write_line(
                    &self.runs,
                    live.leaves.owner,
                    live.run,
                    &serde_json::json!({
                        "type": "control_request",
                        "request_id": format!("interrupt-{request}"),
                        "request": { "subtype": "interrupt" },
                    }),
                )
            }
            Driver::Codex(session) => session.interrupt(),
            Driver::Terminal => return Err(rejected("agents_terminal_only")),
        }
        .map_err(failed)
    }

    fn restart(&self, _: &'static str, id: String) -> Result<(), Refusal> {
        let project = Self::record(&self.held(), &id)?.project;
        let waiting = self.warmed(&project, Some(&id));
        let mut held = self.held();
        if waiting.given_up() {
            return Ok(());
        }
        self.start_again(&mut held, &id)
            .inspect_err(|refusal| start_refused("restart", refusal))
    }

    fn changes(&self, _: &'static str, id: String, after: u32) -> Result<ChangeList, Refusal> {
        self.changed(&id, after)
    }

    fn diff(&self, _: &'static str, id: String, after: u32) -> Result<Diff, Refusal> {
        self.diffed(&id, after)
    }

    fn accept(
        &self,
        _: &'static str,
        id: String,
        tree: String,
        message: String,
    ) -> Result<Accepted, Refusal> {
        self.accept_of(&id, &tree, &message, Read::Whole)
    }

    fn accept_unshown(
        &self,
        _: &'static str,
        id: String,
        tree: String,
        message: String,
    ) -> Result<Accepted, Refusal> {
        self.accept_of(&id, &tree, &message, Read::Names)
    }

    fn discard(&self, _: &'static str, id: String, tree: String) -> Result<(), Refusal> {
        self.discard_of(&id, &tree, None)
    }

    fn unkept(&self, _: &'static str, id: String) -> Result<agents::Unkept, Refusal> {
        let held = self.held();
        Self::record(&held, &id)?;
        let files = held.unkept.get(&id).map(land::lost::told);
        let files = files.unwrap_or_default();
        Ok(agents::Unkept { files })
    }

    fn discard_without(
        &self,
        _: &'static str,
        id: String,
        tree: String,
        files: Vec<String>,
    ) -> Result<(), Refusal> {
        self.discard_of(&id, &tree, Some(&files))
    }

    fn restore(&self, _: &'static str, id: String) -> Result<(), Refusal> {
        let _still = self.reads.changing(Some(&id))?;
        self.restored(&mut self.held(), &id)
    }

    fn undo(&self, _: &'static str, id: String) -> Result<(), Refusal> {
        let _still = self.reads.changing(Some(&id))?;
        self.undone(&mut self.held(), &id)
    }

    fn update(&self, _: &'static str, id: String) -> Result<(), Refusal> {
        let _still = self.reads.changing(Some(&id))?;
        self.updated(&mut self.held(), &id)
    }

    fn branches(&self, _: &'static str, project: String) -> Result<BranchList, Refusal> {
        let root = self.project_root(&project)?;
        let _held = self.held();
        let out = self.git(&root).output(&Verb::Branches).map_err(failed)?;
        let items = String::from_utf8_lossy(&out)
            .lines()
            .filter_map(|line| line.strip_prefix("refs/heads/"))
            .take(sdk::LIST_ITEMS_MAX)
            .map(str::to_owned)
            .collect();
        Ok(BranchList { items })
    }

    fn landing(&self, _: &'static str, project: String) -> Result<Landing, Refusal> {
        self.project_root(&project)?;
        Self::landing_of(&self.held(), &project)
    }

    fn save_landing(
        &self,
        _: &'static str,
        project: String,
        landing: Landing,
    ) -> Result<(), Refusal> {
        let root = self.project_root(&project)?;
        let held = self.held();
        Self::keep_landing(&held, &self.git(&root), project, landing)
    }

    fn commit_owner_files(
        &self,
        _: &'static str,
        project: String,
        message: String,
    ) -> Result<Accepted, Refusal> {
        landing::write::message(&message).map_err(rejected)?;
        let root = self.project_root(&project)?;
        self.owner_committed(&mut self.held(), &root, message)
    }

    fn finished(&self, _: &'static str, project: String, after: u32) -> Result<AgentList, Refusal> {
        let mut held = self.held();
        self.reap(&mut held)?;
        let held = self.expire(held);
        Ok(Self::listed(&held, &project, after, |record| {
            !at_work(record)
        }))
    }

    fn activity(
        &self,
        _: &'static str,
        project: String,
        after: u32,
    ) -> Result<ActivityList, Refusal> {
        let mut held = self.held();
        self.reap(&mut held)?;
        activity::page(self.layout.state_root(), &project, after).map_err(failed)
    }

    fn remove(&self, _: &'static str, id: String) -> Result<(), Refusal> {
        let still = self.reads.changing(Some(&id))?;
        let mut held = self.held();
        Self::not_apart(&held, &id)?;
        let record = Self::record(&held, &id)?;
        if !matches!(record.state, State::Accepted | State::Discarded) {
            return Err(rejected("agents_still_open"));
        }
        Self::noted_going(&mut held, &id, true);
        let apart = Apart::new(self, &mut held, &id);
        drop(held);
        drop(still);
        let (_held, removed) = self.deleted(apart, &record);
        removed.map_err(failed)?;
        discarded_git::forget(&record).map_err(failed)?;
        kept::forget(self.layout.state_root(), &record.id);
        let _ = std::fs::remove_file(briefed::kept_file(self.layout.state_root(), &record.id));
        let _ = std::fs::remove_file(typing::note_file(self.layout.state_root(), &record.id));
        Ok(())
    }

    fn sign_in(
        &self,
        _: &'static str,
        harness: String,
        account: u64,
        device_code: bool,
    ) -> Result<SignIn, Refusal> {
        self.sign_in_started(&harness, account, device_code)
    }

    fn sign_in_status(
        &self,
        _: &'static str,
        harness: String,
        account: u64,
    ) -> Result<SignIn, Refusal> {
        self.sign_in_read(&harness, account)
    }

    fn sign_in_code(
        &self,
        _: &'static str,
        harness: String,
        account: u64,
        code: String,
    ) -> Result<(), Refusal> {
        self.sign_in_coded(&harness, account, &code)
    }

    fn sign_in_cancel(
        &self,
        _: &'static str,
        harness: String,
        account: u64,
    ) -> Result<(), Refusal> {
        self.sign_in_cancelled(&harness, account)
    }

    fn sign_out(&self, _: &'static str, harness: String, account: u64) -> Result<(), Refusal> {
        self.signed_out(&harness, account)
    }

    fn graph(&self, _: &'static str, project: String) -> Result<Graph, Refusal> {
        self.graph_status(&project)
    }

    fn save_graph(&self, _: &'static str, project: String, on: bool) -> Result<(), Refusal> {
        self.turn_graph(&project, on)
    }

    fn cleanup(&self, _: &'static str) -> Result<CleanupSettings, Refusal> {
        Ok(Self::cleanup_settings(&self.held()))
    }

    fn save_cleanup(&self, _: &'static str, settings: CleanupSettings) -> Result<(), Refusal> {
        Self::save_cleanup_settings(&self.held(), settings)
    }

    fn leftovers(
        &self,
        _: &'static str,
        project: String,
        after: u32,
    ) -> Result<LeftoverList, Refusal> {
        let root = self.project_root(&project)?;
        let (items, more) = paged(Self::orphans(&self.held(), &root), after);
        Ok(LeftoverList { items, more })
    }

    fn remove_leftover(
        &self,
        _: &'static str,
        project: String,
        name: String,
    ) -> Result<(), Refusal> {
        let root = self.project_root(&project)?;
        self.removed_orphan(&root, &name)?;
        caches::discard_agent(&self.layout, &root, &name);
        Ok(())
    }
}

/// What a start was asked for: the project, its folder, the harness and the task.
struct Asked {
    project: String,
    root: PathBuf,
    harness: String,
    task: String,
    role: Role,
    session: bool,
}

impl AgentCaps {
    /// Stops every running agent and project shell that started with a wider level or
    /// network, or a toolchain, its project no longer allows, or whose project's saved access
    /// no longer launches, and every agent holding a shared folder or secret its project has
    /// since taken away or made read-only, and both for a folder hidden or a read folder
    /// removed since. A process a
    /// Full access agent started outside its terminal is not reached.
    pub(crate) fn enforce_access(&self) {
        let mut held = self.held();
        let over = |project: &str, began: &Began, reads: fn(&LaunchPaths, &Path) -> Began| {
            let now = self.projects.launch_paths(project);
            match (now, self.projects.root(project)) {
                (Ok(paths), Some(root)) => began.wider_than(&reads(&paths, &root)),
                _ => true,
            }
        };
        let agents: Vec<String> = held
            .live
            .iter()
            .filter(|(id, live)| {
                Self::record(&held, id)
                    .is_ok_and(|record| over(&record.project, &live.began, Began::under))
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in agents {
            if let Err(refusal) = self.halt_for(&mut held, &id, Some(Stop::Access)) {
                eprintln!("agents_lowered_stop_failed id={id} {refusal:?}");
            }
        }
        let shells: Vec<String> = held
            .shells
            .iter()
            .filter(|(_, shell)| over(&shell.project, &shell.began, Began::shell))
            .map(|(id, _)| id.clone())
            .collect();
        for id in shells {
            if let Err(refusal) = self.end_shell(&mut held, &id) {
                eprintln!("agents_lowered_stop_failed id={id} {refusal:?}");
            }
        }
    }

    /// Starts a new agent on an account of the project's pool. Inputs: the project, the
    /// harness, the task and, for a run on a terminal, its size. Output: the agent, or the
    /// refusal, with nothing left behind.
    fn start_new(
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
        let mut held = self.held();
        self.reap(&mut held)?;
        let picked = self
            .accounts
            .pick(spec.id, &project, &task)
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
    fn start_again(&self, held: &mut Held, id: &str) -> Result<(), Refusal> {
        let record = Self::record(held, id)?;
        if matches!(record.state, State::Accepted | State::Discarded) {
            return Err(rejected("agents_already_closed"));
        }
        if record.is_session() {
            return Err(rejected("agents_terminal_only"));
        }
        self.halt_for(held, id, None)?;
        let picked = self
            .accounts
            .pick(&record.harness, &record.project, &record.task)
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

    /// The rest of a start once an account is picked: record, worktree, harness.
    fn started(
        &self,
        held: &mut Held,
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
        git.worktrees_folder().map_err(failed)?;
        let (base, target) = match Self::landing_of(held, &project)?.branch {
            Some(branch) => {
                let tip = Verb::BranchCommit {
                    branch: branch.clone(),
                };
                let gone = |_| failed("agents_landing_branch_gone");
                (git.id(&tip).map_err(gone)?, branch)
            }
            None => (
                git.id(&Verb::Head)
                    .map_err(|_| failed("agents_project_no_commit"))?,
                git.current_branch().map_err(failed)?,
            ),
        };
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
            copy_goes: false,
            landed_on: None,
            started_from: Some(base),
            brought: Vec::new(),
            session: Some(session),
            own_branch: access != AgentAccess::Sandboxed,
            writer: Writer::of_new(access),
        };
        Self::put(held, record.clone())?;
        if role == Role::Workflow {
            held.records
                .note_workflow(&record.id)
                .map_err(|_| failed("agents_record_write_failed"))?;
        }
        let launched = Self::checkout(&git, &record, &Self::worktree(&record))
            .map_err(failed)
            .and_then(|()| {
                self.owe_graph(&held.records, &record);
                if record.own_branch {
                    own_branch::give(
                        &record.root,
                        &Self::worktree(&record),
                        &Self::lease(&record).gitdir,
                        &record.branch,
                        &record.base,
                    )
                    .map_err(failed)?;
                }
                self.launch(held, &mut record, picked, screen)
            });
        if let Err(refusal) = launched {
            self.abandon(held, &record);
            return Err(refusal);
        }
        record.state = State::Running;
        Self::put(held, record.clone())?;
        Ok(Self::view(&record))
    }
}

impl Drop for AgentCaps {
    fn drop(&mut self) {
        let mut held = self.held();
        held.sign_ins = sign_in::SignIns::default();
        let shells: Vec<String> = held.shells.keys().cloned().collect();
        for id in shells {
            let _ = self.end_shell(&mut held, &id);
        }
        let live: Vec<(String, Live)> = held.live.drain().collect();
        for (id, live) in live {
            if let Some(usage) = &live.usage {
                usage.collect();
            }
            drop(live.channel);
            let ended = self.end_run(live.leaves.owner, live.run) == End::Whole;
            if let Ok(mut record) = Self::record(&held, &id)
                && Self::written_by(&mut held, &mut record, |writer| writer.ended(ended)).is_err()
            {
                eprintln!("agent_record_unwritten id={id}");
            }
            if let Some(usage) = live.usage {
                usage.collect();
                usage.finish();
            }
            if let Some(kind) = live.memory {
                self.keep_conversation(&mut held, &id, kind, &live.leaves.home);
            }
            drop(live.credential);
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

/// Writes one JSON line to a harness.
fn write_line(
    runs: &Runs,
    owner: Owner,
    run: RunId,
    value: &serde_json::Value,
) -> Result<(), &'static str> {
    let mut line = value.to_string().into_bytes();
    line.push(b'\n');
    for chunk in line.chunks(WRITE_BYTES_MAX) {
        runs.write(owner, run, chunk)?;
    }
    Ok(())
}
