use super::owner_pick::Picking;
use super::tests::over;
use super::{Dispatch, Phase};
use crate::agents::tests::Case;
use crate::sdk_install::{HOST_STOPPING, Task};
use crate::serving::Serving;
use kernel_storage::fs_home::home;
use serde_json::Value;
use std::path::PathBuf;
use std::sync::Arc;

struct Rig {
    base: tempfile::TempDir,
    dispatch: Arc<Dispatch>,
    _case: Case,
}

fn rig() -> Rig {
    let base = tempfile::tempdir().unwrap();
    for folder in ["state", "home", "from"] {
        std::fs::create_dir(base.path().join(folder)).unwrap();
    }
    let state = base.path().join("state");
    let case = Case::new();
    let dispatch = over(
        &state,
        crate::gateway::bundled_grants(),
        &Arc::new(Serving::new()),
    )
    .with_agents(Arc::new(case.restarted()));
    let mut db = crate::store::open(&state).unwrap();
    let tx = db.transaction().unwrap();
    home::set_home(&tx, &base.path().join("home")).unwrap();
    tx.commit().unwrap();
    Rig {
        base,
        dispatch: Arc::new(dispatch),
        _case: case,
    }
}

impl Rig {
    fn folder(&self, files: usize) -> PathBuf {
        let folder = self.base.path().join("from/photos");
        std::fs::create_dir(&folder).unwrap();
        for file in 0..files {
            std::fs::write(folder.join(format!("{file}.txt")), "kept").unwrap();
        }
        folder
    }
}

fn said(reply: Vec<u8>) -> Value {
    serde_json::from_slice(&reply).unwrap()
}

#[test]
fn a_folder_copy_is_named_as_running_work_until_it_is_done() {
    let rig = rig();
    let folder = rig.folder(200);
    let dispatch = Arc::clone(&rig.dispatch);
    let copy =
        std::thread::spawn(move || said(dispatch.pick(Picking::CopyIn, folder.to_str().unwrap())));
    let mut seen = false;
    while !seen && !copy.is_finished() {
        seen = rig.dispatch.running_work().kinds.get("copies") == Some(&1);
    }
    assert_eq!(copy.join().unwrap()["done"], true);
    assert!(seen, "the copy was never named");
    assert_eq!(rig.dispatch.running_work().total(), 0);
}

#[test]
fn moves_landings_and_resets_are_counted_work_and_none_starts_once_the_host_stops() {
    let rig = rig();
    let refused = |capability: &str| {
        said(
            rig.dispatch
                .call("projects-ui", Phase::Act, capability, b"{}", None),
        )["refused"]
            .clone()
    };
    let counted = [
        "projects.move_home",
        "projects.end_move",
        "projects.move_project",
        "agent_desk.accept",
        "agent_desk.undo",
        "agents.accept",
        "agents.undo",
        "model.spend_reset",
        "model.spend_reset_now",
    ];
    for capability in counted {
        assert_ne!(refused(capability), HOST_STOPPING, "{capability}");
    }
    rig.dispatch.installs().close(|_| Ok(())).unwrap();
    for capability in counted {
        assert_eq!(refused(capability), HOST_STOPPING, "{capability}");
    }
    let folder = rig.folder(1);
    let copied = said(rig.dispatch.pick(Picking::CopyIn, folder.to_str().unwrap()));
    assert_eq!(copied["refused"], HOST_STOPPING);
    assert!(!rig.base.path().join("home/photos").exists());
}

#[test]
fn work_that_cannot_be_counted_is_said_to_be_uncounted_and_still_asks_the_owner() {
    let rig = rig();
    let installs = rig.dispatch.installs();
    let _landing = installs.begin(Task::Landings).unwrap();
    let agents = rig.dispatch.agents.as_ref().unwrap();
    let held = agents.all_closed().unwrap();
    let work = rig.dispatch.running_work();
    assert!(work.uncounted);
    assert_eq!(work.kinds.get("landings"), Some(&1));
    assert_eq!(work.total(), 2);
    drop(held);
    assert!(!rig.dispatch.running_work().uncounted);
}
