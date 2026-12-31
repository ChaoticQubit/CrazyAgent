use std::sync::Mutex;

use bus_gateway::{AllOn, Confirms, Gateway, Grants};
use kernel_plugin_host::generated::permissions::PERMISSIONS;
use sdk::generated::agent_desk;
use sdk::generated::agents::{
    self, Accepted, Activity, ActivityList, Agent, AgentCounts, AgentList, AgentOutput, BranchList,
    ChangeList, CleanupMode, CleanupSettings, Diff, DiffFile, DiffLarge, DiffLink, DiffStatus,
    GivenText, Graph, GraphState, Landing, LandingMode, LeftoverList,
};
use sdk::{Refusal, Tier};
use sdk_host::Bound;
use sdk_host::generated::Providers;

use crate::gateway::HostRefusals;
use crate::generated_served::served::served;

const SCREEN: &str = "agents-ui";
const DESK: &str = "agents";

#[derive(Default)]
struct Seen(Mutex<Vec<String>>);

impl Seen {
    fn note(&self, call: String) {
        self.0.lock().expect("the list locks").push(call);
    }

    fn taken(&self) -> Vec<String> {
        std::mem::take(&mut self.0.lock().expect("the list locks"))
    }

    fn agent(&self, call: String) -> Result<Agent, Refusal> {
        self.note(call);
        Err(absent())
    }

    fn unit(&self, call: String) -> Result<(), Refusal> {
        self.note(call);
        Ok(())
    }

    fn list_of(&self, call: String) -> Result<AgentList, Refusal> {
        self.note(call);
        Ok(AgentList {
            items: Vec::new(),
            more: false,
        })
    }

    fn commit(&self, call: String) -> Result<Accepted, Refusal> {
        self.note(call);
        Ok(Accepted {
            commit: "c1".to_owned(),
        })
    }
}

fn absent() -> Refusal {
    Refusal::Failed {
        code: "seen".to_owned(),
    }
}

impl agents::Provide for Seen {
    fn open(
        &self,
        _: &'static str,
        project: String,
        harness: String,
        task: String,
    ) -> Result<Agent, Refusal> {
        self.agent(format!("open {project} {harness} {task}"))
    }

    fn counts(&self, _: &'static str) -> Result<AgentCounts, Refusal> {
        self.note("counts".to_owned());
        Ok(AgentCounts {
            items: Vec::new(),
            places: Vec::new(),
            more: false,
        })
    }

    fn repository(
        &self,
        _: &'static str,
        p: String,
    ) -> Result<sdk::generated::agents::Repository, Refusal> {
        self.note(format!("repository {p}"));
        Err(absent())
    }
    fn create_repository(
        &self,
        _: &'static str,
        p: String,
        commit: Vec<String>,
        left_out: Vec<String>,
        digest: String,
    ) -> Result<Accepted, Refusal> {
        self.commit(format!(
            "create_repository {p} {} {} {digest}",
            commit.len(),
            left_out.len()
        ))
    }
    fn start(&self, _: &'static str, p: String, h: String, t: String) -> Result<Agent, Refusal> {
        self.agent(format!("start {p} {h} {t}"))
    }
    fn list(&self, _: &'static str, p: String, after: u32) -> Result<AgentList, Refusal> {
        self.list_of(format!("list {p} {after}"))
    }
    fn given(&self, _: &'static str, id: String) -> Result<GivenText, Refusal> {
        self.note(format!("given {id}"));
        Err(absent())
    }
    fn output(&self, _: &'static str, id: String, from: u64) -> Result<AgentOutput, Refusal> {
        self.note(format!("output {id} {from}"));
        Err(absent())
    }
    fn send(&self, _: &'static str, id: String, text: String) -> Result<(), Refusal> {
        self.unit(format!("send {id} {text}"))
    }
    fn stop(&self, _: &'static str, id: String) -> Result<(), Refusal> {
        self.unit(format!("stop {id}"))
    }
    fn interrupt(&self, _: &'static str, id: String) -> Result<(), Refusal> {
        self.unit(format!("interrupt {id}"))
    }
    fn restart(&self, _: &'static str, id: String) -> Result<(), Refusal> {
        self.unit(format!("restart {id}"))
    }
    fn changes(&self, _: &'static str, id: String, after: u32) -> Result<ChangeList, Refusal> {
        self.note(format!("changes {id} {after}"));
        Err(absent())
    }
    fn diff(&self, _: &'static str, id: String, after: u32) -> Result<Diff, Refusal> {
        self.note(format!("diff {id} {after}"));
        Ok(Diff {
            files: vec![DiffFile {
                old_path: Some("p".repeat(4096)),
                new_path: Some("p".repeat(4096)),
                status: DiffStatus::Modified,
                old_mode: Some(0o100644),
                new_mode: Some(0o100755),
                similarity: Some(100),
                binary: false,
                hunks: u32::MAX,
                leads_to: Some("t".repeat(4096)),
            }],
            total: u32::MAX,
            cut: false,
            tree: "a".repeat(64),
            pages: u32::MAX,
            continued: true,
            lines: vec![b'x'; landing::diff::PAGE_BUDGET + 4 * landing::diff::PAGE_LINES_MAX * 2],
            large: Some(DiffLarge {
                branch: "b".repeat(255),
                links: u32::MAX,
                first_links: vec![DiffLink {
                    path: "p".repeat(4096),
                    leads_to: None,
                }],
                programs: u32::MAX,
                first_programs: vec!["p".repeat(4096)],
                submodules: u32::MAX,
                first_submodules: vec!["p".repeat(4096)],
            }),
        })
    }
    fn accept(
        &self,
        _: &'static str,
        id: String,
        tree: String,
        message: String,
    ) -> Result<Accepted, Refusal> {
        self.commit(format!("accept {id} {tree} {message}"))
    }
    fn accept_unshown(
        &self,
        _: &'static str,
        id: String,
        tree: String,
        message: String,
    ) -> Result<agents::Accepted, Refusal> {
        self.note(format!("accept_unshown {id} {tree} {message}"));
        Ok(agents::Accepted { commit: "c".into() })
    }
    fn discard(&self, _: &'static str, id: String, tree: String) -> Result<(), Refusal> {
        self.unit(format!(
            "discard {id} {}",
            tree.get(..4).unwrap_or_default()
        ))
    }
    fn unkept(&self, _: &'static str, id: String) -> Result<agents::Unkept, Refusal> {
        self.note(format!("unkept {id}"));
        let files = vec!["logs/ (no permission to open or move it)".to_owned()];
        Ok(agents::Unkept { files })
    }
    fn discard_without(
        &self,
        _: &'static str,
        id: String,
        tree: String,
        files: Vec<String>,
    ) -> Result<(), Refusal> {
        let files = files.join(", ");
        let tree = tree.get(..4).unwrap_or_default();
        self.unit(format!("discard_without {id} {tree} {files}"))
    }
    fn restore(&self, _: &'static str, id: String) -> Result<(), Refusal> {
        self.unit(format!("restore {id}"))
    }
    fn undo(&self, _: &'static str, id: String) -> Result<(), Refusal> {
        self.unit(format!("undo {id}"))
    }
    fn update(&self, _: &'static str, id: String) -> Result<(), Refusal> {
        self.unit(format!("update {id}"))
    }
    fn branches(&self, _: &'static str, p: String) -> Result<BranchList, Refusal> {
        self.note(format!("branches {p}"));
        Ok(BranchList { items: Vec::new() })
    }
    fn commit_owner_files(
        &self,
        _: &'static str,
        p: String,
        message: String,
    ) -> Result<Accepted, Refusal> {
        self.commit(format!("commit_owner_files {p} {message}"))
    }
    fn finished(&self, _: &'static str, p: String, after: u32) -> Result<AgentList, Refusal> {
        self.list_of(format!("finished {p} {after}"))
    }
    fn activity(&self, _: &'static str, p: String, after: u32) -> Result<ActivityList, Refusal> {
        self.note(format!("activity {p} {after}"));
        let items = vec![Activity {
            at_ms: 1,
            agent: "ag-1".into(),
            kind: "started".into(),
            goal: "g".into(),
            text: "t".into(),
        }];
        Ok(ActivityList { items, more: true })
    }
    fn remove(&self, _: &'static str, id: String) -> Result<(), Refusal> {
        self.unit(format!("remove {id}"))
    }
    fn landing(&self, _: &'static str, p: String) -> Result<Landing, Refusal> {
        self.note(format!("landing {p}"));
        Ok(Landing {
            branch: Some("stage".to_owned()),
            mode: LandingMode::Merge,
        })
    }
    fn save_landing(&self, _: &'static str, p: String, l: Landing) -> Result<(), Refusal> {
        self.unit(format!("save_landing {p} {:?} {:?}", l.branch, l.mode))
    }
    fn graph(&self, _: &'static str, p: String) -> Result<Graph, Refusal> {
        self.note(format!("graph {p}"));
        Ok(Graph {
            state: GraphState::Failed,
            built_ms: Some(5),
            commit: Some("abc".to_owned()),
            reason: Some("graph_build_failed".to_owned()),
        })
    }
    fn save_graph(&self, _: &'static str, p: String, on: bool) -> Result<(), Refusal> {
        self.unit(format!("save_graph {p} {on}"))
    }
    fn cleanup(&self, _: &'static str) -> Result<CleanupSettings, Refusal> {
        self.note("cleanup".to_owned());
        Ok(CleanupSettings {
            mode: CleanupMode::Manual,
            days: 3,
        })
    }
    fn save_cleanup(&self, _: &'static str, s: CleanupSettings) -> Result<(), Refusal> {
        self.unit(format!("save_cleanup {:?} {}", s.mode, s.days))
    }
    fn leftovers(&self, _: &'static str, p: String, after: u32) -> Result<LeftoverList, Refusal> {
        self.note(format!("leftovers {p} {after}"));
        Ok(LeftoverList {
            items: Vec::new(),
            more: false,
        })
    }
    fn remove_leftover(&self, _: &'static str, p: String, name: String) -> Result<(), Refusal> {
        self.unit(format!("remove_leftover {p} {name}"))
    }
    fn sign_in(
        &self,
        _: &'static str,
        _: String,
        _: u64,
        _: bool,
    ) -> Result<sdk::generated::agents::SignIn, Refusal> {
        Err(absent())
    }
    fn sign_in_status(
        &self,
        _: &'static str,
        _: String,
        _: u64,
    ) -> Result<sdk::generated::agents::SignIn, Refusal> {
        Err(absent())
    }
    fn sign_in_code(&self, _: &'static str, _: String, _: u64, _: String) -> Result<(), Refusal> {
        Err(absent())
    }
    fn sign_in_cancel(&self, _: &'static str, _: String, _: u64) -> Result<(), Refusal> {
        Err(absent())
    }
    fn sign_out(&self, _: &'static str, _: String, _: u64) -> Result<(), Refusal> {
        Err(absent())
    }
}

fn grants() -> Grants {
    Grants::new_serving(
        &[
            (
                SCREEN,
                Tier::T3,
                &["agent_desk.confirm", "agent_desk.read", "agent_desk.write"],
            ),
            (DESK, Tier::T2, &["agents.manage", "agents.read"]),
        ],
        &[("agent_desk", DESK)],
        &PERMISSIONS,
    )
    .expect("the desk grants build")
}

/// Runs one screen call through the served desk, confirming `confirmed` first when given.
fn call(seen: &Seen, confirmed: Option<&str>, run: impl FnOnce(&dyn sdk::Host)) {
    let grants = grants();
    let refusals = HostRefusals::new();
    let mut gateway = Gateway::new(&grants, &refusals, &AllOn);
    if let Some(capability) = confirmed {
        let mut confirms = Confirms::new();
        confirms
            .mint(b"t", b"s", capability, b"i", 0)
            .expect("the owner confirms it");
        gateway = gateway.confirming(
            confirms
                .spend(b"t", b"s", capability, b"i", 1)
                .expect("the token is spent"),
        );
    }
    let providers = Providers {
        agents: seen,
        ..Providers::NONE
    };
    let served = served();
    run(&Bound::serving(gateway.bind(SCREEN), &providers, &served));
}

fn text(value: &str) -> String {
    value.to_owned()
}

#[test]
fn every_served_verb_reaches_the_kernel_verb_of_its_own_name() {
    let seen = Seen::default();
    call(&seen, None, |h| {
        let id = || text("ag-1");
        let p = || text("p1");
        let _ = agent_desk::start(h, p(), text("claude-code"), text("do"));
        let _ = agent_desk::open(h, p(), text("claude-code"), text("say"));
        assert!(agent_desk::counts(h).expect("reads").items.is_empty());
        let _ = agent_desk::list(h, p(), 1);
        let _ = agent_desk::output(h, id(), 4);
        let _ = agent_desk::send(h, id(), text("go"));
        let _ = agent_desk::stop(h, id());
        let _ = agent_desk::interrupt(h, id());
        let _ = agent_desk::restart(h, id());
        let _ = agent_desk::changes(h, id(), 2);
        assert!(
            agent_desk::diff(h, id(), 3).is_ok(),
            "a full page passes the bus"
        );
        let _ = agent_desk::accept(h, id(), "a".repeat(40), "wip".into());
        let _ = agent_desk::restore(h, id());
        let _ = agent_desk::undo(h, id());
        let _ = agent_desk::update(h, id());
        let _ = agent_desk::branches(h, p());
        let _ = agent_desk::finished(h, p(), 2);
        let done = agent_desk::activity(h, p(), 3).expect("reads");
        assert_eq!((done.items[0].kind.as_str(), done.more), ("started", true));
        let _ = agent_desk::landing(h, p()).expect("reads");
        let graph = agent_desk::graph(h, p()).expect("reads");
        assert_eq!(graph.state, agent_desk::GraphState::Failed);
        assert_eq!((graph.built_ms, graph.commit), (Some(5), Some(text("abc"))));
        assert_eq!(graph.reason, Some(text("graph_build_failed")));
        let _ = agent_desk::save_graph(h, p(), false);
        let saved = agent_desk::cleanup(h).expect("reads");
        assert_eq!(saved.days, 3);
        let _ = agent_desk::save_cleanup(h, saved);
        let _ = agent_desk::leftovers(h, p(), 5);
        let _ = agent_desk::repository(h, p());
    });
    assert_eq!(
        seen.taken(),
        [
            "start p1 claude-code do",
            "open p1 claude-code say",
            "counts",
            "list p1 1",
            "output ag-1 4",
            "send ag-1 go",
            "stop ag-1",
            "interrupt ag-1",
            "restart ag-1",
            "changes ag-1 2",
            "diff ag-1 3",
            "accept ag-1 aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa wip",
            "restore ag-1",
            "undo ag-1",
            "update ag-1",
            "branches p1",
            "finished p1 2",
            "activity p1 3",
            "landing p1",
            "graph p1",
            "save_graph p1 false",
            "cleanup",
            "save_cleanup Manual 3",
            "leftovers p1 5",
            "repository p1",
        ]
    );
}

fn destroying(name: &str, h: &dyn sdk::Host) -> Result<(), Refusal> {
    match name {
        "agent_desk.discard" => agent_desk::discard(h, text("ag-1"), text(&"a".repeat(40))),
        "agent_desk.discard_without" => {
            let files = vec![text("logs/ (the disk is full)")];
            agent_desk::discard_without(h, text("ag-1"), text(&"a".repeat(40)), files)
        }
        "agent_desk.accept_unshown" => {
            agent_desk::accept_unshown(h, text("ag-1"), text(&"a".repeat(40)), text("wip"))
                .map(drop)
        }
        "agent_desk.remove" => agent_desk::remove(h, text("ag-1")),
        "agent_desk.remove_leftover" => agent_desk::remove_leftover(h, text("p1"), text("ag-2")),
        "agent_desk.create_repository" => {
            agent_desk::create_repository(h, text("p1"), vec![text("a")], vec![], text("d"))
                .map(drop)
        }
        "agent_desk.commit_owner_files" => {
            agent_desk::commit_owner_files(h, text("p1"), text("wip")).map(drop)
        }
        "agent_desk.save_landing" => {
            let squash = agent_desk::Landing {
                branch: None,
                mode: agent_desk::LandingMode::Squash,
            };
            agent_desk::save_landing(h, text("p1"), squash)
        }
        other => panic!("not a destroying verb: {other}"),
    }
}

#[test]
fn a_destroying_verb_reaches_the_kernel_only_with_the_owners_confirmation() {
    let seen = Seen::default();
    let rows = [
        ("agent_desk.discard", "discard ag-1 aaaa"),
        (
            "agent_desk.discard_without",
            "discard_without ag-1 aaaa logs/ (the disk is full)",
        ),
        ("agent_desk.remove", "remove ag-1"),
        (
            "agent_desk.accept_unshown",
            "accept_unshown ag-1 aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa wip",
        ),
        ("agent_desk.remove_leftover", "remove_leftover p1 ag-2"),
        ("agent_desk.create_repository", "create_repository p1 1 0 d"),
        ("agent_desk.commit_owner_files", "commit_owner_files p1 wip"),
        ("agent_desk.save_landing", "save_landing p1 None Squash"),
    ];
    for (name, reached) in rows {
        call(&seen, None, |h| {
            let refused = destroying(name, h).expect_err("the owner did not confirm");
            assert_eq!(
                refused,
                Refusal::Failed {
                    code: text("capability_needs_owner")
                },
                "{name}"
            );
        });
        assert!(seen.taken().is_empty(), "{name}");
        call(&seen, Some(name), |h| {
            destroying(name, h).expect("the confirmed call passes")
        });
        assert_eq!(seen.taken(), [reached]);
    }
}

#[test]
fn a_discard_of_changes_that_were_not_shown_reaches_the_kernel_without_a_tree() {
    let seen = Seen::default();
    call(&seen, Some("agent_desk.discard"), |h| {
        agent_desk::discard(h, text("ag-1"), String::new()).expect("passes");
    });
    call(&seen, Some("agent_desk.discard_without"), |h| {
        let files = vec![text("a.bin")];
        agent_desk::discard_without(h, text("ag-1"), String::new(), files).expect("passes");
    });
    assert_eq!(
        seen.taken(),
        ["discard ag-1 ", "discard_without ag-1  a.bin"]
    );
    call(&seen, Some("agent_desk.discard"), |h| {
        assert!(agent_desk::discard(h, text("ag-1"), text("abc")).is_err());
    });
    assert!(seen.taken().is_empty());
}

#[test]
fn a_bad_input_never_reaches_the_kernel() {
    let seen = Seen::default();
    call(&seen, None, |h| {
        assert!(agent_desk::stop(h, text("../x")).is_err());
        assert!(agent_desk::start(h, text("p1"), text("claude-code"), text(" ")).is_err());
        assert!(agent_desk::send(h, text("ag-1"), text("")).is_err());
        assert!(agent_desk::open(h, text("p1"), text("claude-code"), text(" ")).is_err());
        let none = agent_desk::CleanupSettings {
            mode: agent_desk::CleanupMode::AfterDays,
            days: 0,
        };
        assert!(agent_desk::save_cleanup(h, none).is_err());
    });
    assert!(seen.taken().is_empty());
}
