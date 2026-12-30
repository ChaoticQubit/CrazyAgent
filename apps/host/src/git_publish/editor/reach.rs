//! Fetching and pushing for the editor. What a fetch brought is handed to the editor's own git
//! as a pack and a list of refs; what a push sends is packed in the sandbox, so no git that
//! signs in opens the project.

use std::fs::File;
use std::io::Write as _;
use std::os::fd::{AsFd as _, OwnedFd};
use std::path::PathBuf;

use rustix::fs::{Mode, OFlags};

use super::super::GitPublish;
use super::super::commit;
use super::super::confined::Work;
use super::super::files;
use super::super::ignores;
use super::address::address;
use super::allowed::may_reach;
use super::mirror::{FAILED, FAR, Mirror, Signed};
use super::plan::{Fetch, Plan, plan};
use super::remote::{self, Remote};
use crate::editor::git_shim::{Reach, Reached};
use crate::git_remote::push::{branch_plain, commit_plain};

const NO_REPOSITORY: &str = "This project has no git repository of its own that the editor can \
     reach a remote from. Use your own terminal.";
const NO_BRANCH: &str = "You are not currently on a branch.";
const PULLS_OWN: &str = "The editor pulls only from the branch the current one follows. Use your \
     own terminal.";

/// The files the editor's git takes a fetch from.
const PACK: &str = "pack";
pub(super) const REFS: &str = "refs";

/// The project of one command, as its own git folder says it, read by no git that signs in.
pub(super) struct Project<'a> {
    pub path: PathBuf,
    pub git: OwnedFd,
    pub work: Work<'a>,
    pub settings: Vec<(String, Option<String>)>,
    /// The branch HEAD names, none when it names a commit.
    pub branch: Option<String>,
}

impl<'a> Project<'a> {
    pub(super) fn open(publish: &'a GitPublish<'a>, project: &str) -> Result<Self, String> {
        let path = commit::folder_of(publish, project).map_err(|_| NO_REPOSITORY)?;
        let top = files::folder(&path).map_err(|_| NO_REPOSITORY)?;
        let git = files::inside(top.as_fd(), ".git").ok().flatten();
        let git = git.ok_or(NO_REPOSITORY)?;
        if files::exists(git.as_fd(), "commondir") {
            return Err(NO_REPOSITORY.to_owned());
        }
        let read = |name| {
            files::read(git.as_fd(), name, files::CONFIG_BYTES_MAX, NO_REPOSITORY)
                .map(Option::unwrap_or_default)
        };
        let (config, head) = (read("config")?, read("HEAD")?);
        let work = Work::new(publish, &path).map_err(|_| FAILED)?;
        let settings = ignores::settings_of(&work, &config).map_err(|_| NO_REPOSITORY)?;
        remote::plain_settings(&settings)?;
        let head = String::from_utf8_lossy(&head).into_owned();
        let branch = head.trim_end().strip_prefix("ref: refs/heads/");
        Ok(Self {
            branch: branch.filter(|name| branch_plain(name)).map(str::to_owned),
            path,
            settings,
            git,
            work,
        })
    }

    /// The remote and branch the current branch follows.
    pub(super) fn followed(&self) -> Option<(String, String)> {
        self.followed_by(self.branch.as_deref()?)
    }

    /// The remote and branch a branch follows.
    pub(super) fn followed_by(&self, branch: &str) -> Option<(String, String)> {
        remote::followed(&self.settings, branch)
    }

    /// The remote of a command that names none: the one the branch follows, else the only one,
    /// else origin.
    pub(super) fn usual(&self) -> String {
        let followed = self.followed().map(|(remote, _)| remote);
        followed.unwrap_or_else(|| match &remote::names(&self.settings)[..] {
            [only] => only.clone(),
            _ => "origin".to_owned(),
        })
    }
}

/// Runs one command that reaches a remote. Inputs: the provider, the project and what the
/// editor asked for. Output: what the editor's git prints and takes over, or the sentence that
/// says why nothing was done.
pub(crate) fn reach(
    publish: &GitPublish<'_>,
    project: &str,
    asked: &Reach<'_>,
) -> Result<Reached, String> {
    match plan(asked.words)? {
        Plan::Fetch(wanted) => fetch(publish, project, &wanted, asked),
        Plan::Push(wanted) => super::push::push(publish, project, &wanted, asked),
    }
}

fn fetch(
    publish: &GitPublish<'_>,
    project: &str,
    wanted: &Fetch,
    asked: &Reach<'_>,
) -> Result<Reached, String> {
    if !asked.have.iter().all(|id| commit_plain(id)) {
        return Err(FAILED.to_owned());
    }
    let project = Project::open(publish, project)?;
    let mut only = wanted.branch.clone();
    if wanted.pull {
        project.branch.as_ref().ok_or(NO_BRANCH)?;
        let (remote, branch) = project.followed().ok_or(
            "There is no tracking information for the current branch. Publish the branch first.",
        )?;
        let other = wanted.remote.as_ref().is_some_and(|named| *named != remote)
            || wanted.branch.as_ref().is_some_and(|named| *named != branch);
        if other {
            return Err(PULLS_OWN.to_owned());
        }
        only = None;
    }
    let names = match (&wanted.remote, wanted.every) {
        (Some(name), _) => vec![name.clone()],
        (None, true) => remote::names(&project.settings),
        (None, false) => vec![project.usual()],
    };
    let signed = Signed::new(publish, &project.path)?;
    let mut refs = String::new();
    let mut reached = Reached::default();
    for (at, name) in names.iter().enumerate() {
        let remote = remote::remote(&project.settings, name)?;
        let one = one_remote(&signed, &project, &remote, (&only, wanted.tags), asked, at)?;
        reached.said.push_str(&one.0.said);
        if one.0.code != 0 {
            reached.code = one.0.code;
            break;
        }
        refs.push_str(&one.1);
    }
    let mut file = new_in(asked.folder, REFS)?;
    file.write_all(refs.as_bytes()).map_err(|_| FAILED)?;
    Ok(reached)
}

/// A new file in the folder the editor's git takes a fetch from, never through a link.
pub(super) fn new_in(folder: &OwnedFd, name: &str) -> Result<File, String> {
    let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let file = rustix::fs::openat(folder, name, flags, Mode::from_raw_mode(0o600));
    file.map(File::from).map_err(|_| FAILED.to_owned())
}

/// Fetches one remote into its copy and packs what the project does not have. Inputs: the git
/// that signs in, the project, the remote, the one branch when it is not all that the remote's
/// settings name and whether every tag comes, what asks, and the pack's number.
/// Output: how it went, and a line for each ref: its id and its name in the project. A first
/// line `all` with the start of the names says that no other of them is there any more.
fn one_remote(
    signed: &Signed<'_>,
    project: &Project<'_>,
    remote: &Remote,
    (only, tags): (&Option<String>, bool),
    asked: &Reach<'_>,
    at: usize,
) -> Result<(Reached, String), String> {
    let address = address(&signed.sign_in.leads(&remote.from, false, false))?;
    may_reach(signed, &project.path, &address, None, asked)?;
    let mirror = Mirror::open(signed, &project.path, &address)?;
    let only = only.clone().map(|branch| vec![branch]);
    let branches = only.as_deref().or(remote.branches.as_deref());
    let ran = mirror.fetch(tags)?;
    if ran.code != 0 {
        let said = ran.said;
        return Ok((
            Reached {
                code: ran.code,
                said,
            },
            String::new(),
        ));
    }
    let start = format!("refs/remotes/{}/", remote.name);
    let mut lines = String::new();
    if branches.is_none() {
        lines.push_str(&format!("all {start}\n"));
    }
    let mut wants = Vec::new();
    let mut far = mirror.refs(FAR, None)?;
    if let Some(named) = branches {
        let there = |branch: &&String| far.iter().any(|(_, name)| name == *branch);
        if let Some(missing) = named.iter().find(|branch| !there(branch)) {
            let said = format!("fatal: couldn't find remote ref {missing}");
            return Ok((Reached { code: 128, said }, String::new()));
        }
        far.retain(|(_, name)| named.contains(name));
    }
    let tips: Vec<String> = far.iter().map(|(id, _)| id.clone()).collect();
    let to = (branches.is_some() && !tags).then_some(&tips[..]);
    let tags = mirror.refs("refs/tags/", to)?;
    let far = far
        .into_iter()
        .map(|(id, name)| (id, format!("{start}{name}")));
    let tags = tags
        .into_iter()
        .map(|(id, name)| (id, format!("refs/tags/{name}")));
    for (id, name) in far.chain(tags) {
        lines.push_str(&format!("{id} {name}\n"));
        if !asked.have.contains(&id) {
            wants.push(id);
        }
    }
    if !wants.is_empty() {
        let mut ids: String = wants.iter().map(|id| format!("{id}\n")).collect();
        for id in mirror.has(asked.have)? {
            ids.push_str(&format!("^{id}\n"));
        }
        let into = new_in(asked.folder, &format!("{PACK}-{at}"))?;
        let packing = ["pack-objects", "--revs", "--stdout", "-q"];
        if mirror.git(&packing, &ids, Some(into))?.code != 0 {
            return Err(FAILED.to_owned());
        }
    }
    Ok((
        Reached {
            code: 0,
            said: ran.said,
        },
        lines,
    ))
}
