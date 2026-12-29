//! The `git_publish` capabilities the host serves: reading how a project's git stands,
//! writing the files a publish needs, scanning what would be published and committing it.
//! No git here reads the project's config, hooks or filters: each runs in a private git
//! folder under the state root.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use sdk::Refusal;
use sdk::generated::git_publish::{self, Committed, Local, Scan};

use crate::sdk_install::Installs;

#[cfg(unix)]
mod commit;
#[cfg(unix)]
mod files;
#[cfg(unix)]
mod scan;
#[cfg(unix)]
mod secrets;
#[cfg(all(test, unix))]
#[path = "git_publish_tests.rs"]
mod tests;

/// The folder under the state root that holds the private folders of running calls.
const SCRATCH: &str = "github-publish";

const FAILED: &str = "github_publish_failed";

/// The `git_publish` provider of one job: how a project id names its folder, the folder
/// private work is done in, the words that start git, the count of work a host stop asks
/// about and whether the host is stopping.
pub struct GitPublish<'a> {
    pub root_of: &'a dyn Fn(&str) -> Option<PathBuf>,
    pub scratch: PathBuf,
    pub git: Box<dyn Fn() -> Option<Vec<OsString>>>,
    pub installs: &'a Installs,
    pub stopping: &'a dyn Fn() -> bool,
}

impl<'a> GitPublish<'a> {
    /// The host's own provider. Inputs: the state root, the project lookup, the count and
    /// the stop flag. Output: the provider.
    pub(crate) fn host(
        state_root: &Path,
        root_of: &'a dyn Fn(&str) -> Option<PathBuf>,
        installs: &'a Installs,
        stopping: &'a dyn Fn() -> bool,
    ) -> Self {
        Self {
            root_of,
            scratch: state_root.join(SCRATCH),
            git: Box::new(crate::git_remote::host_git),
            installs,
            stopping,
        }
    }
}

/// The lookup of a project's folder in the host's saved records. Input: the state root.
/// Output: the lookup.
pub(crate) fn saved_projects(state_root: &Path) -> impl Fn(&str) -> Option<PathBuf> {
    use crate::agents::Projects as _;
    let projects = crate::agents::host::HostProjects(state_root.to_path_buf());
    move |project| projects.root(project)
}

/// Removes the private folders a stopped host left. Input: the state root. Output: nothing.
pub(crate) fn sweep_at_start(state_root: &Path) {
    let _ = std::fs::remove_dir_all(state_root.join(SCRATCH));
}

fn refused(code: &'static str) -> Refusal {
    Refusal::Failed {
        code: code.to_owned(),
    }
}

#[cfg(unix)]
impl git_publish::Provide for GitPublish<'_> {
    fn inspect(&self, _: &'static str, project: String) -> Result<Local, Refusal> {
        commit::inspect(self, &project).map_err(refused)
    }

    fn scan(
        &self,
        _: &'static str,
        project: String,
        written: Vec<String>,
    ) -> Result<Scan, Refusal> {
        commit::scan(self, &project, &written).map_err(refused)
    }

    fn prepare(
        &self,
        _: &'static str,
        project: String,
        lines: String,
        docs: bool,
        dependabot: bool,
        security: bool,
    ) -> Result<Vec<String>, Refusal> {
        let choices = files::Choices {
            docs,
            dependabot,
            security,
        };
        commit::root(self, &project)
            .and_then(|root| files::prepare(&root, &lines, &choices))
            .map_err(refused)
    }

    fn commit(
        &self,
        _: &'static str,
        project: String,
        written: Vec<String>,
        login: String,
        user_id: u64,
    ) -> Result<Committed, Refusal> {
        commit::commit(self, &project, &written, (&login, user_id)).map_err(refused)
    }
}

#[cfg(not(unix))]
impl git_publish::Provide for GitPublish<'_> {
    fn inspect(&self, _: &'static str, _: String) -> Result<Local, Refusal> {
        Err(refused("github_publish_unsupported"))
    }

    fn scan(&self, _: &'static str, _: String, _: Vec<String>) -> Result<Scan, Refusal> {
        Err(refused("github_publish_unsupported"))
    }

    fn prepare(
        &self,
        _: &'static str,
        _: String,
        _: String,
        _: bool,
        _: bool,
        _: bool,
    ) -> Result<Vec<String>, Refusal> {
        Err(refused("github_publish_unsupported"))
    }

    fn commit(
        &self,
        _: &'static str,
        _: String,
        _: Vec<String>,
        _: String,
        _: u64,
    ) -> Result<Committed, Refusal> {
        Err(refused("github_publish_unsupported"))
    }
}
