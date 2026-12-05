use super::{PinnedBootstrap, Root};
use crate::protocol::{Cursor, PlanId, RequestId, TaskId};
use crate::worker_dispatch::{AttemptRef, RunnerBootstrap};
use crazyagent_win_sandbox::private;
use std::path::PathBuf;

/// A private owner root in a fresh temp folder spelled as Windows names it, opened as the
/// engine opens one. Output: the temp folder, kept alive by the caller, the root path and
/// the held root.
fn owner_root() -> (tempfile::TempDir, PathBuf, Root) {
    let temp = tempfile::tempdir().unwrap();
    let full = std::fs::canonicalize(temp.path()).unwrap();
    let base = PathBuf::from(full.to_str().unwrap().strip_prefix(r"\\?\").unwrap());
    let path = base.join("root");
    drop(private::dir(&path).unwrap());
    let root = Root::open(&path).unwrap();
    (temp, path, root)
}

#[test]
fn the_runner_bootstrap_file_round_trips() {
    let (_temp, _path, root) = owner_root();
    let value = RunnerBootstrap {
        version: 1,
        registration_id: RequestId::new("runner-unit").unwrap(),
        attempt: AttemptRef {
            plan_id: PlanId::new("unit-plan").unwrap(),
            item_id: TaskId::new("unit-item").unwrap(),
            reservation_cursor: Cursor::new(10),
        },
        slot: 0,
    };
    let made = PinnedBootstrap::create(&root, value.clone()).expect("the engine writes it");
    let read = PinnedBootstrap::read(&root).expect("the runner reads it while the engine holds it");
    assert!(read.value == value);
    made.verify(&root).unwrap();
}
