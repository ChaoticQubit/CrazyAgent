use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};

use super::{COMMITS_MAX, Outside, TOO_MANY, UNREADABLE, outside};
use crate::{BRANCH_INVALID, COMMIT_INVALID, Lease, OPTION_SHAPED, Prefix, TIPS_MAX, Verb, argv};

const MAIN: &str = "refs/heads/main";
const WORK: &str = "refs/heads/work";

/// A repository in a temp folder of its own, made by one `fast-import`.
struct Repo(PathBuf);

impl Repo {
    fn new(stream: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!(
            "landing-merges-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let folder = std::env::temp_dir().join(name);
        fs::create_dir_all(&folder).expect("a folder");
        let repo = Self(fs::canonicalize(folder).expect("a real path"));
        repo.git(&["init", "-q", "-b", "main"], "");
        repo.git(&["fast-import", "--quiet"], stream);
        repo
    }

    fn git(&self, words: &[&str], input: &str) -> String {
        let ran = self.ran(words, input);
        assert!(ran.0, "{words:?} {}", String::from_utf8_lossy(&ran.1));
        String::from_utf8(ran.1).expect("text").trim().to_owned()
    }

    fn ran<W: AsRef<std::ffi::OsStr>>(&self, words: &[W], input: &str) -> (bool, Vec<u8>) {
        let mut git = Command::new("git")
            .args(words)
            .current_dir(&self.0)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("git starts");
        let mut to = git.stdin.take().expect("an input");
        std::io::Write::write_all(&mut to, input.as_bytes()).expect("given");
        drop(to);
        let done = git.wait_with_output().expect("git ends");
        (done.status.success(), done.stdout)
    }

    fn at(&self, name: &str) -> String {
        self.git(&["--no-replace-objects", "rev-parse", name], "")
    }

    /// What the merges of `tips` brought in that no `known` commit holds, by their subjects.
    fn outside(&self, tips: &[&str], known: &[&str]) -> Result<Vec<String>, &'static str> {
        let prefix = Prefix {
            repo: self.0.clone(),
            none: "/dev/null".to_owned(),
            hooks: Vec::new(),
        };
        let verb = Verb::OwnCommits {
            lease: None,
            tips: tips.iter().map(|tip| (*tip).to_owned()).collect(),
            known: known.iter().map(|name| self.at(name)).collect(),
        };
        let (done, out) = self.ran(&argv(&prefix, &verb)?, "");
        if !done {
            return Err("git failed");
        }
        Ok(outside(&out)?.into_iter().map(|one| one.subject).collect())
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// One commit of a `fast-import` stream. Inputs: its branch, its number, which is its mark and
/// its time, its subject, and the marks of its parents.
fn commit(branch: &str, mark: usize, subject: &str, parents: &[usize]) -> String {
    let mut text = format!(
        "commit refs/heads/{branch}\nmark :{mark}\ncommitter A <a@x.invalid> {mark} +0000\ndata {}\n{subject}\n",
        subject.len()
    );
    for (at, parent) in parents.iter().enumerate() {
        let word = if at == 0 { "from" } else { "merge" };
        text.push_str(&format!("{word} :{parent}\n"));
    }
    text.push('\n');
    text
}

/// `main` at 1, 2 and 3; `side` at 4 and 5 from 1; `work` from 1 as the rows say.
fn shaped(work: &[(usize, &str, &[usize])]) -> Repo {
    let mut stream = commit("main", 1, "first", &[]);
    for (branch, mark, parent) in [
        ("main", 2, 1),
        ("main", 3, 2),
        ("side", 4, 1),
        ("side", 5, 4),
    ] {
        stream.push_str(&commit(branch, mark, branch, &[parent]));
    }
    for (mark, subject, parents) in work {
        stream.push_str(&commit("work", *mark, subject, parents));
    }
    Repo::new(&stream)
}

type Work<'a> = &'a [(usize, &'a str, &'a [usize])];

#[test]
fn a_merge_passes_when_every_parent_after_its_first_is_known() {
    let rows: [(&str, Work<'_>, &[&str], &[&str]); 9] = [
        ("no merge", &[(10, "own", &[1])], &["main~2"], &[]),
        (
            "the owner's branch",
            &[(10, "own", &[1]), (11, "takes main", &[10, 3])],
            &["main"],
            &[],
        ),
        (
            "an older commit of the owner's branch",
            &[(10, "own", &[1]), (11, "takes main", &[10, 2])],
            &["main"],
            &[],
        ),
        (
            "a branch known beside it",
            &[(10, "own", &[1]), (11, "takes side", &[10, 5])],
            &["main", "side"],
            &[],
        ),
        (
            "another branch",
            &[(10, "own", &[1]), (11, "takes side", &[10, 5])],
            &["main"],
            &["takes side"],
        ),
        (
            "another branch below a merge of the owner's",
            &[
                (10, "takes side", &[1, 5]),
                (11, "own", &[10]),
                (12, "takes main", &[11, 3]),
            ],
            &["main"],
            &["takes side"],
        ),
        (
            "one parent of many",
            &[(10, "own", &[1]), (11, "takes both", &[10, 3, 5])],
            &["main"],
            &["takes both"],
        ),
        (
            "the owner's branch moved since",
            &[(10, "own", &[1]), (11, "takes main", &[10, 3])],
            &["main~1"],
            &["takes main"],
        ),
        (
            "itself merged into another branch",
            &[(10, "own", &[1]), (11, "onto side", &[5, 10])],
            &["main"],
            &["onto side"],
        ),
    ];
    for (what, work, known, wanted) in rows {
        let repo = shaped(work);
        assert_eq!(repo.outside(&[WORK], known).expect(what), wanted, "{what}");
    }
}

#[test]
fn every_tip_is_looked_through_and_the_newest_merge_is_first() {
    let repo = shaped(&[(10, "takes four", &[1, 4]), (11, "takes five", &[10, 5])]);
    let both = ["takes five", "takes four"];
    assert_eq!(repo.outside(&[MAIN, WORK], &["main"]).expect("read"), both);
    let head = repo.outside(&["HEAD"], &["main~2"]).expect("read");
    assert_eq!(head, Vec::<String>::new());
    repo.git(&["symbolic-ref", "HEAD", WORK], "");
    assert_eq!(repo.outside(&["HEAD"], &["main"]).expect("read"), both);
}

#[test]
fn a_graph_the_agent_shaped_hides_no_parent() {
    let work: Work<'_> = &[(10, "takes side", &[1, 5]), (11, "own", &[10])];
    for shape in ["shallow", "replace"] {
        let repo = shaped(work);
        let (merge, base) = (repo.at("work~1"), repo.at("main~2"));
        if shape == "shallow" {
            fs::write(repo.0.join(".git/shallow"), format!("{merge}\n")).expect("shaped");
        } else {
            repo.git(&["replace", "--graft", &merge, &base], "");
        }
        let seen = repo.git(&["rev-list", "--merges", "work"], "");
        assert_eq!(seen, "", "{shape}");
        let found = repo.outside(&[WORK], &["main"]).expect("read");
        assert_eq!(found, ["takes side"], "{shape}");
    }
}

#[test]
fn more_commits_than_the_bound_are_never_passed() {
    let mut stream = commit("main", 1, "first", &[]);
    stream.push_str(&commit("main", 2, "main", &[1]));
    let first = 10;
    for at in 0..=COMMITS_MAX {
        let below = if at == 0 { 1 } else { first + at - 1 };
        stream.push_str(&commit("work", first + at, "takes main", &[below, 2]));
    }
    let repo = Repo::new(&stream);
    let most = repo.outside(&["refs/heads/work"], &["main", "work~10000"]);
    assert_eq!(most, Ok(Vec::new()));
    assert_eq!(repo.outside(&[WORK], &["main"]), Err(TOO_MANY));
}

#[test]
fn a_commit_that_is_not_there_is_no_answer() {
    let repo = shaped(&[(10, "takes side", &[1, 5]), (11, "own", &[10])]);
    let gone = "1".repeat(40);
    assert_eq!(repo.outside(&[&gone], &["main"]), Err("git failed"));
    assert_eq!(
        repo.outside(&["refs/heads/gone"], &["main"]),
        Err("git failed")
    );
}

#[test]
fn a_listing_that_is_not_whole_is_refused() {
    let (one, two, three) = ("1".repeat(40), "2".repeat(40), "3".repeat(40));
    let merge = format!("commit {one}\n{three} {two}\0takes\n");
    let whole = format!("{merge}commit {two}\n\0side\n");
    let found = Outside {
        brought: vec![two.clone()],
        subject: "takes".to_owned(),
    };
    assert_eq!(outside(b""), Ok(Vec::new()));
    assert_eq!(outside(merge.as_bytes()), Ok(Vec::new()));
    assert_eq!(outside(whole.as_bytes()), Ok(vec![found]));
    for bad in [
        "\n".to_owned(),
        whole.trim_end().to_owned(),
        format!("{whole}{merge}"),
        format!("commit {one}\n"),
        format!("{one}\n{two}\0a\n"),
        format!("commit {one}\n{two}\n"),
        format!("commit {one}\n{two}  {three}\0a\n"),
        format!("commit {one}\n{two} short\0a\n"),
        format!("commit -{one}\n{two}\0a\n"),
        format!("warning: a word\n{whole}"),
    ] {
        assert_eq!(outside(bad.as_bytes()), Err(UNREADABLE), "{bad:?}");
    }
}

#[test]
fn the_walk_takes_checked_tips_and_full_commits_alone() {
    let prefix = Prefix {
        repo: PathBuf::from("/srv/project"),
        none: "/dev/null".to_owned(),
        hooks: Vec::new(),
    };
    let one = "1".repeat(40);
    let built = |tips: &[&str], known: &[&str]| {
        let named = |all: &[&str]| all.iter().map(|one| (*one).to_owned()).collect();
        let verb = Verb::OwnCommits {
            lease: Some(Lease {
                gitdir: PathBuf::from("/srv/project/.git/worktrees/a"),
                path: PathBuf::from("/srv/a"),
            }),
            tips: named(tips),
            known: named(known),
        };
        assert!(!verb.writes());
        let words = argv(&prefix, &verb)?;
        let words = words.into_iter().map(|word| word.into_string().unwrap());
        Ok::<Vec<String>, &str>(words.collect())
    };
    let words = built(&["HEAD", "refs/heads/agent/a"], &[&one]).unwrap();
    let wanted = [
        "-C",
        "/srv/a",
        "--shallow-file",
        "/dev/null",
        "rev-list",
        "--encoding=UTF-8",
        "--format=%P%x00%s",
        "--max-count=10001",
        "--end-of-options",
        "HEAD",
        "refs/heads/agent/a",
        &format!("^{one}"),
        "--",
    ];
    assert!(words.ends_with(&wanted.map(str::to_owned)), "{words:?}");
    let many = vec!["HEAD"; TIPS_MAX + 1];
    for (tips, known, wanted) in [
        (&["main"][..], &[&one[..]][..], COMMIT_INVALID),
        (&["refs/heads/a..b"], &[&one], BRANCH_INVALID),
        (&["refs/tags/a"], &[&one], COMMIT_INVALID),
        (&["--all"], &[&one], OPTION_SHAPED),
        (&["HEAD"], &["main"], COMMIT_INVALID),
        (&["HEAD"], &["--all"], OPTION_SHAPED),
        (&[], &[&one], crate::TOO_MANY),
        (&many, &[], crate::TOO_MANY),
    ] {
        assert_eq!(built(tips, known), Err(wanted), "{tips:?} {known:?}");
    }
}
