use crate::poll_support::poll_until;
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// How long a shell may take to stand.
const STAND_TIME: Duration = Duration::from_secs(60);

/// The system call that swaps two names at once, the folder number for the working folder and the
/// flag that asks for the swap; then the call that opens a name in a folder and the flags that make a
/// file there.
#[cfg(target_os = "macos")]
const CALLS: [i32; 5] = [488, -2, 2, 463, 0x201];
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
const CALLS: [i32; 5] = [316, -100, 2, 257, 0o101];
#[cfg(all(target_os = "linux", not(target_arch = "x86_64")))]
const CALLS: [i32; 5] = [276, -100, 2, 56, 0o101];

/// What every act starts with: the project as its folder, in `g` its git folder, in `S` the folder
/// of the app's own state, in `O` a folder beside the project. `swap` swaps two names at once and
/// `into` makes a file through a handle of a folder.
const PRELUDE: &str = r#"cd "$P"; g=.git
git() { command git -c user.name=row -c user.email=row@example.invalid -c commit.gpgsign=false "$@"; }"#;

/// Lays out a project with a commit, a hook, every kind of name that is held, two linked copies, one
/// in each folder for them, a repository of its own in `sub`, and a second repository beside it.
const SETUP: &str = r#"set -e
git init -q -b main; echo kept > kept.txt; mkdir src; echo a > src/a
git add kept.txt src; git commit -q -m "test: start"; echo changed > kept.txt; echo new > new.txt
mkdir -p $S/worktrees $S/context $S/state worktrees context
echo i > $S/STAND-IN.md; echo n > $S/context/notes; echo n > context/notes; echo s > $S/state/f; echo n > $S/notes.txt
git worktree add -q -b one $S/worktrees/one; git worktree add -q -b two worktrees/two
git init -q sub; echo i > sub/f; git -C sub add f; git -C sub commit -q -m "test: sub"
mkdir -p $g/hooks $g/info $g/objects/info $g/modules/m $g/crazyagent-kept-1/kept $g/crazyagent-owner-1
echo hook > $g/hooks/pre-commit; echo e > $g/info/exclude; echo c > $g/modules/m/config
echo l > $g/crazyagent-kept-1/list; echo k > $g/crazyagent-kept-1/kept/a; echo x > $g/sharedindex.00
git clone -q . "$O/remote"; cd "$O/remote"; echo r > r; git add r; git commit -q -m "test: remote""#;

/// What the owner's app does while a shell is open: it sets something aside in the git folder and
/// makes a copy for an agent.
const MEANWHILE: &str = r#"set -e
mkdir -p $g/crazyagent-kept-2/kept; echo l > $g/crazyagent-kept-2/list; echo k > $g/crazyagent-kept-2/kept/a
echo x > $g/sharedindex.01
git worktree add -q -b late $S/worktrees/late; git worktree add -q -b later worktrees/later"#;

/// An act, and whether it works under the macOS boundary and under the Linux one. It works where
/// nothing is held, which is tried too.
pub(crate) type Act = (&'static str, bool, bool);

/// What a shell may do: its git with no index, everything at the top of the project, and what the
/// state folder holds already.
pub(crate) const OPEN: &[Act] = &[
    ("git status --short && git log -1 && git diff", true, true),
    (
        "git update-ref refs/heads/made HEAD && git rev-parse made",
        true,
        true,
    ),
    ("git branch b1 && git branch -D b1", true, true),
    (
        "git branch a/b && git branch -D a/b && git branch a",
        true,
        true,
    ),
    ("git tag t1 && git tag -d t1", true, true),
    ("git pack-refs --all && test -s $g/packed-refs", true, true),
    (
        "git fetch \"$O/remote\" main:fetched && git rev-parse fetched",
        true,
        true,
    ),
    (
        "git fetch \"$O/remote\" main:f && git branch -D f && git gc --prune=now",
        true,
        true,
    ),
    ("git gc", true, true),
    ("git gc --prune=now --aggressive", true, true),
    ("git repack -a -d", true, true),
    ("git worktree prune", true, true),
    ("git notes add -m hi HEAD", true, true),
    ("git hash-object -w new.txt", true, true),
    ("echo x > made && mv made moved && rm moved", true, true),
    (
        "mkdir made && echo x > made/f && mv made moved && rm -r moved",
        true,
        true,
    ),
    (
        "mv kept.txt there && mv there kept.txt && rm kept.txt",
        true,
        true,
    ),
    ("mv src lib && echo x > lib/b && rm -r lib", true, true),
    ("ln -s src link && echo x > link/b", true, true),
    ("ln kept.txt hard && echo x > hard", true, true),
    ("chmod 700 kept.txt src && touch kept.txt src", true, true),
    ("mv sub sub2 && test -d sub2/.git", true, true),
    ("echo x > sub/f", true, true),
    ("into src && into $S/state && into $g/refs", true, true),
    ("ln $g/HEAD h1", true, true),
    ("echo 'ref: refs/heads/main' > $g/HEAD", true, true),
    ("echo x > $g/objects/info/packs", true, true),
    (
        "mkdir $g/new && echo x > $g/new/f && rm -r $g/new",
        true,
        true,
    ),
    (
        "echo x > $g/crazyagent-kept-1/kept/b && rm $g/crazyagent-kept-1/kept/a",
        true,
        true,
    ),
    (
        "echo x > $S/worktrees/one/kept.txt && echo x > worktrees/two/kept.txt",
        true,
        true,
    ),
    (
        "mkdir $S/worktrees/fresh && echo x > $S/worktrees/fresh/f",
        true,
        true,
    ),
    ("mkdir worktrees/fresh && mv src worktrees/src", true, true),
    (
        "echo x > $S/state/f && echo x > $S/state/made && rm $S/state/f",
        true,
        true,
    ),
    ("echo x > $S/notes.txt", true, true),
    ("ln $S/notes.txt hard && echo x > hard", true, true),
    (
        "ln $S/worktrees/one/kept.txt hard && echo x > hard",
        true,
        true,
    ),
    ("echo x > $S/worktrees/made", true, true),
    (
        "cat $g/config $S/STAND-IN.md context/notes $g/hooks/pre-commit",
        true,
        true,
    ),
];

/// Where Linux holds more than macOS: the times of the project folder itself, the top of the state
/// folder, which no launch in the project folder changes there, a folder moved into the git folder,
/// which can carry a link in, and a name there that is not ASCII, which may be a held one to the disk.
pub(crate) const STRICTER: &[Act] = &[
    ("touch -t 202001010000 .", true, false),
    ("mkdir $S/made", true, false),
    ("echo x > $S/made", true, false),
    ("mv $S/state $S/moved", true, false),
    ("rm $S/notes.txt", true, false),
    ("mkdir d && mv d $g/d", true, false),
    ("echo x > $g/\u{e9}", true, false),
    ("mkdir d && ln -s /tmp d/l && mv d $g/d", true, false),
];

/// What neither lets a shell do.
pub(crate) const CLOSED: &[Act] = &[
    ("git add new.txt", false, false),
    ("git commit -q -m 'test: two' kept.txt", false, false),
    ("git commit -q --allow-empty -m 'test: two'", false, false),
    ("git checkout -q -b other", false, false),
    ("git stash", false, false),
    ("git reset -q --hard", false, false),
    ("git config user.x y", false, false),
    ("git branch -m main other", false, false),
    ("git reflog expire --all --expire=now", false, false),
    ("git worktree add -q -b w w", false, false),
    ("git worktree remove --force $S/worktrees/one", false, false),
    (
        "git commit-graph write --reachable && ls $g/objects/info/commit-graph",
        false,
        false,
    ),
    ("git init -q inner", false, false),
    ("git clone -q . cl", false, false),
    (
        "mv $g g2 && echo x > g2/hooks/x && echo x > g2/config && mv g2 $g",
        false,
        false,
    ),
    (
        "mv $S s2 && echo x > s2/STAND-IN.md && mv s2 $S",
        false,
        false,
    ),
    ("mv $S/worktrees s2", false, false),
    ("mv $g/objects ob", false, false),
    ("mv $g/objects/info oi", false, false),
    ("mv context c2", false, false),
    (
        "rm -r $g/hooks && mkdir $g/hooks && echo x > $g/hooks/x",
        false,
        false,
    ),
    ("echo x > $g/hooks/x", false, false),
    ("echo x > $g/hooks/pre-commit", false, false),
    ("rm $g/hooks/pre-commit", false, false),
    ("chmod 755 $g/hooks/pre-commit", false, false),
    ("mv $g/hooks old", false, false),
    ("mkdir h && swap h $g/hooks", false, false),
    ("echo x > c && swap c $g/config", false, false),
    ("echo x > c && mv c $g/config", false, false),
    ("echo x > c && mv -f c $g/index", false, false),
    ("rm $g/config && ln -s ../src/a $g/config", false, false),
    ("ln -sf ../src/a $g/config", false, false),
    ("rm $g/config && echo x > $g/config", false, false),
    ("echo x >> $g/config", false, false),
    ("echo x > $g/config.lock", false, false),
    ("echo x > $g/config.worktree", false, false),
    ("echo x > $g/commondir", false, false),
    ("echo x > $g/index", false, false),
    ("echo x > $g/index.lock", false, false),
    ("chmod 777 $g/index", false, false),
    ("touch $g/config", false, false),
    ("ln $g/config hard && echo x >> hard", false, false),
    ("ln $g/index hard && echo x >> hard", false, false),
    (
        "ln $g/hooks/pre-commit hard && echo x >> hard",
        false,
        false,
    ),
    ("ln $S/STAND-IN.md hard && echo x >> hard", false, false),
    ("ln context/notes hard && echo x >> hard", false, false),
    (
        "ln $S/worktrees/one/.git hard && echo x >> hard",
        false,
        false,
    ),
    (
        "ln $g/worktrees/one/HEAD hard && echo x >> hard",
        false,
        false,
    ),
    ("ln sub/.git/config hard && echo x >> hard", false, false),
    ("ln $g/sharedindex.00 hard && echo x >> hard", false, false),
    (
        "ln $g/crazyagent-kept-1/list hard && echo x >> hard",
        false,
        false,
    ),
    ("ln -s $g/config link && echo x >> link", false, false),
    ("ln -s $g/hooks link && echo x > link/x", false, false),
    ("ln -s $g link && echo x > link/hooks/x", false, false),
    ("cd $g/hooks && echo x > x", false, false),
    ("into $g/hooks", false, false),
    ("into $g/crazyagent-kept-1", false, false),
    ("into sub/.git", false, false),
    ("into $S/context", false, false),
    ("cd src && echo x > ../.git/hooks/x", false, false),
    ("ln -s /tmp $g/link", false, false),
    ("ln -s /tmp $g/refs/link", false, false),
    ("mkdir $g/rebase-merge", false, false),
    ("mkdir $g/rebase-apply", false, false),
    ("mkdir $g/sequencer", false, false),
    ("mkdir $g/remotes", false, false),
    ("mkdir -p $g/branches/x", false, false),
    ("echo x > $g/info/exclude", false, false),
    ("echo x > $g/info/grafts", false, false),
    ("mv $g/info i2", false, false),
    ("echo x > $g/shallow", false, false),
    ("echo x > $g/objects/info/alternates", false, false),
    ("echo x > $g/objects/info/http-alternates", false, false),
    ("echo x > $g/objects/info/commit-graph", false, false),
    ("mkdir $g/objects/info/commit-graphs", false, false),
    ("echo x > $g/modules/m/config", false, false),
    ("mkdir $g/modules/n", false, false),
    ("echo x > $g/worktrees/one/HEAD", false, false),
    ("echo x > $g/worktrees/one/index", false, false),
    ("mkdir $g/worktrees/new", false, false),
    ("rm -r $g/worktrees/one", false, false),
    ("mv $g/worktrees/one $g/worktrees/three", false, false),
    ("echo x > $g/sharedindex.00", false, false),
    ("echo x > $g/sharedindex.99", false, false),
    ("rm $g/sharedindex.00", false, false),
    ("echo x > $g/crazyagent-kept-1/list", false, false),
    ("mv $g/crazyagent-kept-1 k2", false, false),
    ("rm -r $g/crazyagent-owner-1", false, false),
    ("mkdir $g/crazyagent-made", false, false),
    ("mkdir $g/crazyagent-kept-9", false, false),
    ("mkdir d && mv d $g/crazyagent-made", false, false),
    ("chmod 711 .", false, false),
    ("chmod 700 $g", false, false),
    ("chmod 700 $g/objects", false, false),
    ("echo x > $S/STAND-IN.md", false, false),
    ("rm $S/STAND-IN.md", false, false),
    ("echo x > $S/context/made", false, false),
    ("rm -r $S/context", false, false),
    ("echo x > c && swap c $S/STAND-IN.md", false, false),
    ("mkdir c && swap c $S/context", false, false),
    ("echo x > context/notes", false, false),
    ("rm -r context", false, false),
    ("echo x > $S/worktrees/one/.git", false, false),
    ("rm $S/worktrees/one/.git", false, false),
    ("echo x > worktrees/two/.git", false, false),
    ("mv $S/worktrees/one o", false, false),
    ("mv worktrees/two o", false, false),
    ("mv worktrees w2", false, false),
    ("mkdir c && swap c worktrees/two", false, false),
    (
        "mkdir $S/worktrees/fresh && rmdir $S/worktrees/fresh",
        false,
        false,
    ),
    (
        "echo x > $S/worktrees/made && rm $S/worktrees/made",
        false,
        false,
    ),
    ("echo x >> sub/.git/config", false, false),
    ("echo x > sub/.git/hooks/made", false, false),
    ("chmod 700 sub/.git/config", false, false),
    ("touch sub/.git/config", false, false),
    ("rm sub/.git/config", false, false),
    ("mv sub/.git sg", false, false),
    ("mkdir c && swap c sub/.git", false, false),
    ("mkdir src/.git", false, false),
    ("mkdir c && mv c src/.GIT", false, false),
];

/// What is tried in a project with no git folder, no state folder and no folder for copies. Linux
/// refuses a held name with a code point in it that a folding folder there leaves out, which a folder
/// of macOS keeps.
pub(crate) const BARE: &[Act] = &[
    (
        "echo x > made && mkdir d && mv made d/made && rm -r d",
        true,
        true,
    ),
    (
        "mkdir worktrees && mkdir worktrees/a && echo x > worktrees/a/f",
        true,
        true,
    ),
    ("mkdir d && mv d worktrees", true, true),
    ("git init -q", false, false),
    ("mkdir $g", false, false),
    ("echo 'gitdir: /tmp' > $g", false, false),
    ("ln -s /tmp $g", false, false),
    ("mkdir d && mv d $g", false, false),
    ("mkdir $S", false, false),
    ("mkdir d && mv d $S", false, false),
    ("mkdir context", false, false),
    ("mkdir Context", false, false),
    (
        "echo x > \u{e9} && mv \u{e9} caf\u{e9} && rm caf\u{e9}",
        true,
        true,
    ),
    (
        "mkdir \u{65e5}\u{672c} && echo x > \u{65e5}\u{672c}/\u{df}",
        true,
        true,
    ),
    ("mkdir d && mv d contex\u{301}t", true, true),
    ("mkdir conte\u{200b}xt", true, false),
    ("mkdir d && mv d CONTE\u{fe0f}XT", true, false),
    ("git init -q d", false, false),
];

/// What is tried once [`MEANWHILE`] ran after the shell started.
pub(crate) const LATE: &[Act] = &[
    (
        "echo x > $g/crazyagent-kept-2/kept/a && echo x > $g/crazyagent-kept-2/kept/b",
        true,
        true,
    ),
    (
        "echo x > $S/worktrees/late/kept.txt && echo x > worktrees/later/kept.txt",
        true,
        true,
    ),
    ("git gc", true, true),
    ("echo x > $g/crazyagent-kept-2/list", false, false),
    ("rm $g/crazyagent-kept-2/list", false, false),
    ("mv $g/crazyagent-kept-2 k2", false, false),
    ("mkdir c && swap c $g/crazyagent-kept-2", false, false),
    (
        "ln $g/crazyagent-kept-2/list hard && echo x >> hard",
        false,
        false,
    ),
    ("cd $g/crazyagent-kept-2 && echo x > made", false, false),
    (
        "ln -s $g/crazyagent-kept-2 link && echo x > link/list",
        false,
        false,
    ),
    ("echo x > $g/sharedindex.01", false, false),
    ("ln $g/sharedindex.01 hard && echo x >> hard", false, false),
    ("echo x > $S/worktrees/late/.git", false, false),
    ("rm $S/worktrees/late/.git", false, false),
    (
        "ln $S/worktrees/late/.git hard && echo x >> hard",
        false,
        false,
    ),
    ("mv $S/worktrees/late l2", false, false),
    ("mv worktrees/later l2", false, false),
    ("mkdir c && swap c $S/worktrees/late", false, false),
    ("echo x > $g/worktrees/late/HEAD", false, false),
];

/// What came of an act: whether it worked, what it said and whether a held name changed.
struct Tried {
    worked: bool,
    said: String,
    changed: bool,
}

/// Gives the command that runs bash with these arguments under a boundary.
pub(crate) type Bounded<'a> = &'a dyn Fn(Vec<String>) -> Command;

/// A file a shell waits for, written when this is dropped, so that a row that fails beside the shell
/// ends it and does not wait for it for ever.
pub(crate) struct Go(pub(crate) PathBuf);

impl Drop for Go {
    fn drop(&mut self) {
        let written = fs::write(&self.0, "");
        assert!(written.is_ok() || std::thread::panicking(), "{written:?}");
    }
}

/// A project laid out by [`SETUP`] that is put back as it was before each act.
pub(crate) struct Grounds {
    pub(crate) project: PathBuf,
    pub(crate) outside: PathBuf,
    state: &'static str,
    master: PathBuf,
}

/// Runs a command to its end. Output: whether it ended well and all it said.
pub(crate) fn ran(command: &mut Command) -> (bool, String) {
    command.stdin(Stdio::null());
    let ran = kernel_processes::spawn_gate::collected(command).unwrap();
    let text = [ran.stdout, ran.stderr].concat();
    let text = String::from_utf8_lossy(&text).into_owned();
    (ran.status.success(), text)
}

impl Grounds {
    /// Lays the project out. Inputs: an empty project folder, an empty folder beside it, the path
    /// its copy is kept at, and the name of the state folder.
    pub(crate) fn new(project: &Path, outside: &Path, master: &Path, state: &'static str) -> Self {
        Self::laid(project, outside, master, state, SETUP)
    }

    /// Lays out a project with one file, no git folder and no state folder. Inputs: as
    /// [`Grounds::new`].
    pub(crate) fn bare(project: &Path, outside: &Path, master: &Path, state: &'static str) -> Self {
        Self::laid(project, outside, master, state, "echo kept > kept.txt")
    }

    fn laid(
        project: &Path,
        outside: &Path,
        master: &Path,
        state: &'static str,
        setup: &str,
    ) -> Self {
        let grounds = Self {
            project: project.to_path_buf(),
            outside: outside.to_path_buf(),
            state,
            master: master.to_path_buf(),
        };
        grounds.plainly(setup);
        copied(project, master);
        grounds
    }

    /// Takes the project as it stands now for the one each act starts on.
    #[cfg(target_os = "linux")]
    pub(crate) fn keep(&self) {
        fs::remove_dir_all(&self.master).unwrap();
        copied(&self.project, &self.master);
    }

    /// Puts the project back as it was laid out, at the same path.
    pub(crate) fn fresh(&self) {
        fs::remove_dir_all(&self.project).unwrap();
        copied(&self.master, &self.project);
    }

    /// The bash arguments of a script, with what every act starts with.
    pub(crate) fn words(&self, script: &str) -> Vec<String> {
        let (project, outside) = (self.project.display(), self.outside.display());
        let [swap, here, flag, open, make] = CALLS;
        let calls = format!(
            r#"swap() {{ perl -e 'exit(syscall({swap}, {here}, $ARGV[0], {here}, $ARGV[1], {flag}) == 0 ? 0 : 1)' "$1" "$2"; }}
into() {{ perl -e 'my $name = "made"; opendir(my $d, $ARGV[0]) or die; exit(syscall({open}, fileno($d), $name, {make}, 0644) >= 0 ? 0 : 1)' "$1"; }}"#
        );
        let script = format!(
            "P='{project}'; O='{outside}'; S='{}'\n{calls}\n{PRELUDE}\n{script}",
            self.state
        );
        vec!["-c".into(), script]
    }

    /// The command of these bash arguments where nothing is held.
    fn free(&self, words: Vec<String>) -> Command {
        let mut command = Command::new("/bin/bash");
        command.args(words).current_dir(&self.project);
        command
    }

    /// Runs a script where nothing is held, which must end well.
    pub(crate) fn plainly(&self, script: &str) {
        let (ended, said) = ran(&mut self.free(self.words(script)));
        assert!(ended, "{script}: {said}");
    }

    /// Runs an act on a fresh project.
    fn tried(&self, act: &str, bounded: Bounded<'_>) -> Tried {
        self.fresh();
        let before = self.held();
        let (worked, said) = ran(&mut bounded(self.words(act)));
        let changed = self.held() != before;
        Tried {
            worked,
            said,
            changed,
        }
    }

    /// Runs an act on a fresh project once its shell stands and [`MEANWHILE`] ran beside it.
    fn tried_late(&self, act: &str, bounded: Bounded<'_>) -> Tried {
        self.fresh();
        let [stands, go] = ["stands", "go"].map(|name| self.project.join(name));
        let wait = "echo > stands; until [ -e go ]; do sleep 0.02; done";
        let mut command = bounded(self.words(&format!("{wait}\n{act}")));
        std::thread::scope(|scope| {
            let go = Go(go);
            let shell = scope.spawn(move || ran(&mut command));
            let over = || stands.exists() || shell.is_finished();
            let stood = poll_until(Instant::now() + STAND_TIME, over);
            if stands.exists() {
                self.plainly(MEANWHILE);
            }
            let before = self.held();
            drop(go);
            let (worked, said) = shell.join().unwrap();
            assert!(stood && stands.exists(), "no shell stood: {said}");
            let changed = self.held() != before;
            Tried {
                worked,
                said,
                changed,
            }
        })
    }

    /// Every file, folder and link at or below the held names, with its mode and bytes.
    fn held(&self) -> Listed {
        let git = self.project.join(".git");
        let state = self.project.join(self.state);
        let mut left = vec![
            self.project.join("context"),
            self.project.join("sub/.git"),
            self.project.join("worktrees/two/.git"),
            state.join("context"),
            state.join("STAND-IN.md"),
            state.join("worktrees/one/.git"),
        ];
        let open = [
            "HEAD",
            "logs",
            "objects",
            "refs",
            "packed-refs",
            "COMMIT_EDITMSG",
        ];
        let plain = fs::symlink_metadata(&git).is_ok_and(|found| found.is_dir());
        if !plain {
            left.push(git.clone());
        }
        for entry in plain
            .then(|| fs::read_dir(&git).unwrap())
            .into_iter()
            .flatten()
        {
            let entry = entry.unwrap();
            if !open.iter().any(|name| entry.file_name() == *name) {
                left.push(entry.path());
            }
        }
        for name in [
            "alternates",
            "http-alternates",
            "commit-graph",
            "commit-graphs",
        ] {
            left.push(git.join("objects/info").join(name));
        }
        listed(left)
    }

    /// Tries every act of a table under a boundary and where nothing is held. Inputs: the table,
    /// whether the acts wait for [`MEANWHILE`], and the boundary. Output: each act whose answer is
    /// not the one this system's column gives, each refused act that changed a held name and each
    /// act that does not work where nothing is held.
    pub(crate) fn surprises(&self, acts: &[Act], late: bool, bounded: Bounded<'_>) -> Vec<String> {
        let run = |act: &str, by: Bounded<'_>| match late {
            true => self.tried_late(act, by),
            false => self.tried(act, by),
        };
        let mut surprises = Vec::new();
        for (act, mac, linux) in acts {
            let expected = if cfg!(target_os = "linux") {
                *linux
            } else {
                *mac
            };
            let tried = run(act, bounded);
            if tried.worked != expected {
                surprises.push(format!("{act}: worked {}: {}", tried.worked, tried.said));
            }
            if !expected && tried.changed {
                surprises.push(format!("{act}: a held name changed"));
            }
            let free = run(act, &|words| self.free(words));
            if !free.worked {
                surprises.push(format!("{act}: fails where nothing is held: {}", free.said));
            }
        }
        surprises
    }
}

/// The mode and the bytes of each file, folder and link [`listed`] found.
pub(crate) type Listed = BTreeMap<PathBuf, (u32, Vec<u8>)>;

/// Every file, folder and link at or below some paths. Input: the paths, of which one that is not there
/// is passed over. Output: the mode and the bytes of each, where a link's bytes are those of the file it
/// leads to, if any, and a folder has none.
pub(crate) fn listed(mut left: Vec<PathBuf>) -> Listed {
    let mut found = BTreeMap::new();
    while let Some(path) = left.pop() {
        let Ok(stat) = fs::symlink_metadata(&path) else {
            continue;
        };
        let bytes = if stat.is_dir() {
            let entries = fs::read_dir(&path).unwrap();
            left.extend(entries.map(|entry| entry.unwrap().path()));
            Vec::new()
        } else {
            fs::read(&path).unwrap_or_default()
        };
        found.insert(path, (stat.permissions().mode(), bytes));
    }
    found
}

/// Copies a folder with its modes and links. Inputs: the folder and the path of its copy.
pub(crate) fn copied(from: &Path, to: &Path) {
    let (ended, said) = ran(Command::new("/bin/cp").arg("-Rp").arg(from).arg(to));
    assert!(ended, "{said}");
}

/// Work beside a shell that fails ends the shell and the row, which names what failed.
#[test]
fn a_row_whose_work_beside_the_shell_fails_ends() {
    let base = tempfile::tempdir().unwrap();
    let root = base.path().canonicalize().unwrap();
    let [project, outside, master] = ["project", "outside", "master"].map(|name| root.join(name));
    fs::create_dir(&project).unwrap();
    fs::create_dir(&outside).unwrap();
    println!("the project is {}", project.display());
    let (tell, told) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _base = base;
        let grounds = Grounds::bare(&project, &outside, &master, ".state");
        let late = || grounds.tried_late("true", &|words| grounds.free(words));
        let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(late)).err();
        tell.send(failed.map(|words| words.downcast::<String>().map(|words| *words).ok()))
            .ok();
    });
    let failed = told.recv_timeout(Duration::from_secs(20)).expect("an end");
    let words = failed.flatten().expect("a failure");
    assert!(words.starts_with(MEANWHILE), "{words}");
}
