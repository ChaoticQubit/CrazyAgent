use super::*;

/// Every event git's hook manual names.
const EVENTS: [&str; 28] = [
    "applypatch-msg",
    "pre-applypatch",
    "post-applypatch",
    "pre-commit",
    "pre-merge-commit",
    "prepare-commit-msg",
    "commit-msg",
    "post-commit",
    "pre-rebase",
    "post-checkout",
    "post-merge",
    "pre-push",
    "pre-receive",
    "update",
    "proc-receive",
    "post-receive",
    "post-update",
    "reference-transaction",
    "push-to-checkout",
    "pre-auto-gc",
    "post-rewrite",
    "sendemail-validate",
    "fsmonitor-watchman",
    "p4-changelist",
    "p4-prepare-changelist",
    "p4-post-changelist",
    "p4-pre-submit",
    "post-index-change",
];

/// A project whose settings name a hook for every event, and the file each run of it adds to.
struct Hooked {
    case: Case,
    mark: PathBuf,
}

impl Hooked {
    /// Gives a project its hooks. Inputs: their names, the file below the git folder that holds
    /// them and the settings that lead git there. Output: the project, or none, with the reason
    /// printed, where the owner's git runs no configured hook.
    fn new(names: &[&str], file: &str, leading: &[(&str, &str)]) -> Option<Self> {
        let case = Case::new();
        let mark = case.project.join("ran");
        let mut text = String::new();
        for name in names {
            let quoted = name.replace('\\', "\\\\").replace('"', "\\\"");
            text.push_str(&format!("[hook \"{quoted}\"]\n"));
            text.push_str(&format!("\tcommand = echo x >> '{}'\n", mark.display()));
            for event in EVENTS {
                text.push_str(&format!("\tevent = {event}\n"));
            }
        }
        let git_dir = case.project.join(".git");
        for (key, value) in leading {
            let key = key.replace("{git}", git_dir.to_str().expect("utf-8"));
            git(&case.project, &["config", &key, value]);
        }
        let file = git_dir.join(file);
        let had = fs::read_to_string(&file).unwrap_or_default();
        fs::write(&file, had + &text).expect("the hooks");
        let hooked = Self { case, mark };
        git(&hooked.case.project, &["update-ref", "refs/x/one", "HEAD"]);
        if !hooked.mark.exists() {
            eprintln!("skipped: this computer's git runs no configured hook");
            return None;
        }
        fs::remove_file(&hooked.mark).expect("removed");
        Some(hooked)
    }

    fn quiet(&self, step: &str) {
        assert!(!self.mark.exists(), "a hook ran at {step}");
    }

    /// Starts an agent and takes it through each step the app's own git has a part in.
    fn walked(&self) {
        let case = &self.case;
        let agent = finished(case);
        self.quiet("start");
        let id = || agent.id.clone();
        let shown = shown(case, &agent);
        self.quiet("diff");
        let taken = case
            .caps
            .accept(PLUGIN, id(), shown.clone(), "agent: work".into());
        taken.expect("accepted");
        self.quiet("accept");
        case.caps.undo(PLUGIN, id()).expect("undone");
        self.quiet("undo");
        fs::write(case.project.join("mine.txt"), "mine\n").expect("a file");
        let owned = case
            .caps
            .commit_owner_files(PLUGIN, "p1".into(), "mine".into());
        owned.expect("the owner's commit");
        self.quiet("the owner's commit");
        case.caps.update(PLUGIN, id()).expect("updated");
        self.quiet("update");
        let shown = super::shown(case, &agent);
        case.caps.discard(PLUGIN, id(), shown).expect("discarded");
        self.quiet("discard");
        case.caps.restore(PLUGIN, id()).expect("restored");
        self.quiet("restore");
        let shown = super::shown(case, &agent);
        case.caps.discard(PLUGIN, id(), shown).expect("discarded");
        case.caps.remove(PLUGIN, id()).expect("removed");
        self.quiet("remove");
    }
}

#[test]
fn no_hook_the_projects_settings_name_runs_from_start_to_removal() {
    let names = ["plain", "dot.ted", "sp ace\"q\\b", "Case", ""];
    if let Some(hooked) = Hooked::new(&names, "config", &[]) {
        hooked.walked();
    }
}

#[test]
fn no_hook_of_an_included_file_runs_from_start_to_removal() {
    let leading = [("include.path", "shared.inc")];
    if let Some(hooked) = Hooked::new(&["shared"], "shared.inc", &leading) {
        hooked.walked();
    }
}

#[test]
fn no_hook_of_a_file_included_for_some_folders_or_branches_runs_from_start_to_removal() {
    let leading = [
        ("includeIf.gitdir:{git}.path", "shared.inc"),
        ("includeIf.gitdir:{git}/worktrees/**.path", "shared.inc"),
        ("includeIf.onbranch:agent/**.path", "shared.inc"),
    ];
    if let Some(hooked) = Hooked::new(&["shared"], "shared.inc", &leading) {
        hooked.walked();
    }
}

#[test]
fn no_hook_of_the_projects_own_worktree_settings_runs_from_start_to_removal() {
    let leading = [("extensions.worktreeConfig", "true")];
    if let Some(hooked) = Hooked::new(&["shared"], "config.worktree", &leading) {
        hooked.walked();
    }
}

#[test]
fn a_hook_whose_name_git_cannot_be_told_refuses_a_start_before_anything_is_made() {
    let Some(hooked) = Hooked::new(&["a=b"], "config", &[]) else {
        return;
    };
    let refused = hooked.case.start().expect_err("refused");
    let code = "agents_repo_runs_programs".to_owned();
    assert_eq!(refused, Refusal::Failed { code });
    hooked.quiet("start");
    let branches = git(&hooked.case.project, &["for-each-ref", "refs/heads"]);
    assert_eq!(branches.lines().count(), 1, "{branches}");
    assert!(!hooked.case.project.join(".git/worktrees").exists());
}

/// The hook is named once the agent works. Each refusal comes before the agent is stopped and
/// before a file of its copy goes.
#[test]
fn a_hook_whose_name_git_cannot_be_told_stops_no_agent_and_removes_no_copy() {
    let case = Case::new();
    let agent = finished(&case);
    let shown = shown(&case, &agent);
    let named = || git(&case.project, &["config", "hook.a=b.command", "true"]);
    named();
    let code = "agents_repo_runs_programs";
    case.lands_nothing(&agent, &shown, code);
    git(&case.project, &["config", "--unset", "hook.a=b.command"]);
    case.removes_nothing(&agent, shown, code, || drop(named()));
}

/// The names of the files left out of the first commit are not written for one that is refused.
#[test]
fn a_refused_first_commit_leaves_the_exclude_file_as_it_was() {
    let case = Case::new();
    case.without_a_commit();
    git(&case.project, &["config", "hook.a=b.command", "true"]);
    case.commits_nothing("agents_repo_runs_programs");
}

/// The program is refused before the first run that writes, so no branch is left of the start.
#[test]
fn a_filter_of_the_project_refuses_a_start_before_anything_is_made() {
    let case = Case::new();
    git(&case.project, &["config", "filter.x.smudge", "cat"]);
    let refused = case.start().expect_err("refused");
    let code = "agents_repo_runs_programs".to_owned();
    assert_eq!(refused, Refusal::Failed { code });
    assert!(!case.project.join(".git/worktrees").exists());
    assert!(!case.project.join(".git/logs/refs/heads/agent").exists());
}

/// The settings are read, a hook is added to them, and only then does git write: it may start no
/// program but itself, so the hook stops the run and leaves nothing.
#[cfg(target_os = "macos")]
#[test]
fn a_hook_added_after_the_settings_were_read_does_not_run() {
    let case = Case::new();
    let root = &case.project;
    let git_of = case.caps.git(root);
    let keep = |id: &str| landing::Verb::KeepRef {
        kind: landing::RefKind::Discarded,
        id: id.repeat(32),
        new: head(&case),
    };
    git_of.run(&keep("a")).expect("ran").ok().expect("kept");
    let mark = root.join("ran");
    let perl = root.join("late.pl");
    let made = format!("open(my $f, '>>', '{}');\n", mark.display());
    fs::write(&perl, made).expect("a script");
    let shell = format!("echo x >> '{}'", mark.display());
    let shim = format!("/usr/bin/perl {}", perl.display());
    git(
        root,
        &["config", "hook.late.event", "reference-transaction"],
    );
    for command in [shell, shim] {
        git(root, &["config", "hook.late.command", &command]);
        let late = git_of.run(&keep("b")).expect("ran").ok();
        assert!(!mark.exists(), "the hook ran: {command}");
        assert_eq!(late, Err("agents_git_failed"));
    }
    git(root, &["update-ref", "refs/x/one", "HEAD"]);
    assert!(mark.exists(), "the owner's own git runs it");
    fs::remove_file(&mark).expect("removed");
    let again = case.caps.git(root).run(&keep("b")).expect("ran").ok();
    again.expect("kept once its name is read");
    assert!(!mark.exists());
}
