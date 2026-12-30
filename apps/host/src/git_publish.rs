//! The `git_publish` capabilities the host serves: reading how a project's git stands,
//! writing the files a publish needs, scanning what would be published and committing it.
//! Every git here runs in a sandbox that reads the project and writes only a private folder
//! under the state root; the host itself reads the files that are published and writes what
//! goes into the project, through open folders that follow no link.

use std::path::Path;
#[cfg(unix)]
use std::path::PathBuf;

use sdk::Refusal;
use sdk::generated::git_publish::{self, Approved, Committed, Local, Prepared, Scan};

#[cfg(unix)]
use crate::layout::HostLayout;
#[cfg(unix)]
use crate::sdk_exec::ExecCaps;
#[cfg(unix)]
use crate::sdk_install::Installs;

#[cfg(unix)]
mod commit;
#[cfg(unix)]
mod confined;
#[cfg(unix)]
pub(crate) mod editor;
#[cfg(unix)]
mod files;
#[cfg(unix)]
mod held;
#[cfg(unix)]
mod ignores;
#[cfg(unix)]
mod kept;
#[cfg(unix)]
mod scan;
#[cfg(unix)]
mod secrets;
#[cfg(unix)]
mod seen;
#[cfg(unix)]
mod take;
#[cfg(all(test, unix))]
#[path = "git_publish_tests.rs"]
mod tests;

/// The folder under the state root that holds the private folders of running calls.
const SCRATCH: &str = "github-publish";

#[cfg(unix)]
const FAILED: &str = "github_publish_failed";
#[cfg(unix)]
const CANNOT_LOCK: &str = "github_publish_disk_cannot_lock";

/// The host's folders and the maker of a run's own, or none where the host has no git.
#[cfg(unix)]
type Sandbox<'a> = Box<dyn Fn() -> Option<(HostLayout, ExecCaps)> + Send + Sync + 'a>;

/// The host's own folders and a maker of runs over them.
#[cfg(unix)]
fn installed() -> Option<(HostLayout, ExecCaps)> {
    let layout = crate::layout::installed_layout()?;
    let places = crate::search_places::places(&layout);
    Some((layout.clone(), ExecCaps::new(layout, places)))
}

/// Where the owner's git keeps its settings: the home folder and the folder of settings.
#[cfg(unix)]
pub(crate) struct OwnerGit {
    pub(crate) home: PathBuf,
    pub(crate) config: PathBuf,
    /// Whether the settings of the whole computer count too.
    pub(crate) system: bool,
}

#[cfg(unix)]
impl OwnerGit {
    fn from_environment() -> Option<Self> {
        let set = |name| {
            std::env::var_os(name)
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
        };
        let home = set("HOME")?;
        Some(Self {
            config: set("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config")),
            home,
            system: true,
        })
    }
}

/// The `git_publish` provider of one job: how a project id names its folder, what a sandbox
/// is made from, where the owner's git keeps its settings, the count of work a host stop asks about and whether the host is stopping.
#[cfg(unix)]
pub(crate) struct GitPublish<'a> {
    pub(crate) root_of: &'a dyn Fn(&str) -> Option<PathBuf>,
    pub(crate) sandbox: Sandbox<'a>,
    pub(crate) owner: Option<OwnerGit>,
    pub(crate) installs: &'a Installs,
    pub(crate) stopping: &'a dyn Fn() -> bool,
    /// A step run at each named point of a commit, for the rows that change the project there.
    #[cfg(test)]
    pub(crate) at: &'a dyn Fn(&str),
}

/// The `git_publish` provider on a system where no project is published: every call is refused.
#[cfg(not(unix))]
pub(crate) struct GitPublish;

#[cfg(unix)]
impl<'a> GitPublish<'a> {
    /// The host's own provider. Inputs: the project lookup, the count and the stop flag.
    /// Output: the provider.
    pub(crate) fn host(
        root_of: &'a dyn Fn(&str) -> Option<PathBuf>,
        installs: &'a Installs,
        stopping: &'a dyn Fn() -> bool,
    ) -> Self {
        Self {
            root_of,
            sandbox: Box::new(installed),
            owner: OwnerGit::from_environment(),
            installs,
            stopping,
            #[cfg(test)]
            at: &|_| (),
        }
    }

    /// Marks a point of a commit, which does nothing outside a test.
    fn reached(&self, _point: &str) {
        #[cfg(test)]
        (self.at)(_point);
    }
}

/// The lookup of a project's folder in the host's saved records. Input: the state root.
/// Output: the lookup.
#[cfg(unix)]
pub(crate) fn saved_projects(state_root: &Path) -> impl Fn(&str) -> Option<PathBuf> + use<> {
    use crate::agents::Projects as _;
    let projects = crate::agents::host::HostProjects(state_root.to_path_buf());
    move |project| projects.root(project)
}

/// Finishes or undoes the commits a stopped host was in the middle of, and removes the
/// private folders it left and the copies of remotes nobody used for long. Input: the state
/// root. Output: nothing.
pub(crate) fn sweep_at_start(state_root: &Path) {
    #[cfg(unix)]
    {
        held::settle(&state_root.join(SCRATCH));
        crate::git_remote::push::sweep(&state_root.join(editor::mirror::COPIES));
    }
    #[cfg(not(unix))]
    let _ = std::fs::remove_dir_all(state_root.join(SCRATCH));
}

fn refused(code: &'static str) -> Refusal {
    Refusal::Failed {
        code: code.to_owned(),
    }
}

#[cfg(unix)]
impl git_publish::Provide for GitPublish<'_> {
    fn inspect(&self, _: &'static str, project: String, docs: bool) -> Result<Local, Refusal> {
        commit::inspect(self, &project, docs).map_err(refused)
    }

    fn scan(
        &self,
        _: &'static str,
        project: String,
        written: Vec<String>,
        docs: bool,
    ) -> Result<Scan, Refusal> {
        commit::scan(self, &project, &written, docs).map_err(refused)
    }

    fn prepare(
        &self,
        _: &'static str,
        project: String,
        lines: String,
        docs: bool,
        dependabot: bool,
        security: bool,
        approved: Option<String>,
    ) -> Result<Prepared, Refusal> {
        let choices = files::Choices {
            docs,
            dependabot,
            security,
        };
        seen::prepare(self, &project, &lines, &choices, approved.as_deref()).map_err(refused)
    }

    fn commit(
        &self,
        _: &'static str,
        project: String,
        written: Vec<String>,
        docs: bool,
        approved: Approved,
        login: String,
        user_id: u64,
    ) -> Result<Committed, Refusal> {
        commit::commit(self, &project, &written, docs, &approved, (&login, user_id))
            .map_err(refused)
    }

    fn attach(
        &self,
        _: &'static str,
        project: String,
        owner: String,
        name: String,
        branch: String,
        commit: String,
    ) -> Result<bool, Refusal> {
        kept::attach(self, &project, (&owner, &name), (&branch, &commit)).map_err(refused)
    }

    fn drop(&self, _: &'static str, commit: String) -> Result<(), Refusal> {
        kept::drop(self, &commit).map_err(refused)
    }
}

#[cfg(not(unix))]
impl git_publish::Provide for GitPublish {
    fn inspect(&self, _: &'static str, _: String, _: bool) -> Result<Local, Refusal> {
        Err(refused("github_publish_unsupported"))
    }

    fn scan(&self, _: &'static str, _: String, _: Vec<String>, _: bool) -> Result<Scan, Refusal> {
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
        _: Option<String>,
    ) -> Result<Prepared, Refusal> {
        Err(refused("github_publish_unsupported"))
    }

    fn commit(
        &self,
        _: &'static str,
        _: String,
        _: Vec<String>,
        _: bool,
        _: Approved,
        _: String,
        _: u64,
    ) -> Result<Committed, Refusal> {
        Err(refused("github_publish_unsupported"))
    }

    fn attach(
        &self,
        _: &'static str,
        _: String,
        _: String,
        _: String,
        _: String,
        _: String,
    ) -> Result<bool, Refusal> {
        Err(refused("github_publish_unsupported"))
    }

    fn drop(&self, _: &'static str, _: String) -> Result<(), Refusal> {
        Err(refused("github_publish_unsupported"))
    }
}
