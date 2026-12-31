//! The host's half of git in a project's editor: what the editor's own git may not do inside
//! its sandbox.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::{GitPublish, OwnerGit, Sandbox};
use crate::editor::git_shim::{Hold, OwnGit, Reach, Reached};
use crate::sdk_install::{Installs, Task};

/// A remote's address, read by the host into its parts.
pub(super) mod address;
/// Which remotes the owner lets a project reach.
pub(super) mod allowed;
/// The commands the owner's settings name, and why one is not used.
mod command;
/// The servers a sign-in goes to, for which some blocks of ssh's settings apply.
mod hosts;
/// The project's own index, held and changed for one command.
pub(super) mod index;
/// The host's own copy of a remote, where its git signs in.
pub(crate) mod mirror;
/// Patterns for the names of files.
mod pattern;
/// What a command that reaches a remote asks for, with none of its words left for git.
pub(super) mod plan;
/// Pushing for the editor, once the owner has seen what goes where.
pub(super) mod push;
/// Fetching for the editor.
pub(super) mod reach;
/// Where a remote is, as the project's own settings alone say it.
pub(super) mod remote;
/// How the owner signs in.
pub(super) mod sign_in;
/// The files and commands a line of ssh's settings names.
mod ssh_names;
/// The files ssh takes the owner's settings from.
mod ssh_settings;

const STOPPING: &str = "CrazyAgent is closing. Run the command again once it is open.";

/// What the host does for the git of the projects' editors.
pub(crate) struct EditorGit(Arc<Host>);

/// Names the folder of a project.
type RootOf = dyn Fn(&str) -> Option<PathBuf> + Send + Sync;

struct Host {
    sandbox: fn() -> Option<(crate::layout::HostLayout, crate::sdk_exec::ExecCaps)>,
    root_of: Box<RootOf>,
    installs: Arc<Installs>,
}

impl EditorGit {
    /// The host's own, over its layout and the places programs are found in. Inputs: the state
    /// root, whose records say where a project is, and the count of work a host stop asks about.
    pub(crate) fn host(state_root: &Path, installs: Arc<Installs>) -> Self {
        Self(Arc::new(Host {
            sandbox: super::installed,
            root_of: Box::new(super::saved_projects(state_root)),
            installs,
        }))
    }
}

#[cfg(test)]
impl EditorGit {
    /// The host's half over one lookup of projects and a count of its own.
    pub(crate) fn over(root_of: Box<RootOf>) -> Self {
        Self(Arc::new(Host {
            sandbox: super::installed,
            root_of,
            installs: Arc::default(),
        }))
    }
}

impl Host {
    /// Runs one job over a provider of its own. Inputs: what says to stop, and the job.
    fn with<T>(&self, stopping: &dyn Fn() -> bool, job: impl FnOnce(&GitPublish<'_>) -> T) -> T {
        let sandbox: Sandbox<'_> = Box::new(self.sandbox);
        job(&GitPublish {
            root_of: &*self.root_of,
            sandbox,
            owner: OwnerGit::from_environment(),
            installs: &self.installs,
            stopping,
            #[cfg(test)]
            at: &|_| (),
        })
    }
}

impl OwnGit for EditorGit {
    fn program(&self) -> Option<PathBuf> {
        let (_, exec) = (self.0.sandbox)()?;
        exec.agent_git_ready().then(|| exec.git.clone()).flatten()
    }

    fn hold(&self, project: &str) -> Result<Box<dyn Hold>, String> {
        let taken = self
            .0
            .with(&|| false, |publish| index::take(publish, project))?;
        Ok(Box::new(Holding(Arc::clone(&self.0), taken)))
    }

    fn reach(&self, project: &str, asked: &Reach<'_>) -> Result<Reached, String> {
        let _running = self.0.installs.begin(Task::Pushes).ok_or(STOPPING)?;
        self.0
            .with(asked.stop, |publish| reach::reach(publish, project, asked))
    }
}

/// A held index and the host that changes it.
struct Holding(Arc<Host>, index::Taken);

impl Hold for Holding {
    fn carry(self: Box<Self>, index: Vec<u8>) -> Result<(), String> {
        let Self(host, taken) = *self;
        let _running = host.installs.begin(Task::Pushes).ok_or(STOPPING)?;
        host.with(&|| false, |publish| {
            index::carry(publish, taken, &index).map_err(str::to_owned)
        })
    }
}
