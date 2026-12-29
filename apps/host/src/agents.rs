use began::Began;
use std::collections::HashMap;
use std::fs;
use std::io;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use crazyagent_plugin_harnesses::launch::{Account, GitIdentity, Launch, build};
use crazyagent_plugin_harnesses::spec::harness as known_harness;
use kernel_exec_cap::{ClaudeAccount, Harness, HarnessValues, Proxy};
use kernel_processes::exec::{CLEANUP_UNCONFIRMED, Owner, RunId, Runs, Size, WRITE_BYTES_MAX};
use kernel_processes::finding::Places;
use kernel_sandbox::model_proxy::ModelProxy;
use kernel_sandbox::policy::AgentAccess;
use kernel_sandbox::profile::installed::InstalledSandbox;
use kernel_security::secret::SecretString;
use landing::Verb;
use sdk::Refusal;
use sdk::generated::agents::{
    self, Accepted, Agent, AgentList, AgentOutput, BranchList, ChangeList, CleanupSettings, Diff,
    GivenText, Landing, LeftoverList, SignIn,
};

use crate::layout::{Checkout, HostLayout, agent_sandbox_running};
use crate::project_policy::LaunchPaths;
use crate::sdk_exec::{ExecCaps, Leaves, run_key, torn_down};
use crate::workflow_graphs::WORKFLOW_PLUGIN;

mod account_home;
mod began;
mod brief;
mod briefed;
#[cfg(unix)]
mod channel;
#[cfg(not(unix))]
#[path = "agents/channel_absent.rs"]
mod channel;
mod codex;
pub(crate) mod desk;
mod diff;
mod finished;
mod git;
pub(crate) mod host;
mod land;
mod landing_choice;
#[cfg(all(test, unix))]
mod landing_choice_tests;
mod own_branch;
mod page;
mod reach;
mod records;
mod relay;
mod repository;
mod sign_in;
pub(crate) mod terminal;
#[cfg(test)]
pub(crate) mod tests;
mod usage;

use account_home::{Credential, Handoff};
pub(crate) use account_home::{
    STORED_SIGN_IN, SignInRecord, UsageSignIn, sign_in_home, usage_sign_in,
};
use briefed::Given;
use channel::Channel;
use desk::Desk;
use git::Git;
use page::{at_work, paged};
use records::{Record, Records, State};

/// The most bytes of a task.
pub const TASK_BYTES_MAX: usize = 32 * 1024;

/// The most agents running at once.
pub const RUNNING_MAX: usize = 8;

/// The folder of the agent records under the host's state folder.
const RECORDS_FOLDER: &str = "agent-records";

/// The object id of the empty tree in a SHA-1 and a SHA-256 repository.
const EMPTY_TREES: [&str; 2] = [
    "4b825dc642cb6eb9a060e54bf8d69288fbee4904",
    "6ef19b41225c5369f1c104d45d8d85efa9b057b53b14b4b9b939dd74decc5321",
];

/// The endpoint a harness with its own sign-in or key and no address of its own reaches.
const CLAUDE_ENDPOINT: &str = "https://api.anthropic.com";

/// The endpoints Codex's model traffic goes to with its own sign-in: ChatGPT and the OpenAI
/// API.
const CODEX_ENDPOINTS: [&str; 2] = ["https://chatgpt.com", "https://api.openai.com"];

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

/// A harness that has started: its run and everything that lives as long as it.
struct Spawned {
    began: Began,
    relay: Option<relay::Relay>,
    run: RunId,
    driver: Driver,
    credential: Option<Credential>,
    installed: InstalledSandbox,
    proxy: Option<ModelProxy>,
    /// What the harness was given, none without a desk.
    given: Option<Given>,
    /// The harness's way to ask the owner.
    channel: Option<Channel>,
}

/// One started harness: its run, its files, the sandbox it runs in and the account it
/// still holds.
struct Live {
    account: Option<u64>,
    run: RunId,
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
    /// The access level the run started with.
    began: Began,
    /// Carries the run's traffic and closes with it.
    _proxy: Option<ModelProxy>,
    /// Holds a keyed account's key and closes with the run.
    _relay: Option<relay::Relay>,
}

/// What the provider holds between calls.
struct Held {
    records: Records,
    live: HashMap<String, Live>,
    owners: u64,
    sign_ins: sign_in::SignIns,
    shells: terminal::Shells,
    closing: bool,
}

/// The `agents` provider: it gives each agent a git worktree of its project on a branch of
/// its own, runs the harness in the host's agent sandbox confined to that worktree, and
/// keeps a record of it across restarts.
pub struct AgentCaps {
    layout: HostLayout,
    exec: ExecCaps,
    runs: Arc<Runs>,
    projects: Box<dyn Projects>,
    accounts: Arc<dyn Accounts>,
    desk: Option<Arc<dyn Desk>>,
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
            runs: Arc::new(Runs::contained(kernel_sandbox::profile::warden::contained)),
            projects,
            accounts: accounts.into(),
            desk: None,
            held: Mutex::new(Held {
                records,
                live: HashMap::new(),
                owners: 0,
                sign_ins: sign_in::SignIns::default(),
                shells: terminal::Shells::new(),
                closing: false,
            }),
        })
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

    /// Whether an agent works in a project, or one's work there is neither accepted nor
    /// discarded. Input: the project id. Output: true for either.
    pub(crate) fn holds(&self, project: &str) -> bool {
        self.held().records.all().any(|record| {
            record.project == project && !matches!(record.state, State::Accepted | State::Discarded)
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
    fn launch(
        &self,
        held: &mut Held,
        record: &Record,
        picked: &Picked,
        screen: Option<Size>,
    ) -> Result<(), Refusal> {
        if held.closing {
            return Err(failed("agents_host_stopping"));
        }
        let spec = known_harness(&record.harness).map_err(rejected)?;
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
        match self.spawn(record, picked, start, &leaves, screen) {
            Ok(Spawned {
                run,
                driver,
                credential,
                installed,
                proxy,
                began,
                relay,
                given,
                channel,
            }) => {
                let codex = record.harness == "codex";
                let followed = (codex || screen.is_none()).then(|| {
                    usage::Follower::start(usage::Source {
                        state_root: self.layout.state_root().to_path_buf(),
                        runs: Arc::clone(&self.runs),
                        owner,
                        run,
                        account: picked.id,
                        project: record.project.clone(),
                        agent: record.id.clone(),
                        model: picked.model.clone(),
                        rollouts: codex.then(|| leaves.home.clone()),
                    })
                });
                let usage = match followed.transpose() {
                    Ok(usage) => usage,
                    Err(code) => {
                        let _ = self.runs.stop(owner, run);
                        drop(credential);
                        torn_down(&leaves.folder, &leaves.profile);
                        return Err(failed(code));
                    }
                };
                held.live.insert(
                    record.id.clone(),
                    Live {
                        account: Some(picked.id),
                        run,
                        driver,
                        credential,
                        given,
                        channel,
                        usage,
                        leaves,
                        _installed: installed,
                        began,
                        _proxy: proxy,
                        _relay: relay,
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
        screen: Option<Size>,
    ) -> Result<Spawned, Refusal> {
        let text = |path: &Path| {
            path.to_str()
                .map(str::to_owned)
                .ok_or_else(|| failed("agents_path_not_text"))
        };
        let worktree = Self::worktree(record);
        let identity = landing::engine_identity();
        let state = text(self.layout.state_root())?;
        let owner_home = std::env::var("HOME").map_err(|_| failed("agents_home_unset"))?;
        let relayed = picked
            .key
            .as_ref()
            .map(|saved| relayed(saved, &leaves.home))
            .transpose()
            .map_err(failed)?;
        let (relay, account) = match relayed {
            Some((relay, account)) => (Some(relay), account),
            None => (None, picked.account.clone()),
        };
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
            account: account.clone(),
            git_identity: GitIdentity {
                name: identity.name.clone(),
                email: identity.email.clone(),
            },
        })
        .map_err(rejected)?;
        let codex = known_harness(&record.harness).map_err(rejected)?.id == "codex";
        let (harness, endpoints) = harness_of(codex, &account, picked.model.as_deref());
        let paths = self.projects.launch_paths(&record.project)?;
        let access = paths.policy().access;
        if record.own_branch && access == AgentAccess::Sandboxed {
            return Err(failed("agent_access_lowered"));
        }
        let choice = paths.policy().network;
        let reach = match access {
            AgentAccess::Full => reach::unbounded(),
            AgentAccess::Sandboxed | AgentAccess::OwnBranch => reach::reach(
                choice,
                i64::try_from(leaves.owner.0).unwrap_or(i64::MAX),
                &endpoints,
            )
            .map_err(failed)?,
        };
        let channel = self
            .desk
            .as_ref()
            .filter(|_| cfg!(target_os = "macos"))
            .map(|desk| Channel::open(Arc::clone(desk), &record.id, &record.project))
            .transpose()
            .map_err(|_| failed("agents_channel_unavailable"))?;
        let asking = channel.as_ref().map_or("", |_| channel::tool::ASK_RULE);
        let given = self
            .desk
            .as_deref()
            .map(|desk| Given::read(desk, &record.project, &record.root, access, asking))
            .transpose()?;
        let mut argv = built.argv;
        if let Some(channel) = &channel {
            channel
                .name_server(codex, &mut argv)
                .map_err(|()| failed("agents_channel_unnamed"))?;
        }
        let paths = match &channel {
            Some(channel) => paths.reaching(channel.socket()),
            None => paths,
        };
        if let Some(given) = &given {
            given
                .hand_over(codex, &leaves.home, &mut argv)
                .and_then(|()| given.keep(self.layout.state_root(), &record.id))
                .map_err(|_| failed("agents_given_unwritten"))?;
        }
        let (program, words) = argv.split_first().expect("a launch has a program");
        let installed = agent_sandbox_running(
            &self.layout,
            &record.root,
            &worktree,
            &leaves.home,
            &leaves.folder.join("tmp"),
            reach.network,
            &leaves.profile,
            Some(Path::new(program)),
            &paths,
            match record.own_branch {
                true => Checkout::Own,
                false => Checkout::Linked,
            },
        )
        .map_err(|error| {
            eprintln!("agents_sandbox_refused {error}");
            failed("agents_sandbox_refused")
        })?;
        let credential = self.signed_in(record, picked, codex, &leaves.home, leaves.owner)?;
        let mut command = match screen {
            Some(_) => {
                let mut command = terminal::shimmed(program);
                command.args(terminal::interactive(codex, words));
                command
            }
            None => {
                let mut command = Command::new(program);
                command.args(words);
                command
            }
        };
        command.current_dir(&worktree);
        if screen.is_some() && !codex {
            let first_run = terminal::claude_first_run(&text(&worktree)?);
            std::fs::write(leaves.home.join(".claude.json"), first_run)
                .map_err(|_| failed("agents_home_unwritten"))?;
        }
        let values = HarnessValues {
            harness,
            tools: true,
            identity_name: &identity.name,
            identity_email: &identity.email,
            proxy: reach.proxy.as_ref().map(|proxy| Proxy {
                port: proxy.port(),
                direct_loopback: reach.direct,
            }),
        };
        let wrap = match installed.is_unconfined() {
            true => kernel_exec_cap::full_access_harness,
            false => kernel_exec_cap::confined_harness,
        };
        let asking = match installed.is_unconfined() {
            true => kernel_exec_cap::full_access_harness_asking,
            false => kernel_exec_cap::confined_harness_asking,
        };
        let confined = match &channel {
            Some(channel) => asking(&installed, &worktree, &command, &values, channel.token()),
            None => wrap(&installed, &worktree, &command, &values),
        }
        .map_err(failed)?;
        if let Some(size) = screen {
            let run = kernel_exec_cap::start_terminal(&self.runs, leaves.owner, confined, size)
                .map_err(failed)?;
            let driver = Driver::Terminal;
            let proxy = reach.proxy;
            return Ok(Spawned {
                began: Began::under(paths.policy(), &record.root),
                relay,
                given,
                channel,
                run,
                driver,
                credential,
                installed,
                proxy,
            });
        }
        let run = kernel_exec_cap::start(&self.runs, leaves.owner, confined).map_err(failed)?;
        match self.drive(codex, leaves.owner, run, text(&worktree)?, &record.task) {
            Ok(driver) => Ok(Spawned {
                began: Began::under(paths.policy(), &record.root),
                relay,
                given,
                channel,
                run,
                driver,
                credential,
                installed,
                proxy: reach.proxy,
            }),
            Err(code) => {
                let _ = self.runs.stop(leaves.owner, run);
                Err(failed(code))
            }
        }
    }

    /// The copy of the account's sign-in a subscription run gets in its own home; a keyed
    /// account needs none. Inputs: the record, the account, whether it is Codex and the
    /// agent's home. Output: the copy, or the refusal of the sign-in.
    fn signed_in(
        &self,
        record: &Record,
        picked: &Picked,
        codex: bool,
        agent_home: &Path,
        owner: Owner,
    ) -> Result<Option<Credential>, Refusal> {
        if picked.account != Account::Subscription {
            return Ok(None);
        }
        let source = sign_in_home(self.layout.state_root(), &record.harness, picked.id);
        let handoff = Handoff {
            source: &source,
            agent_home,
            agents: self.layout.agents(),
            codex,
        };
        let handed = match Credential::hand(&handoff) {
            Err(account_home::EXPIRED) => {
                let (_, cli) = self.cli(&record.harness, picked.id)?;
                sign_in::renew(&self.runs, owner, &cli).and_then(|()| Credential::hand(&handoff))
            }
            handed => handed,
        };
        self.noted(picked.id, handed).map(Some)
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

    /// Gives a started harness its task. Inputs: whether it is Codex, the run and its owner,
    /// the worktree and the task. Output: the driver, or the refusal code.
    fn drive(
        &self,
        codex: bool,
        owner: Owner,
        run: RunId,
        worktree: String,
        task: &str,
    ) -> Result<Driver, &'static str> {
        if codex {
            let runs = Arc::clone(&self.runs);
            return codex::Session::start(runs, owner, run, worktree, task.to_owned())
                .map(Driver::Codex);
        }
        self.say(owner, run, task)?;
        Ok(Driver::Claude)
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
            if let Some(live) = held.live.get_mut(&id) {
                live.credential = None;
                live.channel = None;
            }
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

    /// How many project shells have a process that has not ended.
    fn open_shells(&self, held: &Held) -> usize {
        held.shells
            .values()
            .filter(|shell| {
                let (owner, run) = shell.run;
                self.runs.read(owner, run, 0).is_ok_and(|read| !read.ended)
            })
            .count()
    }

    /// How much work runs now: agents, project shells and open sign-ins.
    ///
    /// # Errors
    ///
    /// When the record of an ended agent cannot be written.
    pub(crate) fn running(&self) -> Result<usize, Refusal> {
        let mut held = self.held();
        let agents = self.unended(&mut held)?.len();
        Ok(agents + self.open_shells(&held) + held.sign_ins.open())
    }

    /// Readies the provider for the host to stop: no agent, shell or sign-in starts
    /// afterwards. Input: whether the owner agreed to stop running work. Output: nothing,
    /// every agent, shell and sign-in ended.
    ///
    /// # Errors
    ///
    /// `agents_running`, with nothing changed, when work runs and the owner did not agree.
    pub(crate) fn close(&self, stop_running: bool) -> Result<(), Refusal> {
        let mut held = self.held();
        let running = self.unended(&mut held)?;
        let others = self.open_shells(&held) + held.sign_ins.open();
        if !stop_running && running.len() + others > 0 {
            return Err(failed("agents_running"));
        }
        held.closing = true;
        held.sign_ins = sign_in::SignIns::default();
        let mut ended = Ok(());
        for shell in std::mem::take(&mut held.shells).into_values() {
            ended = ended.and(self.end_run(shell.run.0, shell.run.1));
        }
        for id in running {
            ended = ended.and(self.halt(&mut held, &id));
        }
        held.closing = ended.is_ok();
        ended
    }

    /// Stops a run of the agents' table. Inputs: its owner and id. Output: Ok once the run
    /// is stopped or was already gone, or `agents_stop_unconfirmed` when something it
    /// started could not be confirmed ended.
    fn end_run(&self, owner: Owner, run: RunId) -> Result<(), Refusal> {
        match self.runs.stop(owner, run) {
            Err(CLEANUP_UNCONFIRMED) => Err(failed("agents_stop_unconfirmed")),
            _ => Ok(()),
        }
    }

    /// Ends an agent's harness, removes its run files and gives its account back.
    fn halt(&self, held: &mut Held, id: &str) -> Result<(), Refusal> {
        self.reap(held)?;
        let mut ended = Ok(());
        if let Some(live) = held.live.remove(id) {
            if let Some(usage) = &live.usage {
                usage.collect();
            }
            drop(live.channel);
            ended = self.end_run(live.leaves.owner, live.run);
            if let Some(usage) = &live.usage {
                usage.collect();
            }
            drop(live.credential);
            if ended.is_ok() {
                torn_down(&live.leaves.folder, &live.leaves.profile);
            }
            if let Some(account) = live.account {
                self.accounts.release(account);
            }
        }
        let mut record = Self::record(held, id)?;
        if record.state == State::Running {
            record.state = State::Stopped;
            Self::put(held, record)?;
        }
        ended
    }

    fn put(held: &mut Held, record: Record) -> Result<(), Refusal> {
        held.records
            .put(record)
            .map_err(|_| failed("agents_record_write_failed"))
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
        let started = self.start_new(project, harness, task);
        match caller {
            WORKFLOW_PLUGIN => started,
            _ => started.inspect_err(|refusal| start_refused("agent", refusal)),
        }
    }

    fn list(&self, _: &'static str, project: String, after: u32) -> Result<AgentList, Refusal> {
        let mut held = self.held();
        self.reap(&mut held)?;
        self.expire(&held);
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
        Ok(GivenText { chunks, more })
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
        self.start_again(&id)
            .inspect_err(|refusal| start_refused("restart", refusal))
    }

    fn changes(&self, _: &'static str, id: String, after: u32) -> Result<ChangeList, Refusal> {
        self.changed(&self.held(), &id, after)
    }

    fn diff(&self, _: &'static str, id: String, after: u32) -> Result<Diff, Refusal> {
        self.diffed(&self.held(), &id, after)
    }

    fn accept(&self, _: &'static str, id: String, tree: String) -> Result<Accepted, Refusal> {
        self.accepted(&mut self.held(), &id, &tree)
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
        let _held = self.held();
        self.owner_committed(&root, message)
    }

    fn finished(&self, _: &'static str, project: String, after: u32) -> Result<AgentList, Refusal> {
        let mut held = self.held();
        self.reap(&mut held)?;
        self.expire(&held);
        Ok(Self::listed(&held, &project, after, |record| {
            !at_work(record)
        }))
    }

    fn remove(&self, _: &'static str, id: String) -> Result<(), Refusal> {
        let held = self.held();
        let record = Self::record(&held, &id)?;
        if !matches!(record.state, State::Accepted | State::Discarded) {
            return Err(rejected("agents_still_open"));
        }
        self.remove_copy(&record).map_err(failed)?;
        let _ = std::fs::remove_file(briefed::kept_file(self.layout.state_root(), &record.id));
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
        self.removed_orphan(&self.held(), &root, &name)
    }
}

/// What a start was asked for: the project, its folder, the harness and the task.
struct Asked {
    project: String,
    root: PathBuf,
    harness: String,
    task: String,
}

impl AgentCaps {
    /// Stops every running agent and project shell that started with a wider level or
    /// network, or a toolchain, its project no longer allows, or whose project's saved access no longer launches. A process a
    /// Full access agent started outside its terminal is not reached.
    pub(crate) fn enforce_access(&self) {
        let mut held = self.held();
        let over = |project: &str, began: &Began| {
            let now = self.projects.launch_paths(project);
            match (now, self.projects.root(project)) {
                (Ok(paths), Some(root)) => began.wider_than(&Began::under(paths.policy(), &root)),
                _ => true,
            }
        };
        let agents: Vec<String> = held
            .live
            .iter()
            .filter(|(id, live)| {
                Self::record(&held, id).is_ok_and(|record| over(&record.project, &live.began))
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in agents {
            if let Err(refusal) = self.halt(&mut held, &id) {
                eprintln!("agents_lowered_stop_failed id={id} {refusal:?}");
            }
        }
        let shells: Vec<String> = held
            .shells
            .iter()
            .filter(|(_, shell)| over(&shell.project, &shell.began))
            .map(|(id, _)| id.clone())
            .collect();
        for id in shells {
            if let Some(shell) = held.shells.remove(&id)
                && let Err(refusal) = self.end_run(shell.run.0, shell.run.1)
            {
                eprintln!("agents_lowered_stop_failed id={id} {refusal:?}");
            }
        }
    }

    /// Starts a new agent on an account of the project's pool. Inputs: the project, the
    /// harness and the task. Output: the agent, or the refusal, with nothing left behind.
    fn start_new(&self, project: String, harness: String, task: String) -> Result<Agent, Refusal> {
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
        let started = self.started(
            &mut held,
            Asked {
                project,
                root,
                harness,
                task,
            },
            &picked,
            None,
        );
        if started.is_err() {
            self.accounts.release(picked.id);
        }
        started
    }

    /// Starts the harness of an agent that is neither accepted nor discarded again. Input:
    /// its id. Output: nothing, or the refusal.
    fn start_again(&self, id: &str) -> Result<(), Refusal> {
        let mut held = self.held();
        let record = Self::record(&held, id)?;
        if matches!(record.state, State::Accepted | State::Discarded) {
            return Err(rejected("agents_already_closed"));
        }
        if record.task == terminal::SESSION_TASK {
            return Err(rejected("agents_terminal_only"));
        }
        self.halt(&mut held, id)?;
        let picked = self
            .accounts
            .pick(&record.harness, &record.project, &record.task)
            .map_err(failed)?;
        let mut record = Self::record(&held, id)?;
        record.account = picked.id;
        if let Err(refusal) = self.launch(&mut held, &record, &picked, None) {
            self.accounts.release(picked.id);
            return Err(refusal);
        }
        record.state = State::Running;
        Self::put(&mut held, record)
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
        } = asked;
        let access = self.projects.launch_paths(&project)?.policy().access;
        let git = self.git(&root);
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
            root,
            harness,
            task,
            state: State::Stopped,
            base: base.clone(),
            target,
            account: picked.id,
            kept: None,
            accepted: None,
            accepted_at_ms: 0,
            landed_on: None,
            started_from: Some(base),
            own_branch: access != AgentAccess::Sandboxed,
        };
        Self::put(held, record.clone())?;
        let launched = self
            .checkout(&record, &Self::worktree(&record))
            .map_err(failed)
            .and_then(|()| {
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
                self.launch(held, &record, picked, screen)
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
        for shell in std::mem::take(&mut held.shells).into_values() {
            let _ = self.runs.stop(shell.run.0, shell.run.1);
        }
        for (_, live) in held.live.drain() {
            if let Some(usage) = &live.usage {
                usage.collect();
            }
            drop(live.channel);
            let _ = self.runs.stop(live.leaves.owner, live.run);
            if let Some(usage) = live.usage {
                usage.collect();
                usage.finish();
            }
            drop(live.credential);
            torn_down(&live.leaves.folder, &live.leaves.profile);
        }
    }
}

/// Logs why something the owner started did not start, by its fixed code alone. Inputs: what
/// was started and the refusal.
fn start_refused(what: &'static str, refusal: &Refusal) {
    let code = match refusal {
        Refusal::Rejected { code } | Refusal::Failed { code } => code.as_str(),
        _ => "not_allowed",
    };
    eprintln!("agents_start_refused what={what} code={code}");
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

/// The file in an agent's home that holds its relay token, which is not a key.
const TOKEN_FILE: &str = ".key-relay-token";

/// Starts a keyed account's relay and writes the token the harness sends it into the
/// agent's home. Inputs: the saved key and the home. Output: the relay and the account the
/// harness is launched as, or a refusal code.
fn relayed(saved: &SavedKey, home: &Path) -> Result<(relay::Relay, Account), &'static str> {
    const UNWRITTEN: &str = "agents_home_unwritten";
    let relay = relay::Relay::start(&saved.upstream, Arc::clone(&saved.value))?;
    let file = home.join(TOKEN_FILE);
    let _ = fs::remove_file(&file);
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
        .open(&file)
        .and_then(|mut open| open.write_all(relay.token().as_bytes()))
        .map_err(|_| UNWRITTEN)?;
    let account = Account::Keyed {
        key_file: file.to_str().ok_or("agents_path_not_text")?.to_owned(),
        base_url: Some(relay.base_url()),
    };
    Ok((relay, account))
}

/// The kernel's harness of a launch and the addresses it may reach. Inputs: whether it is
/// Codex, the account and the model. Output: the harness and the endpoints.
fn harness_of<'a>(
    codex: bool,
    account: &'a Account,
    model: Option<&'a str>,
) -> (Harness<'a>, Vec<&'a str>) {
    let endpoint = match account {
        Account::Subscription => None,
        Account::Keyed { base_url, .. } => base_url.as_deref(),
        Account::Endpoint { base_url, .. } => Some(base_url.as_str()),
    };
    if codex {
        let endpoints = match (endpoint, account) {
            (Some(endpoint), _) => vec![endpoint],
            (None, Account::Subscription) => CODEX_ENDPOINTS.to_vec(),
            (None, _) => vec![CODEX_ENDPOINTS[1]],
        };
        return (Harness::Codex, endpoints);
    }
    let claude = match account {
        Account::Subscription => ClaudeAccount::Subscription,
        Account::Keyed { .. } => ClaudeAccount::Keyed {
            key_file: true,
            base_url: endpoint,
            model,
        },
        Account::Endpoint { key_file, .. } => ClaudeAccount::Keyed {
            key_file: key_file.is_some(),
            base_url: endpoint,
            model,
        },
    };
    (
        Harness::Claude(claude),
        vec![endpoint.unwrap_or(CLAUDE_ENDPOINT)],
    )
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
