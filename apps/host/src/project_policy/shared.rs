use std::path::{Path, PathBuf};

use kernel_sandbox::error::SandboxError;
use kernel_sandbox::paths;
use kernel_sandbox::policy::AgentAccess;
use kernel_sandbox::profile::ProjectSandbox;

use super::LaunchPaths;

impl LaunchPaths {
    /// Keeps the project folder's secret files closed to an agent, open again only those the
    /// owner shared back inside a folder the saved choice shares. Full access keeps none.
    /// Inputs: the agent's sandbox and the project root. Output: the sandbox, or the refusal.
    pub(crate) fn secrets_closed(
        &self,
        sandbox: ProjectSandbox,
        project_root: &Path,
    ) -> Result<ProjectSandbox, SandboxError> {
        if self.policy.access == AgentAccess::Full {
            return Ok(sandbox);
        }
        let root = paths::canonical(project_root)?;
        let shared = &self.policy.shared_folders;
        let revealed: Vec<PathBuf> = shared
            .secrets
            .iter()
            .filter(|path| shared.shares(path.split('/').next().unwrap_or_default()))
            .map(|path| root.join(path))
            .collect();
        sandbox.keep_project_secrets(&root, &revealed)
    }
}
