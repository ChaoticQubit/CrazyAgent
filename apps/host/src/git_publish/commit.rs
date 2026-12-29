//! Building what a publish pushes and committing it. The tree is made in a private git
//! folder, the commit's objects are copied into a second private folder that names each by
//! its content, that copy is scanned, and only that same pack goes into the project.

use std::ffi::{OsStr, OsString};
use std::io::{Read as _, Write as _};
use std::os::fd::AsFd as _;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use kernel_processes::spawn_gate;
use sdk::generated::git_publish::{Committed, Local, Scan};

use super::files::{self, Repository};
use super::scan::{self, BYTES_MAX, LISTING_BYTES_MAX, TOO_LARGE};
use super::{FAILED, GitPublish};
use crate::git_remote::command;

const NO_PROJECT: &str = "github_publish_project_missing";
const NO_GIT: &str = "github_git_missing";
const NESTED: &str = "github_publish_nested_repository";
const UNREADABLE: &str = "github_publish_unreadable_file";
const FILE_INVALID: &str = "github_publish_file_invalid";
const IDENTITY_INVALID: &str = "github_publish_identity_invalid";
const LOCKED: &str = "github_publish_index_locked";
const MOVED: &str = "github_publish_head_moved";
const SECRET: &str = "github_publish_secret_found";
const STOPPED: &str = "github_publish_stopped";
const TIMED_OUT: &str = "github_publish_timed_out";

const WORK_TIME: Duration = Duration::from_secs(600);
const OUTPUT_BYTES_MAX: u64 = BYTES_MAX + (16 << 20);
const ERROR_BYTES_MAX: u64 = 64 << 10;
const INDEX_BYTES_MAX: u64 = 64 << 20;
const FILES_MAX: usize = 20_000;
const GITIGNORE_REPLY_MAX: u64 = 64 << 10;
const REMOTE_BYTES_MAX: usize = 4096;
const LOGIN_BYTES_MAX: usize = 39;
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
const MESSAGE: &str = "Publish with CrazyAgent";
const START_EMAIL: &str = "engine@crazyagent.invalid";
const START_MESSAGE: &str = "Start project";

const SETTINGS: [&str; 9] = [
    "core.hooksPath=/dev/null",
    "core.fsmonitor=false",
    "core.attributesFile=/dev/null",
    "core.excludesFile=/dev/null",
    "core.autocrlf=false",
    "core.precomposeUnicode=true",
    "core.protectHFS=true",
    "core.commitGraph=false",
    "gc.auto=0",
];

/// The project's folder as the host's records name it.
pub(super) fn root(publish: &GitPublish<'_>, project: &str) -> Result<PathBuf, &'static str> {
    let root = (publish.root_of)(project).ok_or(NO_PROJECT)?;
    let folder = std::fs::symlink_metadata(&root).map_err(|_| NO_PROJECT)?;
    (root.is_absolute() && folder.is_dir())
        .then_some(root)
        .ok_or(NO_PROJECT)
}

/// The private folders of one call, removed when dropped: an empty home, the git folder the
/// tree is built in and the one the copy to scan is read from.
pub(super) struct Work<'a> {
    publish: &'a GitPublish<'a>,
    words: Vec<OsString>,
    folder: PathBuf,
    since: Instant,
}

impl Drop for Work<'_> {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

struct Ran {
    ok: bool,
    out: Vec<u8>,
    err: Vec<u8>,
}

fn bounded(mut from: impl std::io::Read, max: u64) -> (Vec<u8>, bool) {
    let mut kept = Vec::new();
    let read = from.by_ref().take(max).read_to_end(&mut kept);
    let more = std::io::copy(&mut from, &mut std::io::sink());
    let over = read.is_err() || !matches!(more, Ok(0));
    (kept, over)
}

impl<'a> Work<'a> {
    fn new(publish: &'a GitPublish<'a>) -> Result<Self, &'static str> {
        use std::os::unix::fs::DirBuilderExt as _;
        let words = (publish.git)().ok_or(NO_GIT)?;
        let folder = publish.scratch.join(files::random()?);
        let work = Self {
            publish,
            words,
            folder,
            since: Instant::now(),
        };
        let mut private = std::fs::DirBuilder::new();
        private.recursive(true).mode(0o700);
        for name in ["home", "work.git", "snap.git"] {
            private.create(work.folder.join(name)).map_err(|_| FAILED)?;
        }
        for name in ["work.git", "snap.git"] {
            let git = work.folder.join(name);
            for inner in ["objects/info", "objects/pack", "refs/heads", "info"] {
                private.create(git.join(inner)).map_err(|_| FAILED)?;
            }
            std::fs::write(git.join("HEAD"), "ref: refs/heads/main\n").map_err(|_| FAILED)?;
        }
        Ok(work)
    }

    fn git(&self, gitdir: &str) -> Command {
        let mut command = command::git(&self.words, &self.folder.join("home"), "none");
        command
            .env("GIT_GRAFT_FILE", "/dev/null")
            .env("LC_ALL", "C")
            .arg("--git-dir")
            .arg(self.folder.join(gitdir))
            .args(["--no-replace-objects", "--literal-pathspecs"]);
        for setting in SETTINGS {
            command.args(["-c", setting]);
        }
        command
    }

    /// A git over the project's files with the private index at `index`.
    fn over(&self, project: &Path, index: &str) -> Command {
        let mut command = self.git("work.git");
        command
            .arg("--work-tree")
            .arg(project)
            .current_dir(project)
            .env("GIT_INDEX_FILE", self.folder.join(index));
        command
    }

    fn run(&self, command: &mut Command, input: &[u8]) -> Result<Ran, &'static str> {
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0);
        let mut child = spawn_gate::spawn(command).map_err(|_| FAILED)?;
        let mut stdin = child.stdin.take().expect("stdin is piped");
        let stdout = child.stdout.take().expect("stdout is piped");
        let stderr = child.stderr.take().expect("stderr is piped");
        std::thread::scope(|scope| {
            let writer = scope.spawn(move || stdin.write_all(input));
            let out = scope.spawn(|| bounded(stdout, OUTPUT_BYTES_MAX));
            let err = scope.spawn(|| bounded(stderr, ERROR_BYTES_MAX));
            let status = command::wait(child, FAILED, || self.give_up());
            let written = writer.join().map_err(|_| FAILED)?;
            let (out, over) = out.join().map_err(|_| FAILED)?;
            let (err, _) = err.join().map_err(|_| FAILED)?;
            let ok = status?.success() && written.is_ok();
            if over {
                return Err(TOO_LARGE);
            }
            Ok(Ran { ok, out, err })
        })
    }

    /// The reason to give up now, if there is one: the host stops or the work's time is over.
    pub(super) fn give_up(&self) -> Option<&'static str> {
        command::overdue(
            self.since,
            WORK_TIME,
            self.publish.stopping,
            STOPPED,
            TIMED_OUT,
        )
    }

    fn checked(&self, command: &mut Command, input: &[u8]) -> Result<Vec<u8>, &'static str> {
        let ran = self.run(command, input)?;
        ran.ok.then_some(ran.out).ok_or(FAILED)
    }

    /// The output of a git over the scanned copy.
    pub(super) fn read(&self, args: &[&str], input: &[u8]) -> Result<Vec<u8>, &'static str> {
        let out = self.checked(self.git("snap.git").args(args), input)?;
        if args.first() != Some(&"cat-file") && out.len() as u64 > LISTING_BYTES_MAX {
            return Err(TOO_LARGE);
        }
        Ok(out)
    }

    fn id(&self, command: &mut Command) -> Result<String, &'static str> {
        let out = self.checked(command, &[])?;
        let id = String::from_utf8(out).map_err(|_| FAILED)?;
        let id = id.trim_end();
        (id.len() == 40 && id.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .then(|| id.to_owned())
            .ok_or(FAILED)
    }

    /// Lets the private git folder read the project's objects.
    fn borrow(&self, project: &Path) -> Result<(), &'static str> {
        let objects = project.join(".git/objects");
        let line = objects
            .to_str()
            .filter(|path| !path.contains('\n') && !path.starts_with(['"', '#']))
            .ok_or(FAILED)?;
        std::fs::write(
            self.folder.join("work.git/objects/info/alternates"),
            format!("{line}\n"),
        )
        .map_err(|_| FAILED)
    }

    /// Whether the commit is the one the host made to start a project, which holds nothing.
    fn is_start(&self, commit: &str) -> Result<bool, &'static str> {
        let out = self.checked(
            self.git("work.git").args(["cat-file", "commit", commit]),
            &[],
        )?;
        let text = String::from_utf8_lossy(&out);
        let (head, message) = text.split_once("\n\n").ok_or(FAILED)?;
        let author = format!("<{START_EMAIL}>");
        Ok(head.lines().next() == Some(&format!("tree {EMPTY_TREE}"))
            && !head.lines().any(|line| line.starts_with("parent "))
            && head
                .lines()
                .any(|line| line.starts_with("author ") && line.contains(&author))
            && message.trim_end() == START_MESSAGE)
    }

    /// Every file the ignore rules keep, with no index to start from. A folder or file git
    /// cannot read, and a repository inside the project, are refusals.
    fn whole(&self, project: &Path) -> Result<(), &'static str> {
        let listed = self.run(
            self.over(project, "index")
                .args(["ls-files", "-z", "--others", "--exclude-standard"]),
            &[],
        )?;
        if unreadable(&listed.err) {
            return Err(UNREADABLE);
        }
        if !listed.ok {
            return Err(FAILED);
        }
        let mut bytes = 0_u64;
        let mut count = 0_usize;
        for path in listed
            .out
            .split(|byte| *byte == 0)
            .filter(|p| !p.is_empty())
        {
            if path.ends_with(b"/") {
                return Err(NESTED);
            }
            let path = project.join(<OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(path));
            let found = std::fs::symlink_metadata(path).map_err(|_| UNREADABLE)?;
            bytes = bytes.saturating_add(found.len());
            count += 1;
            if bytes > BYTES_MAX || count > FILES_MAX {
                return Err(TOO_LARGE);
            }
        }
        let added = self.run(self.over(project, "index").args(["add", "-A"]), &[])?;
        if unreadable(&added.err) {
            return Err(UNREADABLE);
        }
        added.ok.then_some(()).ok_or(FAILED)
    }

    /// Adds the written files that are there to the private index at `index`.
    fn add_written(
        &self,
        project: &Path,
        index: &str,
        written: &[&str],
    ) -> Result<(), &'static str> {
        let mut paths = Vec::new();
        for path in written {
            match std::fs::symlink_metadata(project.join(path)) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Ok(found) if found.is_file() && found.len() <= BYTES_MAX => paths.push(*path),
                _ => return Err(FILE_INVALID),
            }
        }
        if paths.is_empty() {
            return Ok(());
        }
        let added = self.run(
            self.over(project, index)
                .args(["add", "-f", "--"])
                .args(paths),
            &[],
        )?;
        if unreadable(&added.err) {
            return Err(UNREADABLE);
        }
        added.ok.then_some(()).ok_or(FAILED)
    }
}

fn unreadable(errors: &[u8]) -> bool {
    let text = String::from_utf8_lossy(errors);
    ["Permission denied", "could not open", "unable to "]
        .iter()
        .any(|words| text.contains(words))
}

/// What a publish would push, built and copied but not yet in the project.
struct Built {
    repository: Repository,
    history: bool,
    commit: String,
    pack: Vec<u8>,
    scan: Scan,
}

fn known(written: &[String]) -> Result<Vec<&str>, &'static str> {
    if written
        .iter()
        .any(|path| !files::WRITTEN.contains(&path.as_str()))
    {
        return Err(FILE_INVALID);
    }
    Ok(written.iter().map(String::as_str).collect())
}

/// Builds the commit a publish would push and scans everything it reaches. With the
/// owner's history only the written files are added to HEAD's tree; without it the whole
/// folder is taken as the ignore rules leave it. Inputs: the work, the project, the written
/// paths and the author. Output: the built commit, with nothing in the project changed.
fn build(
    work: &Work<'_>,
    project: &Path,
    written: &[&str],
    (name, email): (&str, &str),
) -> Result<Built, &'static str> {
    let repository = files::repository(project)?.ok_or(files::NOT_PLAIN)?;
    let base = repository.head.clone();
    if base.is_some() {
        work.borrow(project)?;
    }
    let history = match &base {
        Some(base) => !work.is_start(base)?,
        None => false,
    };
    let exclude = files::inside(repository.git.as_fd(), "info")?
        .map(|info| files::read(info.as_fd(), "exclude", 1 << 20, files::NOT_PLAIN))
        .transpose()?
        .flatten();
    if let Some(exclude) = exclude {
        std::fs::write(work.folder.join("work.git/info/exclude"), exclude).map_err(|_| FAILED)?;
    }
    let kept = match &base {
        Some(base) if history => {
            work.checked(work.over(project, "index").args(["read-tree", base]), &[])?;
            let kept = work.id(work.over(project, "index").arg("write-tree"))?;
            work.add_written(project, "index", written)?;
            Some(kept)
        }
        _ => {
            work.whole(project)?;
            None
        }
    };
    let tree = work.id(work.over(project, "index").arg("write-tree"))?;
    let commit = match &base {
        Some(base) if kept.as_ref() == Some(&tree) => base.clone(),
        _ => {
            let mut making = work.git("work.git");
            making
                .env("GIT_AUTHOR_NAME", name)
                .env("GIT_AUTHOR_EMAIL", email)
                .env("GIT_COMMITTER_NAME", name)
                .env("GIT_COMMITTER_EMAIL", email)
                .args(["commit-tree", "--no-gpg-sign", "-m", MESSAGE]);
            if let Some(base) = &base {
                making.args(["-p", base]);
            }
            work.id(making.arg(&tree))?
        }
    };
    let pack = work.checked(
        work.git("work.git")
            .args(["pack-objects", "--revs", "--stdout", "-q"]),
        format!("{commit}\n").as_bytes(),
    )?;
    work.checked(
        work.git("snap.git")
            .args(["index-pack", "--stdin", "--strict"]),
        &pack,
    )?;
    let scan = scan::scan(work, &commit, &tree, &repository.branch)?;
    Ok(Built {
        repository,
        history,
        commit,
        pack,
        scan,
    })
}

/// Reads how a project's git stands. Inputs: the provider and the project. Output: it.
pub(super) fn inspect(publish: &GitPublish<'_>, project: &str) -> Result<Local, &'static str> {
    let project = root(publish, project)?;
    let top = files::folder(&project)?;
    let gitignore = files::read(
        top.as_fd(),
        files::GITIGNORE,
        GITIGNORE_REPLY_MAX,
        "github_publish_gitignore_invalid",
    )?
    .unwrap_or_default();
    let workflows = std::fs::read_dir(project.join(".github/workflows")).is_ok_and(|entries| {
        entries.flatten().any(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            name.ends_with(".yml") || name.ends_with(".yaml")
        })
    });
    let Some(repository) = files::repository(&project)? else {
        return Ok(Local {
            repository: false,
            history: false,
            branch: None,
            remote: None,
            gitignore,
            workflows,
        });
    };
    let work = Work::new(publish)?;
    let history = match &repository.head {
        Some(head) => {
            work.borrow(&project)?;
            !work.is_start(head)?
        }
        None => false,
    };
    let remote = remote(&work, &repository)?;
    Ok(Local {
        repository: true,
        history,
        branch: Some(repository.branch),
        remote,
        gitignore,
        workflows,
    })
}

/// The address of origin, else of the first remote, with no user or password. git lists
/// the keys of a private copy of the config, with includes left out.
fn remote(work: &Work<'_>, repository: &Repository) -> Result<Option<String>, &'static str> {
    let Some(config) = files::read(
        repository.git.as_fd(),
        "config",
        files::CONFIG_BYTES_MAX,
        files::NOT_PLAIN,
    )?
    else {
        return Ok(None);
    };
    let copy = work.folder.join("config");
    std::fs::write(&copy, config).map_err(|_| FAILED)?;
    let listed = work.checked(
        work.git("work.git")
            .args(["config", "--file"])
            .arg(&copy)
            .args(["--no-includes", "-z", "--list"]),
        &[],
    )?;
    let remotes: Vec<(String, String)> = listed
        .split(|byte| *byte == 0)
        .filter_map(|entry| {
            let entry = std::str::from_utf8(entry).ok()?;
            let (key, value) = entry.split_once('\n')?;
            let name = key.strip_prefix("remote.")?.strip_suffix(".url")?;
            Some((name.to_owned(), value.to_owned()))
        })
        .collect();
    Ok(remotes
        .iter()
        .find(|(name, _)| name == "origin")
        .or_else(|| remotes.first())
        .map(|(_, address)| without_sign_in(address))
        .filter(|address| address.len() <= REMOTE_BYTES_MAX))
}

fn without_sign_in(address: &str) -> String {
    let (scheme, rest) = match address.split_once("://") {
        Some((scheme, rest)) => (format!("{scheme}://"), rest),
        None => (String::new(), address),
    };
    let end = rest.find('/').unwrap_or(rest.len());
    let start = rest[..end].rfind('@').map_or(0, |at| at + 1);
    format!("{scheme}{}", &rest[start..])
}

/// Scans what a publish would push. Inputs: the provider, the project and the written
/// paths. Output: the findings, with nothing in the project changed.
pub(super) fn scan(
    publish: &GitPublish<'_>,
    project: &str,
    written: &[String],
) -> Result<Scan, &'static str> {
    let written = known(written)?;
    let project = root(publish, project)?;
    let work = Work::new(publish)?;
    Ok(build(&work, &project, &written, ("scan", "scan@localhost"))?.scan)
}

/// A lock file in the project's git folder, removed unless it took its place.
struct Lock<'a> {
    at: std::os::fd::BorrowedFd<'a>,
    name: String,
    held: bool,
}

impl<'a> Lock<'a> {
    fn take(
        at: std::os::fd::BorrowedFd<'a>,
        leaf: &str,
        bytes: &[u8],
        code: &'static str,
    ) -> Result<Self, &'static str> {
        let name = format!("{leaf}.lock");
        files::create(at, &name, bytes).map_err(|_| code)?;
        Ok(Self {
            at,
            name,
            held: true,
        })
    }

    fn put(mut self, leaf: &str) -> Result<(), &'static str> {
        files::rename(self.at, &self.name, leaf)?;
        self.held = false;
        Ok(())
    }
}

impl Drop for Lock<'_> {
    fn drop(&mut self) {
        if self.held {
            files::remove(self.at, &self.name);
        }
    }
}

/// Commits what a publish pushes, once its scan finds nothing: the same pack that was
/// scanned goes into the project, the branch moves only from the HEAD it was built on, and
/// the owner's index is put to match. Inputs: the provider, the project, the written paths
/// and the account's login and id. Output: the branch and the commit, or the refusal with
/// HEAD, the branch and the index as they were.
pub(super) fn commit(
    publish: &GitPublish<'_>,
    project: &str,
    written: &[String],
    (login, id): (&str, u64),
) -> Result<Committed, &'static str> {
    let written = known(written)?;
    let plain = !login.is_empty()
        && login.len() <= LOGIN_BYTES_MAX
        && login
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-');
    if !plain {
        return Err(IDENTITY_INVALID);
    }
    let email = format!("{id}+{login}@users.noreply.github.com");
    let project = root(publish, project)?;
    let _running = publish.installs.begin().ok_or(STOPPED)?;
    let work = Work::new(publish)?;
    let built = build(&work, &project, &written, (login, &email))?;
    if !built.scan.findings.is_empty() {
        return Err(SECRET);
    }
    assert!(!built.scan.more);
    let Built {
        repository,
        history,
        commit,
        pack,
        ..
    } = built;
    let done = Committed {
        branch: repository.branch.clone(),
        commit: commit.clone(),
    };
    if repository.head.as_ref() == Some(&commit) {
        return Ok(done);
    }
    let git = repository.git.as_fd();
    let index = if history {
        let own = files::read(git, "index", INDEX_BYTES_MAX, files::NOT_PLAIN)?;
        match own {
            Some(own) => std::fs::write(work.folder.join("owner"), own).map_err(|_| FAILED)?,
            None => {
                work.checked(
                    work.over(&project, "owner").args(["read-tree", &commit]),
                    &[],
                )?;
            }
        }
        work.add_written(&project, "owner", &written)?;
        "owner"
    } else {
        "index"
    };
    let index = std::fs::read(work.folder.join(index)).map_err(|_| FAILED)?;
    let index = Lock::take(git, "index", &index, LOCKED)?;
    work.checked(
        work.git("work.git")
            .env("GIT_OBJECT_DIRECTORY", project.join(".git/objects"))
            .args(["unpack-objects", "-q"]),
        &pack,
    )?;
    let (folder, leaf) = files::ref_place(git, &repository.branch, true)?.ok_or(FAILED)?;
    let line = format!("{commit}\n");
    let moved = Lock::take(folder.as_fd(), leaf, line.as_bytes(), MOVED)?;
    let now = files::repository(&project)?.ok_or(MOVED)?;
    if now.branch != repository.branch || now.head != repository.head {
        return Err(MOVED);
    }
    moved.put(leaf)?;
    index.put("index")?;
    Ok(done)
}
