//! What a commit leaves for its push: a private repository that holds that commit's objects
//! alone, which nothing in the project can change. And what a push leaves for the project:
//! an origin that names the repository on GitHub.

use std::fs::File;
use std::io::Write as _;
use std::os::fd::{AsFd as _, BorrowedFd};
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};

use super::commit::{Lock, Project, STOPPED};
use super::confined::{Call, STORE, Work};
use super::held::{Held, Locked};
use super::{FAILED, GitPublish, files, ignores};
use crate::git_remote::plain;
use crate::git_remote::push::{CONFIG, Making, PUSHES, branch_plain, commit_plain, store_of};
use crate::sdk_install::Task;

const INPUT_INVALID: &str = "github_publish_origin_invalid";
const LOCKED: &str = "github_publish_config_locked";
const WEB: &str = "https://github.com/";
/// The private copy of a project's config that git changes.
const CHANGED: &str = "changed-config";

/// The packs of what `ids` names, made from the scanned objects. Inputs: the work, the ids as
/// `pack-objects --revs` reads them and the start of the pack's file name. Output: the pack's
/// name, the pack and its index, open.
pub(super) fn packed(
    work: &Work<'_>,
    ids: &str,
    start: &str,
) -> Result<(String, File, File), &'static str> {
    const IDS: &str = "wanted";
    std::fs::write(work.path(IDS), ids).map_err(|_| FAILED)?;
    let packing = ["pack-objects", "--revs", "-q", start];
    let out = work.read(Call::new(STORE, &packing).reading(IDS))?;
    let name = String::from_utf8(out).map_err(|_| FAILED)?;
    let name = name.trim_end().to_owned();
    if !commit_plain(&name) {
        return Err(FAILED);
    }
    let open = |end: &str| {
        let place = work.path(&format!("{start}-{name}.{end}"));
        files::plain_file(&place).ok_or(FAILED)
    };
    let (pack, index) = (open("pack")?, open("idx")?);
    Ok((format!("pack-{name}"), pack, index))
}

fn pushes(work: &Work<'_>) -> Result<PathBuf, &'static str> {
    let root = work.beside().parent().ok_or(FAILED)?;
    Ok(root.join(PUSHES))
}

/// Keeps a scanned commit for its push. Its repository is put in place only when whole.
/// Inputs: the work and the commit. Output: done, or the refusal.
pub(super) fn keep(work: &Work<'_>, commit: &str) -> Result<(), &'static str> {
    if !commit_plain(commit) {
        return Err(FAILED);
    }
    let pushes = pushes(work)?;
    let (name, mut pack, mut index) = packed(work, &format!("{commit}\n"), "kept")?;
    let making = Making::new(&pushes).ok_or(FAILED)?;
    let store = making.folder.join("store");
    let mut private = std::fs::DirBuilder::new();
    private.recursive(true).mode(0o700);
    for folder in ["objects/info", "objects/pack", "refs/heads"] {
        private.create(store.join(folder)).map_err(|_| FAILED)?;
    }
    for (file, text) in [("HEAD", "ref: refs/heads/main\n"), ("config", CONFIG)] {
        File::create_new(store.join(file))
            .and_then(|mut file| {
                file.write_all(text.as_bytes())
                    .and_then(|()| file.sync_all())
            })
            .map_err(|_| FAILED)?;
    }
    let opened = files::folder(&store)?;
    files::keep_pack(opened.as_fd(), &name, &mut pack, &mut index)?;
    let place = store_of(&pushes, commit);
    let _ = std::fs::remove_dir_all(&place);
    std::fs::rename(&store, &place).map_err(|_| FAILED)
}

/// Removes the copy of a commit kept for a push that will not come. Inputs: the provider and the
/// commit. Output: done, also when there is none, or the refusal.
pub(super) fn drop(publish: &GitPublish<'_>, commit: &str) -> Result<(), &'static str> {
    if !commit_plain(commit) {
        return Err(FAILED);
    }
    let (layout, _) = (publish.sandbox)().ok_or(FAILED)?;
    match std::fs::remove_dir_all(store_of(&layout.state_root().join(PUSHES), commit)) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(FAILED),
        _ => Ok(()),
    }
}

/// Points a pushed project at its repository: `origin`, the branch's upstream and what is
/// known of the remote branch. An origin that names another place is left as it is, and so is
/// an upstream the branch has. git changes a private copy of the config; the host takes git's
/// own lock only to see that the config is still what was copied and to put the copy in its
/// place. Then the commit kept for the push goes. Inputs: the provider, the project, the owner
/// and name, the branch and the commit. Output: whether origin names the repository, or the
/// refusal, with the config as it was when another git changed it meanwhile.
pub(super) fn attach(
    publish: &GitPublish<'_>,
    project: &str,
    (owner, name): (&str, &str),
    (branch, commit): (&str, &str),
) -> Result<bool, &'static str> {
    if !plain(owner) || !plain(name) || !branch_plain(branch) || !commit_plain(commit) {
        return Err(INPUT_INVALID);
    }
    let address = format!("{WEB}{owner}/{name}.git");
    let project = Project::open(publish, project)?;
    let _running = publish.installs.begin(Task::Pushes).ok_or(STOPPED)?;
    let repository = project.repository()?.ok_or(files::NOT_PLAIN)?;
    let git = repository.git.as_fd();
    let work = Work::new(publish, &project.path)?;
    let config = read(git)?.unwrap_or_default();
    let settings = ignores::settings_of(&work, &config)?;
    let origin = setting(&settings, "remote.origin.url");
    if origin.as_ref().is_some_and(|origin| *origin != address) {
        let _ = std::fs::remove_dir_all(store_of(&pushes(&work)?, commit));
        return Ok(false);
    }
    let upstream = format!("branch.{branch}.remote");
    let mut wanted = Vec::new();
    if origin.is_none() {
        let every = "+refs/heads/*:refs/remotes/origin/*";
        wanted.push(("remote.origin.url".to_owned(), address));
        wanted.push(("remote.origin.fetch".to_owned(), every.to_owned()));
    }
    if setting(&settings, &upstream).is_none() {
        wanted.push((upstream, "origin".to_owned()));
        wanted.push((
            format!("branch.{branch}.merge"),
            format!("refs/heads/{branch}"),
        ));
    }
    changed(&work, (&project.path, git), branch, &config, &wanted)?;
    let at = ["refs", "remotes", "origin"];
    if let Some((folder, leaf)) = files::ref_below(git, &at, branch, true)?
        && !files::exists(folder.as_fd(), leaf)
    {
        files::create(folder.as_fd(), leaf, format!("{commit}\n").as_bytes())?;
    }
    let _ = std::fs::remove_dir_all(store_of(&pushes(&work)?, commit));
    Ok(true)
}

/// A project's config as its bytes.
pub(super) fn read(git: BorrowedFd<'_>) -> Result<Option<Vec<u8>>, &'static str> {
    files::read(git, "config", files::CONFIG_BYTES_MAX, files::NOT_PLAIN)
}

/// The last value of one setting.
fn setting(settings: &[(String, Option<String>)], name: &str) -> Option<String> {
    let found = settings.iter().rfind(|(key, _)| key == name);
    found.map(|(_, value)| value.clone().unwrap_or_default())
}

/// Sets settings in a project's config. git changes a private copy; the host takes git's own
/// lock only to see that the config is still what was copied and to put the copy in its place.
/// Inputs: the work, the project's folder and git folder, the branch the change is about, the
/// config as it was read and the settings. Output: done, or the refusal.
pub(super) fn changed(
    work: &Work<'_>,
    (path, git): (&Path, BorrowedFd<'_>),
    branch: &str,
    config: &[u8],
    wanted: &[(String, String)],
) -> Result<(), &'static str> {
    work.write(CHANGED, config)?;
    let copy = work.path(CHANGED);
    let copy = copy.to_str().ok_or(FAILED)?;
    for (key, text) in wanted {
        let words = ["config", "--file", copy, "--replace-all", key, text];
        work.read(Call::new(STORE, &words))?;
    }
    let folder = files::folder(work.path(CHANGED).parent().ok_or(FAILED)?)?;
    let changed = files::read(folder.as_fd(), CHANGED, files::CONFIG_BYTES_MAX, FAILED)?;
    let changed = changed.ok_or(FAILED)?;
    let now = ignores::settings_of(work, &changed)?;
    if wanted
        .iter()
        .any(|(key, text)| setting(&now, key).as_ref() != Some(text))
    {
        return Err(FAILED);
    }
    work.publish.reached("computed");
    if changed != config {
        let held;
        let mut lock = Lock::take(git, Locked::Config.leaf(), LOCKED)?;
        held = Held::new(work.beside(), path, branch, Locked::Config, &lock.file)?;
        if read(git)?.unwrap_or_default() != config {
            return Err(LOCKED);
        }
        if let Some(own) = files::open_plain(git, Locked::Config.leaf())? {
            let mode = own.metadata().map_err(|_| FAILED)?.permissions();
            lock.file.set_permissions(mode).map_err(|_| FAILED)?;
        }
        lock.fill(&changed)?;
        work.publish.reached("attaching");
        lock.put(Locked::Config.leaf())?;
        std::mem::drop(held);
    }
    Ok(())
}
