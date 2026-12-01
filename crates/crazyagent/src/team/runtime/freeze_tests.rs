use super::*;
use crate::harnesses::terminal_session::end_left_pane;
use std::net::TcpListener;
use std::os::unix::fs::DirBuilderExt;

/// A sandbox profile that allows everything but signals to processes outside the sandbox,
/// so the pane's warden is armed as under an agent profile.
pub(super) const CONFINED_SIGNALS: &str =
    "(version 1)\n(allow default)\n(deny signal)\n(allow signal (target same-sandbox))\n";

/// How long a row watches a held port for a request from a frozen pane.
const HELD_WATCH: Duration = Duration::from_secs(3);

/// Opens team runtimes whose project's account is an endpoint, so a kept pane with a model
/// proxy is taken over with that endpoint's host. Input: the fixture. Output: the opener.
fn endpoint_runtimes(fixture: &Fixture) -> impl Fn() -> TeamRuntime + '_ {
    let mut access = fixture.access.clone();
    access.connections[0].endpoint = ModelEndpoint::Http {
        url: "https://models.crazyagent.test/v1".into(),
    };
    move || {
        let access = access.clone();
        TeamRuntime::open(
            &fixture.base.join("engine.db"),
            &fixture.base.join("team"),
            BTreeMap::from([("codex", fixture.base.join("codex"))]),
            Box::new(move || Some(access.clone())),
            TeamLimits::default(),
        )
        .unwrap()
    }
}

/// Finds a model proxy port no socket holds now. Output: the port.
fn free_proxy_port() -> u16 {
    let model = ModelHost::new("models.crazyagent.test", 443).unwrap();
    let port = ModelProxy::bind(7, vec![model], None, &[]).unwrap().port();
    assert!(kernel_sandbox::ports::PROXY_PORTS.contains(&port));
    port
}

/// When a stand-in harness kills the warden its pane shim forked beside it, as an agent
/// that ends its own warden would: never, as soon as it starts, or on its first dial after
/// the row writes `kill.warden`. A stand-in that killed it writes `warden.killed` whole,
/// through a rename as its other pid files, so a row never reads it half written.
#[derive(Clone, Copy)]
enum WardenKill {
    Never,
    AtStart,
    OnAsk,
}

/// One proxied pane under the keeper, its warden armed, whose stand-in harness started a
/// process in a session of its own and dials both loopback addresses of its proxy port
/// every 100 ms, counting each dial that connected. The process in its own session runs
/// until the row writes `stop` in the pane's folder.
struct Proxied {
    agent: AgentId,
    folder: PathBuf,
    port: u16,
}

/// Writes `stop` in a stand-in's folder when the row ends, passed or failed, so a process
/// the stand-in started in a session of its own, which can outlive its pane, exits then.
struct StopChild(PathBuf);

impl Drop for StopChild {
    fn drop(&mut self) {
        let _ = std::fs::write(self.0.join("stop"), "");
    }
}

impl Proxied {
    /// Starts the pane for team agent `id` as an earlier engine would have and keeps its
    /// record. Inputs: the fixture, the host, the agent and its proxy port. Output: the pane.
    fn keep(fixture: &Fixture, host: &Arc<dyn Host>, id: i64, port: u16) -> Self {
        Self::keep_killing(fixture, host, id, port, WardenKill::Never)
    }

    /// Starts and keeps the pane as [`Proxied::keep`] does, its stand-in killing its warden
    /// when `kill` says. The stand-in finds the warden, the shim's `perl` child of its shell,
    /// with `pgrep`, since the setuid `/bin/ps` cannot start inside `sandbox-exec`. Inputs:
    /// the fixture, the host, the agent, its proxy port and when the warden is killed.
    /// Output: the pane.
    fn keep_killing(
        fixture: &Fixture,
        host: &Arc<dyn Host>,
        id: i64,
        port: u16,
        kill: WardenKill,
    ) -> Self {
        let folder = fixture.base.join(format!("frozen-{id}"));
        std::fs::create_dir(&folder).unwrap();
        let profile = folder.join("agent.sb");
        std::fs::write(&profile, CONFINED_SIGNALS).unwrap();
        let dir = folder.display();
        let warden = format!(
            "for p in $(/usr/bin/pgrep -P $$ perl); do kill -9 $p \
             && echo $p > '{dir}/warden.killed.new' \
             && mv '{dir}/warden.killed.new' '{dir}/warden.killed'; done"
        );
        let (started, dialing) = match kill {
            WardenKill::Never => (String::new(), String::new()),
            WardenKill::AtStart => (format!("{warden}\n"), String::new()),
            WardenKill::OnAsk => (
                String::new(),
                format!(
                    "[ -e '{dir}/kill.warden' ] && [ ! -e '{dir}/warden.killed' ] && {{ {warden}; }}; "
                ),
            ),
        };
        let script = format!(
            "/usr/bin/perl -MPOSIX -e 'exit 0 if fork; POSIX::setsid(); open(my $out, \">\", \"$ARGV[0]/child.pid.new\") or die; print $out \"$$\\n\"; close($out); rename(\"$ARGV[0]/child.pid.new\", \"$ARGV[0]/child.pid\"); sleep 1 until -e \"$ARGV[0]/stop\"' '{dir}'\n\
             echo $$ > '{dir}/harness.pid.new' && mv '{dir}/harness.pid.new' '{dir}/harness.pid'\n\
             {started}while :; do {dialing}for address in 127.0.0.1 ::1; do /usr/bin/nc -z -G 1 $address {port} 2>/dev/null && echo x >> '{dir}/dialed'; done; sleep 0.1; done\n"
        );
        let state = agent_pane_state(&fixture.base.join("team"), id);
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(state.parent().unwrap())
            .unwrap();
        let argv = kernel_sandbox::profile::command::kept_pane(
            vec![
                kernel_sandbox::profile::command::SANDBOX_EXEC.to_owned(),
                "-f".to_owned(),
                profile.display().to_string(),
                "/bin/sh".to_owned(),
                "-c".to_owned(),
                script,
            ],
            Some(&state),
        )
        .unwrap();
        let file = fixture.base.join(format!("session-{id}.jsonl"));
        std::fs::write(&file, format!("{TURN_OPEN}\n{TURN_DONE}\n")).unwrap();
        let command = InteractiveCommand {
            argv,
            cwd: fixture.base.clone(),
            env: vec![],
            transcript: Transcript::ClaudeSession { file },
        };
        let agent = AgentId::team(id).unwrap();
        let since = SystemTime::now();
        let pane = host
            .spawn(
                &agent,
                &kernel_processes::terminal::PaneCommand::from(&command),
            )
            .unwrap();
        let record = PaneRecord {
            access: Some(AgentAccess::Sandboxed),
            toolchains: Some(Vec::new()),
            proxy: Some(port),
            freeze: Some(true),
            ..PaneRecord::new(&command.transcript, &command.cwd, since, pane.pid, None).unwrap()
        };
        fixture.keep(id, &record);
        let proxied = Self {
            agent,
            folder,
            port,
        };
        proxied.pid("harness.pid");
        proxied.pid("child.pid");
        proxied
    }

    /// Reads a process id the stand-in wrote, waiting for it. Input: the file name. Output:
    /// the id.
    fn pid(&self, name: &str) -> u32 {
        let deadline = Instant::now() + WAIT;
        loop {
            if let Ok(text) = std::fs::read_to_string(self.folder.join(name)) {
                return text.trim().parse().unwrap();
            }
            assert!(Instant::now() < deadline, "the stand-in never wrote {name}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// The stand-in's processes: the harness and the one in a session of its own.
    fn pids(&self) -> [u32; 2] {
        [self.pid("harness.pid"), self.pid("child.pid")]
    }

    /// How many of the stand-in's dials connected so far.
    fn dialed(&self) -> usize {
        std::fs::read_to_string(self.folder.join("dialed")).map_or(0, |text| text.lines().count())
    }

    /// Waits until every process of the stand-in is gone. Input: what the row checks.
    fn gone(&self, what: &str) {
        let deadline = Instant::now() + WAIT;
        for pid in self.pids() {
            while state_of(pid).is_some() {
                assert!(
                    Instant::now() < deadline,
                    "{what}: process {pid} still runs"
                );
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }

    /// Ends the pane and every process its stand-in started. Input: the host.
    fn end(&self, host: &Arc<dyn Host>) {
        let _ = end_left_pane(host.as_ref(), &self.agent, "team");
        self.gone("the pane ended at the row's end");
    }
}

/// The first letter of a process's state as `ps` shows it, `T` for stopped, or none for a
/// process that is gone. Input: the process id. Output: the letter.
fn state_of(pid: u32) -> Option<char> {
    let shown = kernel_processes::spawn_gate::output(
        Command::new("/bin/ps")
            .args(["-o", "stat=", "-p", &pid.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null()),
    )
    .unwrap();
    String::from_utf8(shown.stdout)
        .unwrap()
        .trim()
        .chars()
        .next()
}

/// Holds a loopback address on `port` that answers nothing. Inputs: the address and the
/// port. Output: the listener, not blocking.
fn hold(address: &str, port: u16) -> TcpListener {
    let listener = kernel_processes::spawn_gate::bind_tcp_std((address, port)).unwrap();
    listener.set_nonblocking(true).unwrap();
    listener
}

/// Tells whether a held listener took a connection. Input: the listener. Output: true then.
fn requested(listener: &TcpListener) -> bool {
    kernel_processes::spawn_gate::accept_tcp_std(listener).is_ok()
}

/// DEC-158: a kept pane with a model proxy is stopped once the engine quits, every process
/// of it, a process in a session of its own included, so it sends nothing while its proxy
/// port is free, and the agent shows as frozen.
#[test]
fn a_kept_proxied_pane_is_stopped_after_shutdown_with_its_setsid_child() {
    let fixture = Fixture::new(1);
    let host = fixture.host();
    let open = endpoint_runtimes(&fixture);
    let id = fixture.agent(AgentRole::Master, "codex", AgentStatus::Idle);
    let pane = Proxied::keep(&fixture, &host, id, free_proxy_port());
    let mut team = open().with_terminal(host.clone()).unwrap();
    fixture.until(&mut team, "the proxied pane is taken over", |f| {
        f.agent_status(id) == (AgentStatus::Idle, None)
    });

    assert_eq!(team.shutdown().unwrap(), names(&[id]));
    for pid in pane.pids() {
        assert_eq!(state_of(pid), Some('T'), "process {pid} still runs");
    }
    assert_eq!(
        fixture.agent_status(id),
        (AgentStatus::Stopped, Some(FROZEN_NOTE.into()))
    );
    assert!(fixture.recorded(id));
    pane.end(&host);
    host.close(&[]).unwrap();
}

/// SA freeze_or_end: a kept proxied pane whose agent killed its warden cannot be frozen at
/// quit, and its keeper does not confirm the end, so while the agent's setsid child runs on
/// the agent is stopped with a note that its sandbox could not be confirmed empty.
#[test]
fn a_kept_proxied_pane_whose_agent_killed_its_warden_is_not_recorded_plainly_stopped_at_quit() {
    let fixture = Fixture::new(1);
    let host = fixture.host();
    let open = endpoint_runtimes(&fixture);
    let id = fixture.agent(AgentRole::Master, "codex", AgentStatus::Idle);
    let pane = Proxied::keep_killing(&fixture, &host, id, free_proxy_port(), WardenKill::OnAsk);
    let _stop = StopChild(pane.folder.clone());
    let mut team = open().with_terminal(host.clone()).unwrap();
    fixture.until(&mut team, "the proxied pane is taken over", |f| {
        f.agent_status(id) == (AgentStatus::Idle, None)
    });
    std::fs::write(pane.folder.join("kill.warden"), "").unwrap();
    pane.pid("warden.killed");

    assert!(team.shutdown().unwrap().is_empty());
    let child = state_of(pane.pid("child.pid"));
    assert!(
        child.is_some_and(|state| state != 'T'),
        "the agent's setsid child runs on: {child:?}"
    );
    assert_eq!(
        fixture.agent_status(id),
        (
            AgentStatus::Stopped,
            Some(with_code(
                kernel_sandbox::profile::warden::CLEANUP_UNCERTAIN,
                Some(crate::harnesses::leftovers::UNCERTAIN)
            ))
        )
    );
    host.close(&[]).unwrap();
}

/// SA freeze_or_end: a kept proxied pane an earlier engine left unfrozen, whose agent killed
/// its warden, fails its thaw at the next engine start, and its note says its sandbox could
/// not be confirmed empty while the agent's setsid child runs on.
#[test]
fn a_kept_pane_whose_agent_killed_its_warden_fails_its_thaw_with_its_cleanup_named_uncertain() {
    let fixture = Fixture::new(1);
    let host = fixture.host();
    let open = endpoint_runtimes(&fixture);
    let id = fixture.agent(AgentRole::Master, "codex", AgentStatus::Idle);
    let pane = Proxied::keep_killing(&fixture, &host, id, free_proxy_port(), WardenKill::AtStart);
    let _stop = StopChild(pane.folder.clone());
    pane.pid("warden.killed");

    let mut team = open().with_terminal(host.clone()).unwrap();
    assert!(!host.alive().unwrap().contains(&pane.agent));
    let child = state_of(pane.pid("child.pid"));
    assert!(
        child.is_some_and(|state| state != 'T'),
        "the agent's setsid child runs on: {child:?}"
    );
    assert!(
        fixture.note(&format!(
            "The terminal of team agent {id} was closed: it could not be continued after its freeze. {}.",
            kernel_sandbox::profile::warden::CLEANUP_UNCERTAIN
        )),
        "the note names the cleanup uncertain"
    );
    assert!(team.shutdown().unwrap().is_empty());
    host.close(&[]).unwrap();
}

/// SA vid 10 (a): a kept proxied pane an earlier engine left unfrozen, whose agent killed
/// its warden, is refused by the next engine before its thaw since its proxy port is held,
/// and its note says its sandbox could not be confirmed empty while the setsid child runs on.
#[test]
fn a_pane_refused_before_its_thaw_after_its_warden_was_killed_names_its_cleanup_uncertain() {
    let fixture = Fixture::new(1);
    let host = fixture.host();
    let open = endpoint_runtimes(&fixture);
    let id = fixture.agent(AgentRole::Master, "codex", AgentStatus::Idle);
    let pane = Proxied::keep_killing(&fixture, &host, id, free_proxy_port(), WardenKill::AtStart);
    let _stop = StopChild(pane.folder.clone());
    pane.pid("warden.killed");
    let _held = [hold("127.0.0.1", pane.port), hold("::1", pane.port)];

    let mut team = open().with_terminal(host.clone()).unwrap();
    assert!(!host.alive().unwrap().contains(&pane.agent));
    let child = state_of(pane.pid("child.pid"));
    assert!(
        child.is_some_and(|state| state != 'T'),
        "the agent's setsid child runs on: {child:?}"
    );
    assert!(
        fixture.note(&format!(
            "The terminal of team agent {id} was closed: its model proxy port {} is taken. {}.",
            pane.port,
            kernel_sandbox::profile::warden::CLEANUP_UNCERTAIN
        )),
        "the note names the cleanup uncertain"
    );
    assert!(team.shutdown().unwrap().is_empty());
    host.close(&[]).unwrap();
}

/// SA vid 10 (b): with team agents set to stop when CrazyAgent quits, a proxied pane whose
/// agent killed its warden is stopped at quit with no end its keeper confirmed, so while the
/// agent's setsid child runs on the agent is stopped with a note that its sandbox could not
/// be confirmed empty, never plainly.
#[test]
fn an_agent_stopped_at_quit_after_its_warden_was_killed_is_not_recorded_plainly_stopped() {
    let fixture = Fixture::new(1);
    let host = fixture.host();
    let open = endpoint_runtimes(&fixture);
    let id = fixture.agent(AgentRole::Master, "codex", AgentStatus::Idle);
    let pane = Proxied::keep_killing(&fixture, &host, id, free_proxy_port(), WardenKill::OnAsk);
    let _stop = StopChild(pane.folder.clone());
    crate::quit_settings::save(
        &fixture.connection,
        &crate::quit_settings::QuitSettings {
            on_quit: crate::quit_settings::OnQuit::Stop,
            ..crate::quit_settings::QuitSettings::default()
        },
    )
    .unwrap();
    let mut team = open().with_terminal(host.clone()).unwrap();
    fixture.until(&mut team, "the proxied pane is taken over", |f| {
        f.agent_status(id) == (AgentStatus::Idle, None)
    });
    std::fs::write(pane.folder.join("kill.warden"), "").unwrap();
    pane.pid("warden.killed");

    assert!(team.shutdown().unwrap().is_empty());
    let child = state_of(pane.pid("child.pid"));
    assert!(
        child.is_some_and(|state| state != 'T'),
        "the agent's setsid child runs on: {child:?}"
    );
    assert_eq!(
        fixture.agent_status(id),
        (
            AgentStatus::Stopped,
            Some(with_code(
                kernel_sandbox::profile::warden::CLEANUP_UNCERTAIN,
                Some(crate::harnesses::leftovers::UNCERTAIN)
            ))
        )
    );
    host.close(&[]).unwrap();
}

/// DEC-158: a listener that takes a frozen pane's proxy port while no engine runs gets no
/// request from it, and the next engine, finding the port held, ends the pane without
/// letting it run again.
#[test]
fn a_port_taken_while_the_engine_is_closed_gets_no_request_and_ends_the_frozen_pane() {
    let fixture = Fixture::new(1);
    let host = fixture.host();
    let open = endpoint_runtimes(&fixture);
    let id = fixture.agent(AgentRole::Master, "codex", AgentStatus::Idle);
    let pane = Proxied::keep(&fixture, &host, id, free_proxy_port());
    let mut team = open().with_terminal(host.clone()).unwrap();
    fixture.until(&mut team, "the proxied pane is taken over", |f| {
        f.agent_status(id) == (AgentStatus::Idle, None)
    });
    assert_eq!(team.shutdown().unwrap(), names(&[id]));

    let held = [hold("127.0.0.1", pane.port), hold("::1", pane.port)];
    let until = Instant::now() + HELD_WATCH;
    while Instant::now() < until {
        assert!(
            !held.iter().any(requested),
            "the frozen pane reached the listener on its proxy port"
        );
        std::thread::sleep(Duration::from_millis(50));
    }

    let mut again = open().with_terminal(host.clone()).unwrap();
    assert!(!host.alive().unwrap().contains(&pane.agent));
    assert!(fixture.note(&format!(
        "The terminal of team agent {id} was closed: its model proxy port {} is taken.",
        pane.port
    )));
    pane.gone("the frozen pane whose port is held ended");
    assert!(
        !held.iter().any(requested),
        "the ended pane reached the listener on its proxy port"
    );
    assert!(again.shutdown().unwrap().is_empty());
    host.close(&[]).unwrap();
}

/// DEC-158: a frozen pane runs again only once its proxy holds both loopback addresses:
/// with only ::1 taken the next engine ends it unresumed, and with the port free it runs
/// and reaches its proxy again.
#[test]
fn a_frozen_pane_continues_only_after_both_proxy_addresses_bind() {
    let fixture = Fixture::new(2);
    let host = fixture.host();
    let open = endpoint_runtimes(&fixture);
    let half = fixture.agent(AgentRole::Master, "codex", AgentStatus::Idle);
    let partly = Proxied::keep(&fixture, &host, half, free_proxy_port());
    let whole = fixture.agent(AgentRole::Sub, "codex", AgentStatus::Idle);
    let freed = Proxied::keep(&fixture, &host, whole, free_proxy_port());
    let mut team = open().with_terminal(host.clone()).unwrap();
    fixture.until(&mut team, "both proxied panes are taken over", |f| {
        f.agent_status(half) == (AgentStatus::Idle, None)
            && f.agent_status(whole) == (AgentStatus::Idle, None)
    });
    assert_eq!(team.shutdown().unwrap(), names(&[half, whole]));

    let held = hold("::1", partly.port);
    let before = freed.dialed();
    let mut again = open().with_terminal(host.clone()).unwrap();
    assert!(fixture.note(&format!(
        "The terminal of team agent {half} was closed: its model proxy port {} is taken.",
        partly.port
    )));
    partly.gone("the frozen pane with ::1 held ended");
    assert!(
        !requested(&held),
        "the pane reached ::1 although its proxy did not hold it"
    );

    fixture.until(&mut again, "the pane whose port is free runs again", |f| {
        f.agent_status(whole) == (AgentStatus::Idle, None) && freed.dialed() > before
    });
    for pid in freed.pids() {
        assert_ne!(state_of(pid), Some('T'), "process {pid} is still stopped");
    }
    assert_eq!(again.shutdown().unwrap(), names(&[whole]));
    freed.end(&host);
    host.close(&[]).unwrap();
}

/// DEC-158 Q4: the time a pane spent frozen while no engine ran does not count toward its
/// session time once a later engine takes it over.
#[test]
fn a_frozen_span_does_not_count_toward_the_session_time() {
    let fixture = Fixture::new(1);
    let host = fixture.host();
    let id = fixture.agent(AgentRole::Master, "codex", AgentStatus::Idle);
    let now = u64::try_from(now_ms()).unwrap();
    let record = PaneRecord {
        since_ms: now - 600_000,
        frozen_ms: Some(now - 540_000),
        ..fixture.pane(&host, id)
    };
    fixture.keep(id, &record);
    let mut team = fixture.runtime().with_terminal(host.clone()).unwrap();
    fixture.until(&mut team, "the pane is taken over", |f| {
        f.agent_status(id) == (AgentStatus::Idle, None)
    });
    let ran = team.workers[&id].ran();
    assert!(
        ran >= Duration::from_secs(55) && ran < Duration::from_secs(120),
        "the frozen span counted toward the session: {ran:?}"
    );
    assert_eq!(team.shutdown().unwrap(), names(&[id]));
    host.close(&[]).unwrap();
}

/// One native lead started on its own server and its teammates' server as the lead's
/// worker does, with [`LEAVING_CLAUDE`] as its stand-in, its session left as an engine that
/// quits leaves it, and its pane record naming a model proxy port.
struct NativeLead {
    fixture: Fixture,
    runtime: TeamRuntime,
    host: Arc<dyn Host>,
    id: i64,
    record: PaneRecord,
    left: u32,
    beats: PathBuf,
    worktree: PathBuf,
    _down: LeadServersDown,
}

/// A stand-in Claude Code that, run as a native lead, starts one process in a session of
/// its own, as [`LEAVING_CLAUDE`] does, which opens `beats` in the lead's folder before it
/// names itself and then adds a line to that open file every 50 ms, so a row sees whether
/// it ran at all, whatever happens to the lead's folder.
const BEATING_CLAUDE: &str = r#"#!/bin/sh
/usr/bin/perl -MPOSIX -e 'POSIX::setsid() > 0 or die; open(my $beat, ">>", $ARGV[1]) or die; select((select($beat), $| = 1)[0]); open(my $out, ">", "$ARGV[0].part") or die; print $out "$$\n"; close($out); rename("$ARGV[0].part", $ARGV[0]) or die; while (1) { print $beat "x\n"; select(undef, undef, undef, 0.05) }' "$PWD/left.pid" "$PWD/beats" &
exec /bin/sleep 300
"#;

impl NativeLead {
    /// Starts the lead with [`LEAVING_CLAUDE`]. Output: the lead.
    fn start() -> Self {
        Self::start_with(LEAVING_CLAUDE)
    }

    /// Starts the lead with the stand-in `script`, its worktree recorded and its add settled
    /// as the engine's launch does before the harness starts, so a later engine keeps that
    /// worktree, and waits for its process in a session of its own. Input: the stand-in.
    /// Output: the lead.
    fn start_with(script: &str) -> Self {
        use crate::coord::settings::{HarnessKind, SubagentMode, set_mode};
        let fixture = Fixture::new(1);
        let project = ProjectId::new(PROJECT).unwrap();
        set_mode(
            &fixture.connection,
            &project,
            HarnessKind::ClaudeCode,
            SubagentMode::Native,
        )
        .unwrap();
        std::fs::set_permissions(
            fixture.base.join("engine.db"),
            std::fs::Permissions::from_mode(0o600),
        )
        .unwrap();
        crate::sandbox::policy_store::save(
            &fixture.connection,
            PROJECT,
            &kernel_sandbox::policy::AgentPolicy {
                network: kernel_sandbox::policy::AgentNetwork::None,
                ..kernel_sandbox::policy::AgentPolicy::default()
            },
        )
        .unwrap();
        let host = crate::terminal::tmux_host(&fixture.base, Some(fixture.tmux.clone()));
        let runtime = standin_claude_runtime(&fixture, script)
            .with_terminal(host.clone())
            .unwrap();
        let profile = reference("managed-profile");
        let managed = runtime.custody.as_ref().unwrap().profile_home(&profile);
        std::fs::create_dir_all(&managed).unwrap();
        std::fs::set_permissions(&managed, std::fs::Permissions::from_mode(0o700)).unwrap();
        let account = TeamAccount {
            connection: reference("managed-connection"),
            reach: TeamReach::Managed {
                profile_ref: profile,
                model: None,
            },
        };
        let id = fixture.agent(AgentRole::Sub, "claude-code", AgentStatus::Starting);
        let (root, plan, _) = runtime
            .prepare(
                &fixture.setup,
                id,
                AgentRole::Sub,
                "claude-code",
                true,
                &account,
                false,
                Layout::Linked,
                false,
            )
            .unwrap();
        assert!(plan.native, "the lead starts with native teammates");
        let landing = agent_git_dir(&root, &plan.working_dir, Layout::Linked).unwrap();
        runtime
            .connection
            .execute(
                "INSERT INTO team_worktrees(agent,project,repository,worktree,git_dir) VALUES (?1,?2,?3,?4,?5)",
                params![id, PROJECT, landing[0], landing[1], landing[2]],
            )
            .unwrap();
        spawn_ledger::settle(&runtime.connection, &runtime.root, id, true);
        let lead = AgentId::team(id).unwrap();
        let mates_socket = crate::terminal::tmux::teammates_socket(&fixture.base, &lead).unwrap();
        let down = LeadServersDown {
            host: host.clone(),
            lead: lead.clone(),
            tmux: fixture.tmux.clone(),
            scratch: mates_socket.parent().unwrap().to_path_buf(),
        };
        let home = agent_home(&runtime.state, id);
        let context = runtime
            .context(&project, id, AgentRole::Sub, true, Layout::Linked)
            .unwrap();
        let request = plan
            .request(AccountBinding::Subscription { home }, plan.access)
            .unwrap();
        let session = AgentSession::start_resuming(
            request,
            plan.team_context(context),
            plan.pane.clone(),
            None,
        )
        .unwrap();
        let written = plan.working_dir.join("left.pid");
        let deadline = Instant::now() + WAIT;
        let left = loop {
            if let Some(pid) = std::fs::read_to_string(&written)
                .ok()
                .and_then(|text| text.trim().parse::<u32>().ok())
            {
                break pid;
            }
            assert!(
                Instant::now() < deadline,
                "the stand-in never wrote left.pid"
            );
            std::thread::sleep(Duration::from_millis(50));
        };
        let record = session.pane_record().expect("the lead's pane has a record");
        assert!(
            record.proxy.is_some(),
            "a native lead under None gets a model proxy"
        );
        assert_eq!(record.freeze, Some(true));
        fixture.keep(id, &record);
        session.leave();
        let beating = plan.working_dir.join("beats");
        let beats = fixture.base.join(format!("beats-{id}"));
        if beating.exists() {
            std::fs::hard_link(&beating, &beats).unwrap();
        }
        Self {
            fixture,
            runtime,
            host,
            id,
            record,
            left,
            beats,
            worktree: plan.working_dir.clone(),
            _down: down,
        }
    }

    /// How many beats a [`BEATING_CLAUDE`] lead's process wrote so far, read through the
    /// row's own link to its beats file in the fixture base, outside the lead's folders, so
    /// the count does not depend on the lead's folder.
    fn beats(&self) -> usize {
        std::fs::read_to_string(&self.beats).map_or(0, |text| text.lines().count())
    }

    /// The processes each server keeper of a frozen record keeps: the lead's own server and
    /// its teammates' server, each started as the keeper's child. Input: the frozen record.
    /// Output: their ids.
    fn servers(frozen: &PaneRecord) -> Vec<u32> {
        frozen
            .keepers
            .as_ref()
            .expect("a frozen native lead keeps its server keepers")
            .iter()
            .flat_map(|keeper| {
                let shown = kernel_processes::spawn_gate::output(
                    Command::new("/usr/bin/pgrep")
                        .args(["-P", &keeper.pid.to_string()])
                        .stdin(Stdio::null())
                        .stdout(Stdio::piped())
                        .stderr(Stdio::null()),
                )
                .unwrap();
                String::from_utf8(shown.stdout)
                    .unwrap()
                    .lines()
                    .map(|line| line.trim().parse::<u32>().unwrap())
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    /// Ends both servers through their keepers, frozen or not, and waits for the lead's
    /// process in a session of its own to be gone. Input: the frozen record.
    fn end(&self, frozen: &PaneRecord) {
        for keeper in frozen.keepers.iter().flatten() {
            let pid = rustix::process::Pid::from_raw(i32::try_from(keeper.pid).unwrap()).unwrap();
            let _ = rustix::process::kill_process(pid, rustix::process::Signal::TERM);
        }
        let deadline = Instant::now() + WAIT;
        while state_of(self.left).is_some() {
            assert!(
                Instant::now() < deadline,
                "the lead's process outlived its servers"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

/// DEC-158 Q3: a kept native lead with a model proxy is frozen through the keepers of both
/// its servers, so its own server, its teammates' server and a process it started in a
/// session of its own all stop.
#[test]
fn a_kept_proxied_native_lead_is_stopped_in_both_servers_when_frozen() {
    let lead = NativeLead::start();
    let frozen = lead
        .runtime
        .freeze_kept(&lead.host, lead.id, &lead.record)
        .expect("the native lead froze");
    assert!(frozen.frozen_ms.is_some());
    assert_eq!(frozen.keepers.as_ref().map(Vec::len), Some(2));
    assert_eq!(
        state_of(lead.left),
        Some('T'),
        "the lead's own process runs"
    );
    for pid in NativeLead::servers(&frozen) {
        assert_eq!(state_of(pid), Some('T'), "server process {pid} runs");
    }
    lead.end(&frozen);
}

/// DEC-158 Q3: an engine that starts while a native lead is frozen does not wait on its
/// stopped servers, and leaves no process of the lead stopped: the lead runs again after
/// its proxy binds, or ends.
#[test]
fn an_engine_start_does_not_wait_on_a_frozen_native_lead_and_leaves_it_unfrozen() {
    let lead = NativeLead::start();
    let frozen = lead
        .runtime
        .freeze_kept(&lead.host, lead.id, &lead.record)
        .expect("the native lead froze");
    lead.fixture
        .connection
        .execute(
            "UPDATE team_panes SET record=?2 WHERE agent=?1",
            params![lead.id, frozen.encode().unwrap()],
        )
        .unwrap();
    let (opened, started) = std::sync::mpsc::channel();
    let host = lead.host.clone();
    let next = standin_claude_runtime(&lead.fixture, LEAVING_CLAUDE);
    std::thread::spawn(move || {
        let _ = opened.send(next.with_terminal(host).map(|_| ()).map_err(|e| e.0));
    });
    started
        .recv_timeout(WAIT)
        .expect("the engine start waited on the frozen lead's servers")
        .unwrap();
    assert_ne!(
        state_of(lead.left),
        Some('T'),
        "the lead's own process stayed stopped"
    );
    for pid in NativeLead::servers(&frozen) {
        assert_ne!(
            state_of(pid),
            Some('T'),
            "server process {pid} stayed stopped"
        );
    }
    lead.end(&frozen);
}

/// Moves a native lead onto a Claude Code endpoint account named by an https host, so the
/// next engine can bind its model proxy again and nothing but a takeover check refuses
/// it. Takes the lead. Returns the access the next engine opens with.
fn admissible(lead: &NativeLead) -> ModelAccess {
    let mut access = lead.fixture.access.clone();
    let mut named = access.connections[0].clone();
    named.id = reference("named-claude");
    named.harness = reference("claude");
    named.protocol = reference("anthropic-messages");
    named.endpoint = ModelEndpoint::Http {
        url: "https://models.crazyagent.test/v1".into(),
    };
    access.connections.push(named);
    access.pools[0].members.push(reference("named-claude"));
    lead.fixture
        .connection
        .execute(
            "UPDATE team_agents SET connection='named-claude' WHERE id=?1",
            [lead.id],
        )
        .unwrap();
    access
}

/// DEC-158: a frozen native lead on its signed-in account that every takeover check
/// admits, its native teammates checked against the engine's terminal host, is thawed
/// before the next engine lists its panes and is taken over: its process runs again.
#[test]
fn a_frozen_native_lead_the_next_engine_admits_runs_again() {
    let mut lead = NativeLead::start_with(BEATING_CLAUDE);
    let deadline = Instant::now() + WAIT;
    while lead.beats() == 0 {
        assert!(Instant::now() < deadline, "the lead's process never beat");
        std::thread::sleep(Duration::from_millis(50));
    }
    let frozen = lead
        .runtime
        .freeze_kept(&lead.host, lead.id, &lead.record)
        .expect("the native lead froze");
    lead.fixture
        .connection
        .execute(
            "UPDATE team_panes SET record=?2 WHERE agent=?1",
            params![lead.id, frozen.encode().unwrap()],
        )
        .unwrap();
    let mut setup = lead.fixture.setup.clone();
    setup.team.sub_harnesses = vec![HarnessSlot {
        harness: "claude-code".into(),
        agents: 1,
        tools: false,
    }];
    lead.fixture
        .connection
        .execute(
            "UPDATE project_setups SET body=?2 WHERE project=?1",
            params![PROJECT, serde_json::to_string(&setup).unwrap()],
        )
        .unwrap();
    let managed = ModelConnection {
        id: reference("managed-connection"),
        provider: reference("anthropic"),
        harness: reference("claude-code"),
        protocol: reference("native"),
        account_ref: reference("managed-account"),
        endpoint: ModelEndpoint::Native {},
        model: ModelReference {
            id: "native-default".into(),
            author: reference("anthropic"),
        },
        auth: ModelAuthentication::NativeManaged {
            profile_ref: reference("managed-profile"),
        },
    };
    lead.fixture
        .access
        .accounts
        .push(managed.account_ref.clone());
    lead.fixture.access.pools[0]
        .members
        .push(managed.id.clone());
    lead.fixture.access.connections.push(managed);
    lead.fixture
        .connection
        .execute(
            "UPDATE team_agents SET connection='managed-connection' WHERE id=?1",
            [lead.id],
        )
        .unwrap();
    let before = lead.beats();

    let mut next = standin_claude_runtime(&lead.fixture, BEATING_CLAUDE)
        .with_terminal(lead.host.clone())
        .unwrap();
    assert!(
        next.workers.contains_key(&lead.id),
        "the admitted frozen lead was not taken over: {:#?}",
        lead.fixture.status()
    );
    let deadline = Instant::now() + WAIT;
    while lead.beats() == before {
        assert!(
            Instant::now() < deadline,
            "the taken-over lead never ran again"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = next.shutdown();
    lead.end(&frozen);
}

/// A terminal host that cannot list its panes, as a tmux server that does not answer;
/// every other call goes to the real host.
struct ListFails(Arc<dyn Host>);

impl Host for ListFails {
    fn spawn(
        &self,
        agent: &AgentId,
        command: &kernel_processes::terminal::PaneCommand,
    ) -> Result<kernel_processes::terminal::PaneRef, kernel_processes::terminal::HostError> {
        self.0.spawn(agent, command)
    }

    fn attach(
        &self,
        agent: &AgentId,
    ) -> Result<kernel_processes::terminal::TerminalStream, kernel_processes::terminal::HostError>
    {
        self.0.attach(agent)
    }

    fn input(
        &self,
        agent: &AgentId,
        bytes: &[u8],
    ) -> Result<(), kernel_processes::terminal::HostError> {
        self.0.input(agent, bytes)
    }

    fn resize(
        &self,
        agent: &AgentId,
        cols: u16,
        rows: u16,
    ) -> Result<(), kernel_processes::terminal::HostError> {
        self.0.resize(agent, cols, rows)
    }

    fn kill(&self, agent: &AgentId) -> Result<(), kernel_processes::terminal::HostError> {
        self.0.kill(agent)
    }

    fn alive(&self) -> Result<Vec<AgentId>, kernel_processes::terminal::HostError> {
        Err(kernel_processes::terminal::HostError(
            "terminal_list_failed".into(),
        ))
    }
}

/// A host found for a runtime that started without one but that cannot list its panes is
/// not kept, now that frozen native leads thaw against the host before the listing, so the
/// next live master start looks for a host again.
#[test]
fn a_host_that_cannot_list_its_panes_is_not_kept() {
    let fixture = Fixture::new(1);
    let mut team = fixture.runtime();
    assert!(team.terminal.is_none());
    let failing: Arc<dyn Host> = Arc::new(ListFails(fixture.host()));
    assert!(team.attach_terminal(failing).is_err());
    assert!(
        team.terminal.is_none(),
        "a host that cannot list its panes was kept"
    );
}

/// DEC-158: a frozen native lead that the next engine refuses, here because its team was
/// paused while no engine ran, is ended while still frozen: no process of it runs again,
/// not even for the moment before the refusal, so it never runs with its proxy port free,
/// and its worktree stays, so nothing it left there uncommitted is lost.
#[test]
fn a_frozen_native_lead_the_next_engine_refuses_ends_without_running_again() {
    let mut lead = NativeLead::start_with(BEATING_CLAUDE);
    let deadline = Instant::now() + WAIT;
    while lead.beats() == 0 {
        assert!(Instant::now() < deadline, "the lead's process never beat");
        std::thread::sleep(Duration::from_millis(50));
    }
    let frozen = lead
        .runtime
        .freeze_kept(&lead.host, lead.id, &lead.record)
        .expect("the native lead froze");
    assert_eq!(
        state_of(lead.left),
        Some('T'),
        "the lead's own process runs"
    );
    lead.fixture
        .connection
        .execute(
            "UPDATE team_panes SET record=?2 WHERE agent=?1",
            params![lead.id, frozen.encode().unwrap()],
        )
        .unwrap();
    lead.fixture
        .connection
        .execute(
            "INSERT INTO team_paused_projects(project,since_ms) VALUES (?1,1)",
            [PROJECT],
        )
        .unwrap();
    let access = admissible(&lead);
    assert!(
        matches!(
            lead.runtime.rebind(lead.id, &frozen, &access),
            Ok(Ok(Some(_)))
        ),
        "the lead's proxy cannot bind again, so the pause is not what refuses it"
    );
    lead.fixture.access = access;
    let before = lead.beats();
    assert!(
        before >= 1,
        "the lead's process never beat before its freeze"
    );

    let mut next = standin_claude_runtime(&lead.fixture, BEATING_CLAUDE)
        .with_terminal(lead.host.clone())
        .unwrap();
    assert!(lead.fixture.note(&format!(
        "The terminal of team agent {} was closed: the team is paused.",
        lead.id
    )));
    assert!(
        lead.worktree.join(".git").is_file(),
        "the next engine removed the refused paused lead's worktree"
    );
    let deadline = Instant::now() + WAIT;
    while state_of(lead.left).is_some() {
        assert!(
            Instant::now() < deadline,
            "the refused lead's process still runs"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(
        lead.beats(),
        before,
        "the refused lead ran again after its freeze"
    );
    assert!(next.shutdown().unwrap().is_empty());
    lead.end(&frozen);
}

/// v242 mates(): a native lead an earlier engine left running, whose teammates' server
/// ended while no engine ran, is still ended by the next engine, which holds no keeper for
/// that server and has no record of the lead: its kill finds no teammates' server rather
/// than failing on the ended one, so the next engine starts instead of failing.
#[test]
fn an_unrecorded_native_lead_whose_teammates_server_ended_is_ended_by_a_next_engine() {
    let lead = NativeLead::start_with(BEATING_CLAUDE);
    let deadline = Instant::now() + WAIT;
    while lead.beats() == 0 {
        assert!(Instant::now() < deadline, "the lead's process never beat");
        std::thread::sleep(Duration::from_millis(50));
    }
    let agent = AgentId::team(lead.id).unwrap();
    let mates = crate::terminal::tmux::teammates_socket(&lead.fixture.base, &agent).unwrap();
    assert!(
        kernel_processes::spawn_gate::connect_unix_std(&mates).is_ok(),
        "the lead's teammates' server listens"
    );
    let ended = kernel_processes::spawn_gate::status(
        Command::new(&lead.fixture.tmux)
            .arg("-S")
            .arg(&mates)
            .arg("kill-server")
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    )
    .unwrap();
    assert!(ended.success(), "the teammates' server was not ended");
    let deadline = Instant::now() + WAIT;
    while kernel_processes::spawn_gate::connect_unix_std(&mates).is_ok() {
        assert!(
            Instant::now() < deadline,
            "the ended teammates' server still listens"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(
        std::fs::symlink_metadata(&mates)
            .is_ok_and(|found| std::os::unix::fs::FileTypeExt::is_socket(&found.file_type())),
        "the ended teammates' server's socket file stays"
    );
    lead.fixture
        .connection
        .execute("DELETE FROM team_panes WHERE agent=?1", [lead.id])
        .unwrap();

    let fresh = crate::terminal::tmux_host(&lead.fixture.base, Some(lead.fixture.tmux.clone()));
    let mut next = match standin_claude_runtime(&lead.fixture, BEATING_CLAUDE).with_terminal(fresh)
    {
        Ok(next) => next,
        Err(problem) => panic!(
            "the next engine failed on the lead's ended teammates' server: {}",
            problem.0
        ),
    };
    assert!(lead.fixture.note(&format!(
        "The terminal of team agent {} was closed: the engine has no record of it.",
        lead.id
    )));
    let deadline = Instant::now() + WAIT;
    while state_of(lead.left).is_some() {
        assert!(
            Instant::now() < deadline,
            "the unrecorded lead's process still runs"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(next.shutdown().unwrap().is_empty());
}

/// DEC-158: when the quitting engine cannot store one frozen pane's record, that pane is
/// ended rather than left frozen with nothing to thaw it by, every later proxied pane is
/// still frozen, and the failure is still reported.
#[test]
fn a_frozen_record_that_cannot_be_stored_ends_its_pane_and_later_panes_still_freeze() {
    let fixture = Fixture::new(2);
    let host = fixture.host();
    let open = endpoint_runtimes(&fixture);
    let first = fixture.agent(AgentRole::Master, "codex", AgentStatus::Idle);
    let failing = Proxied::keep(&fixture, &host, first, free_proxy_port());
    let second = fixture.agent(AgentRole::Sub, "codex", AgentStatus::Idle);
    let later = Proxied::keep(&fixture, &host, second, free_proxy_port());
    assert!(first < second, "the failing pane is frozen first");
    let mut team = open().with_terminal(host.clone()).unwrap();
    fixture.until(&mut team, "both proxied panes are taken over", |f| {
        f.agent_status(first) == (AgentStatus::Idle, None)
            && f.agent_status(second) == (AgentStatus::Idle, None)
    });
    fixture
        .connection
        .execute_batch(&format!(
            "CREATE TRIGGER refused_record BEFORE UPDATE ON team_panes WHEN NEW.agent={first} \
             BEGIN SELECT RAISE(ABORT, 'disk I/O error'); END;"
        ))
        .unwrap();

    assert!(
        team.shutdown().is_err(),
        "the failed store was not reported"
    );
    for pid in later.pids() {
        assert_eq!(
            state_of(pid),
            Some('T'),
            "process {pid} of the later pane still runs"
        );
    }
    failing.gone("the pane whose frozen record could not be stored ended");
    later.end(&host);
    host.close(&[]).unwrap();
}

/// DEC-158: a pane whose record no longer fits its bound once it says when the pane froze
/// is ended while the engine quits, not kept frozen with no record to thaw it by.
#[test]
fn a_pane_whose_frozen_record_does_not_fit_is_ended_not_kept() {
    let fixture = Fixture::new(1);
    let host = fixture.host();
    let open = endpoint_runtimes(&fixture);
    let id = fixture.agent(AgentRole::Master, "codex", AgentStatus::Idle);
    let pane = Proxied::keep(&fixture, &host, id, free_proxy_port());
    let mut team = open().with_terminal(host.clone()).unwrap();
    fixture.until(&mut team, "the proxied pane is taken over", |f| {
        f.agent_status(id) == (AgentStatus::Idle, None)
    });
    let kept = team
        .kept_record(id)
        .unwrap()
        .expect("the taken-over pane has a record");
    let padded = |length: usize| PaneRecord {
        key: Some(PathBuf::from(format!("/{}", "k".repeat(length)))),
        ..kept.clone()
    };
    let record = (1..)
        .map(padded)
        .take_while(|record| record.encode().is_some())
        .last()
        .expect("the record fits with a short key");
    let at = u64::try_from(now_ms()).unwrap();
    assert!(
        PaneRecord {
            frozen_ms: Some(at),
            ..record.clone()
        }
        .encode()
        .is_none(),
        "the frozen record still fits"
    );
    fixture
        .connection
        .execute(
            "UPDATE team_panes SET record=?2 WHERE agent=?1",
            params![id, record.encode().unwrap()],
        )
        .unwrap();

    assert!(team.shutdown().unwrap().is_empty());
    pane.gone("the pane whose frozen record does not fit ended");
    assert!(!fixture.recorded(id));
    host.close(&[]).unwrap();
}

/// DEC-158: a quitting engine that cannot store a native lead's frozen record ends the
/// lead through the keepers of both its servers, so no stopped process of it is left with
/// nothing to thaw it by, and the failure is still reported.
#[test]
fn a_native_lead_whose_frozen_record_cannot_be_stored_is_ended() {
    let lead = NativeLead::start();
    lead.fixture
        .connection
        .execute_batch(&format!(
            "CREATE TRIGGER refused_record BEFORE UPDATE ON team_panes WHEN NEW.agent={} \
             BEGIN SELECT RAISE(ABORT, 'disk I/O error'); END;",
            lead.id
        ))
        .unwrap();

    let (left, problem) = lead.runtime.freeze_or_end(lead.id);
    assert_eq!(
        left,
        AtQuit::Ended,
        "the lead whose record could not be stored stayed frozen or its end was not confirmed"
    );
    assert!(problem.is_some(), "the failed store was not reported");
    let deadline = Instant::now() + WAIT;
    while state_of(lead.left).is_some() {
        assert!(
            Instant::now() < deadline,
            "the lead's process outlived the failed store"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// DEC-158: a proxied agent's pane starts under a keeper given the engine's freeze record,
/// and its pane record says so: the engine freezes the launched pane through that keeper
/// and thaws it again, which a keeper started without the record never confirms.
#[test]
fn a_proxied_agent_s_pane_record_says_its_keeper_can_freeze_it() {
    let fixture = Fixture::new(1);
    let (runtime, id, plan, _) = proxied_agent(&fixture);
    std::fs::write(
        fixture.base.join("bin").join("codex"),
        "#!/bin/sh\n[ \"$1\" = app-server ] && exit 0\nexec /bin/sleep 300\n",
    )
    .unwrap();
    let (request, context) = proxied_launch(&fixture, &runtime, id, &plan);
    let host = fixture.host();
    let agent = AgentId::team(id).unwrap();
    let session =
        TerminalSession::start(host.clone(), agent.clone(), request, Some(context)).unwrap();
    let record = session
        .record()
        .cloned()
        .expect("the launched pane has a record");
    assert_eq!(record.freeze, Some(true));
    let frozen = runtime
        .freeze_kept(&host, id, &record)
        .expect("the launched pane's keeper confirmed no freeze through the engine's record");
    assert!(frozen.frozen_ms.is_some());
    assert!(
        hold_keeper(
            record.pid,
            &agent_pane_state(&runtime.state, id),
            Hold::Thaw
        ),
        "the launched pane's keeper confirmed no thaw through the engine's record"
    );
    drop(session);
    let _ = end_left_pane(host.as_ref(), &agent, "team");
    host.close(&[]).unwrap();
}

/// DEC-158 (rv-secreview S4B r2 residual 1): a server keeper whose state `ps` cannot read
/// is not signalled, since its id may by then name another process of the owner's, and
/// the keepers do not count as ended, so the lead's proxy stays bound.
#[test]
fn a_keeper_whose_state_cannot_be_read_is_not_signalled() {
    let mut child = kernel_processes::spawn_gate::spawn(
        Command::new("/bin/sleep").arg("30").stdin(Stdio::null()),
    )
    .unwrap();
    let pin = KeeperPin {
        pid: child.id(),
        started: keeper_started(child.id()).expect("the stand-in keeper's start reads"),
        mates: false,
    };
    assert_eq!(keeper_seen(&pin), Some(true), "the stand-in keeper runs");
    assert!(
        !end_seen_keepers(std::slice::from_ref(&pin), |_| None),
        "keepers whose state could not be read counted as ended"
    );
    assert_eq!(
        child.try_wait().unwrap(),
        None,
        "a keeper whose state could not be read was signalled"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

/// DEC-158 (S4B psfail r1 F1, both tracks): a server keeper whose first `ps` read fails is
/// signalled once a later read in the wait sees it running as its pin names, so a passing
/// `ps` failure still ends the lead and frees its proxy.
#[test]
fn a_keeper_whose_first_read_fails_is_signalled_once_it_reads_running() {
    use std::os::unix::process::ExitStatusExt;
    let mut child = kernel_processes::spawn_gate::spawn(
        Command::new("/bin/sleep").arg("30").stdin(Stdio::null()),
    )
    .unwrap();
    let pin = KeeperPin {
        pid: child.id(),
        started: keeper_started(child.id()).expect("the stand-in keeper's start reads"),
        mates: false,
    };
    let reads = std::cell::Cell::new(0_u32);
    let ended = end_seen_keepers(std::slice::from_ref(&pin), |pin| {
        reads.set(reads.get() + 1);
        if reads.get() == 1 {
            None
        } else {
            keeper_seen(pin)
        }
    });
    assert!(reads.get() > 1, "the keeper was read only once");
    assert!(
        ended,
        "a keeper read running after one failed read was not ended"
    );
    assert_eq!(
        child.wait().unwrap().signal(),
        Some(15),
        "the keeper read running after one failed read was not sent TERM"
    );
}
