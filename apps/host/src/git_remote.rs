//! The `git_remote` capabilities the host serves: cloning a GitHub repository into the
//! projects folder and pushing a checked commit with the stored token, and keeping the GitHub
//! CLI's sign-in.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use kernel_security::secrets::Secrets;
use sdk::Refusal;
use sdk::generated::git_remote::{self, Cloned};
use sdk::generated::secrets::Secret;

use crate::sdk_exec::program_words;
use crate::sdk_install::Installs;
use crate::start_checks::{PROGRAM_REPLACEABLE, PROGRAM_SECOND_NAME};
use clone::{GIT_REPLACEABLE, GIT_SECOND_NAME, NO_GIT};

pub use cli::Cli;
#[cfg(unix)]
pub(crate) use clone::plain;

mod cli;
mod clone;
pub(crate) mod command;
pub(crate) mod push;
#[cfg(all(test, unix))]
#[path = "git_remote_tests.rs"]
mod tests;

/// Where GitHub's repositories are cloned from.
const WEB: &str = "https://github.com/";

/// The folder under the state root that records the unfinished clones.
const RECORDS: &str = "github-clones";

/// The longest a stopping host waits for a clone to end its git.
const DRAIN_TIME: Duration = Duration::from_secs(5);

/// When a clone is given up: after this long, or past this much on disk.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub time: Duration,
    pub bytes: u64,
    pub files: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            time: Duration::from_secs(30 * 60),
            bytes: 8 << 30,
            files: 1_000_000,
        }
    }
}

/// What the provider works with: the web address repositories are cloned from, the words
/// that start git, the projects folder, the folder that records unfinished clones, the
/// folder of the commits ready to push, the limits, the GitHub CLI and whether cloning and
/// pushing are on for this system.
pub struct Setup {
    pub web: url::Url,
    pub git: Box<dyn Fn() -> Result<Vec<OsString>, &'static str>>,
    pub home: Option<PathBuf>,
    pub records: PathBuf,
    pub pushes: PathBuf,
    pub limits: Limits,
    pub cli: Cli,
    pub on: bool,
}

impl Setup {
    /// The host's own setup. Cloning is off on Linux, where a sandboxed agent is not yet
    /// shown to be unable to reach the desktop's secret store. Inputs: the state root and
    /// the saved projects folder. Output: the setup.
    pub(crate) fn github(state_root: &Path, home: Option<PathBuf>) -> Self {
        Self {
            web: url::Url::parse(WEB).expect("a fixed address parses"),
            git: Box::new(host_git),
            home,
            records: state_root.join(RECORDS),
            pushes: state_root.join(push::PUSHES),
            limits: Limits::default(),
            cli: Cli::of_this_computer(),
            on: !cfg!(target_os = "linux"),
        }
    }
}

/// The words that start the git the host's one tool finder gives, with no folder an agent
/// can write, or why there are none.
fn host_git() -> Result<Vec<OsString>, &'static str> {
    let layout = crate::layout::installed_layout().ok_or(NO_GIT)?;
    git_in(&crate::search_places::places(&layout))
}

/// The words that start the git found in the places. Input: the places. Output: the words,
/// [`GIT_REPLACEABLE`] for a git someone else could replace, [`GIT_SECOND_NAME`] or
/// [`NO_GIT`].
pub(crate) fn git_in(
    places: &kernel_processes::finding::Places,
) -> Result<Vec<OsString>, &'static str> {
    match program_words("git", places) {
        Ok((program, words)) => Ok(std::iter::once(program).chain(words).collect()),
        Err(PROGRAM_REPLACEABLE) => Err(GIT_REPLACEABLE),
        Err(PROGRAM_SECOND_NAME) => Err(GIT_SECOND_NAME),
        Err(_) => Err(NO_GIT),
    }
}

/// The `git_remote` provider of one job.
pub struct GitRemote<'a, 's> {
    secrets: &'a Secrets<'s>,
    setup: Setup,
    installs: &'a Installs,
    stopping: &'a dyn Fn() -> bool,
    job: String,
    home_moving: bool,
}

impl<'a, 's> GitRemote<'a, 's> {
    /// The provider. Inputs: the job's secret store, the setup, the count of work a host
    /// stop asks about and whether the host is stopping. Output: the provider.
    ///
    /// # Panics
    ///
    /// When the web address is neither https nor plain http on a loopback address.
    pub fn new(
        secrets: &'a Secrets<'s>,
        setup: Setup,
        installs: &'a Installs,
        stopping: &'a dyn Fn() -> bool,
    ) -> Self {
        let loopback = match setup.web.host() {
            Some(url::Host::Ipv4(address)) => address.is_loopback(),
            Some(url::Host::Ipv6(address)) => address.is_loopback(),
            _ => false,
        };
        assert!(
            setup.web.scheme() == "https" || (setup.web.scheme() == "http" && loopback),
            "a token goes only over https, or to this computer"
        );
        Self {
            secrets,
            setup,
            installs,
            stopping,
            job: String::new(),
            home_moving: false,
        }
    }

    /// Names the job a clone runs for, so a clone put in place can be told to it after a
    /// stop. Input: the job's id. Output: the provider.
    #[must_use]
    pub(crate) fn for_job(mut self, job: &str) -> Self {
        job.clone_into(&mut self.job);
        self
    }

    /// The web address of a repository, with no user or password, and its host as a token's
    /// hosts name it. Inputs: the owner and the name, each a plain word.
    fn address(&self, owner: &str, name: &str) -> Option<(url::Url, String)> {
        let address = self.setup.web.join(&format!("{owner}/{name}.git")).ok()?;
        assert!(address.username().is_empty() && address.password().is_none());
        let host = address.host_str()?;
        let host = match address.port() {
            Some(port) => format!("{host}:{port}"),
            None => host.to_owned(),
        };
        Some((address, host))
    }

    /// Refuses clones while a move of the projects folder is on record. Input: whether one
    /// is. Output: the provider.
    #[must_use]
    pub(crate) fn while_home_moves(mut self, moving: bool) -> Self {
        self.home_moving = moving;
        self
    }
}

fn failed(code: &str) -> Refusal {
    Refusal::Failed {
        code: code.to_owned(),
    }
}

impl git_remote::Provide for GitRemote<'_, '_> {
    fn clone(
        &self,
        caller: &'static str,
        owner: String,
        name: String,
        token: Secret,
    ) -> Result<Cloned, Refusal> {
        clone::clone(self, caller, (&owner, &name), token.kernel_id()).map_err(failed)
    }

    fn push(
        &self,
        caller: &'static str,
        owner: String,
        name: String,
        commit: String,
        branch: String,
        token: Secret,
    ) -> Result<(), Refusal> {
        let what = (commit.as_str(), branch.as_str());
        push::push(self, caller, (&owner, &name), what, token.kernel_id()).map_err(failed)
    }

    fn keep_cli_token(&self, caller: &'static str) -> Result<bool, Refusal> {
        if !self.setup.on {
            return Ok(false);
        }
        self.setup
            .cli
            .keep(self.secrets, caller, self.stopping)
            .map_err(failed)
    }
}

/// Removes the folders clones recorded under this state root and did not finish, and the
/// commits kept too long for a push. Input: the state root. Output: nothing.
pub(crate) fn sweep_at_start(state_root: &Path) {
    clone::sweep(&state_root.join(RECORDS));
    push::sweep(&state_root.join(push::PUSHES));
}

/// The clone a host put in place and has not yet recorded as done. Input: the state root.
/// Output: its job and folder, or none.
pub(crate) fn placed(state_root: &Path) -> Option<(String, String)> {
    clone::placed(&state_root.join(RECORDS))
}

/// Drops what was written down about the clone put in place, once its end is recorded.
/// Input: the state root.
pub(crate) fn forget_placed(state_root: &Path) {
    let _ = std::fs::remove_file(clone::placing_record(&state_root.join(RECORDS)));
}

/// Ends every process this host started and every group one of them leads. Sessions that
/// left the host's process tree, as a tmux server does, are not touched.
#[cfg(unix)]
pub(crate) fn end_started() {
    command::end_descendants(std::process::id());
}

/// Waits, for a bounded time, until no counted work is left, so a clone has ended its git
/// before the host goes. Input: the count. Output: nothing.
pub(crate) fn drain(installs: &Installs) {
    let since = Instant::now();
    while installs.running() > 0 && since.elapsed() < DRAIN_TIME {
        std::thread::sleep(command::POLL);
    }
}
