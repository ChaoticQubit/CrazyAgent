//! Building what a publish pushes and committing it. The commit is made in a private git
//! folder from bytes the host read, that folder's objects are scanned, and only a pack made
//! from them goes into the project.

use std::fs::File;
use std::io::Write as _;
use std::os::fd::{AsFd as _, BorrowedFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use sdk::generated::git_publish::{Approved, Committed, Local, Scan};

use super::confined::{Call, STORE, THEIRS, Work};
use super::files::{self, Repository};
use super::held::{Held, Locked, Refused};
use super::ignores;
use super::kept;
use super::scan::{self, LISTING_BYTES_MAX, PATHS_SHOWN_MAX, Scanned, TOO_LARGE};
use super::secrets;
use super::seen::{self, Seen};
use super::take::{CHANGED, Folders, Stream, UNREADABLE};
use super::{CANNOT_LOCK, FAILED, GitPublish};
use crate::sdk_install::Task;

const NO_PROJECT: &str = "github_publish_project_missing";
pub(super) const NESTED: &str = "github_publish_nested_repository";
const FILE_INVALID: &str = "github_publish_file_invalid";
const IDENTITY_INVALID: &str = "github_publish_identity_invalid";
const LOCKED: &str = "github_publish_index_locked";
pub(super) const MOVED: &str = "github_publish_head_moved";
/// The commit holds a file the owner was not shown.
const NOT_SEEN: &str = "github_publish_files_not_seen";
const SECRET: &str = "github_publish_secret_found";
const OLDER: &str = "github_publish_older_private_files";
pub(super) const STOPPED: &str = "github_publish_stopped";

/// How long git lists before the host looks for a pipe that holds it, and the most between
/// two looks.
const LISTING_STUCK: Duration = Duration::from_secs(2);
const LISTING_STUCK_MAX: Duration = Duration::from_secs(60);

pub(super) const INDEX_BYTES_MAX: u64 = 64 << 20;
const GITIGNORE_REPLY_MAX: u64 = 64 << 10;
const REMOTE_BYTES_MAX: usize = 4096;
const LOGIN_BYTES_MAX: usize = 39;
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
const MESSAGE: &str = "Publish with CrazyAgent\n";
const START_EMAIL: &str = "engine@crazyagent.invalid";
const START_MESSAGE: &str = "Start project";

/// The private branch the commit is made on.
const MADE: &str = "refs/heads/made";
/// The private files git reads.
const IDS: &str = "ids";
const HISTORY: &str = "history.pack";
const STREAM: &str = "stream";
const ENTRIES: &str = "entries";

/// The project's folder as the host's records name it, with every link on the way followed.
pub(super) fn folder_of(publish: &GitPublish<'_>, project: &str) -> Result<PathBuf, &'static str> {
    let root = (publish.root_of)(project).ok_or(NO_PROJECT)?;
    let folder = std::fs::symlink_metadata(&root).map_err(|_| NO_PROJECT)?;
    if !root.is_absolute() || !folder.is_dir() {
        return Err(NO_PROJECT);
    }
    kernel_sandbox::paths::canonical(&root).map_err(|_| NO_PROJECT)
}

/// A project held open: its path, which only a sandboxed git is given, and its folder, which
/// is all the host itself reads and writes through.
pub(super) struct Project {
    pub path: PathBuf,
    top: OwnedFd,
}

impl Project {
    pub(super) fn open(publish: &GitPublish<'_>, project: &str) -> Result<Self, &'static str> {
        let path = folder_of(publish, project)?;
        let top = files::folder(&path)?;
        Ok(Self { path, top })
    }

    pub(super) fn top(&self) -> BorrowedFd<'_> {
        self.top.as_fd()
    }

    pub(super) fn repository(&self) -> Result<Option<Repository>, &'static str> {
        files::repository(self.top.as_fd())
    }
}

fn object_id(text: &[u8]) -> Result<String, &'static str> {
    (text.len() == 40 && text.iter().all(u8::is_ascii_hexdigit))
        .then(|| String::from_utf8_lossy(text).into_owned())
        .ok_or(FAILED)
}

/// Lets the borrowing git folder read the objects of a project. Inputs: the work and the
/// project's folder.
pub(super) fn borrow(work: &Work<'_>, project: &Path) -> Result<(), &'static str> {
    let objects = project.join(".git/objects");
    let line = objects
        .to_str()
        .filter(|path| !path.contains('\n') && !path.starts_with(['"', '#']))
        .ok_or(FAILED)?;
    work.write(
        &format!("{THEIRS}/objects/info/alternates"),
        format!("{line}\n").as_bytes(),
    )
}

/// Whether the commit is the one the host made to start a project, which holds nothing.
fn is_start(work: &Work<'_>, gitdir: &str, commit: &str) -> Result<bool, &'static str> {
    let out = work.read(Call::new(gitdir, &["cat-file", "commit", commit]))?;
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

/// Whether a project has commits of the owner's own. Inputs: the work, the project and its
/// repository, if it has one.
pub(super) fn has_history(
    work: &Work<'_>,
    project: &Project,
    repository: Option<&Repository>,
) -> Result<bool, &'static str> {
    let Some(head) = repository.and_then(|repository| repository.head.as_deref()) else {
        return Ok(false);
    };
    borrow(work, &project.path)?;
    Ok(!is_start(work, THEIRS, head)?)
}

/// Copies everything a commit of the project reaches into the store, where each object is
/// checked against its name.
fn copied(work: &Work<'_>, project: &Project, commit: &str) -> Result<(), &'static str> {
    borrow(work, &project.path)?;
    work.write(IDS, format!("{commit}\n").as_bytes())?;
    work.publish.reached("checked");
    let packing = ["pack-objects", "--revs", "--stdout", "-q"];
    work.open(&Call::new(THEIRS, &packing).reading(IDS).into(HISTORY))?;
    let checking = ["index-pack", "--stdin", "--strict"];
    work.read(Call::new(STORE, &checking).reading(HISTORY))?;
    std::fs::remove_file(work.path(HISTORY)).map_err(|_| FAILED)
}

/// Every file the ignore rules keep, as git lists them, in a folder with no repository too. A
/// folder or file git cannot read, or one that would hold it for ever, is a refusal.
pub(super) fn listed(
    work: &Work<'_>,
    project: &Project,
    repository: Option<&Repository>,
) -> Result<Vec<u8>, &'static str> {
    let info = repository.map(|repository| files::inside(repository.git.as_fd(), "info"));
    let exclude = info
        .transpose()?
        .flatten()
        .map(|info| files::read(info.as_fd(), "exclude", 1 << 20, files::NOT_PLAIN))
        .transpose()?
        .flatten();
    if let Some(exclude) = exclude {
        work.write(&format!("{STORE}/info/exclude"), &exclude)?;
    }
    let listing = ["ls-files", "-z", "--others", "--exclude-standard"];
    let mut call = Call::new(STORE, &listing);
    let settings = ignores::settings(work, repository, work.publish.owner.as_ref())?;
    call.settings = &settings;
    call.over = true;
    call.max = LISTING_BYTES_MAX;
    let mut looked = Instant::now();
    let mut wait = LISTING_STUCK;
    let ran = work.run(&call, &mut || {
        if looked.elapsed() < wait {
            return None;
        }
        let blocked = files::blocks_git(project.top.as_fd(), &|| work.give_up().is_some());
        wait = (wait * 2).min(LISTING_STUCK_MAX);
        looked = Instant::now();
        blocked.then_some(UNREADABLE)
    })?;
    if unreadable(&ran.err) {
        return Err(UNREADABLE);
    }
    if !ran.ok {
        return Err(FAILED);
    }
    let mut paths = Vec::new();
    std::io::Read::read_to_end(&mut &ran.out, &mut paths).map_err(|_| FAILED)?;
    Ok(paths)
}

fn unreadable(errors: &[u8]) -> bool {
    let text = String::from_utf8_lossy(errors);
    ["Permission denied", "could not open", "unable to "]
        .iter()
        .any(|words| text.contains(words))
}

/// Adds the whole folder as the ignore rules leave it and notes what was added. A repository
/// inside the project is a refusal.
fn add_whole(
    work: &Work<'_>,
    project: &Project,
    repository: &Repository,
    choice: &Choice<'_>,
    folders: &mut Folders<'_>,
    stream: &mut Stream,
    seen: &mut Seen,
) -> Result<(), &'static str> {
    let listing = listed(work, project, Some(repository))?;
    work.publish.reached("listed");
    for path in seen::whole(&listing, choice.docs)? {
        if let Some(code) = work.give_up() {
            return Err(code);
        }
        let mark = stream.add(folders, path)?.ok_or(CHANGED)?;
        seen.files.insert(path.to_vec(), mark);
    }
    Ok(())
}

/// What the owner chose to publish: the files written for it and whether the docs go too.
struct Choice<'c> {
    written: Vec<&'c str>,
    docs: bool,
}

/// What a publish would push, made and scanned but not yet in the project.
struct Built {
    history: bool,
    commit: String,
    scan: Scan,
    workflows: bool,
    /// What the files were as they were taken.
    seen: Seen,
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

/// Makes the commit a publish would push and scans everything it reaches. With the owner's
/// history only the written files are added to HEAD's tree; without it the whole folder is
/// taken as the ignore rules leave it. Inputs: the work, the project and its repository, the
/// choice and the author. Output: the commit, with nothing in the project changed.
fn build(
    work: &Work<'_>,
    project: &Project,
    repository: &Repository,
    choice: &Choice<'_>,
    author: (&str, &str),
) -> Result<Built, &'static str> {
    let base = repository.head.as_deref();
    let history = match base {
        Some(base) => {
            copied(work, project, base)?;
            !is_start(work, STORE, base)?
        }
        None => false,
    };
    let to = File::create_new(work.path(STREAM)).map_err(|_| FAILED)?;
    let mut stream = Stream::new(to, MADE, author, MESSAGE, base)?;
    let mut folders = Folders::new(project.top.as_fd());
    let mut seen = Seen::of(Some(repository));
    if history {
        for path in &choice.written {
            files::plain(project.top.as_fd(), path).map_err(|_| FILE_INVALID)?;
        }
        work.publish.reached("listed");
        for path in &choice.written {
            if let Some(mark) = stream.add(&mut folders, path.as_bytes())? {
                seen.files.insert(path.as_bytes().to_vec(), mark);
            }
        }
        seen::mark_written(&mut folders, &mut seen, &choice.written);
    } else {
        let (folders, stream) = (&mut folders, &mut stream);
        add_whole(
            work, project, repository, choice, folders, stream, &mut seen,
        )?;
    }
    stream.end()?;
    let making = ["fast-import", "--quiet", "--done", "--date-format=now"];
    work.read(Call::new(STORE, &making).reading(STREAM))?;
    std::fs::remove_file(work.path(STREAM)).map_err(|_| FAILED)?;

    let tree_of = |commit: &str| {
        let name = format!("{commit}^{{tree}}");
        let out = work.read(Call::new(STORE, &["rev-parse", "--verify", &name]))?;
        object_id(out.trim_ascii_end())
    };
    let tree = tree_of(MADE)?;
    let commit = match base {
        Some(base) if history && tree_of(base)? == tree => base.to_owned(),
        _ => object_id(
            work.read(Call::new(STORE, &["rev-parse", "--verify", MADE]))?
                .trim_ascii_end(),
        )?,
    };
    let scanned = Scanned {
        commit: &commit,
        tree: &tree,
        head: base,
        branch: &repository.branch,
        docs: choice.docs,
    };
    let (scan, workflows) = scan::scan(work, &scanned)?;
    Ok(Built {
        history,
        commit,
        scan,
        workflows,
        seen,
    })
}

/// The number of commits a commit reaches, itself included.
fn counted(work: &Work<'_>, commit: &str) -> Result<u32, &'static str> {
    let out = work.read(Call::new(THEIRS, &["rev-list", "--count", commit]))?;
    let text = std::str::from_utf8(&out).map_err(|_| FAILED)?;
    text.trim_end().parse().map_err(|_| FAILED)
}

/// Reads how a project's git stands and which files a publish would send as they are now,
/// with no count of them when there are too many to list and no digest when one of them cannot
/// be taken.
/// Inputs: the provider, the project and whether the docs go too. Output: it.
pub(super) fn inspect(
    publish: &GitPublish<'_>,
    project: &str,
    docs: bool,
) -> Result<Local, &'static str> {
    let project = Project::open(publish, project)?;
    let top = project.top.as_fd();
    let gitignore = files::read(
        top,
        files::GITIGNORE,
        GITIGNORE_REPLY_MAX,
        "github_publish_gitignore_invalid",
    )?
    .unwrap_or_default();
    let workflows = files::workflows(top);
    let ecosystems: Vec<String> = files::ecosystems(top).into_iter().map(Into::into).collect();
    let repository = project.repository()?;
    let repository = repository.as_ref();
    let head = repository.and_then(|repository| repository.head.as_deref());
    let work = Work::new(publish, &project.path)?;
    let history = has_history(&work, &project, repository)?;
    let commits = match head.filter(|_| history) {
        Some(head) => counted(&work, head)?,
        None => 0,
    };
    let sent = match head {
        Some(head) if history => {
            let listing = ["ls-tree", "-r", "-z", "--full-tree", "--name-only", head];
            work.read(Call::new(THEIRS, &listing))
        }
        _ => listed(&work, &project, repository),
    };
    let sent = match sent {
        Err(code) if code != TOO_LARGE => return Err(code),
        sent => sent.ok(),
    };
    let listing = sent.as_deref().filter(|_| !history);
    let seen = match history || listing.is_some() {
        true => seen::look(&work, &project, repository, listing, docs)?,
        false => None,
    };
    let paths: Vec<&[u8]> = sent
        .as_deref()
        .unwrap_or_default()
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty() && (history || !ignores::private(path, docs)))
        .collect();
    let remote = match repository {
        Some(repository) => remote(&work, repository)?,
        None => None,
    };
    Ok(Local {
        repository: repository.is_some(),
        history,
        branch: repository.map(|repository| repository.branch.clone()),
        remote,
        gitignore,
        workflows,
        head: head.map(str::to_owned),
        commits,
        file_count: sent
            .is_some()
            .then(|| u32::try_from(paths.len()).unwrap_or(u32::MAX)),
        ecosystems,
        files: paths
            .iter()
            .take(PATHS_SHOWN_MAX)
            .map(|path| secrets::shown(&String::from_utf8_lossy(path)))
            .collect(),
        digest: seen.map(|seen| seen.digest()),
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
    let remotes: Vec<(String, String)> = ignores::settings_of(work, &config)?
        .into_iter()
        .filter_map(|(key, value)| {
            let name = key.strip_prefix("remote.")?.strip_suffix(".url")?;
            Some((name.to_owned(), value?))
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

/// Scans what a publish would push. Inputs: the provider, the project, the written paths
/// and whether the docs go too. Output: the findings, with nothing in the project changed.
pub(super) fn scan(
    publish: &GitPublish<'_>,
    project: &str,
    written: &[String],
    docs: bool,
) -> Result<Scan, &'static str> {
    let choice = Choice {
        written: known(written)?,
        docs,
    };
    let project = Project::open(publish, project)?;
    let repository = project.repository()?.ok_or(files::NOT_PLAIN)?;
    let work = Work::new(publish, &project.path)?;
    let author = ("scan", "scan@localhost");
    Ok(build(&work, &project, &repository, &choice, author)?.scan)
}

/// The lock of a branch in the project's git folder, removed unless it took its place.
struct Lock<'a> {
    at: BorrowedFd<'a>,
    name: String,
    file: File,
    held: bool,
}

impl<'a> Lock<'a> {
    fn take(at: BorrowedFd<'a>, leaf: &str, code: &'static str) -> Result<Self, &'static str> {
        let name = format!("{leaf}.lock");
        let file = files::new_file(at, &name).map_err(|_| code)?;
        Ok(Self {
            at,
            name,
            file,
            held: true,
        })
    }

    fn fill(&mut self, bytes: &[u8]) -> Result<(), &'static str> {
        let durable = |file: &mut File| {
            file.write_all(bytes)?;
            file.sync_all()
        };
        durable(&mut self.file).map_err(|_| FAILED)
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

/// The index the project gets with the new commit: with history the owner's own, with only
/// the written files put to match, else the commit's.
fn index_after(
    work: &Work<'_>,
    git: BorrowedFd<'_>,
    built: &Built,
    written: &[&str],
) -> Result<Vec<u8>, &'static str> {
    let own = match built.history {
        true => files::read(git, "index", INDEX_BYTES_MAX, files::NOT_PLAIN)?,
        false => None,
    };
    let gitdir = match own {
        Some(own) => {
            work.write(&format!("{THEIRS}/index"), &own)?;
            let mut listing = vec!["ls-tree", "-z", "--full-tree", &built.commit, "--"];
            listing.extend(written);
            if !written.is_empty() {
                work.open(&Call::new(STORE, &listing).into(ENTRIES))?;
                let staging = ["update-index", "-z", "--index-info"];
                work.read(Call::new(THEIRS, &staging).reading(ENTRIES))?;
            }
            THEIRS
        }
        None => {
            work.read(Call::new(STORE, &["read-tree", &built.commit]))?;
            STORE
        }
    };
    std::fs::read(work.path(gitdir).join("index")).map_err(|_| FAILED)
}

/// Puts what the commit adds to its base into the project's store, as a pack made from the
/// objects that were scanned.
fn hand_over(work: &Work<'_>, repository: &Repository, commit: &str) -> Result<(), &'static str> {
    let mut ids = format!("{commit}\n");
    if let Some(base) = &repository.head {
        ids.push_str(&format!("^{base}\n"));
    }
    let (name, mut pack, mut index) = kept::packed(work, &ids, "new")?;
    files::keep_pack(repository.git.as_fd(), &name, &mut pack, &mut index)
}

/// Commits what a publish pushes, once its scan finds nothing: the objects that were scanned
/// are kept for the push and go into the project, the branch moves only from the HEAD it was built on, and the owner's
/// index, held from before it is read, is put to match. Inputs: the provider, the project,
/// the written paths, whether the docs go too, what the owner approved, which holds for that
/// history alone, and the account's login and id. Output: the branch and the commit, or the
/// refusal with HEAD, the branch and the index as they were.
pub(super) fn commit(
    publish: &GitPublish<'_>,
    project: &str,
    written: &[String],
    docs: bool,
    approved: &Approved,
    (login, id): (&str, u64),
) -> Result<Committed, &'static str> {
    let choice = Choice {
        written: known(written)?,
        docs,
    };
    let plain = !login.is_empty()
        && login.len() <= LOGIN_BYTES_MAX
        && login
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-');
    if !plain {
        return Err(IDENTITY_INVALID);
    }
    let email = format!("{id}+{login}@users.noreply.github.com");
    let project = Project::open(publish, project)?;
    let _running = publish.installs.begin(Task::Pushes).ok_or(STOPPED)?;
    let repository = project.repository()?.ok_or(files::NOT_PLAIN)?;
    if repository.head != approved.head {
        return Err(MOVED);
    }
    let git = repository.git.as_fd();
    let work = Work::new(publish, &project.path)?;
    let place = (project.path.as_path(), git);
    let index = Held::take(
        publish,
        work.beside(),
        place,
        &repository.branch,
        Locked::Index,
    );
    let mut index = index.map_err(|refused| match refused {
        Refused::Taken => LOCKED,
        Refused::Disk => CANNOT_LOCK,
        Refused::Failed => FAILED,
    })?;
    let built = build(&work, &project, &repository, &choice, (login, &email))?;
    if !built.scan.findings.is_empty() {
        return Err(SECRET);
    }
    assert!(!built.scan.more);
    if built.scan.older_count != approved.older_count {
        return Err(OLDER);
    }
    if approved.digest.as_deref().ok_or(NOT_SEEN)? != built.seen.digest() {
        return Err(MOVED);
    }
    kept::keep(&work, &built.commit)?;
    let commit = &built.commit;
    let done = Committed {
        branch: repository.branch.clone(),
        commit: commit.clone(),
        workflows: built.workflows,
    };
    if repository.head.as_ref() == Some(commit) {
        return Ok(done);
    }
    publish.reached("scanned");
    let after = index_after(&work, git, &built, &choice.written)?;
    publish.reached("indexed");
    index.fill(&after)?;
    index.ready(commit)?;
    hand_over(&work, &repository, commit)?;
    let (folder, leaf) = files::ref_place(git, &repository.branch, true)?.ok_or(FAILED)?;
    let mut moved = Lock::take(folder.as_fd(), leaf, MOVED)?;
    moved.fill(format!("{commit}\n").as_bytes())?;
    let now = project.repository()?.ok_or(MOVED)?;
    if now.branch != repository.branch || now.head != repository.head {
        return Err(MOVED);
    }
    publish.reached("ready");
    moved.put(leaf)?;
    publish.reached("moved");
    index.put()?;
    Ok(done)
}
