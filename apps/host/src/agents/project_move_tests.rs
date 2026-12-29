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

    relink(&from, &to).unwrap();

    assert_eq!(
        fs::read_to_string(&alternates).unwrap(),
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
