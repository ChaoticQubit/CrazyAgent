use super::relink;
use crate::agents::tests::{Case, PLUGIN, git};
use sdk::generated::agents::Provide;
use std::fs;

#[test]
fn a_moved_projects_agent_copy_still_works_and_its_accept_can_be_undone() {
    let case = Case::new();
    let agent = case.start().expect("started");
    case.printed(&agent, "ready");
    let shown = case
        .caps
        .diff(PLUGIN, agent.id.clone(), 0)
        .expect("the changes")
        .tree;
    let before = git(&case.project, &["rev-parse", "HEAD"]);
    case.caps
        .accept(PLUGIN, agent.id.clone(), shown, "agent: work".into())
        .expect("accepted");
    let from = case.project.clone();
    let to = from.with_file_name("moved");
    fs::rename(&from, &to).expect("moved");
    let copy = to.join(".crazyagent/worktrees").join(&agent.id);

    for _ in 0..2 {
        relink(&from, &to).expect("relinked");
        case.caps.repoint("p1", &from, &to).expect("repointed");
    }

    assert_eq!(git(&copy, &["branch", "--show-current"]), agent.branch);
    assert_eq!(
        git(&to, &["worktree", "list", "--porcelain"])
            .matches(to.to_str().unwrap())
            .count(),
        2
    );
    case.caps.undo(PLUGIN, agent.id.clone()).expect("undone");
    assert_eq!(git(&to, &["rev-parse", "HEAD"]), before);
}

#[test]
fn links_inside_the_old_folder_are_rewritten_and_nothing_is_written_through_a_link() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let (from, to) = (base.join("old"), base.join("new"));
    let copy = to.join(".crazyagent/worktrees/a1");
    fs::create_dir_all(copy.join(".git/objects/info")).unwrap();
    fs::create_dir_all(to.join(".git/worktrees/a1")).unwrap();
    fs::create_dir_all(to.join(".git/worktrees/theirs")).unwrap();
    let alternates = copy.join(".git/objects/info/alternates");
    let note = to.join(".git/worktrees/a1/gitdir");
    let theirs = to.join(".git/worktrees/theirs/gitdir");
    let shared = format!("{}/.git/objects\n/elsewhere/objects\n", from.display());
    fs::write(&alternates, &shared).unwrap();
    fs::write(
        &note,
        format!("{}/.crazyagent/worktrees/a1/.git\n", from.display()),
    )
    .unwrap();
    fs::write(&theirs, "/beside/.git\n").unwrap();
    let outside = base.join("outside");
    let planted = format!("gitdir: {}/.git/worktrees/a2\n", from.display());
    fs::write(&outside, &planted).unwrap();
    fs::create_dir_all(to.join(".crazyagent/worktrees/a2")).unwrap();
    std::os::unix::fs::symlink(&outside, to.join(".crazyagent/worktrees/a2/.git")).unwrap();
    let linked = base.join("linked");
    fs::create_dir_all(linked.join("objects/info")).unwrap();
    fs::write(linked.join("objects/info/alternates"), &shared).unwrap();
    fs::create_dir_all(to.join(".crazyagent/worktrees/a3")).unwrap();
    std::os::unix::fs::symlink(&linked, to.join(".crazyagent/worktrees/a3/.git")).unwrap();
    let kept = to.join(".git/crazyagent-discarded");
    let kept_alternates = kept.join("a4/objects/info/alternates");
    fs::create_dir_all(kept.join("a4/objects/info")).unwrap();
    fs::write(&kept_alternates, &shared).unwrap();
    std::os::unix::fs::symlink(&linked, kept.join("a5")).unwrap();
    fs::create_dir_all(kept.join("a6")).unwrap();
    std::os::unix::fs::symlink(linked.join("objects"), kept.join("a6/objects")).unwrap();

    relink(&from, &to).unwrap();

    assert_eq!(
        fs::read_to_string(&alternates).unwrap(),
        format!("{}/.git/objects\n/elsewhere/objects\n", to.display())
    );
    assert_eq!(
        fs::read_to_string(&kept_alternates).unwrap(),
        format!("{}/.git/objects\n/elsewhere/objects\n", to.display())
    );
    assert_eq!(
        fs::read_to_string(&note).unwrap(),
        format!("{}/.crazyagent/worktrees/a1/.git\n", to.display())
    );
    assert_eq!(fs::read_to_string(&theirs).unwrap(), "/beside/.git\n");
    assert_eq!(fs::read_to_string(&outside).unwrap(), planted);
    assert_eq!(
        fs::read_to_string(linked.join("objects/info/alternates")).unwrap(),
        shared
    );
}

#[test]
fn a_link_that_may_not_be_written_is_passed_over_and_the_rest_are_rewritten() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let (from, to) = (base.join("old"), base.join("new"));
    let notes = ["a1", "a2", "a3"].map(|name| to.join(".git/worktrees").join(name));
    for note in &notes {
        fs::create_dir_all(note).unwrap();
        fs::write(note.join("gitdir"), format!("{}/x/.git\n", from.display())).unwrap();
    }
    let mode = |bits| fs::set_permissions(&notes[1], fs::Permissions::from_mode(bits)).unwrap();
    mode(0o555);
    let done = relink(&from, &to);
    mode(0o755);
    assert_eq!(done, Ok(["a2".into()].into()));
    let read = |at: usize| fs::read_to_string(notes[at].join("gitdir")).unwrap();
    let moved = format!("{}/x/.git\n", to.display());
    assert_eq!((read(0), read(2)), (moved.clone(), moved));
    assert_eq!(read(1), format!("{}/x/.git\n", from.display()));
}

#[test]
fn a_link_is_changed_whatever_bytes_it_holds_and_one_that_cannot_be_is_named() {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let (from, to) = (base.join("old"), base.join("new"));
    let below = |root: &std::path::Path| {
        let theirs = b"/elsewhere/\xff/objects\n";
        let ours = root.join(".git/objects");
        [&theirs[..], ours.as_os_str().as_bytes(), b"\n"].concat()
    };
    let copies = to.join(".crazyagent/worktrees");
    let alternates = |name: &str| copies.join(name).join(".git/objects/info/alternates");
    for name in ["bytes", "closed", "large"] {
        fs::create_dir_all(alternates(name).parent().unwrap()).unwrap();
        fs::write(alternates(name), below(&from)).unwrap();
    }
    let large = [below(&from), vec![b'x'; 64 * 1024]].concat();
    fs::write(alternates("large"), &large).unwrap();
    let mode = |bits| {
        let closed = copies.join("closed");
        fs::set_permissions(closed, fs::Permissions::from_mode(bits)).unwrap();
    };
    mode(0o000);
    let done = relink(&from, &to);
    mode(0o755);
    assert_eq!(fs::read(alternates("bytes")).unwrap(), below(&to));
    assert_eq!(fs::read(alternates("large")).unwrap(), large);
    let left = ["closed", "large"].map(std::ffi::OsString::from);
    assert_eq!(done, Ok(left.into()));
}

#[test]
fn a_folder_of_links_that_cannot_be_read_does_not_stop_a_move() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let (from, to) = (base.join("old"), base.join("new"));
    let notes = to.join(".git/worktrees");
    fs::create_dir_all(notes.join("a1")).unwrap();
    let mode = |bits| fs::set_permissions(&notes, fs::Permissions::from_mode(bits)).unwrap();
    mode(0o000);
    let done = relink(&from, &to);
    mode(0o755);
    assert_eq!(done, Ok(["worktrees".into()].into()));
}

#[test]
fn a_copy_set_aside_to_be_deleted_is_passed_over_by_a_move_and_no_other_is() {
    let held = tempfile::tempdir().unwrap();
    let base = held.path().canonicalize().unwrap();
    let (from, to) = (base.join("old"), base.join("new"));
    let place = to.join(".crazyagent/worktrees");
    let link = format!("gitdir: {}/.git/worktrees/ag-1\n", from.display());
    for name in ["ag-1", "ag-1-removed-5", "theirs-removed-5"] {
        fs::create_dir_all(place.join(name)).unwrap();
        fs::write(place.join(name).join(".git"), &link).unwrap();
    }
    relink(&from, &to).unwrap();
    let now = |name: &str| fs::read_to_string(place.join(name).join(".git")).unwrap();
    assert!(now("ag-1").contains("/new/"));
    assert!(now("theirs-removed-5").contains("/new/"));
    assert_eq!(now("ag-1-removed-5"), link);
}
