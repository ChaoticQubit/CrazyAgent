use std::fs;
use std::path::{Path, PathBuf};

use sdk::generated::agents::{Agent, Landing, LandingMode, Provide};

use crate::agents::land::putback_tests::{accept, code, finished, on_disk, put};
use crate::agents::tests::{Case, PLUGIN, git, policy};
use crate::project_policy::new_project_policy;

const MODES: [LandingMode; 2] = [LandingMode::Squash, LandingMode::Merge];
const OUTSIDE: &str = "agents_merged_other_work";
const TOO_MANY: &str = "agents_merges_too_many";
const UNREADABLE: &str = "agents_merges_unreadable";

/// Every kind of copy an agent has, one that shares the project's git folder and one with its
/// own, under every kind of commit the owner can choose.
fn each(row: impl Fn(&Case, LandingMode, &str)) {
    for own in [false, true] {
        for mode in MODES {
            let case = match own {
                true => policy::under(new_project_policy()).0,
                false => Case::new(),
            };
            save(&case, None, mode);
            row(&case, mode, &format!("own {own} {mode:?}"));
        }
    }
}

fn save(case: &Case, branch: Option<&str>, mode: LandingMode) {
    let branch = branch.map(str::to_owned);
    let landing = Landing { branch, mode };
    let saved = case.caps.save_landing(PLUGIN, "p1".into(), landing);
    saved.expect("saved");
}

/// Adds a branch with one commit that no other branch has. Output: the commit.
fn side(case: &Case, name: &str) -> String {
    let on = git(&case.project, &["branch", "--show-current"]);
    git(&case.project, &["checkout", "-q", "-b", name]);
    let commit = moved_on(case, &format!("{name}.txt"));
    git(&case.project, &["checkout", "-q", &on]);
    commit
}

/// Commits one new file on the branch the project is on. Output: the commit.
fn moved_on(case: &Case, file: &str) -> String {
    put(&case.project, file, "theirs\n");
    git(&case.project, &["add", file]);
    git(&case.project, &["commit", "-qm", &format!("add {file}")]);
    git(&case.project, &["rev-parse", "HEAD"])
}

/// Runs git in a copy as an agent that calls it by its full path.
fn run(copy: &Path, args: &[&str]) -> String {
    let named = ["-c", "user.name=Agent", "-c", "user.email=a@x.invalid"];
    git(copy, &[&named[..], args].concat())
}

fn own_step(copy: &Path, file: &str) {
    put(copy, file, "mine\n");
    run(copy, &["add", "-A"]);
    run(copy, &["commit", "-qm", &format!("own step {file}")]);
}

fn merges(copy: &Path, commits: &[&str]) {
    let merge = ["merge", "-q", "--no-ff", "--no-edit"];
    run(copy, &[&merge[..], commits].concat());
}

/// An agent that made one commit and left one more file.
fn worked(case: &Case) -> (Agent, PathBuf) {
    let (agent, copy) = finished(case);
    own_step(&copy, "own.txt");
    put(&copy, "later.txt", "later\n");
    (agent, copy)
}

/// Every ref of the project, its files, and what git says of them.
fn state(case: &Case) -> (String, String, String, String) {
    let said = |args: &[&str]| git(&case.project, args);
    (
        said(&["for-each-ref"]),
        said(&["status", "--porcelain", "--branch"]),
        said(&["ls-files", "--stage"]),
        format!("{:?}", on_disk(&case.project)),
    )
}

fn refused(case: &Case, agent: &Agent, wanted: &str, what: &str) {
    let before = state(case);
    assert_eq!(accept(case, agent), Err(wanted.to_owned()), "{what}");
    assert_eq!(state(case), before, "{what}");
}

#[test]
fn work_that_merged_another_branch_is_refused_and_changes_nothing() {
    each(|case, _, what| {
        let other = side(case, "side");
        let (agent, copy) = worked(case);
        merges(&copy, &[&other]);
        refused(case, &agent, OUTSIDE, what);
    });
}

#[test]
fn activity_names_what_was_merged_once() {
    let case = Case::new();
    let other = side(&case, "side");
    let (agent, copy) = worked(&case);
    let said = "x\u{202e}".repeat(200);
    let merge = ["merge", "-q", "--no-ff", "-m"];
    for number in 1..=4 {
        let other = match number {
            1 => other.clone(),
            _ => side(&case, &format!("side{number}")),
        };
        run(
            &copy,
            &[&merge[..], &[&format!("{number}{said}"), &other]].concat(),
        );
    }
    let brought = git(&case.project, &["rev-parse", "side4"]);
    for _ in 0..2 {
        refused(&case, &agent, OUTSIDE, "refused");
    }
    let told = case.caps.activity(PLUGIN, "p1".into(), 0).expect("rows");
    let rows = told.items.iter().filter(|row| row.kind == "not_accepted");
    let rows: Vec<&str> = rows.map(|row| row.text.as_str()).collect();
    let [row] = rows[..] else {
        panic!("{rows:?}");
    };
    assert!(row.contains("\"4xxx"), "{row}");
    assert!(
        row.contains(&format!("(brought in {})", &brought[..8])),
        "{row}"
    );
    assert!(row.contains("and 2 more merges"), "{row}");
    assert!(row.contains("Nothing in your project was changed"), "{row}");
    assert!(!row.contains('\u{202e}'), "{row}");
}

#[test]
fn a_merge_whose_files_were_thrown_away_is_refused_too() {
    each(|case, _, what| {
        let other = side(case, "side");
        let (agent, copy) = worked(case);
        let ours = ["merge", "-q", "-s", "ours", "--no-edit", &other];
        run(&copy, &ours);
        assert!(!copy.join("side.txt").exists());
        refused(case, &agent, OUTSIDE, what);
    });
}

#[test]
fn a_merge_of_the_owners_branch_or_of_nothing_new_is_accepted() {
    each(|case, _, what| {
        let (agent, copy) = worked(case);
        let main = moved_on(case, "owner.txt");
        merges(&copy, &[&main]);
        own_step(&copy, "after.txt");
        accept(case, &agent).expect(what);
        for file in ["own.txt", "owner.txt", "after.txt", "later.txt"] {
            assert!(case.project.join(file).exists(), "{what} {file}");
        }
    });
}

#[test]
fn work_the_app_updated_from_the_owners_branch_is_accepted() {
    for mode in MODES {
        let case = policy::under(new_project_policy()).0;
        save(&case, None, mode);
        let (agent, copy) = worked(&case);
        moved_on(&case, "owner.txt");
        case.caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
        let updated = case.caps.update(PLUGIN, agent.id.clone());
        updated.expect("updated");
        assert!(copy.join("owner.txt").exists(), "{mode:?}");
        accept(&case, &agent).expect("accepted");
    }
}

#[test]
fn a_merge_is_measured_from_the_branch_the_work_goes_to_and_the_one_the_project_is_on() {
    each(|case, mode, what| {
        let stage = side(case, "stage");
        let (agent, copy) = worked(case);
        let main = moved_on(case, "owner.txt");
        merges(&copy, &[&main]);
        merges(&copy, &[&stage]);
        refused(case, &agent, OUTSIDE, what);
        save(case, Some("stage"), mode);
        accept(case, &agent).expect(what);
    });
}

#[test]
fn a_merge_the_owner_made_first_is_accepted() {
    each(|case, _, what| {
        let other = side(case, "side");
        let (agent, copy) = worked(case);
        merges(&copy, &[&other]);
        refused(case, &agent, OUTSIDE, what);
        let taken = ["-c", "user.name=Owner", "merge", "-q", "--no-edit", "side"];
        git(&case.project, &taken);
        accept(case, &agent).expect(what);
    });
}

#[test]
fn no_merge_hides_behind_another_or_on_another_branch_of_the_copy() {
    type Shape = fn(&Path, &str, &str);
    let shapes: [(&str, Shape); 4] = [
        ("below a merge of the owner's", |copy, side, main| {
            merges(copy, &[side]);
            own_step(copy, "between.txt");
            merges(copy, &[main]);
        }),
        ("one parent of many", |copy, side, main| {
            merges(copy, &[main, side]);
        }),
        ("another branch checked out", |copy, side, _| {
            run(copy, &["checkout", "-q", "-b", "feature"]);
            merges(copy, &[side]);
        }),
        ("no branch checked out", |copy, side, _| {
            run(copy, &["checkout", "-q", "--detach"]);
            merges(copy, &[side]);
        }),
    ];
    for (shape, merged) in shapes {
        each(|case, _, what| {
            let other = side(case, "side");
            let (agent, copy) = worked(case);
            let main = moved_on(case, "owner.txt");
            merged(&copy, &other, &main);
            refused(case, &agent, OUTSIDE, &format!("{shape} {what}"));
        });
    }
}

#[test]
fn a_graph_the_agent_shaped_hides_no_merge() {
    for shape in ["grafts", "shallow", "replace"] {
        each(|case, mode, what| {
            let other = side(case, "side");
            let (agent, copy) = worked(case);
            let base = git(&case.project, &["rev-parse", "main"]);
            merges(&copy, &[&other]);
            let merge = run(&copy, &["rev-parse", "HEAD"]);
            own_step(&copy, "after.txt");
            let own = copy.join(".git");
            let shares = !own.is_dir();
            let written = if shares {
                case.project.join(".git")
            } else {
                own
            };
            match shape {
                "grafts" => {
                    fs::create_dir_all(written.join("info")).expect("a folder");
                    let line = format!("{merge} {base}\n");
                    fs::write(written.join("info/grafts"), line).expect("a graft");
                }
                "shallow" => {
                    let line = format!("{merge}\n");
                    fs::write(written.join("shallow"), line).expect("a shallow file");
                }
                _ => drop(run(&copy, &["replace", "--graft", &merge, &base])),
            }
            let seen = run(&copy, &["rev-list", "--merges", "HEAD"]);
            assert_eq!(seen, "", "{shape} {what}");
            let wanted = match (shape, mode) {
                ("shallow", LandingMode::Merge) if shares => "agents_merge_needs_shared_history",
                _ => OUTSIDE,
            };
            refused(case, &agent, wanted, &format!("{shape} {what}"));
        });
    }
}

/// Takes a file of the repository away and checks that an accept of work that was shown before is
/// refused and changes nothing, then puts the file back.
fn refused_without(case: &Case, agent: &Agent, file: &Path, wanted: &str, what: &str) {
    let shown = case.caps.diff(PLUGIN, agent.id.clone(), 0);
    let tree = shown.expect("a diff").tree;
    let before = state(case);
    let aside = file.with_extension("aside");
    fs::rename(file, &aside).expect("taken out");
    let id = agent.id.clone();
    let accepted = case.caps.accept(PLUGIN, id, tree, "agent: work".into());
    fs::rename(&aside, file).expect("put back");
    let refused = accepted.map(|done| done.commit).map_err(code);
    assert_eq!(refused, Err(wanted.to_owned()), "{what}");
    assert_eq!(state(case), before, "{what}");
}

#[test]
fn commits_that_cannot_be_read_are_refused() {
    for new in [false, true] {
        let case = match new {
            true => policy::under(new_project_policy()).0,
            false => Case::new(),
        };
        let other = side(&case, "side");
        let (agent, copy) = worked(&case);
        merges(&copy, &[&other]);
        let merge = run(&copy, &["rev-parse", "HEAD"]);
        own_step(&copy, "after.txt");
        let (own, project) = (copy.join(".git"), case.project.join(".git"));
        let (objects, head, headless) = match own.is_dir() {
            true => (own.join("objects"), own.join("HEAD"), UNREADABLE),
            false => (
                project.join("objects"),
                project.join("worktrees").join(&agent.id).join("HEAD"),
                "agents_copy_unread",
            ),
        };
        let object = objects.join(&merge[..2]).join(&merge[2..]);
        refused_without(
            &case,
            &agent,
            &object,
            UNREADABLE,
            &format!("new {new}, a commit"),
        );
        refused_without(
            &case,
            &agent,
            &head,
            headless,
            &format!("new {new}, the head"),
        );
        refused(&case, &agent, OUTSIDE, &format!("new {new}, all there"));
    }
}

#[test]
fn more_commits_than_are_looked_through_are_refused() {
    let case = Case::new();
    let (agent, copy) = worked(&case);
    let branch = &agent.branch;
    let mut from = format!("from {}\n", run(&copy, &["rev-parse", "HEAD"]));
    let mut stream = String::new();
    for at in 0..=landing::merges::COMMITS_MAX {
        let head = format!("commit refs/heads/{branch}\ncommitter A <a@x.invalid> {at} +0000\n");
        stream.push_str(&format!("{head}data 0\n{from}\n"));
        from.clear();
    }
    let file = case.project.with_file_name("stream");
    fs::write(&file, stream).expect("a stream");
    let import = std::process::Command::new("/usr/bin/git")
        .args(["fast-import", "--quiet"])
        .current_dir(&copy)
        .stdin(fs::File::open(&file).expect("the stream"))
        .status();
    assert!(import.expect("git").success());
    refused(&case, &agent, TOO_MANY, "a squash");
}

#[test]
fn a_project_whose_own_history_is_cut_short_still_takes_work() {
    each(|case, _, what| {
        moved_on(case, "second.txt");
        let head = git(&case.project, &["rev-parse", "HEAD"]);
        let first = git(&case.project, &["rev-parse", "HEAD~1"]);
        fs::write(case.project.join(".git/shallow"), format!("{head}\n")).expect("cut short");
        let objects = case.project.join(".git/objects");
        fs::remove_file(objects.join(&first[..2]).join(&first[2..])).expect("not fetched");
        let (agent, copy) = worked(case);
        let main = moved_on(case, "owner.txt");
        merges(&copy, &[&main]);
        accept(case, &agent).expect(what);
    });
}

#[test]
fn work_that_merged_another_branch_is_refused_after_it_was_discarded_and_restored() {
    let case = policy::under(new_project_policy()).0;
    let other = side(&case, "side");
    let (agent, copy) = worked(&case);
    merges(&copy, &[&other]);
    let shown = case.caps.diff(PLUGIN, agent.id.clone(), 0).expect("a diff");
    let gone = case.caps.discard(PLUGIN, agent.id.clone(), shown.tree);
    gone.expect("discarded");
    let back = case.caps.restore(PLUGIN, agent.id.clone());
    back.expect("restored");
    refused(&case, &agent, OUTSIDE, "restored");
}
