use super::*;
use crate::gateway::bundled_grants;
use crate::layout::HostLayout;
use crate::sdk_install::{Ran, Recipe};
use crate::switches::HostSwitches;
use crate::tick::{Tick, prune_job};
use sdk::generated::programs;
use sdk::generated::setup::Serve as _;
use std::cell::RefCell;

thread_local! {
    static RAN: RefCell<Vec<Recipe>> = const { RefCell::new(Vec::new()) };
}

const INSTALLS: InstallCaps = InstallCaps::with(record);

/// A program search that finds nothing and pins one Node.
struct Pins;

impl programs::Provide for Pins {
    fn elsewhere(&self, _: &'static str, _: String) -> Result<Option<String>, Refusal> {
        Ok(None)
    }

    fn refused(&self, _: &'static str, _: String) -> Result<Option<String>, Refusal> {
        Ok(None)
    }

    fn find(&self, _: &'static str, _: String) -> Result<Vec<programs::Program>, Refusal> {
        Ok(Vec::new())
    }

    fn pin(&self, _: &'static str, program: String) -> Result<Option<programs::Pin>, Refusal> {
        Ok((program == "node").then(|| programs::Pin {
            version: "26.13.1".to_owned(),
            target: "aarch64-apple-darwin".to_owned(),
            sha256: "a".repeat(64),
        }))
    }
}

fn record(recipe: &Recipe) -> Result<Ran, &'static str> {
    RAN.with_borrow_mut(|ran| ran.push(recipe.clone()));
    Ok(Ran {
        code: 0,
        output: b"added 1 package".to_vec(),
        env: Vec::new(),
    })
}

struct Rig {
    root: tempfile::TempDir,
    writer: Mutex<Connection>,
    switches: HostSwitches,
    serving: Arc<Serving>,
}

impl Rig {
    fn new() -> Rig {
        let root = tempfile::tempdir().expect("a temp folder");
        let db = store::open(root.path()).expect("the store");
        let switches = HostSwitches::load(&db);
        RAN.with_borrow_mut(Vec::clear);
        Rig {
            root,
            writer: Mutex::new(db),
            switches,
            serving: Arc::new(Serving::new()),
        }
    }

    fn drain(&self) -> Drain<'_> {
        Drain {
            writer: &self.writer,
            state_root: self.root.path(),
            grants: bundled_grants(),
            switches: &self.switches,
            serving: &self.serving,
            process: &INSTALLS,
            programs: &Pins,
        }
    }

    fn queue(&self, ids: &[&str]) {
        let ids = ids.iter().map(|id| (*id).to_owned()).collect();
        write(&self.drain(), 1, &installer::INSTALL_MANY, |host| {
            crazyagent_plugin_installers::INSTALLER.install_many(host, HOST_CALLER, ids)
        })
        .expect("queued");
    }

    fn update(&self, id: &str) {
        let id = id.to_owned();
        write(&self.drain(), 1, &installer::UPDATE, |host| {
            crazyagent_plugin_installers::INSTALLER.update(host, HOST_CALLER, id)
        })
        .expect("queued");
    }

    fn one(&self) -> Option<Ended> {
        drain_once(&self.drain(), || 42).expect("the drain")
    }

    fn events(&self, kind: &str) -> i64 {
        self.writer
            .lock()
            .expect("the writer")
            .query_row(
                "SELECT COUNT(*) FROM state_log WHERE kind = ?1",
                [kind],
                |row| row.get(0),
            )
            .expect("the log")
    }
}

fn npm(package: &str, verb: kernel_processes::install::Verb) -> Recipe {
    Recipe::NpmGlobal {
        package: package.to_owned(),
        version: String::new(),
        verb,
        flags: vec!["--ignore-scripts".to_owned()],
    }
}

/// RN9 and RN12: through the gateway and the bundled grant table each drain runs one pair in
/// order, the mapped recipe carries `--ignore-scripts`, and the result is kept and emitted.
#[test]
fn a_drain_runs_one_queued_install_in_order_with_scripts_off() {
    use kernel_processes::install::Verb;
    let rig = Rig::new();
    rig.queue(&["codex", "claude-code"]);
    let first = rig.one().expect("one ran");
    assert_eq!(
        (first.id.as_str(), first.ok, first.ended_ms),
        ("codex", true, 42)
    );
    assert_eq!(RAN.with_borrow(Vec::len), 1);
    rig.update("codex");
    assert_eq!(rig.one().expect("one ran").id, "claude-code");
    assert_eq!(rig.one().expect("one ran").id, "codex");
    assert_eq!(rig.one(), None);
    let ran = RAN.with_borrow(Clone::clone);
    assert_eq!(
        ran,
        [
            npm("@openai/codex", Verb::Install),
            npm("@anthropic-ai/claude-code", Verb::Install),
            npm("@openai/codex", Verb::Update),
        ]
    );
    assert_eq!(rig.events("plugin.installers.HarnessQueued"), 3);
    assert_eq!(rig.events("plugin.installers.HarnessInstallEnded"), 2);
    assert_eq!(rig.events("plugin.installers.HarnessUpdateEnded"), 1);
}

/// A queued tool goes through the same drain: the plugin builds the archive recipe from
/// the host's pin.
#[test]
fn a_drain_installs_a_queued_tool_from_the_hosts_pin() {
    let rig = Rig::new();
    write(&rig.drain(), 1, &sdk::generated::setup::RUN, |host| {
        crazyagent_plugin_installers::SETUP.run(host, HOST_CALLER, "node".to_owned())
    })
    .expect("queued");
    let ended = rig.one().expect("one ran");
    assert_eq!((ended.id.as_str(), ended.ok), ("node", true));
    assert_eq!(
        RAN.with_borrow(Clone::clone),
        [Recipe::NodeArchive {
            version: "26.13.1".to_owned(),
            target: "aarch64-apple-darwin".to_owned(),
            sha256: "a".repeat(64),
        }]
    );
    assert_eq!(rig.events("plugin.installers.SetupQueued"), 1);
}

/// A drain on an empty queue starts nothing, and a stopping host writes nothing.
#[test]
fn an_empty_queue_or_a_stopping_host_starts_nothing() {
    let rig = Rig::new();
    assert_eq!(rig.one(), None);
    rig.queue(&["codex"]);
    rig.serving.stop();
    assert!(drain_once(&rig.drain(), || 42).is_err());
    assert_eq!(RAN.with_borrow(Vec::len), 0);
}

/// RN13: the installer table names the harness catalog's ids, and each package is the one
/// the pinned recipe installs on every target that pins Node.
#[test]
fn the_installer_table_matches_the_harness_catalog_and_the_pins() {
    let catalog: Vec<&str> = crazyagent_plugin_harnesses::spec::catalog()
        .iter()
        .map(|harness| harness.id)
        .collect();
    let table = crazyagent_plugin_installers::TARGETS;
    assert_eq!(table.map(|target| target.id).to_vec(), catalog);
    let mut pinned = 0;
    for target in kernel_processes::install::TARGETS {
        for entry in table {
            let cli = match entry.id {
                "claude-code" => installers::Installer::ClaudeCode,
                _ => installers::Installer::Codex,
            };
            let Ok(Recipe::NpmGlobal { package, .. }) =
                installers::recipe(cli, kernel_processes::install::Verb::Install, target)
            else {
                continue;
            };
            assert_eq!(package, entry.package, "{target}");
            pinned += 1;
        }
    }
    assert!(pinned >= 4, "{pinned}");
}

/// The tick job over an empty queue runs beside the prune and reports no failure.
#[test]
fn the_drain_job_on_an_empty_queue_reports_nothing() {
    let rig = Rig::new();
    let base = kernel_sandbox::paths::canonical(rig.root.path()).expect("the temp folder");
    let layout = HostLayout::from_env(&move |name: &str| match name {
        "HOME" | "LOCALAPPDATA" => Some(base.clone().into_os_string()),
        _ => None,
    })
    .expect("a layout");
    let writer = Arc::new(Mutex::new(store::open(rig.root.path()).expect("a writer")));
    let drain = job(
        writer,
        rig.root.path().to_path_buf(),
        bundled_grants(),
        HostSwitches::load(&rig.writer.lock().expect("the writer")),
        Arc::clone(&rig.serving),
        HostPrograms::new(layout),
        Arc::default(),
    );
    let tick = Tick::new(prune_job(
        store::open(rig.root.path()).expect("a prune writer"),
    ))
    .with(drain);
    assert_eq!(tick.names(), ["prune", "installer_drain"]);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("a runtime");
    let mut failed = Vec::new();
    runtime.block_on(tick.once(|name, code| failed.push(format!("{name} {code}"))));
    assert_eq!(failed, Vec::<String>::new());
}
