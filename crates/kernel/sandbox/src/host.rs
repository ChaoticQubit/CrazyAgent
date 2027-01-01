#[cfg(target_os = "linux")]
use crate::linux::launch as linux;
use crate::profile::{ProjectSandbox, linux_unbridged_notice_on};
use crate::settings::LinuxSupervisor;
use std::path::Path;

/// What this Linux holds for an agent beyond its Landlock file and network rules: `nested` when it
/// starts agents in a process namespace of their own, `scoped` when the kernel keeps their signals
/// inside their own Landlock domain (Linux 6.12 or newer), `supervised` when the call supervisor
/// holds every guard here, as launches start it, `root` when CrazyAgent runs as root, where it
/// starts no supervisor, `armored` when AppArmor's user namespace restriction is why it nests none,
/// and `routed` when it gives an agent limited to ports on any host a network of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LinuxHost {
    pub nested: bool,
    pub scoped: bool,
    pub supervised: bool,
    pub root: bool,
    pub armored: bool,
    pub routed: bool,
}

/// Why the app's own git may not change a project's git folder on this Linux: the owner turned the
/// call supervisor off, CrazyAgent runs as root, the kernel holds no Landlock rules, or the
/// supervisor does not work here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitGap {
    SupervisorOff,
    Root,
    NoLandlock,
    SupervisorFails,
}

/// Why this Linux cannot hold an agent confined to a worktree of its own: what keeps the app's own
/// git from writing ([`GitGap`]) keeps nothing safe from the agent either, or no control group can
/// be made for its run, so a process that left the run would outlive its stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentGap {
    SupervisorOff,
    Root,
    NoLandlock,
    SupervisorFails,
    NoRunGroup,
}

impl AgentGap {
    /// What an agent of its own worktree lacks here. Inputs: why no call supervisor holds its
    /// launch, if none does, whether the end of its outer process ends every process it started,
    /// and the question whether a control group can be made, asked only when nothing else ends
    /// them. Output: the first thing missing, or none when the launch is held.
    pub fn of(
        unsupervised: Option<GitGap>,
        ends_every_session: bool,
        makes_groups: impl FnOnce() -> bool,
    ) -> Option<Self> {
        match unsupervised {
            Some(GitGap::SupervisorOff) => Some(Self::SupervisorOff),
            Some(GitGap::Root) => Some(Self::Root),
            Some(GitGap::NoLandlock) => Some(Self::NoLandlock),
            Some(GitGap::SupervisorFails) => Some(Self::SupervisorFails),
            None if ends_every_session || makes_groups() => None,
            None => Some(Self::NoRunGroup),
        }
    }

    /// The reason the refusal of such an agent carries, which
    /// [`refusal_code`](crate::lines::refusal_code) gives a code of its own. Output: the reason.
    pub const fn reason(self) -> &'static str {
        match self {
            Self::SupervisorOff => {
                "an agent in its own worktree needs the Linux call supervisor, which is off in \
                 Settings"
            }
            Self::Root => {
                "an agent in its own worktree needs the Linux call supervisor, which does not \
                 start as root"
            }
            Self::NoLandlock => {
                "an agent in its own worktree needs Landlock file rules (Linux 6.2 or newer); \
                 bubblewrap alone cannot give the git folders their own rights"
            }
            Self::SupervisorFails => {
                "an agent in its own worktree needs the Linux call supervisor to keep the \
                 project's git folder, and it does not hold on this Linux"
            }
            Self::NoRunGroup => {
                "an agent in its own worktree needs a control group of its own, so that its stop \
                 ends every process it started, and CrazyAgent may make none here"
            }
        }
    }
}

impl LinuxHost {
    /// What this Linux holds under the owner's Linux call supervisor setting: supervised
    /// only while it is On, and run as root only while it is not Off, so the root line says
    /// why no supervisor runs. Input: the setting, none when it cannot be read, which shows
    /// every line. Output: the facts the access lines read; what is kept is never changed.
    pub fn under(self, calls: Option<LinuxSupervisor>) -> Self {
        assert!(!(self.root && self.supervised));
        let held = Self {
            supervised: self.supervised && calls == Some(LinuxSupervisor::On),
            root: self.root && calls != Some(LinuxSupervisor::Off),
            ..self
        };
        assert!(self.supervised || !held.supervised);
        assert!(!(held.root && held.supervised));
        held
    }
}

/// [`linux_unbridged_notice_on`] for this computer as it was last read, under the owner's
/// call supervisor setting ([`LinuxHost::under`]). Inputs: the project's network choice,
/// the agent's sandbox as launched and the setting, none when it cannot be read, which
/// counts as no supervisor. Output: the sentences, or none.
pub fn linux_unbridged_notice(
    choice: crate::policy::AgentNetwork,
    sandbox: &ProjectSandbox,
    calls: Option<LinuxSupervisor>,
) -> Option<String> {
    let host = linux_host_kept().map(|host| host.under(calls));
    linux_unbridged_notice_on(host, choice, sandbox)
}

/// What this computer holds as [`LinuxHost`] says, read through the sandbox helper its
/// launches take, again once what is kept is a minute old. A reader calls it before it opens
/// its database transaction, so no view inside one waits on a program. No input. Output:
/// none on another system; on Linux the facts, each false when it cannot be read, so its
/// gap line is shown.
pub fn linux_host() -> Option<LinuxHost> {
    #[cfg(target_os = "linux")]
    {
        Some(linux::host::host_now())
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

/// What this computer holds as [`linux_host`] last read it, however long ago, so a caller
/// inside a database transaction starts no helper; it reads only when nothing was read
/// yet. No input. Output: as [`linux_host`].
pub fn linux_host_kept() -> Option<LinuxHost> {
    #[cfg(target_os = "linux")]
    {
        Some(linux::host::host_kept())
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

/// Tells whether a project may hold a git repository besides its own top-level `.git`,
/// which an agent may still change under the call supervisor: on Linux what a bounded read
/// of the folder finds; elsewhere yes, where no Linux line shows. Input: the project
/// folder. Output: true when one may be there.
pub fn linux_other_git(project: &Path) -> bool {
    #[cfg(target_os = "linux")]
    {
        linux::host::holds_other_git(project)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = project;
        true
    }
}
