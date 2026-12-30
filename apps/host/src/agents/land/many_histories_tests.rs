use std::cell::Cell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use sdk::generated::agents::{Agent, LandingMode, Provide};

use super::putback_tests::{Thing, accept, finished, on_disk, put};
use super::update_tests::{run, save, update};
use crate::agents::tests::{Case, PLUGIN, git, policy};
use crate::project_policy::new_project_policy;

const FILES: [&str; 3] = ["a.txt", "b.txt", "c.txt"];
/// The text of each file where a history begins.
const FIRST: &str = "0\n";
/// Histories whose lines one side put back are among these.
const SEEDS: [u64; 6] = [0, 14, 17, 24, 25, 29];
const STEPS: u64 = 14;

/// Numbers that are the same for the same seed.
struct Dice(Cell<u64>);

impl Dice {
    /// A number below `sides`.
    fn roll(&self, sides: u64) -> u64 {
        let next = self.0.get().wrapping_add(0x9e37_79b9_7f4a_7c15);
        self.0.set(next);
        let mixed = (next ^ (next >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        let mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        (mixed ^ (mixed >> 31)) % sides
    }

    fn file(&self) -> &'static str {
        FILES[usize::try_from(self.roll(3)).expect("a file")]
    }

    /// Writes one of a few texts to one of a few files, so the two sides often meet.
    fn edit(&self, folder: &Path) -> String {
        let file = self.file();
        let text = format!("{}\n", self.roll(4));
        put(folder, file, &text);
        format!("{file}={}", text.trim())
    }
}

/// Runs git as whoever works in a folder. Output: whether it ended well.
fn tried(folder: &Path, args: &[&str]) -> bool {
    let ran = Command::new("/usr/bin/git")
        .args(["-c", "user.name=Any", "-c", "user.email=any@x.invalid"])
        .args(args)
        .current_dir(folder)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output();
    ran.expect("git runs").status.success()
}

/// A plain repository that reads the project's and the copy's commits, in which git itself
/// merges.
struct Plain(PathBuf);

impl Plain {
    fn new(case: &Case, copy: &Path, number: u64) -> Self {
        let folder = case.project.with_file_name(format!("plain{number}"));
        std::fs::create_dir(&folder).expect("a folder");
        git(&folder, &["init", "-q", "."]);
        let mut borrowed = format!("{}\n", case.project.join(".git/objects").display());
        if copy.join(".git").is_dir() {
            borrowed += &format!("{}\n", copy.join(".git/objects").display());
        }
        put(&folder, ".git/objects/info/alternates", &borrowed);
        Self(folder)
    }

    /// Commits the files of a copy over some commits and has git merge a branch into that.
    /// Inputs: the copy, the commits and the branch's commit. Output: the files after it, none
    /// for a conflict, and how many newest commits the two shared.
    fn merges(&self, copy: &Path, over: &[&str], main: &str) -> (Option<Files>, usize) {
        let from = format!("--work-tree={}", copy.display());
        git(&self.0, &["--git-dir=.git", &from, "add", "-A", "."]);
        let tree = git(&self.0, &["write-tree"]);
        let mut words = vec!["commit-tree", "-m", "work", &tree];
        words.extend(over.iter().flat_map(|commit| ["-p", commit]));
        let work = run(&self.0, &words);
        git(&self.0, &["checkout", "-q", "-f", "--detach", &work]);
        git(&self.0, &["clean", "-qfdx"]);
        let shared = git(&self.0, &["merge-base", "--all", &work, main]);
        let clean = tried(&self.0, &["merge", "-q", "--no-edit", main]);
        let files = clean.then(|| on_disk(&self.0));
        git(&self.0, &["reset", "-q", "--hard"]);
        (files, shared.lines().count())
    }
}

type Files = BTreeMap<PathBuf, Thing>;

/// What the histories of a row came to, so that a row of nothing but one kind is seen.
#[derive(Debug, Default)]
struct Seen {
    updated: Cell<u32>,
    updated_after_own_merge: Cell<u32>,
    conflicts: Cell<u32>,
    landed: Cell<u32>,
    refused: Cell<u32>,
}

fn more(count: &Cell<u32>) {
    count.set(count.get() + 1);
}

/// One agent and its owner, who both change the same few files.
struct History<'a> {
    case: &'a Case,
    dice: Dice,
    agent: Agent,
    copy: PathBuf,
    plain: Plain,
    /// The commit the last update brought in, where the agent's own history does not say it.
    brought: Option<String>,
    merged: bool,
    told: Vec<String>,
}

impl History<'_> {
    fn main(&self) -> String {
        git(&self.case.project, &["rev-parse", "main"])
    }

    fn owner_edits(&mut self, branch: &str) {
        git(&self.case.project, &["checkout", "-q", branch]);
        let edit = self.dice.edit(&self.case.project);
        git(&self.case.project, &["add", "-A"]);
        let commit = ["commit", "-q", "--allow-empty", "-m", &edit];
        git(&self.case.project, &commit);
        git(&self.case.project, &["checkout", "-q", "main"]);
        self.told.push(format!("{branch} {edit}"));
    }

    fn owner_merges_side(&mut self) {
        let clean = tried(&self.case.project, &["merge", "-q", "--no-edit", "side"]);
        if !clean {
            git(&self.case.project, &["merge", "--abort"]);
        }
        self.told.push(format!("main merges side {clean}"));
    }

    fn agent_commits(&mut self) {
        run(&self.copy, &["add", "-A"]);
        run(&self.copy, &["commit", "-q", "--allow-empty", "-m", "own"]);
        self.told.push("agent commits".into());
    }

    fn agent_merges(&mut self, from: &str) {
        self.agent_commits();
        let commit = git(&self.case.project, &["rev-parse", from]);
        let side = ["ours", "theirs"][usize::try_from(self.dice.roll(2)).expect("a side")];
        let merge = ["merge", "-q", "--no-edit", "-X", side, &commit];
        let clean = tried(&self.copy, &merge);
        if !clean {
            run(&self.copy, &["merge", "--abort"]);
        }
        self.merged |= clean;
        self.told
            .push(format!("agent merges {from} {side} {clean}"));
    }

    /// Updates the agent and holds what is in its copy to what git makes of the same histories.
    /// Output: whether it was updated.
    fn updates(&mut self, seen: &Seen) -> bool {
        let main = self.main();
        let head = run(&self.copy, &["rev-parse", "HEAD"]);
        let mut over = vec![head.as_str()];
        over.extend(self.brought.as_deref());
        let (wanted, shared) = self.plain.merges(&self.copy, &over, &main);
        let before = on_disk(&self.copy);
        let done = update(self.case, &self.agent);
        let told = self.told.join(", ");
        let now = on_disk(&self.copy);
        match done {
            Ok(()) => {
                assert_eq!(Some(&now), wanted.as_ref(), "{told}");
                self.brought = self.copy.join(".git").is_dir().then_some(main);
                more(&seen.updated);
                if self.merged {
                    more(&seen.updated_after_own_merge);
                }
            }
            Err(code) => {
                assert_eq!(code, "agents_update_conflict", "{told}");
                assert_eq!(now, before, "{told}");
                assert!(wanted.is_none() || shared > 1, "{told}");
                more(&seen.conflicts);
            }
        }
        self.told.push(format!("update {}", now != before));
        wanted.is_some() && shared == 1
    }

    /// Accepts, after an update where one is asked for, and holds the project to what git makes
    /// of the same histories.
    fn lands(&mut self, seen: &Seen) {
        let main = self.main();
        let head = run(&self.copy, &["rev-parse", "HEAD"]);
        let mut over = vec![head.as_str()];
        over.extend(self.brought.as_deref());
        let (wanted, _) = self.plain.merges(&self.copy, &over, &main);
        let before = on_disk(&self.case.project);
        let told = self.told.join(", ");
        match accept(self.case, &self.agent) {
            Ok(_) => {
                assert_eq!(Some(on_disk(&self.case.project)), wanted, "{told}");
                more(&seen.landed);
            }
            Err(code) if code == "agents_accept_conflict" => {
                assert_eq!(on_disk(&self.case.project), before, "{told}");
                more(&seen.refused);
                if self.updates(seen) {
                    let files = on_disk(&self.copy);
                    match accept(self.case, &self.agent) {
                        Ok(_) => assert_eq!(on_disk(&self.case.project), files, "{told}"),
                        Err(code) => assert_eq!(code, "agents_merged_other_work", "{told}"),
                    }
                }
            }
            Err(code) => assert_eq!(code, "agents_merged_other_work", "{told}"),
        }
    }

    fn step(&mut self, seen: &Seen) {
        match self.dice.roll(10) {
            0 | 1 => self.owner_edits("main"),
            2 => self.owner_edits("side"),
            3 => self.owner_merges_side(),
            4 => {
                let edit = self.dice.edit(&self.copy);
                self.told.push(format!("agent {edit}"));
            }
            5 => {
                let file = self.dice.file();
                put(&self.copy, file, FIRST);
                self.told.push(format!("agent puts {file} back"));
            }
            6 => self.agent_commits(),
            7 => self.agent_merges("main"),
            8 => {
                let from = ["side", "main~1"][usize::try_from(self.dice.roll(2)).expect("one")];
                self.agent_merges(from);
            }
            _ => drop(self.updates(seen)),
        }
    }
}

/// Makes up the histories of agents of one kind and lands each. Input: whether a copy has a git
/// folder of its own.
fn many(own: bool) {
    let seen = Seen::default();
    let case = match own {
        true => policy::under(new_project_policy()).0,
        false => Case::new(),
    };
    for seed in SEEDS {
        for file in FILES {
            put(&case.project, file, FIRST);
        }
        git(&case.project, &["add", "-A"]);
        git(
            &case.project,
            &["commit", "-q", "--allow-empty", "-m", "next"],
        );
        git(&case.project, &["branch", "-f", "side", "main"]);
        let mode = [LandingMode::Squash, LandingMode::Merge][usize::from(seed % 2 == 1)];
        save(&case, None, mode);
        let (agent, copy) = finished(&case);
        case.caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
        put(&copy, &format!("own{seed}.txt"), "mine\n");
        let mut history = History {
            plain: Plain::new(&case, &copy, seed),
            case: &case,
            dice: Dice(Cell::new(seed)),
            agent,
            copy,
            brought: None,
            merged: false,
            told: vec![format!("own {own} {mode:?} seed {seed}")],
        };
        for _ in 0..STEPS {
            history.step(&seen);
        }
        history.lands(&seen);
    }
    println!("{seen:?}");
    for count in [
        &seen.updated,
        &seen.updated_after_own_merge,
        &seen.conflicts,
        &seen.landed,
        &seen.refused,
    ] {
        assert!(count.get() > 0, "{seen:?}");
    }
}

/// Whatever the two did, an update and an accept give what git's own merge of the two histories
/// gives, or say that there is a conflict and change nothing.
#[test]
fn many_histories_of_copies_that_share_the_git_folder_end_as_a_plain_merge() {
    many(false);
}

/// As above. Each commit an update brought in counts as merged by the agent, whose own history
/// an update leaves as it is.
#[test]
fn many_histories_of_copies_with_their_own_git_folder_end_as_a_plain_merge() {
    many(true);
}
