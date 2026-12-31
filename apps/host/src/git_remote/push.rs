//! Pushing one checked commit. A commit that passed its check is kept as a private bare
//! repository under the state root that holds its objects and nothing of the project: no
//! setting, hook or borrowed store. The git that gets the token reads only that.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant, SystemTime};

use super::clone::{plain, private_folder};
use super::{GitRemote, command};
use crate::sdk_install::Task;

/// The folder under the state root that holds the commits ready to push.
pub(crate) const PUSHES: &str = "github-pushes";

/// The end of a folder's name while it is in use or not yet whole.
const MAKING: &str = "making";

/// The whole config of a kept commit's repository.
pub(crate) const CONFIG: &str = "[core]\n\trepositoryformatversion = 0\n\tbare = true\n";

/// How long a commit nobody pushed is kept.
const KEPT_TIME: Duration = Duration::from_secs(14 * 24 * 60 * 60);

const BRANCH_BYTES_MAX: usize = 255;

const NAME_INVALID: &str = "github_repo_name_invalid";
const COMMIT_INVALID: &str = "github_push_commit_invalid";
const UNSUPPORTED: &str = "github_push_unsupported";
const NOT_KEPT: &str = "github_push_commit_not_kept";
const NO_GIT: &str = "github_git_missing";
const NOT_SIGNED_IN: &str = "github_not_signed_in";
const FAILED: &str = "github_push_failed";
const STOPPED: &str = "github_push_stopped";
const TIMED_OUT: &str = "github_push_timed_out";

/// Whether a word is a branch name git takes and that reads as itself in a refspec.
pub(crate) fn branch_plain(branch: &str) -> bool {
    !branch.is_empty()
        && branch.len() <= BRANCH_BYTES_MAX
        && !branch
            .chars()
            .any(|c| c.is_control() || " ~^:?*[\\".contains(c))
        && !branch.contains("..")
        && branch.split('/').all(|part| {
            !part.is_empty() && !part.starts_with(['.', '-']) && !part.ends_with(".lock")
        })
}

/// Whether a text is a commit's id in full.
pub(crate) fn commit_plain(commit: &str) -> bool {
    let digit = |byte: u8| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte);
    commit.len() == 40 && commit.bytes().all(digit)
}

/// Where the repository of a kept commit is. Inputs: the folder of kept commits and the id.
pub(crate) fn store_of(pushes: &Path, commit: &str) -> PathBuf {
    assert!(commit_plain(commit));
    pushes.join(format!("{commit}.git"))
}

/// A folder of its own among the kept commits, removed when dropped unless it was moved.
pub(crate) struct Making {
    pub(crate) folder: PathBuf,
}

impl Making {
    pub(crate) fn new(pushes: &Path) -> Option<Self> {
        let mut random = [0_u8; 8];
        getrandom::fill(&mut random).ok()?;
        let id: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
        if private_folder(pushes).is_err() && !pushes.is_dir() {
            return None;
        }
        let folder = pushes.join(format!("{id}.{MAKING}"));
        private_folder(&folder).ok()?;
        Some(Self { folder })
    }
}

impl Drop for Making {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

/// Whether a kept repository is as it was made: its own config alone, no hook and no
/// borrowed objects.
fn as_made(store: &Path) -> bool {
    let absent = |name: &str| std::fs::symlink_metadata(store.join(name)).is_err();
    std::fs::symlink_metadata(store).is_ok_and(|found| found.is_dir())
        && std::fs::read(store.join("config")).is_ok_and(|config| config == CONFIG.as_bytes())
        && absent("hooks")
        && absent("objects/info/alternates")
        && absent("objects/info/http-alternates")
}

/// Pushes a kept commit to one branch of `owner/name` with the caller's kept token, never by
/// force. git's arguments, environment and files never hold the token. Inputs: the provider,
/// the calling plugin, the owner and name, the commit, the branch and the token's handle.
/// Output: done, or one of this file's codes.
pub(super) fn push(
    remote: &GitRemote<'_, '_>,
    caller: &'static str,
    (owner, name): (&str, &str),
    (commit, branch): (&str, &str),
    token: u64,
) -> Result<(), &'static str> {
    let setup = &remote.setup;
    if !plain(owner) || !plain(name) {
        return Err(NAME_INVALID);
    }
    if !commit_plain(commit) || !branch_plain(branch) {
        return Err(COMMIT_INVALID);
    }
    if !setup.on {
        return Err(UNSUPPORTED);
    }
    let store = store_of(&setup.pushes, commit);
    if !as_made(&store) {
        return Err(NOT_KEPT);
    }
    let (address, host) = remote.address(owner, name).ok_or(NAME_INVALID)?;
    let git = (setup.git)().ok_or(NO_GIT)?;
    let _running = remote.installs.begin(Task::Pushes).ok_or(STOPPED)?;
    if (remote.stopping)() {
        return Err(STOPPED);
    }
    let helper = remote
        .secrets
        .git_helper(caller, token, &host)
        .map_err(|_| NOT_SIGNED_IN)?;
    let empty = Making::new(&setup.pushes).ok_or(FAILED)?;
    let none = empty.folder.join("none");
    private_folder(&none).map_err(|_| FAILED)?;

    let scheme = address.scheme();
    let mut push = command::git(&git, &empty.folder, scheme);
    command::reach(&mut push, &helper, &none, scheme);
    push.env("GIT_DIR", &store)
        .args(["-c", "push.gpgSign=false", "-c", "push.negotiate=false"])
        .args(["push", "--quiet", "--no-verify", "--no-follow-tags"])
        .args(["--recurse-submodules=no", "--"])
        .arg(address.as_str())
        .arg(format!("{commit}:refs/heads/{branch}"))
        .stdout(Stdio::null());
    let child = command::start(&mut push).ok_or(FAILED)?;
    let since = Instant::now();
    let status = command::wait(child, FAILED, || {
        command::overdue(
            since,
            setup.limits.time,
            remote.stopping,
            STOPPED,
            TIMED_OUT,
        )
    })?;
    status.success().then_some(()).ok_or(FAILED)
}

/// Whether a folder has a name the host makes: 16 digits for one being made, 40 for a commit or
/// 32 for the copy of a remote.
fn host_named(place: &Path) -> bool {
    let digit = |byte: u8| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte);
    let name = place.file_name().and_then(|name| name.to_str());
    name.and_then(|name| name.split_once('.'))
        .is_some_and(|(digits, end)| {
            digits.bytes().all(digit)
                && match end {
                    MAKING => digits.len() == 16,
                    "git" => matches!(digits.len(), 32 | 40),
                    _ => false,
                }
        })
}

/// Removes what a stopped host left half made and the commits kept too long. A folder of another
/// name stays. Input: the
/// folder of kept commits.
pub(crate) fn sweep(pushes: &Path) {
    let Ok(entries) = std::fs::read_dir(pushes) else {
        return;
    };
    for entry in entries.flatten() {
        let place = entry.path();
        if !host_named(&place) {
            continue;
        }
        let old = entry
            .metadata()
            .and_then(|found| found.modified())
            .is_ok_and(|at| {
                SystemTime::now()
                    .duration_since(at)
                    .is_ok_and(|age| age > KEPT_TIME)
            });
        if old || place.extension().is_some_and(|end| end == MAKING) {
            let _ = std::fs::remove_dir_all(&place);
        }
    }
}
