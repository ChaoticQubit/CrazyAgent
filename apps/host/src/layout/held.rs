use std::path::Path;

use kernel_sandbox::engine_root::EngineRoot;
use kernel_sandbox::error::{SandboxError, invalid};
use kernel_sandbox::net::{SandboxNetwork, SandboxRemote};
use kernel_sandbox::ports::PROXY_PORTS;
use kernel_sandbox::profile::ProjectSandbox;
use kernel_sandbox::profile::installed::InstalledSandbox;

use super::{
    ENGINE_DATABASE, HOST_ACCESS, HOST_HOOKS, HostLayout, hook_layout, refuse_outside,
    saved_settings,
};
use crate::project_policy::{LaunchPaths, Reader};

/// Whether this computer can hold an agent of a project in a worktree of its own, asked with the
/// project's choices and the network every agent has before there is a worktree: a sandbox like
/// the agent's is installed, starts nothing and is never handed out. Inputs: the layout, the
/// project, the run's home, temp folder and profile, and the choices. Output: Ok, or the refusal
/// the agent's own start would give.
pub(crate) fn agents_held(
    layout: &HostLayout,
    project_root: &Path,
    [agent_home, agent_tmp, profile]: [&Path; 3],
    paths: &LaunchPaths,
) -> Result<(), SandboxError> {
    let proxied = SandboxRemote::Loopback(*PROXY_PORTS.start());
    let network = SandboxNetwork::Only(vec![proxied]);
    refuse_outside(layout, profile, agent_home, agent_tmp).map_err(invalid)?;
    assert_eq!(
        hook_layout().as_ref(),
        Some(layout),
        "the hooks read the layout given"
    );
    let engine = EngineRoot::of_database(&layout.state_root.join(ENGINE_DATABASE))?;
    let mut sandbox =
        ProjectSandbox::new(&HOST_HOOKS, project_root, agent_home, agent_tmp, network)?
            .guard_engine(&engine)?;
    for root in layout.retained() {
        sandbox = sandbox.guard_retained(root)?;
    }
    let sandbox = sandbox.guard_retained(layout.hooks_root())?.for_agent();
    let sandbox = paths.applied(
        &HOST_ACCESS,
        sandbox,
        project_root,
        &layout.state_root,
        Reader::Agent,
    )?;
    let settings = saved_settings(layout);
    let installed = InstalledSandbox::install(
        sandbox.limit_sockets(settings.linux_sockets),
        profile,
        settings.linux_supervisor,
        settings.linux_strict,
    )?;
    match installed.agent_gap() {
        Some(gap) => Err(SandboxError::Unavailable(gap.reason().into())),
        None => Ok(()),
    }
}
