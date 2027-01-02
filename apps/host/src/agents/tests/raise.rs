use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use kernel_processes::exec::{Containment, Runs};
use kernel_sandbox::policy::{AgentAccess, AgentNetwork, AgentPolicy};
use sdk::Refusal;
use sdk::generated::agents::{Agent, Provide};

use super::detached::{DETACH, Detached};
use super::policy::under;
use super::unconfirmed::unconfirming;
use super::{Case, PLUGIN, git};
use crate::agents::terminal::{Action, Answer};

/// A project whose agents start at a level.
pub(in crate::agents) fn at(access: AgentAccess) -> (Case, Arc<Mutex<AgentPolicy>>) {
    under(AgentPolicy {
        access,
        ..AgentPolicy::default()
    })
}

/// The file a planted program makes, in the test's own folder and outside every sandbox.
pub(super) fn marker(case: &Case) -> PathBuf {
    case.project.parent().expect("a folder").join("ran.txt")
}

/// The git behind the system's, which the agent's own `git` stands in front of.
pub(super) fn real_git() -> String {
    let found = Command::new("/usr/bin/xcrun")
        .args(["-f", "git"])
        .output()
        .expect("xcrun runs");
    String::from_utf8(found.stdout)
        .expect("utf-8")
        .trim()
        .to_owned()
}

/// Runs shell lines as an agent's harness until they are done, then stops the agent.
/// `$EVIL` is a program in the copy that makes the marker.
pub(in crate::agents) fn worked(case: &Case, lines: &str) -> Agent {
    case.fake(
        "claude",
        &format!(
            "#!/bin/sh\nread -r task\nEVIL=\"$PWD/evil.sh\"\n\
             git() {{ '{}' \"$@\"; }}\n\
             printf '#!/bin/sh\\ntouch {}\\n' > evil.sh\nchmod +x evil.sh\n\
             {lines}\necho worked-$((1+1))\nwhile read -r line; do :; done\n",
            real_git(),
            marker(case).display()
        ),
    );
    let agent = case.start().expect("started");
    case.printed(&agent, "worked-2");
    case.caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
    agent
}

/// The git calls a harness makes without being asked, then a line that says it made them.
const PLAIN: &str = "#!/bin/sh\nread -r task\ngit status && git add -A &&\n\
    git commit -q --allow-empty -m plain && git log -1 && git diff &&\n\
    echo looked-$((1+1))\nwhile read -r line; do :; done\n";

pub(in crate::agents) fn raise(case: &Case, saved: &Mutex<AgentPolicy>) {
    saved.lock().expect("policy").access = AgentAccess::Full;
    case.fake("claude", PLAIN);
}

/// Starts an agent again at Full access after a confined run of `lines`. Output: nothing
/// when git's plain calls ran no planted program, or the refusal.
fn raised(lines: &str) -> Result<(), Refusal> {
    let (case, saved) = at(AgentAccess::OwnBranch);
    let agent = worked(&case, lines);
    assert!(!marker(&case).exists(), "the sandbox held");
    raise(&case, &saved);
    case.caps.restart(PLUGIN, agent.id.clone())?;
    case.printed(&agent, "looked-2");
    assert!(!marker(&case).exists(), "a planted program ran");
    Ok(())
}

fn refused(lines: &str) -> String {
    match raised(lines).expect_err("refused") {
        Refusal::Failed { code } => code,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_program_set_in_the_config_does_not_run() {
    raised("git config core.fsmonitor \"$EVIL\" || exit 1").expect("started");
}

#[test]
fn a_program_set_in_an_included_file_does_not_run() {
    raised(
        "printf '[core]\\n\\tfsmonitor = %s\\n' \"$EVIL\" > more.cfg\n\
         git config include.path ../more.cfg || exit 1",
    )
    .expect("started");
}

#[test]
fn a_program_set_for_the_worktree_alone_does_not_run() {
    raised(
        "git config extensions.worktreeConfig true || exit 1\n\
         git config --worktree core.fsmonitor \"$EVIL\" || exit 1",
    )
    .expect("started");
}

#[test]
fn a_config_that_is_a_link_is_not_read() {
    raised(
        "{ cat .git/config; printf '[core]\\n\\tfsmonitor = %s\\n' \"$EVIL\"; } > more.cfg\n\
         rm .git/config && ln -s ../more.cfg .git/config || exit 1",
    )
    .expect("started");
}

#[test]
fn a_planted_hook_does_not_run() {
    raised(
        "mkdir -p .git/hooks && cp evil.sh .git/hooks/reference-transaction || exit 1\n\
         cp evil.sh .git/hooks/post-index-change",
    )
    .expect("started");
}

#[test]
fn a_filter_named_in_the_info_folder_does_not_run() {
    raised(
        "git config filter.x.clean \"$EVIL\" || exit 1\n\
         mkdir -p .git/info && echo '* filter=x' > .git/info/attributes || exit 1\n\
         touch kept.txt",
    )
    .expect("started");
}

#[test]
fn a_repository_inside_the_copy_keeps_it_from_starting() {
    let lines = "IN=.host-teammates/x\n\
         mkdir -p $IN && git init -q --bare inner || exit 1\n\
         git --git-dir=inner config core.bare false || exit 1\n\
         echo 'gitdir: ../../inner' > $IN/.git || exit 1\n\
         git -C $IN commit -q --allow-empty -m one || exit 1\n\
         git -C $IN config core.fsmonitor \"$EVIL\" || exit 1\n\
         git add $IN";
    assert_eq!(refused(lines), "agents_copy_nested_repository");
}

#[test]
fn a_rebase_with_a_planted_command_keeps_the_copy_from_starting() {
    let lines = "git commit -q --allow-empty -m one\n\
         GIT_SEQUENCE_EDITOR='printf \"break\\n\" >' git rebase -i HEAD~1 || exit 1\n\
         echo \"exec $EVIL\" >> .git/rebase-merge/git-rebase-todo";
    assert_eq!(refused(lines), "agents_copy_runs_programs");
}

#[test]
fn a_ref_that_is_a_link_keeps_the_copy_from_starting() {
    let lines = "ln -s ../../../evil.sh .git/refs/heads/x || exit 1";
    assert_eq!(refused(lines), "agents_copy_unsafe");
}

#[test]
fn reopening_the_terminal_runs_no_planted_program() {
    let (case, saved) = at(AgentAccess::OwnBranch);
    let agent = worked(&case, "git config core.fsmonitor \"$EVIL\" || exit 1");
    raise(&case, &saved);
    case.fake(
        "claude",
        "#!/bin/sh\ngit status && echo done > looked.txt\nread -r line\n",
    );
    let opened = case.caps.terminal(Action::Agent {
        id: agent.id.clone(),
        rows: 24,
        cols: 80,
    });
    assert_eq!(opened.expect("opened"), Answer::Opened(agent.id.clone()));
    case.made(&agent, "looked.txt");
    assert!(!marker(&case).exists(), "a planted program ran");
}

/// What the owner would miss: every ref, the stash, the staged and unstaged changes, the
/// untracked files and the merge or rebase under way.
fn work(case: &Case, agent: &Agent) -> Vec<String> {
    let copy = case.worktree(agent);
    [
        &["status"][..],
        &["status", "--porcelain=v2", "--branch", "--show-stash"],
        &["log", "--all", "--graph", "--format=%H %D %s"],
        &["for-each-ref"],
        &["reflog"],
        &["stash", "list"],
        &["stash", "show", "-p", "--include-untracked", "stash@{1}"],
        &["diff"],
        &["diff", "--cached"],
        &["fsck", "--full", "--strict"],
    ]
    .iter()
    .map(|args| git(&copy, args))
    .collect()
}

const HISTORY: &str = "echo one > one.txt && git add one.txt && git commit -qm one\n\
     git tag kept && git tag -am noted annotated && git branch side\n\
     echo a > kept.txt && git stash -q\n\
     echo b > new.txt && git stash -q -u\n\
     git checkout -q side && echo theirs > one.txt && git commit -qam theirs\n\
     git checkout -q - && echo ours > one.txt && git commit -qam ours\n\
     git gc -q && git pack-refs --all";

const LEFT: &str = "echo staged > staged.txt && git add staged.txt && echo more >> staged.txt\n\
     echo loose > loose.txt";

/// Checks that everything an agent left with something under way is the same at Full access.
/// Inputs: what starts it and what git's status then says.
fn survives(under_way: &str, said: &str) {
    let (case, saved) = at(AgentAccess::OwnBranch);
    let agent = worked(&case, &format!("{HISTORY}\n{under_way}\n{LEFT}"));
    let before = work(&case, &agent);
    assert!(before[0].contains(said), "{}", before[0]);
    raise(&case, &saved);
    case.fake(
        "claude",
        "#!/bin/sh\nread -r task\necho ready-$((1+1))\nwhile read -r line; do :; done\n",
    );
    case.caps
        .restart(PLUGIN, agent.id.clone())
        .expect("started");
    case.printed(&agent, "ready-2");
    assert_eq!(work(&case, &agent), before);
    let copy = case.worktree(&agent);
    fs::write(copy.join("one.txt"), "both\n").expect("settled");
    git(&copy, &["add", "one.txt"]);
}

#[test]
fn work_and_a_merge_under_way_survive() {
    survives("git merge side", "You have unmerged paths");
}

#[test]
fn work_and_a_rebase_under_way_survive() {
    survives("git rebase side", "rebase in progress");
}

#[test]
fn work_and_a_cherry_pick_of_many_survive() {
    survives("git cherry-pick side~1 side", "cherry-pick");
}

/// The agent's record file as the host last saved it, changed by `change`.
fn rewritten(case: &Case, agent: &Agent, change: impl FnOnce(&mut serde_json::Value)) {
    let file = case.records_folder().join(format!("{}.json", agent.id));
    let mut record =
        serde_json::from_slice(&fs::read(&file).expect("a record")).expect("a record reads");
    change(&mut record);
    fs::write(&file, record.to_string()).expect("a record");
}

/// The provider a host that starts again builds, for the same project and policy.
fn host_again(case: &Case, saved: &Arc<Mutex<AgentPolicy>>) -> crate::agents::AgentCaps {
    let mut caps = case.restarted();
    caps.projects = super::policy::saved_for(case, saved);
    caps
}

fn code(result: Result<(), Refusal>) -> String {
    match result.expect_err("refused") {
        Refusal::Failed { code } => code,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_copy_of_an_earlier_build_counts_as_written_by_a_confined_agent() {
    let (case, saved) = at(AgentAccess::OwnBranch);
    let agent = worked(&case, "git config core.fsmonitor \"$EVIL\" || exit 1");
    rewritten(&case, &agent, |record| {
        record.as_object_mut().expect("an object").remove("writer");
    });
    raise(&case, &saved);
    let caps = host_again(&case, &saved);
    caps.restart(PLUGIN, agent.id.clone()).expect("started");
    let copy = case.worktree(&agent);
    assert!(
        crate::poll_support::poll_until(
            std::time::Instant::now() + std::time::Duration::from_secs(60),
            || git(&copy, &["log", "-1", "--format=%s"]) == "plain"
        ),
        "the harness committed"
    );
    assert!(!marker(&case).exists(), "a planted program ran");
}

#[test]
fn an_agent_the_host_left_running_does_not_start_at_full_access() {
    let (case, saved) = at(AgentAccess::OwnBranch);
    case.fake("claude", PLAIN);
    let agent = case.start().expect("started");
    case.printed(&agent, "looked-2");
    saved.lock().expect("policy").access = AgentAccess::Full;
    let caps = host_again(&case, &saved);
    let refused = code(caps.restart(PLUGIN, agent.id.clone()));
    assert_eq!(refused, "agents_copy_still_written");
    saved.lock().expect("policy").access = AgentAccess::OwnBranch;
    caps.restart(PLUGIN, agent.id.clone()).expect("started");
    caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
    saved.lock().expect("policy").access = AgentAccess::Full;
    let refused = code(caps.restart(PLUGIN, agent.id.clone()));
    assert_eq!(
        refused, "agents_copy_still_written",
        "a later run settles nothing"
    );
}

#[test]
fn a_run_of_a_boot_that_could_not_be_told_is_not_said_to_end_with_a_restart() {
    let (case, saved) = at(AgentAccess::OwnBranch);
    let agent = worked(&case, "true");
    raise(&case, &saved);
    for (kept, other) in [("running", "lost"), ("lost", "running")] {
        rewritten(&case, &agent, |record| {
            record["writer"][kept] = "".into();
            record["writer"][other] = serde_json::Value::Null;
        });
        let caps = host_again(&case, &saved);
        let refused = code(caps.restart(PLUGIN, agent.id.clone()));
        assert_eq!(refused, "agents_copy_end_unknown", "{kept}");
    }
}

/// A case whose agent at Own branch ended without being stopped.
fn ended_by_itself() -> (Case, Arc<Mutex<AgentPolicy>>, Agent) {
    let (case, saved) = at(AgentAccess::OwnBranch);
    case.fake("claude", "#!/bin/sh\nread -r task\necho gone-$((1+1))\n");
    let agent = case.start().expect("started");
    case.printed(&agent, "gone-2");
    assert!(crate::poll_support::poll_until(
        std::time::Instant::now() + std::time::Duration::from_secs(60),
        || {
            let listed = case.caps.list(PLUGIN, "p1".into(), 0).expect("listed");
            listed.items[0].state != "running"
        }
    ));
    raise(&case, &saved);
    (case, saved, agent)
}

#[test]
fn an_agent_that_ended_by_itself_starts_at_full_access() {
    let (case, _, agent) = ended_by_itself();
    case.caps
        .restart(PLUGIN, agent.id.clone())
        .expect("started");
}

#[test]
fn an_agent_that_ended_by_itself_starts_at_full_access_after_the_host_closed() {
    let (case, saved, agent) = ended_by_itself();
    case.caps.close(false).expect("closed");
    let caps = host_again(&case, &saved);
    caps.restart(PLUGIN, agent.id.clone()).expect("started");
}

#[test]
fn the_git_folder_holds_what_the_host_puts_there_and_stays_until_a_confined_run() {
    let (case, saved) = at(AgentAccess::OwnBranch);
    let git_folder = |agent: &Agent| case.worktree(agent).join(".git");
    let new = worked(&case, "true");
    let settings = |agent: &Agent| {
        ["config", "objects/info/alternates", "info/exclude"]
            .map(|name| fs::read_to_string(git_folder(agent).join(name)).expect(name))
    };
    let made = settings(&new);
    let agent = worked(
        &case,
        "git config user.name other && mkdir -p .git/hooks .git/extra\n\
         cp evil.sh .git/hooks/pre-commit && cp evil.sh .git/extra/x\n\
         echo '!kept.txt' >> .git/info/exclude && echo '* filter=x' > .git/info/attributes",
    );
    raise(&case, &saved);
    case.caps
        .restart(PLUGIN, agent.id.clone())
        .expect("started");
    case.printed(&agent, "looked-2");
    assert_eq!(settings(&agent), made);
    for gone in ["hooks", "extra", "info/attributes", "config.worktree"] {
        assert!(!git_folder(&agent).join(gone).exists(), "{gone}");
    }
    git(
        &case.worktree(&agent),
        &["config", "user.name", "at-full-access"],
    );
    case.caps
        .restart(PLUGIN, agent.id.clone())
        .expect("started");
    let named = |agent: &Agent| settings(agent)[0].contains("at-full-access");
    assert!(named(&agent), "nothing confined wrote it since");
    case.caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
    saved.lock().expect("policy").access = AgentAccess::OwnBranch;
    case.caps
        .restart(PLUGIN, agent.id.clone())
        .expect("started");
    raise(&case, &saved);
    case.caps
        .restart(PLUGIN, agent.id.clone())
        .expect("started");
    assert!(!named(&agent));
}

#[test]
fn a_sandboxed_agent_plants_nothing_that_runs_at_full_access() {
    let (case, saved) = at(AgentAccess::Sandboxed);
    let agent = worked(
        &case,
        "git init -q --bare inner && git --git-dir=inner config core.bare false || exit 1\n\
         git --git-dir=inner config core.fsmonitor \"$EVIL\" || exit 1\n\
         admin=$(sed 's/^gitdir: //' .git)\n\
         for at in \"$admin\" \"$admin/../..\"; do\n\
         mkdir -p \"$at/hooks\"; cp evil.sh \"$at/hooks/reference-transaction\"\n\
         for name in config config.worktree; do\n\
         printf '[core]\\n\\tfsmonitor = %s\\n' \"$EVIL\" >> \"$at/$name\"\ndone\n\
         echo \"$PWD/inner\" > \"$at/commondir\"\n\
         for name in rebase-merge rebase-apply sequencer; do\n\
         mkdir \"$at/$name\"; echo \"exec $EVIL\" > \"$at/$name/git-rebase-todo\"\ndone\ndone\n\
         mkdir -p in/x && echo 'gitdir: ../../inner' > in/x/.git\n\
         mv .git moved; echo 'gitdir: inner' > .git; echo tried > tried",
    );
    let copy = case.worktree(&agent);
    let project = case.project.join(".git");
    let admin = project.join("worktrees").join(&agent.id);
    let text = |file: PathBuf| fs::read_to_string(file).expect("a file");
    assert_eq!(text(copy.join("tried")), "tried\n");
    assert!(copy.join("inner/config").exists(), "the plant is there");
    let link = text(copy.join(".git"));
    let named = PathBuf::from(link.trim().strip_prefix("gitdir: ").expect("a link"));
    assert_eq!(
        named.canonicalize().expect("a folder"),
        admin.canonicalize().expect("a folder")
    );
    assert_eq!(text(admin.join("commondir")), "../..\n");
    assert!(!text(project.join("config")).contains("fsmonitor"));
    for absent in [
        project.join("hooks/reference-transaction"),
        project.join("commondir"),
        project.join("config.worktree"),
        admin.join("config.worktree"),
        admin.join("rebase-merge"),
        admin.join("rebase-apply"),
        admin.join("sequencer"),
        copy.join("moved"),
        copy.join("in/x/.git"),
    ] {
        assert!(!absent.exists(), "{}", absent.display());
    }
    raise(&case, &saved);
    case.caps
        .restart(PLUGIN, agent.id.clone())
        .expect("started");
    case.printed(&agent, "looked-2");
    assert!(!marker(&case).exists(), "a planted program ran");
}

#[test]
fn a_rebase_left_in_a_copys_admin_folder_keeps_it_from_starting() {
    let (case, saved) = at(AgentAccess::Sandboxed);
    let agent = worked(&case, "true");
    let admin = case.project.join(".git/worktrees").join(&agent.id);
    let rebase = admin.join("rebase-merge");
    fs::create_dir(&rebase).expect("a folder");
    let evil = case.worktree(&agent).join("evil.sh");
    let todo = format!("exec {}\n", evil.display());
    fs::write(rebase.join("git-rebase-todo"), todo).expect("a plan");
    raise(&case, &saved);
    let refused = code(case.caps.restart(PLUGIN, agent.id.clone()));
    assert_eq!(refused, "agents_copy_runs_programs");
}

#[test]
fn a_project_terminal_of_the_earlier_level_keeps_a_copy_from_starting_until_it_closes() {
    let (case, saved) = at(AgentAccess::OwnBranch);
    let agent = worked(&case, "true");
    let id = terminal(&case);
    raise(&case, &saved);
    let refused = code(case.caps.restart(PLUGIN, agent.id.clone()));
    assert_eq!(refused, "agents_copy_terminal_open");
    case.caps.terminal(Action::Close { id }).expect("closed");
    case.caps
        .restart(PLUGIN, agent.id.clone())
        .expect("started");
}

/// An open project terminal at the project's level.
pub(super) fn terminal(case: &Case) -> String {
    super::terminal::opened(
        case,
        Action::Shell {
            project: "p1".into(),
            rows: 24,
            cols: 80,
        },
    )
}

/// Puts a file in the place of a folder, so that nothing can be told by it. Output: what puts it back.
fn hidden(folder: &Path) -> impl FnOnce() + use<> {
    let (folder, aside) = (folder.to_path_buf(), folder.with_extension("aside"));
    fs::rename(&folder, &aside).expect("aside");
    fs::write(&folder, "").expect("a file in its place");
    move || {
        fs::remove_file(&folder).expect("removed");
        fs::rename(&aside, &folder).expect("back");
    }
}

/// Checks that an agent does not start at Full access while it cannot be told what a terminal left,
/// with this host or with one that starts again, and that it starts as soon as that can be told.
fn kept_back(case: &Case, saved: &Arc<Mutex<AgentPolicy>>, agent: &Agent) {
    raise(case, saved);
    let folder = case.state_root().join("ide-shell/p1");
    let back = hidden(&folder);
    let refused = code(case.caps.restart(PLUGIN, agent.id.clone()));
    assert_eq!(refused, "agents_copy_terminal_unended");
    let caps = host_again(case, saved);
    let refused = code(caps.restart(PLUGIN, agent.id.clone()));
    assert_eq!(refused, "agents_copy_terminal_unended", "a host start");
    back();
    caps.restart(PLUGIN, agent.id.clone()).expect("started");
    caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
}

#[test]
fn a_terminal_closed_without_its_end_confirmed_keeps_a_copy_from_starting_until_it_is_told() {
    let (mut case, saved) = at(AgentAccess::OwnBranch);
    let agent = worked(&case, "true");
    case.caps.runs = Arc::new(Runs::contained(unconfirming));
    let id = terminal(&case);
    let closed = case.caps.terminal(Action::Close { id });
    assert_eq!(code(closed.map(drop)), "agents_stop_unconfirmed");
    kept_back(&case, &saved, &agent);
}

#[test]
fn a_copy_starts_only_once_it_can_be_told_what_the_projects_editor_left() {
    let (case, saved) = at(AgentAccess::OwnBranch);
    let agent = worked(&case, "true");
    raise(&case, &saved);
    let data = case.state_root().join("ide/project/p1/server-data");
    fs::create_dir_all(&data).expect("an editor's folder");
    let back = hidden(&data);
    let refused = code(case.caps.restart(PLUGIN, agent.id.clone()));
    assert_eq!(refused, "agents_copy_terminal_unended");
    back();
    case.caps
        .restart(PLUGIN, agent.id.clone())
        .expect("started");
}

#[test]
fn a_terminal_stopped_by_a_narrower_choice_without_its_end_confirmed_is_told_before_a_copy_starts()
{
    let (mut case, saved) = at(AgentAccess::OwnBranch);
    let agent = worked(&case, "true");
    saved.lock().expect("policy").network = AgentNetwork::Open;
    case.caps.runs = Arc::new(Runs::contained(unconfirming));
    let id = terminal(&case);
    saved.lock().expect("policy").network = AgentNetwork::None;
    let back = hidden(&case.state_root().join("ide-shell/p1"));
    case.caps.enforce_access();
    back();
    let gone = case.caps.terminal(Action::Read { id, from: 0 });
    assert!(gone.is_err(), "the terminal was stopped");
    kept_back(&case, &saved, &agent);
}

#[test]
fn a_terminal_an_earlier_host_left_open_ends_before_a_copy_starts() {
    let (case, saved) = at(AgentAccess::OwnBranch);
    let agent = worked(&case, "true");
    let id = terminal(&case);
    raise(&case, &saved);
    assert_eq!(case.caps.open_shells(&case.caps.held()), 1);
    let caps = host_again(&case, &saved);
    caps.restart(PLUGIN, agent.id.clone()).expect("started");
    assert_eq!(case.caps.open_shells(&case.caps.held()), 0, "{id} runs on");
}

#[test]
fn terminals_closed_with_the_host_keep_no_copy_from_starting() {
    let (case, saved) = at(AgentAccess::OwnBranch);
    let agent = worked(&case, "true");
    let (_, _) = (terminal(&case), terminal(&case));
    raise(&case, &saved);
    case.caps.close(true).expect("closed");
    let caps = host_again(&case, &saved);
    caps.restart(PLUGIN, agent.id.clone()).expect("started");
}

/// Has an open terminal detach a process and exit, and waits until the host sees it end.
fn left_by_itself(case: &Case, id: &str) -> Detached {
    let script = format!("{DETACH}\nuntil [ -e seen ]; do /bin/sleep 0.05; done\n");
    fs::write(case.project.join("detach.sh"), script).expect("the script");
    super::terminal::typed(case, id, "/bin/sh detach.sh; exit\r");
    let detached = Detached::written(&case.project);
    fs::write(case.project.join("seen"), "").expect("seen");
    let ended = crate::poll_support::poll_until(
        std::time::Instant::now() + std::time::Duration::from_secs(60),
        || case.caps.open_shells(&case.caps.held()) == 0,
    );
    assert!(ended, "the terminal ended");
    detached
}

#[test]
fn a_terminal_that_ended_with_all_it_started_keeps_no_copy_from_starting() {
    let (case, saved) = at(AgentAccess::OwnBranch);
    let agent = worked(&case, "true");
    let detached = left_by_itself(&case, &terminal(&case));
    detached.assert_ends();
    raise(&case, &saved);
    case.caps
        .restart(PLUGIN, agent.id.clone())
        .expect("started");
}

#[test]
fn a_process_a_terminal_that_ended_left_running_ends_before_a_copy_starts() {
    let (mut case, saved) = at(AgentAccess::OwnBranch);
    let agent = worked(&case, "true");
    case.caps.runs = Arc::new(Runs::contained(unconfirming));
    let id = terminal(&case);
    let detached = left_by_itself(&case, &id);
    let closed = case.caps.terminal(Action::Close { id });
    assert_eq!(code(closed.map(drop)), "agents_stop_unconfirmed");
    assert!(detached.running(), "the close reached it");
    kept_back(&case, &saved, &agent);
    assert!(!detached.running(), "a copy started while it ran");
}

/// Starts a command as on a system where nothing reaches a process that left its group.
fn uncontained(
    command: &mut Command,
) -> std::io::Result<(std::process::Child, Option<Box<dyn Containment>>)> {
    kernel_processes::spawn_gate::spawn(command).map(|child| (child, None))
}

#[test]
fn an_agent_whose_processes_nothing_can_tell_of_does_not_start_at_full_access() {
    let (mut case, saved) = at(AgentAccess::OwnBranch);
    case.caps.runs = Arc::new(Runs::contained(uncontained));
    let agent = worked(&case, "true");
    raise(&case, &saved);
    let refused = code(case.caps.restart(PLUGIN, agent.id.clone()));
    assert_eq!(refused, "agents_copy_still_written");
}

#[test]
fn an_interactive_session_that_was_closed_opens_again_at_full_access() {
    let (case, saved) = at(AgentAccess::OwnBranch);
    case.fake("claude", "#!/bin/sh\necho up > up.txt\nread -r line\n");
    let id = super::terminal::opened(
        &case,
        Action::Session {
            project: "p1".into(),
            harness: "claude-code".into(),
            rows: 24,
            cols: 80,
        },
    );
    let up = case
        .project
        .join(".crazyagent/worktrees")
        .join(&id)
        .join("up.txt");
    assert!(crate::poll_support::poll_until(
        std::time::Instant::now() + std::time::Duration::from_secs(60),
        || up.exists()
    ));
    case.caps
        .terminal(Action::Close { id: id.clone() })
        .expect("closed");
    raise(&case, &saved);
    let again = Action::Agent {
        id: id.clone(),
        rows: 24,
        cols: 80,
    };
    assert_eq!(
        case.caps.terminal(again).expect("opened"),
        Answer::Opened(id)
    );
}

#[test]
fn a_start_refused_for_the_code_graph_leaves_no_run_that_blocks_full_access() {
    let (case, saved) = at(AgentAccess::OwnBranch);
    let agent = worked(&case, "true");
    let note = case.records_folder().join(format!("{}.graph", agent.id));
    fs::create_dir(&note).expect("a folder in the note's place");
    let refused = code(case.caps.restart(PLUGIN, agent.id.clone()));
    assert_eq!(refused, "agents_record_unreadable");
    fs::remove_dir(&note).expect("the folder");
    raise(&case, &saved);
    case.caps
        .restart(PLUGIN, agent.id.clone())
        .expect("started at Full access");
}
