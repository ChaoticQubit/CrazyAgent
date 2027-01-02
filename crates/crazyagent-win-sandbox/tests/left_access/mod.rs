#[cfg(feature = "test-watch")]
mod changed;
#[cfg(feature = "test-watch")]
mod guarded;
#[cfg(feature = "test-watch")]
mod linked;
#[cfg(feature = "test-watch")]
mod made;
#[cfg(feature = "test-watch")]
mod opened;
#[cfg(feature = "test-watch")]
mod started;
mod told;

use super::{Case, case, entries, install, plain, ran, read_sddl, run, without, write_raw};
use crazyagent_win_sandbox::{container_sid, release};
use std::fs;
use std::path::{Path, PathBuf};

/// The SID of a container as an access list in text names it.
fn sid_of(container: &str) -> String {
    super::container_sids::sid_text(&container_sid(container).unwrap())
}

/// Which of some paths name a container on their list. A list that cannot be read counts.
fn naming<'a>(paths: &[&'a Path], sid: &str) -> Vec<&'a Path> {
    let names = |path: &&&Path| {
        let list = read_sddl(path);
        !list.starts_with("D:") || list.contains(sid)
    };
    paths.iter().filter(names).copied().collect()
}

/// An agent that reads its project and writes in one folder two folders below it, as a run does in
/// its worktree. Output: the case, and the folders and files of the project, the worktree last.
fn run_in_worktree(container: &str) -> (Case, Vec<PathBuf>) {
    let case = case(container);
    let worktree = case.project.join("state").join("worktree");
    fs::create_dir_all(worktree.join("src")).unwrap();
    fs::write(worktree.join("src").join("main.rs"), "main\r\n").unwrap();
    let mut profile = case.base.clone();
    profile.guarded.clear();
    profile.read_roots = vec![plain(&case.project)];
    profile.write_roots[0] = plain(&worktree);
    install(&case, &profile);
    let below = [
        case.project.join("readme.txt"),
        case.project.join("state"),
        worktree.join("src").join("main.rs"),
        worktree.join("src"),
        worktree,
    ];
    (case, below.to_vec())
}

/// A grant that was stopped while Windows passed the project's entry on below it: the files and
/// folders have it, the project does not yet. The release takes it off every one of them.
#[test]
fn a_grant_stopped_below_its_root_leaves_no_entry_after_the_release() {
    const CONTAINER: &str = "crazyagent.test.left.below";
    let (case, below) = run_in_worktree(CONTAINER);
    let below: Vec<&Path> = below.iter().map(PathBuf::as_path).collect();
    let sid = sid_of(CONTAINER);
    let before: Vec<String> = below.iter().map(|path| entries(path)).collect();
    let done = run(&case, &["/C", "exit", "0"]);
    assert!(done.status.success(), "{}", ran(&done));

    write_raw(&case.project, &without(&read_sddl(&case.project), &sid));
    assert_eq!(naming(&[&case.project], &sid), Vec::<&Path>::new());
    assert_eq!(naming(&below, &sid), below, "the situation is made");

    release(&case.profile, CONTAINER).unwrap();
    assert_eq!(naming(&below, &sid), Vec::<&Path>::new());
    let after: Vec<String> = below.iter().map(|path| entries(path)).collect();
    assert_eq!(after, before);
    assert_eq!(
        fs::read_dir(&case.grants)
            .unwrap()
            .filter(is_record)
            .count(),
        0
    );
}

/// The folder a project is in was moved elsewhere by its owner, who left a junction in its place. The
/// release finds the files the agent made with a list of their own all the same.
#[test]
fn a_project_whose_folder_moved_behind_a_junction_keeps_no_entry() {
    const CONTAINER: &str = "crazyagent.test.left.moved";
    let (case, below) = run_in_worktree(CONTAINER);
    let sid = sid_of(CONTAINER);
    let done = run(&case, &["/C", "exit", "0"]);
    assert!(done.status.success(), "{}", ran(&done));
    let file = &below[2];
    let list = format!("D:P(A;;FA;;;{sid})(A;;FA;;;WD)");
    write_raw(file, &list);

    let (top, moved) = (case.project.as_path(), case.outside.join("moved"));
    let state = top.join("state");
    fs::rename(&state, &moved).unwrap();
    fs::create_dir(&state).unwrap();
    super::home_rows::to_junction(&state, &plain(&moved)).unwrap();
    assert_eq!(
        naming(&[file], &sid),
        [file],
        "reached through the junction"
    );
    release(&case.profile, CONTAINER).unwrap();
    assert_eq!(naming(&[file], &sid), Vec::<&Path>::new());
}

fn is_record(item: &std::io::Result<fs::DirEntry>) -> bool {
    let name = item.as_ref().unwrap().file_name();
    name.to_string_lossy().starts_with("container-")
}

/// A helper that ends right after it wrote its first entry has recorded every folder it was about
/// to open to the agent, and the release takes that one entry off again.
#[cfg(feature = "test-watch")]
#[test]
fn an_entry_is_recorded_before_it_is_written() {
    const CONTAINER: &str = "crazyagent.test.left.first";
    const STOPPED_EXIT: i32 = 86;
    let (case, below) = run_in_worktree(CONTAINER);
    let worktree = below.last().unwrap();
    let sid = sid_of(CONTAINER);
    let mut stopped = super::boundary(&case);
    stopped.env("CRAZYAGENT_TEST_FAILING", "stopped");
    let stopped = super::output(stopped, &["/C", "exit", "0"]);
    assert_eq!(
        stopped.status.code(),
        Some(STOPPED_EXIT),
        "{}",
        ran(&stopped)
    );

    let roots = [worktree, &case.home, &case.project].map(PathBuf::as_path);
    assert_eq!(naming(&roots, &sid), [worktree], "one entry is written");
    let record = case.grants.join(format!("container-{CONTAINER}.grants"));
    let record = fs::read_to_string(record).unwrap();
    for root in roots {
        assert!(
            record.contains(&plain(root)),
            "{}\n{record}",
            root.display()
        );
    }

    release(&case.profile, CONTAINER).unwrap();
    assert_eq!(naming(&roots, &sid), Vec::<&Path>::new());
}
