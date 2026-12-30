use std::os::unix::fs::symlink;
use std::sync::atomic::AtomicUsize;

use super::*;
use crate::editor::bridge::Agents;
use crate::editor::bridge::Bridge;
use crate::editor::bridge::tests::{ask, session};
use crate::editor::git_shim::Sending;
use crate::poll_support::poll_until;

struct NoAgents;

impl Agents for NoAgents {
    fn listed(&self, _: &str) -> Result<Vec<sdk::generated::agents::Agent>, String> {
        Ok(Vec::new())
    }

    fn sent(&self, _: &str, _: String) -> Result<(), String> {
        Ok(())
    }
}

/// A host's half that notes what it was given.
#[derive(Default)]
struct Noting {
    held: Arc<AtomicUsize>,
    carried: Arc<Mutex<Vec<Vec<u8>>>>,
}

struct Noted(Arc<AtomicUsize>, Arc<Mutex<Vec<Vec<u8>>>>);

impl Drop for Noted {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Hold for Noted {
    fn carry(self: Box<Self>, index: Vec<u8>) -> Result<(), String> {
        let refused = index == b"bad";
        locked(&self.1).push(index);
        if refused {
            return Err("not carried".into());
        }
        Ok(())
    }
}

impl OwnGit for Noting {
    fn program(&self) -> Option<PathBuf> {
        None
    }

    fn hold(&self, project: &str) -> Result<Box<dyn Hold>, String> {
        assert_eq!(project, "p1");
        if self.held.fetch_add(1, Ordering::SeqCst) > 0 {
            self.held.fetch_sub(1, Ordering::SeqCst);
            return Err("busy".into());
        }
        Ok(Box::new(Noted(
            Arc::clone(&self.held),
            Arc::clone(&self.carried),
        )))
    }

    fn reach(&self, project: &str, asked: &Reach<'_>) -> Result<Reached, String> {
        assert_eq!(project, "p1");
        match asked.words[0].as_str() {
            "refused" => Err("not that".into()),
            "waits" => {
                while !(asked.stop)() {
                    std::thread::yield_now();
                }
                self.held.store(9, Ordering::SeqCst);
                Err("stopped".into())
            }
            "push" => {
                let sending = Sending {
                    address: "ssh://git@far.invalid/repo.git".into(),
                    branch: "main".into(),
                    commit: "a".repeat(40),
                    subject: "first".into(),
                    commits: 1,
                    new: false,
                    lost: 0,
                };
                let sent = (asked.confirm)(sending);
                Ok(Reached {
                    code: i32::from(!sent),
                    said: String::new(),
                })
            }
            _ => Ok(Reached {
                code: 1,
                said: asked.have.join(" "),
            }),
        }
    }
}

/// A project's bridge over a host that notes what it was given.
struct Place {
    _held: tempfile::TempDir,
    top: PathBuf,
    project: PathBuf,
    bridge: Bridge,
    session: Vec<u8>,
    git: Arc<Noting>,
}

impl Place {
    fn new() -> Self {
        let held = tempfile::Builder::new()
            .prefix("ca-og-")
            .tempdir_in("/private/tmp")
            .unwrap();
        let top = fs::canonicalize(held.path()).unwrap();
        let project = top.join("project");
        fs::create_dir_all(project.join(".crazyagent/worktrees/a1")).unwrap();
        fs::create_dir_all(top.join("other")).unwrap();
        let bridge = Bridge::open(&top, &top, "p1", &project, Arc::new(NoAgents)).unwrap();
        let git = Arc::new(Noting::default());
        bridge.serves_git(git.clone());
        let session = session(&bridge);
        Self {
            _held: held,
            top,
            project,
            bridge,
            session,
            git,
        }
    }

    fn ask(&self, name: &str, args: Value) -> Value {
        ask(&self.bridge, &self.session, name, args)
    }

    fn begin(&self) -> (String, PathBuf) {
        let begun = self.ask("ide.git_begin", json!({ "folder": self.project }));
        let data = &begun["data"];
        let hold = data["hold"].as_str().unwrap_or_else(|| panic!("{begun}"));
        (hold.to_owned(), data["index"].as_str().unwrap().into())
    }

    fn left(&self, hold: &str) -> Value {
        let ended = self.ask("ide.git_end", json!({ "hold": hold }));
        let job = ended["data"]["job"].clone();
        let told = self.ask("ide.git_wait", json!({ "job": job }));
        assert_eq!(told["data"]["done"], true, "{told}");
        told["data"]["left"].clone()
    }
}

#[test]
fn a_command_hands_over_the_index_it_left_and_the_hold_ends() {
    let place = Place::new();
    let (hold, index) = place.begin();
    assert!(index.starts_with(&place.top));
    let busy = place.ask("ide.git_begin", json!({ "folder": place.project }));
    assert_eq!(busy["data"]["refused"], "busy");
    let kept = place.ask("ide.git_keep", json!({ "hold": hold }));
    assert_eq!(kept["kind"], "ok");
    fs::write(&index, "index").unwrap();
    assert_eq!(place.left(&hold), Value::Null);
    assert_eq!(*locked(&place.git.carried), [b"index"]);
    assert_eq!(place.git.held.load(Ordering::SeqCst), 0);

    let (hold, index) = place.begin();
    fs::write(&index, "bad").unwrap();
    assert_eq!(place.left(&hold)["refused"], "not carried");
    let (hold, _) = place.begin();
    let dropped = place.ask("ide.git_drop", json!({ "hold": hold }));
    assert_eq!(dropped["kind"], "ok");
    assert_eq!(place.git.held.load(Ordering::SeqCst), 0);
    for name in ["ide.git_end", "ide.git_keep", "ide.git_drop"] {
        assert_eq!(place.ask(name, json!({ "hold": hold }))["code"], GONE);
    }
}

#[test]
fn only_the_projects_own_folder_is_staged_in() {
    let place = Place::new();
    symlink(place.top.join("other"), place.project.join("link")).unwrap();
    for folder in [
        place.project.join(".crazyagent/worktrees/a1"),
        place.project.join(".crazyagent"),
        place.project.join(".."),
        place.project.join("link"),
        place.top.join("other"),
        PathBuf::from("/"),
        PathBuf::from("."),
        PathBuf::new(),
    ] {
        let begun = place.ask("ide.git_begin", json!({ "folder": folder }));
        assert_eq!(begun["data"]["refused"], NOT_HERE, "{folder:?}");
    }
    assert_eq!(place.git.held.load(Ordering::SeqCst), 0);
    for args in [
        json!({}),
        json!({ "folder": place.project, "x": 1 }),
        json!([]),
    ] {
        assert_eq!(place.ask("ide.git_begin", args)["code"], INVALID);
    }
}

#[test]
fn a_private_index_that_leads_elsewhere_is_not_read() {
    let place = Place::new();
    fs::write(place.top.join("secret"), "secret").unwrap();
    for planted in ["link", "folder", "swapped", "none"] {
        let (hold, index) = place.begin();
        let folder = index.parent().unwrap();
        match planted {
            "link" => symlink(place.top.join("secret"), &index).unwrap(),
            "folder" => fs::create_dir(&index).unwrap(),
            "swapped" => {
                fs::rename(folder, place.top.join("moved")).unwrap();
                fs::create_dir(folder).unwrap();
                fs::write(&index, "other").unwrap();
            }
            _ => {}
        }
        assert_eq!(place.left(&hold)["refused"], UNREADABLE, "{planted}");
    }
    assert!(locked(&place.git.carried).is_empty());
}

#[test]
fn a_hold_nobody_keeps_ends_and_so_does_one_of_a_closed_editor() {
    let place = Place::new();
    let (hold, _) = place.begin();
    let desk = &place.bridge.served().desk;
    desk.sweep(Instant::now());
    assert_eq!(place.git.held.load(Ordering::SeqCst), 1);
    desk.sweep(Instant::now() + KEPT);
    assert_eq!(place.git.held.load(Ordering::SeqCst), 0);
    assert_eq!(
        place.ask("ide.git_keep", json!({ "hold": hold }))["code"],
        GONE
    );

    let (hold, _) = place.begin();
    if let Some(held) = locked(&desk.held).as_mut() {
        held.asked = Instant::now() + HELD_MAX;
    }
    desk.sweep(Instant::now() + HELD_MAX);
    assert_eq!(place.git.held.load(Ordering::SeqCst), 0, "{hold}");

    place.begin();
    let held = Arc::clone(&place.git.held);
    drop(place);
    assert_eq!(held.load(Ordering::SeqCst), 0);
}

#[test]
fn an_editor_the_host_gave_no_git_asks_in_vain() {
    let held = tempfile::Builder::new()
        .prefix("ca-og-")
        .tempdir_in("/private/tmp")
        .unwrap();
    let top = fs::canonicalize(held.path()).unwrap();
    let bridge = Bridge::open(&top, &top, "p1", &top, Arc::new(NoAgents)).unwrap();
    let session = session(&bridge);
    let begun = ask(&bridge, &session, "ide.git_begin", json!({ "folder": top }));
    assert_eq!(begun["code"], "ide_git_unavailable");
}

#[test]
fn a_command_that_reaches_a_remote_runs_alone_and_leaves_what_it_said() {
    let place = Place::new();
    let run = |word: &str, folder: &Path| {
        let args = json!({ "args": [word], "folder": folder, "have": ["a", "b"] });
        place.ask("ide.git_run", args)["data"].clone()
    };
    let left = |job: &Value| {
        let told = place.ask("ide.git_wait", json!({ "job": job }));
        assert_eq!(told["data"]["done"], true, "{told}");
        told["data"]["left"].clone()
    };
    let done = left(&run("fetch", &place.project)["job"]);
    assert_eq!((&done["code"], &done["said"]), (&json!(1), &json!("a b")));
    let folder = PathBuf::from(done["folder"].as_str().unwrap());
    assert!(folder.is_dir() && folder.starts_with(&place.top));
    let refused = left(&run("refused", &place.project)["job"]);
    assert_eq!(refused["refused"], "not that");

    let agents = place.project.join(".crazyagent/worktrees/a1");
    assert_eq!(run("fetch", &agents)["refused"], NOT_HERE);
    let many = vec!["a"; HAVE_MAX + 1];
    let args = json!({ "args": ["fetch"], "folder": place.project, "have": many });
    assert_eq!(place.ask("ide.git_run", args)["data"]["refused"], FAILED);

    assert!(run("waits", &place.project)["job"].is_string());
    assert_eq!(run("fetch", &place.project)["refused"], RUNNING);
    let desk = &place.bridge.served().desk;
    desk.sweep(Instant::now() + FORGOTTEN);
    let ended = || place.git.held.load(Ordering::SeqCst) == 9;
    assert!(poll_until(Instant::now() + Duration::from_secs(20), ended));
    let free = || !desk.running.load(Ordering::SeqCst);
    assert!(poll_until(Instant::now() + Duration::from_secs(20), free));
    let job = run("waits", &place.project)["job"].clone();
    let stopped = place.ask("ide.git_stop", json!({ "job": job }));
    assert_eq!(stopped["kind"], "ok");
    assert!(poll_until(Instant::now() + Duration::from_secs(20), free));
    assert!(run("fetch", &place.project)["job"].is_string());
}

#[test]
fn an_editor_reaches_a_remote_only_so_often() {
    let place = Place::new();
    let refused = (0..40).any(|_| {
        let args = json!({ "args": ["fetch"], "folder": place.project, "have": [] });
        let begun = place.ask("ide.git_run", args)["data"].clone();
        if let Some(job) = begun["job"].as_str() {
            place.ask("ide.git_wait", json!({ "job": job }));
        }
        begun["refused"] == TOO_OFTEN
    });
    assert!(refused);
}

#[test]
fn a_push_waits_for_the_owners_answer_in_the_app() {
    let place = Place::new();
    let served = place.bridge.served();
    let asked = || {
        let args = json!({ "args": ["push"], "folder": place.project, "have": [] });
        let job = place.ask("ide.git_run", args)["data"]["job"].clone();
        assert!(job.is_string());
        let mut open = Value::Null;
        assert!(poll_until(Instant::now() + Duration::from_secs(20), || {
            open = served.push_asked();
            open.is_object()
        }));
        (job, open)
    };
    let left = |job: &Value| {
        let told = place.ask("ide.git_wait", json!({ "job": job }));
        assert_eq!(told["data"]["done"], true, "{told}");
        told["data"]["left"]["code"].clone()
    };
    for (approve, code) in [(true, 0), (false, 1)] {
        let (job, open) = asked();
        assert_eq!(open["fresh"], true);
        assert_eq!(served.push_asked()["fresh"], false);
        assert_eq!(open["sending"]["branch"], "main");
        let id = open["id"].as_str().unwrap();
        assert_eq!(served.push_answered("other", true), Err("editor_push_gone"));
        assert_eq!(served.push_answered(id, approve), Ok(()));
        assert!(served.push_answered(id, true).is_err(), "answered once");
        assert_eq!(left(&job), code);
        assert_eq!(served.push_asked(), Value::Null);
        assert!(served.push_answered(id, true).is_err());
    }
    for name in [
        "ide.git_push",
        "ide.git_answer",
        "ide.push",
        "ide.git_question",
    ] {
        assert_eq!(place.ask(name, json!({}))["kind"], "rejected", "{name}");
    }
    let (_, open) = asked();
    served.desk.end();
    let gone = || served.push_asked().is_null();
    assert!(poll_until(Instant::now() + Duration::from_secs(20), gone));
    assert!(
        served
            .push_answered(open["id"].as_str().unwrap(), true)
            .is_err()
    );
}
