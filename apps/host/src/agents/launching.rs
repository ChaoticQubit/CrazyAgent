use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Instant;

use crazyagent_plugin_harnesses::launch::{Account, GitIdentity, Launch, Trust, build};
use crazyagent_plugin_harnesses::spec::harness as known_harness;
use kernel_exec_cap::{ClaudeAccount, Harness, HarnessValues, Proxy};
use kernel_processes::exec::{CLEANUP_UNCONFIRMED, End, Owner, RunId, Size};
use kernel_sandbox::model_proxy::ModelProxy;
use kernel_sandbox::policy::AgentAccess;
use kernel_sandbox::profile::installed::InstalledSandbox;
use kernel_sandbox::shared_folders::SharedAccess;
use kernel_storage::private_files;
use sdk::Refusal;
use sdk::launch::{Asked, Role, Server};

use super::account_home::{self, Credential, Handoff, sign_in_home};
use super::activity;
use super::began::Began;
use super::briefed;
use super::briefed::Given;
use super::bundle;
use super::channel::{self, Channel};
use super::home_caches::{self, Carried, Starting};
use super::kept::{self, Restored};
use super::records::Record;
use super::turn::Turn;
use super::unended::end_left;
use super::writer::boot;
use super::{
    AgentCaps, Driver, Live, Picked, RUNNING_MAX, SEQ, SavedKey, failed, given_up, now_ms,
    rejected, unstarted,
};
use super::{clone_git, codex, codex_folder, reach, relay, sign_in, terminal, typing, usage};
use crate::layout::{Checkout, agent_sandbox_running};
use crate::project_policy::LaunchPaths;
use crate::sdk_exec::{Leaves, run_key};

/// The endpoint a harness with its own sign-in or key and no address of its own reaches.
const CLAUDE_ENDPOINT: &str = "https://api.anthropic.com";

/// The endpoints Codex's model traffic goes to with its own sign-in: ChatGPT and the OpenAI
/// API.
const CODEX_ENDPOINTS: [&str; 2] = ["https://chatgpt.com", "https://api.openai.com"];

/// Why a harness did not start, and what is known of everything its launch started.
struct Unstarted {
    refusal: Refusal,
    end: End,
}

impl Unstarted {
    /// What a code of the run table says.
    fn of(code: &str) -> Self {
        Self {
            refusal: unstarted(code),
            end: match code {
                CLEANUP_UNCONFIRMED => End::Unconfirmed,
                _ => End::Whole,
            },
        }
    }
}

impl From<Refusal> for Unstarted {
    /// A refusal before anything was started.
    fn from(refusal: Refusal) -> Self {
        Self {
            refusal,
            end: End::Whole,
        }
    }
}

/// A harness that has started: its run and everything that lives as long as it.
struct Spawned {
    began: Began,
    relay: Option<relay::Relay>,
    server_relay: Option<relay::ServerRelay>,
    run: RunId,
    driver: Driver,
    credential: Option<Credential>,
    installed: InstalledSandbox,
    proxy: Option<ModelProxy>,
    /// What the harness was given, none without a desk.
    given: Option<Given>,
    /// The harness's way to ask the owner.
    channel: Option<Channel>,
    /// Whose conversation a terminal run keeps, and why it did not get the kept one.
    memory: Option<(kept::Kind, Option<&'static str>)>,
    /// Whether a terminal run continues the kept conversation.
    continued: bool,
    key_files: bundle::KeyFiles,
}

impl AgentCaps {
    /// Starts the harness of an agent in its sandbox and sends it its task. On a terminal the
    /// task is typed once the screen takes it, unless the stored record says the last run had
    /// no terminal or this one continues a conversation.
    pub(super) fn launch(
        &self,
        held: &mut Turn<'_>,
        record: &mut Record,
        picked: &Picked,
        screen: Option<Size>,
    ) -> Result<(), Refusal> {
        if held.closing {
            return Err(failed("agents_host_stopping"));
        }
        let spec = known_harness(&record.harness).map_err(rejected)?;
        self.make_room(held)?;
        if held
            .live
            .values()
            .filter(|live| live.account.is_some())
            .count()
            >= RUNNING_MAX
        {
            return Err(failed("agents_running_full"));
        }
        let (program, first) = held.apart(|| {
            let (program, first) = self.harness_file(spec).map_err(failed)?;
            let program = std::fs::canonicalize(program);
            let program = program.map_err(|_| failed("agents_program_unreadable"))?;
            Ok((program.into_os_string(), first))
        })?;
        let start = std::iter::once(program)
            .chain(first)
            .map(|word| word.into_string())
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| failed("agents_program_path_not_text"))?;
        let paths = self.projects.launch_paths(&record.project)?;
        self.readied(held, record, paths.policy().access)?;
        if let Err(code) = self.place_graph(held, record, paths.hidden_folders()) {
            Self::written_by(held, record, |writer| writer.ended(true))?;
            return Err(failed(code));
        }
        held.owners += 1;
        let owner = Owner(held.owners);
        let key = run_key(std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed));
        let leaves = match self.exec.reserve(&key, owner) {
            Ok(leaves) => leaves,
            Err(code) => {
                Self::written_by(held, record, |writer| writer.ended(true))?;
                return Err(failed(code));
            }
        };
        let role = match held.records.workflow(&record.id) {
            true => Role::Workflow,
            false => Role::Agent,
        };
        let mut carried = Carried::default();
        let places = (&leaves, &mut carried);
        let spawned = held.apart(|| {
            super::openings::hold_a_start();
            self.spawn(record, picked, (start, role), paths, places, screen)
        });
        match spawned {
            Ok(Spawned {
                run,
                driver,
                credential,
                installed,
                proxy,
                began,
                relay,
                server_relay,
                given,
                channel,
                memory,
                continued,
                key_files,
            }) => {
                if let Some((_, Some(lost))) = memory {
                    held.records.note_conversation(&record.id, Some(lost));
                }
                let records = match (record.harness == "codex", screen) {
                    (true, _) => usage::Records::Rollouts(leaves.home.clone()),
                    (false, Some(_)) => usage::Records::Transcripts(leaves.home.clone()),
                    (false, None) => usage::Records::Output,
                };
                let followed = usage::Follower::start(usage::Source {
                    state_root: self.layout.state_root().to_path_buf(),
                    runs: Arc::clone(&self.runs),
                    owner,
                    run,
                    account: picked.id,
                    project: record.project.clone(),
                    agent: record.id.clone(),
                    model: picked.model.clone(),
                    records,
                });
                let usage = match followed {
                    Ok(usage) => Some(usage),
                    Err(code) => {
                        let end = held.apart(|| {
                            let end = self.end_run(owner, run);
                            drop(credential);
                            home_caches::leave(&self.layout, carried, end, &leaves);
                            end
                        });
                        Self::written_by(held, record, |writer| writer.ended(end == End::Whole))?;
                        return Err(given_up(end, code));
                    }
                };
                let note = typing::note_file(self.layout.state_root(), &record.id);
                let _ = fs::remove_file(&note);
                let last_had_one = held
                    .records
                    .get(&record.id)
                    .is_some_and(|last| last.terminal);
                let typed = screen.is_some() && !continued && last_had_one && !record.is_session();
                if typed {
                    typing::Typing {
                        runs: Arc::clone(&self.runs),
                        owner,
                        run,
                        codex: record.harness == "codex",
                        task: record.task.clone(),
                        note,
                        within: self.ready_within,
                    }
                    .begin();
                }
                held.live.insert(
                    record.id.clone(),
                    Live {
                        key_files: Some(key_files),
                        account: Some(picked.id),
                        run,
                        read_to: 0,
                        driver,
                        credential,
                        given,
                        channel,
                        usage,
                        leaves,
                        installed,
                        began: began.carrying(carried),
                        read_at: Instant::now(),
                        _proxy: proxy,
                        _relay: relay,
                        server_relay,
                        memory: memory.map(|(kind, _)| kind),
                    },
                );
                Ok(())
            }
            Err(Unstarted { refusal, end }) => {
                held.apart(|| home_caches::leave(&self.layout, carried, end, &leaves));
                Self::written_by(held, record, |writer| writer.ended(end == End::Whole))?;
                Err(refusal)
            }
        }
    }

    /// Makes an agent's copy ready for a run at a level and saves that such a run can write
    /// it. Before Full access, a copy a confined run could write gets a git folder made anew
    /// or, with none of its own, is looked through, while every agent can be looked at and for at
    /// most `change_within`. Only a call with the turn opens a terminal, so nothing that was told to
    /// have ended writes the copy meanwhile. Inputs: the turn, the record and the level. Output:
    /// done, or the refusal, on which the copy counts as confined still.
    fn readied(
        &self,
        held: &mut Turn<'_>,
        record: &mut Record,
        access: AgentAccess,
    ) -> Result<(), Refusal> {
        if record.writer.confined_before(access) {
            if held.unended.open(&record.project) {
                return Err(failed("agents_copy_terminal_open"));
            }
            let state_root = self.layout.state_root();
            let ask = |project: &str| end_left(state_root, project);
            if let Err((project, programs)) = held.unended.settled(&record.project, ask) {
                let from = activity::Leaver::Terminal;
                activity::note_left(state_root, &project, from, &programs, now_ms());
                return Err(failed("agents_copy_terminal_unended"));
            }
            if record.writer.may_remain(boot()) {
                return Err(failed(match record.writer.restart_tells(boot()) {
                    true => "agents_copy_still_written",
                    false => "agents_copy_end_unknown",
                }));
            }
            let until = Instant::now() + self.git_limits.change_within;
            let copy = clone_git::Copy {
                root: &record.root,
                id: &record.id,
                base: &record.base,
                over: &|| Instant::now() >= until,
            };
            held.apart(|| match record.own_branch {
                true => copy.renewed(&|folder| self.put_away(record, folder)),
                false => copy.judged(),
            })
            .map_err(failed)?;
        }
        Self::written_by(held, record, |writer| writer.begun(access, boot()))
    }

    fn spawn(
        &self,
        record: &Record,
        picked: &Picked,
        (start, role): (Vec<String>, Role),
        paths: LaunchPaths,
        (leaves, carried): (&Leaves, &mut Carried),
        screen: Option<Size>,
    ) -> Result<Spawned, Unstarted> {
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
        let codex = known_harness(&record.harness).map_err(rejected)?.id == "codex";
        let paths = paths.running(self.graph_tool_for(&record.project));
        let access = paths.policy().access;
        let holds = cfg!(target_os = "macos") && access != AgentAccess::Full;
        let trust = match screen {
            Some(_) => {
                codex_folder::terminal_trust(&worktree, &record.root, holds).map_err(failed)?
            }
            None => Trust::Untrusted(vec![text(&worktree)?]),
        };
        let unread = (codex && trust == Trust::Working).then_some(codex_folder::SETTINGS);
        let built = build(&Launch {
            harness: known_harness(&record.harness).map_err(rejected)?,
            start,
            working_dir: text(&worktree)?,
            trust,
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
        let (harness, endpoints) = harness_of(codex, &account, picked.model.as_deref());
        if record.own_branch && access == AgentAccess::Sandboxed {
            return Err(failed("agent_access_lowered").into());
        }
        let choice = paths.policy().network;
        let mut reach = match access {
            AgentAccess::Full => reach::unbounded(),
            AgentAccess::Sandboxed | AgentAccess::OwnBranch => reach::reach(
                choice,
                i64::try_from(leaves.owner.0).unwrap_or(i64::MAX),
                &endpoints,
            )
            .map_err(failed)?,
        };
        let asked = Asked {
            project: &record.project,
            harness: &record.harness,
            role,
        };
        let added = self
            .desk
            .as_deref()
            .map(|desk| desk.bundle(&asked))
            .transpose()?
            .unwrap_or_default();
        let ask_off = added.off.iter().any(|off| {
            off.server == channel::tool::SERVER_NAME && off.tool == channel::tool::ASK_TOOL
        });
        let channel = self
            .desk
            .as_ref()
            .filter(|_| cfg!(target_os = "macos"))
            .map(|desk| {
                let from = activity::who(record);
                Channel::open(
                    Arc::clone(desk),
                    &record.id,
                    &record.project,
                    &from,
                    !ask_off,
                )
            })
            .transpose()
            .map_err(|_| failed("agents_channel_unavailable"))?;
        let asking = channel
            .as_ref()
            .filter(|_| !ask_off)
            .map_or("", |_| channel::tool::ASK_RULE);
        let bounded = (access != AgentAccess::Full).then_some(choice);
        let saved = |server: &Server, kept: &str| self.desk.as_deref()?.server_key(server, kept);
        let ask = channel.as_ref().map(Channel::server);
        let servers = bundle::Servers::of(ask, &added.servers, codex, saved)
            .reached(bounded)
            .switched(&added.off);
        let (servers, server_relay) = servers.guarded(bounded.map(|_| &mut reach));
        let servers = match bounded {
            Some(_) => servers.opening(&mut reach),
            None => servers,
        };
        let mut argv = built.argv;
        let paths = match &channel {
            Some(channel) => paths.reaching(channel.socket()),
            None => paths,
        };
        let unwritten = |error: std::io::Error| {
            failed(match error.kind() {
                std::io::ErrorKind::ArgumentListTooLong => "agents_instructions_too_long",
                _ => "agents_given_unwritten",
            })
        };
        let unapplied = |unapplied| match unapplied {
            bundle::Unapplied::Unnamed => failed("agents_channel_unnamed"),
            bundle::Unapplied::Unwritten => failed("agents_given_unwritten"),
            bundle::Unapplied::TooLong => failed("agents_bundle_too_large"),
            bundle::Unapplied::HooksPath => failed("agents_hooks_home_unusable"),
            bundle::Unapplied::HooksUnsafe => failed("agents_hooks_folder_unsafe"),
            bundle::Unapplied::HookUnplaced => failed("agents_bundle_hook_unplaced"),
            bundle::Unapplied::ProjectSkills => failed("agents_project_skills_unread"),
        };
        let packs = bundle::Packs::place(
            &added.skills,
            &added.hooks,
            codex,
            argv.iter().any(|word| word == "--bare"),
            &leaves.home,
            &self.layout,
        )
        .map_err(unapplied)?;
        let program = argv.first().expect("a launch has a program").clone();
        let opened = paths
            .clone()
            .starting(servers.programs(&added.servers), [&record.root, &worktree])
            .caching(&record.id, picked.id, servers.plugged(&added.servers));
        let installed = agent_sandbox_running(
            &self.layout,
            &record.root,
            &worktree,
            &leaves.home,
            &leaves.folder.join("tmp"),
            reach.network,
            &leaves.profile,
            Some(Path::new(&program)),
            &opened,
            match record.own_branch {
                true => Checkout::Own,
                false => Checkout::Linked,
            },
            unread,
            packs.hook_folder(),
        )
        .map_err(|error| {
            eprintln!("agents_sandbox_refused {error}");
            failed(crate::project_policy::refusal(&error).unwrap_or("agents_sandbox_refused"))
        })?;
        let servers = servers.read_by(&added.servers, |folder| {
            bundle::opens(&installed, [&record.root, &worktree], folder)
        });
        let held_read_only = installed.sandbox().shared_held_read_only();
        let writable = !installed.sandbox().shared_writes().is_empty();
        let cached = installed.sandbox().holds_tool_cache();
        let mut given = self
            .desk
            .as_deref()
            .map(|desk| {
                let mut policy = paths.policy().clone();
                if held_read_only {
                    policy.shared_folders.access = SharedAccess::ReadOnly;
                }
                let given = Given::read(desk, &record.project, &record.root, &policy, asking)?;
                Ok::<_, Refusal>(match held_read_only {
                    true => given.saying(briefed::HELD_READ_ONLY_LINE),
                    false => given,
                })
            })
            .transpose()?;
        if let Some(given) = &mut given {
            given.add(&added.sections, servers.listed(&packs));
            given
                .hand_over(codex, &leaves.home, &mut argv)
                .map_err(unwritten)?;
        }
        let key_files = packs
            .apply(codex, &leaves.home, &mut argv)
            .and_then(|()| servers.apply(codex, &worktree, &leaves.home, &mut argv))
            .map_err(unapplied)?;
        if codex {
            bundle::codex_skills::switch_off(&worktree, &mut argv).map_err(unapplied)?;
        }
        if let Some(given) = &given {
            given
                .keep(self.layout.state_root(), &record.id)
                .map_err(unwritten)?;
        }
        let words = &argv[1..];
        let credential = self.signed_in(record, picked, codex, &leaves.home, leaves.owner)?;
        let memory = screen.map(|_| {
            let kind = kept::Kind::of(codex, &account);
            let state = self.layout.state_root();
            (kind, kept::restore(state, &record.id, kind, &leaves.home))
        });
        let began = Began::under(&paths, &record.root).granted(writable, cached);
        *carried = home_caches::take_in(
            &self.layout,
            &Starting {
                project: &record.root,
                agent: &record.id,
                account: picked.id,
                harness: &record.harness,
                began: &began,
                servers: servers.plugged(&added.servers).collect(),
                in_checkout: worktree == record.root,
                choice: paths.policy().home_caches,
                home: &leaves.home,
            },
        );
        let resume = matches!(memory, Some((_, Restored::Resume)));
        let memory = memory.map(|(kind, restored)| match restored {
            Restored::Lost(code) => (kind, Some(code)),
            Restored::Resume | Restored::Fresh => (kind, None),
        });
        let mut command = match screen {
            Some(_) => {
                let mut command = terminal::shimmed(&program);
                command.args(terminal::interactive(codex, words, resume));
                command
            }
            None => {
                let mut command = Command::new(&program);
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
                .map_err(Unstarted::of)?;
            let driver = Driver::Terminal;
            let proxy = reach.proxy;
            return Ok(Spawned {
                began,
                relay,
                server_relay,
                given,
                channel,
                run,
                driver,
                credential,
                installed,
                proxy,
                memory,
                continued: resume,
                key_files,
            });
        }
        let run =
            kernel_exec_cap::start(&self.runs, leaves.owner, confined).map_err(Unstarted::of)?;
        let hooks = packs.hook_keys();
        match self.drive(codex, leaves.owner, run, text(&worktree)?, record, hooks) {
            Ok(driver) => Ok(Spawned {
                began,
                relay,
                server_relay,
                given,
                channel,
                run,
                driver,
                credential,
                installed,
                proxy: reach.proxy,
                memory,
                continued: resume,
                key_files,
            }),
            Err(code) => {
                let end = self.end_run(leaves.owner, run);
                Err(Unstarted {
                    refusal: given_up(end, code),
                    end,
                })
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
            #[cfg(target_os = "macos")]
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

    /// Gives a started harness its task. Inputs: whether it is Codex, the run and its owner,
    /// the worktree, the agent's record and the keys of its hooks under Codex. Output: the
    /// driver, or the refusal code.
    fn drive(
        &self,
        codex: bool,
        owner: Owner,
        run: RunId,
        worktree: String,
        record: &Record,
        hooks: Vec<String>,
    ) -> Result<Driver, &'static str> {
        if codex {
            let runs = Arc::clone(&self.runs);
            let (state, id) = (self.layout.state_root().to_owned(), record.id.clone());
            let hooked = codex::Hooked {
                keys: hooks,
                tell: Box::new(move |heard| {
                    if briefed::keep_heard(&state, &id, heard).is_err() {
                        eprintln!("agents_hooks_unkept {heard:?}");
                    }
                }),
            };
            return codex::Session::start(runs, owner, run, worktree, record.task.clone(), hooked)
                .map(Driver::Codex);
        }
        self.say(owner, run, &record.task)?;
        Ok(Driver::Claude)
    }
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
    private_files::fresh_in_home(home, &file, relay.token().as_bytes()).map_err(|_| UNWRITTEN)?;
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
