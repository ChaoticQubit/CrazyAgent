#[cfg(target_os = "linux")]
use std::fs;
#[cfg(unix)]
use std::path::Path;
#[cfg(any(target_os = "linux", all(test, unix)))]
use std::path::PathBuf;

#[cfg(unix)]
use kernel_common::names::ENGINE_DATABASE;
#[cfg(unix)]
use kernel_sandbox::engine_root::EngineRoot;
#[cfg(unix)]
use kernel_sandbox::error::SandboxError;
#[cfg(target_os = "linux")]
use kernel_sandbox::error::invalid;
#[cfg(unix)]
use kernel_sandbox::ide_shell;
#[cfg(unix)]
use kernel_sandbox::net::SandboxNetwork;
#[cfg(unix)]
use kernel_sandbox::policy::AgentAccess;
#[cfg(all(unix, not(target_os = "linux")))]
use kernel_sandbox::policy::AgentNetwork;
#[cfg(target_os = "linux")]
use kernel_sandbox::profile::ProjectSandbox;
#[cfg(target_os = "linux")]
use kernel_sandbox::profile::installed::InstalledSandbox;
#[cfg(target_os = "linux")]
use kernel_sandbox::toolchains::{ToolHomes, make_tmp, prepare_cargo_home};

#[cfg(unix)]
use super::{HOST_ACCESS, HOST_HOOKS, HostLayout};
#[cfg(target_os = "linux")]
use super::{hook_layout, private_folder, saved_settings};
#[cfg(unix)]
use crate::project_policy::{LaunchPaths, Reader};

/// The folder in the state root that holds the home, temp folder and profile of each project's
/// shells.
#[cfg(target_os = "linux")]
const SHELLS_FOLDER: &str = "ide-shell";

/// The system's list of login shells, and the most of it that is read.
#[cfg(target_os = "linux")]
const SHELLS: &str = "/etc/shells";
#[cfg(target_os = "linux")]
const SHELLS_BYTES_MAX: u64 = 16 * 1024;

/// The shells tried, in this order, when the owner's own cannot run.
#[cfg(any(target_os = "linux", all(test, unix)))]
const FALLBACK_SHELLS: [&str; 2] = ["/bin/bash", "/bin/sh"];

/// Why this computer serves no project shell, as a fixed code, or none.
pub(crate) fn shell_unserved() -> Option<&'static str> {
    let served = cfg!(any(target_os = "macos", target_os = "linux"));
    (!served).then_some("terminal_unserved")
}

/// The access level a project's shell runs at for the saved one. A shell works in the
/// project's own folder, where Own branch gives nothing more than Sandboxed. Input: the saved
/// level. Output: Sandboxed or Full access.
#[cfg(unix)]
pub(crate) fn shell_access(saved: AgentAccess) -> AgentAccess {
    match saved {
        AgentAccess::Full => AgentAccess::Full,
        AgentAccess::Sandboxed | AgentAccess::OwnBranch => AgentAccess::Sandboxed,
    }
}

/// The command of the owner's login shell confined to one project: the project's folder is
/// writable, the host's state is guarded, and it has a home of its own. It reads what the
/// project's saved policy lets its agents read and reaches only `network`. Inputs: the
/// layout, the project's id and folder, the shell, the saved choices and the network.
/// Output: the command, or the refusal.
#[cfg(all(unix, not(target_os = "linux")))]
pub(crate) fn project_shell(
    layout: &HostLayout,
    project: &str,
    root: &Path,
    shell: &Path,
    paths: &LaunchPaths,
    network: SandboxNetwork,
) -> Result<std::process::Command, SandboxError> {
    let engine = EngineRoot::of_database(&layout.state_root.join(ENGINE_DATABASE))?;
    let terminal = [("TERM".into(), "xterm-256color".into())];
    ide_shell::command_reaching(
        &HOST_HOOKS,
        &ide_shell::Launch {
            root: &engine,
            project,
            folder: root,
            cwd: root,
            shell,
            arguments: &[],
            incoming: &terminal,
            extra_reads: &[],
            level: shell_access(paths.policy().access),
            network: AgentNetwork::None,
            kept_ports: &[],
            agent_files: paths.agent_files(),
        },
        network,
        |sandbox| {
            let sandbox = sandbox.guard_retained(layout.hooks_root())?;
            let reader = Reader::ProjectShell;
            paths.applied(&HOST_ACCESS, sandbox, root, &layout.state_root, reader)
        },
    )
}

/// The boundary one project's shell runs in and the shell it starts: the project's folder is
/// writable less what its agents may not change either, the host's state is closed, and it has a
/// home of its own, kept from one shell to the next less the files a shell runs on its own, the
/// programs first on its search path, the settings by which git, cargo, npm and yarn run a program
/// and the user's own Python packages, which each shell starts without. What else a program of a
/// shell left in that home, the next shell's programs read. It reads what the project's saved
/// policy lets its agents read and reaches only `network`. It is installed as an agent's is, under
/// the owner's Linux settings, and for the same missing parts of this computer it is refused as an
/// agent is. Inputs: the layout, the project's id and folder, the owner's shell when there is one,
/// the saved choices and the network. Output: the boundary and the shell with what its terminal says
/// of it, or the refusal.
#[cfg(target_os = "linux")]
pub(crate) fn project_shell(
    layout: &HostLayout,
    project: &str,
    root: &Path,
    owners: Option<PathBuf>,
    paths: &LaunchPaths,
    network: SandboxNetwork,
) -> Result<(InstalledSandbox, Started), SandboxError> {
    assert_eq!(
        hook_layout().as_ref(),
        Some(layout),
        "the hooks read the layout given"
    );
    kernel_common::names::validate_identity(project).map_err(invalid)?;
    let engine = EngineRoot::of_database(&layout.state_root.join(ENGINE_DATABASE))?;
    let place = engine.path().join(SHELLS_FOLDER).join(project);
    let (home, tmp) = (place.join("home"), place.join("tmp"));
    for folder in [&engine.path().join(SHELLS_FOLDER), &place, &home, &tmp] {
        private_child(folder)?;
    }
    let toolchain = HOST_HOOKS.toolchain;
    (toolchain.remove_shell_startup)(&home, engine.path()).map_err(invalid)?;
    crate::agents::terminal::reset_tool_settings(&home).map_err(invalid)?;
    let links = prepare_cargo_home(toolchain, &home, &ToolHomes::owner()?)?;
    let mut sandbox =
        ProjectSandbox::new(&HOST_HOOKS, root, &home, &tmp, network)?.guard_engine(&engine)?;
    for retained in layout.retained() {
        sandbox = sandbox.guard_retained(retained)?;
    }
    let sandbox = sandbox
        .guard_retained(layout.hooks_root())?
        .keep_cache_links(links)
        .allow_scratch(&make_tmp(toolchain, &home)?)?
        .keep_owner_config()
        .protect_agent_files(paths.agent_files());
    let reader = Reader::ProjectShell;
    let sandbox = paths
        .applied(&HOST_ACCESS, sandbox, root, &layout.state_root, reader)?
        .guard_engine(&engine)?
        .for_project_shell();
    let account = ide_shell::owner_shell().ok();
    let shell = shell_that_runs(
        owners.into_iter().chain(account),
        &listed_shells(),
        |real| !real.starts_with(root) && sandbox.reads(real),
    )
    .ok_or_else(|| invalid("no login shell of this computer runs in the sandbox"))?;
    let settings = saved_settings(layout);
    let installed = InstalledSandbox::install(
        sandbox.limit_sockets(settings.linux_sockets),
        &place.join("shell.sb"),
        settings.linux_supervisor,
        settings.linux_strict,
    )?;
    Ok((installed, shell))
}

/// Makes a folder private to this user, or takes the one that is there. Input: the folder.
/// Output: done, or `Invalid` for a link, a file or a folder another user reaches.
#[cfg(target_os = "linux")]
fn private_child(folder: &Path) -> Result<(), SandboxError> {
    use std::os::unix::fs::DirBuilderExt as _;
    match fs::DirBuilder::new().mode(0o700).create(folder) {
        Err(error) if error.kind() != std::io::ErrorKind::AlreadyExists => return Err(error.into()),
        _ => {}
    }
    match private_folder(folder)? {
        true => Ok(()),
        false => Err(invalid("the terminal folder must be a real private folder")),
    }
}

/// The login shells the system lists, none where its list cannot be read.
#[cfg(target_os = "linux")]
fn listed_shells() -> Vec<PathBuf> {
    use std::io::Read as _;
    let mut text = String::new();
    let read = fs::File::open(SHELLS)
        .and_then(|file| file.take(SHELLS_BYTES_MAX).read_to_string(&mut text));
    if let Err(error) = read {
        eprintln!("terminal_shells_unlisted {error}");
        return Vec::new();
    }
    text.lines()
        .map(|line| PathBuf::from(line.trim()))
        .collect()
}

/// The shell a project's terminal starts and, when that is not the owner's own, the line that says
/// so there.
#[cfg(any(target_os = "linux", all(test, unix)))]
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Started {
    pub(crate) shell: PathBuf,
    pub(crate) notice: Option<String>,
}

/// The shell a project's terminal starts: the first of the owner's that the system lists as a
/// login shell and that the sandbox opens, else the first of [`FALLBACK_SHELLS`] it opens. Inputs:
/// the owner's shells, best first, the listed ones and whether the sandbox opens a real file.
/// Output: the shell, with a line that names it and says why the owner's first one did not start,
/// or none.
#[cfg(any(target_os = "linux", all(test, unix)))]
pub(super) fn shell_that_runs(
    owners: impl IntoIterator<Item = PathBuf>,
    listed: &[PathBuf],
    opens: impl Fn(&Path) -> bool,
) -> Option<Started> {
    let real = |shell: &Path| {
        let real = shell.canonicalize().ok().filter(|real| real.is_file());
        real.filter(|_| shell.is_absolute())
    };
    let runs = |shell: &Path| real(shell).is_some_and(|real| opens(&real));
    let owners: Vec<PathBuf> = owners.into_iter().collect();
    let own = owners
        .iter()
        .find(|shell| listed.contains(shell) && runs(shell));
    let shell = own.cloned().or_else(|| {
        let mut fallback = FALLBACK_SHELLS.iter().map(PathBuf::from);
        fallback.find(|shell| runs(shell))
    })?;
    let first = owners.first();
    if first == Some(&shell) {
        return Some(Started {
            shell,
            notice: None,
        });
    }
    let why = first.map(|first| {
        let why = match (real(first), listed.contains(first)) {
            (None, _) => "there is no such program. Choose another login shell for your account",
            (_, false) => {
                "it isn't in /etc/shells, the list of this computer's login shells. Add it there"
            }
            _ => "the sandbox can't open it. Use one that your system installed",
        };
        format!("not your own {}, because {why}", plain(first))
    });
    let why = why.unwrap_or_else(|| "because your account names no login shell".to_owned());
    let notice = format!("This terminal runs {}, {why}.", plain(&shell));
    eprintln!("terminal_shell_fallback {notice}");
    Some(Started {
        shell,
        notice: Some(notice),
    })
}

/// A path as a terminal may print it, with a question mark for each control character.
#[cfg(any(target_os = "linux", all(test, unix)))]
fn plain(path: &Path) -> String {
    let text = path.to_string_lossy();
    text.replace(char::is_control, "?")
}
