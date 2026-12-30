use std::os::unix::fs::symlink;
use std::sync::atomic::AtomicUsize;

use super::*;
use crate::editor::bridge::Agents;
use crate::editor::bridge::Bridge;
use crate::editor::bridge::tests::{ask, session};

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
