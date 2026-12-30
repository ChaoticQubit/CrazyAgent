//! The host's half of git in a project's editor.

use std::path::PathBuf;

use super::Sandbox;
use crate::editor::git_shim::{Hold, OwnGit};

/// What the host does for the git of the projects' editors.
pub(crate) struct EditorGit {
    sandbox: Sandbox<'static>,
}

impl EditorGit {
    /// The host's own, over its layout and the places programs are found in.
    pub(crate) fn host() -> Self {
        Self {
            sandbox: Box::new(super::installed),
        }
    }
}

impl OwnGit for EditorGit {
    fn program(&self) -> Option<PathBuf> {
        let (_, exec) = (self.sandbox)()?;
        exec.agent_git_ready().then(|| exec.git.clone()).flatten()
    }

    fn hold(&self, _: &str) -> Result<Box<dyn Hold>, String> {
        Err("The editor cannot stage in this project yet. Use your own terminal.".to_owned())
    }
}
