use super::{
    CHECK_FOLDER, CHECK_PROFILES, CHECKS_MAX, EngineError, ServerSpec, check, check_profile,
    failure, valid_id,
};
use kernel_sandbox::engine_root::EngineRoot;
use kernel_sandbox::engine_scratch::EngineScratch;
use kernel_sandbox::error::SandboxError;
use kernel_sandbox::profile::ProjectSandbox;
use kernel_sandbox::profile::installed::InstalledSandbox;
use kernel_sandbox::settings::{LinuxStrict, LinuxSupervisor};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

/// The servers whose checks run now, one entry per running check, and the servers removed
/// while one of their checks ran, whose check folder is cleared when their last check ends.
/// Both stay within [`CHECKS_MAX`], since every entry holds a check slot.
pub(super) struct Checking {
    pub(super) running: Vec<String>,
    pub(super) removed: Vec<String>,
}

static CHECKING: std::sync::Mutex<Checking> = std::sync::Mutex::new(Checking {
    running: Vec::new(),
    removed: Vec::new(),
});

pub(super) fn checking() -> std::sync::MutexGuard<'static, Checking> {
    CHECKING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// One check of one server, counted from before the engine reads the server until its run
/// in the boundary ended, before its result is recorded, so a removal in between leaves its
/// check folder to that end ([`removed_server_checks`]).
pub(super) struct CheckOf {
    id: String,
    checks: PathBuf,
}

impl CheckOf {
    /// Counts a check of `id` as running, one at a time per server, so a check never clears
    /// the fresh check folder another check of the same server runs in. Inputs: the server
    /// id and the engine's check folder, with a check slot held. Output: the count, ended
    /// when dropped, or `server_check_busy` while another check of `id` runs.
    pub(super) fn take(id: &str, checks: PathBuf, _slot: &CheckSlot) -> Result<Self, EngineError> {
        let mut checking = checking();
        if checking.running.iter().any(|running| running == id) {
            return Err(failure("server_check_busy"));
        }
        checking.running.push(id.to_owned());
        assert!(checking.running.len() <= CHECKS_MAX);
        Ok(Self {
            id: id.to_owned(),
            checks,
        })
    }
}

impl Drop for CheckOf {
    /// Ends the count, and clears the server's check folder when the server was removed while
    /// it ran and this was its last check.
    fn drop(&mut self) {
        let last_of_removed = {
            let mut checking = checking();
            let at = checking.running.iter().position(|id| *id == self.id);
            assert!(at.is_some());
            if let Some(at) = at {
                checking.running.swap_remove(at);
            }
            let left = checking.running.contains(&self.id);
            match checking.removed.iter().position(|id| *id == self.id) {
                Some(at) if !left => {
                    checking.removed.swap_remove(at);
                    true
                }
                _ => false,
            }
        };
        if last_of_removed {
            drop(remove_check_folder(&self.checks, &self.id));
        }
    }
}

/// Clears a removed server's check folder now, or when its last running check ends, so no
/// check still running puts back the folder, the profile or a grant after the clearing.
/// Inputs: the engine's check folder and the server id.
pub(super) fn removed_server_checks(checks: &Path, id: &str) {
    let running = {
        let mut checking = checking();
        let running = checking.running.iter().any(|running| running == id);
        if running && !checking.removed.iter().any(|removed| removed == id) {
            checking.removed.push(id.to_owned());
        }
        assert!(checking.removed.len() <= CHECKS_MAX);
        running
    };
    if !running {
        drop(remove_check_folder(checks, id));
    }
}

/// Clears a removed server's check folder, with whatever its checks wrote there while they
/// held the server's secrets, and its check profile: the folder moves aside at once, then on
/// a blocking thread of its own that nothing in the engine waits for, so neither a check home
/// size nor the boundary's access lists hold up the answer, the profile goes once the grants
/// its checks held are taken back ([`crate::storage::plugins::withdraw_check_profile`]) and
/// the moved folder is deleted. The start sweeps delete what a crash left. Inputs: the
/// engine's check folder and the server id. Output: the blocking task, for a row to wait on.
/// A failure other than a missing entry is logged.
pub(super) fn remove_check_folder(checks: &Path, id: &str) -> tokio::task::JoinHandle<()> {
    let aside = match crate::storage::plugins::move_check_folder_aside(checks, id) {
        Ok(aside) => aside,
        Err(problem) => {
            eprintln!("plugin_check_folder_not_removed cause={}", problem.0);
            None
        }
    };
    let (checks, id) = (checks.to_path_buf(), id.to_owned());
    tokio::task::spawn_blocking(move || {
        crate::storage::plugins::withdraw_check_profile(&checks, &id);
        if let Some(aside) = aside
            && let Err(problem) = std::fs::remove_dir_all(aside)
        {
            eprintln!("plugin_check_folder_not_removed cause={problem}");
        }
    })
}

static CHECKS: AtomicUsize = AtomicUsize::new(0);

pub(super) struct CheckSlot;

impl CheckSlot {
    pub(super) fn take() -> Result<Self, EngineError> {
        if CHECKS.fetch_add(1, Ordering::SeqCst) >= CHECKS_MAX {
            CHECKS.fetch_sub(1, Ordering::SeqCst);
            return Err(failure("server_check_busy"));
        }
        Ok(Self)
    }
}

impl Drop for CheckSlot {
    fn drop(&mut self) {
        let before = CHECKS.fetch_sub(1, Ordering::SeqCst);
        assert!(before > 0);
    }
}

/// Makes a server's check folders fresh for one check: its project folder is the engine
/// scratch made new in `<checks>/<id>`, after the last check's one is cleared, and its home
/// and temp folders are the plain private folders the engine made there. Inputs: the engine
/// folder, its check folder and the server id. Output: the project and the home and temp
/// folders, or the cause of the refusal.
pub(super) fn fresh_check_folders(
    root: &Path,
    checks: &Path,
    id: &str,
) -> Result<(EngineScratch, [PathBuf; 2]), String> {
    let cause = |error: &dyn std::fmt::Display| error.to_string();
    let [project, home, tmp] =
        crate::storage::plugins::check_sandbox_folders(checks, id).map_err(|e| cause(&e))?;
    let place = project
        .parent()
        .ok_or("check folder has no server folder")?;
    let mut private = std::fs::DirBuilder::new();
    private.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut private, 0o700);
    private.create(place).map_err(|e| cause(&e))?;
    let plain = "check folder is not the plain folder the engine made";
    for folder in [checks, place] {
        engine_made(folder).map_err(|e| cause(&e))?;
    }
    if kernel_sandbox::paths::canonical(place).map_err(|e| cause(&e))? != place {
        return Err(plain.into());
    }
    clear_check_project(&project).map_err(|e| cause(&e))?;
    let made = crate::sandbox::engine_scratch(root, place, "project").map_err(|e| cause(&e))?;
    if made.path() != project {
        return Err(plain.into());
    }
    for folder in [&home, &tmp] {
        private.create(folder).map_err(|e| cause(&e))?;
        if kernel_sandbox::paths::canonical(folder).map_err(|e| cause(&e))? != *folder {
            return Err(plain.into());
        }
    }
    Ok((made, [home, tmp]))
}

/// Refuses a folder the engine did not make: a link, no folder, or one another user owns.
/// Input: the folder. Output: unit, the refusal, or the error reading it, `NotFound` for a
/// missing one.
fn engine_made(folder: &Path) -> std::io::Result<()> {
    let metadata = std::fs::symlink_metadata(folder)?;
    #[cfg(unix)]
    let owned =
        std::os::unix::fs::MetadataExt::uid(&metadata) == rustix::process::geteuid().as_raw();
    #[cfg(not(unix))]
    let owned = true;
    if !metadata.is_dir() || metadata.file_type().is_symlink() || !owned {
        return Err(std::io::Error::other(
            "check folder is not one the engine made",
        ));
    }
    Ok(())
}

/// Clears the project folder a server's last check left, so each check runs in a fresh
/// one: only a real folder owned by this user is removed, never through a link, and a
/// missing one is left as it is. Input: the check's project folder. Output: unit, or the
/// error naming why it was not removed.
pub(super) fn clear_check_project(project: &Path) -> std::io::Result<()> {
    match engine_made(project) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
        Ok(()) => std::fs::remove_dir_all(project),
    }
}

/// What one server check's sandbox reaches beyond its own folders: its network, the local
/// model ports it keeps, the command's folder and the server's shared install, both read.
pub(super) struct CheckReach<'a> {
    pub(super) network: kernel_sandbox::net::SandboxNetwork,
    pub(super) kept: &'a [u16],
    pub(super) reads: &'a Path,
    pub(super) install: Option<&'a Path>,
}

/// Builds and installs the sandbox one server check runs in: its fresh project folder as a
/// job folder with its home and temp, guarded against the engine folder, then its reach,
/// at its profile under the call supervisor choice. Inputs: the engine folder, the check's
/// project, home and temp folders, its reach, the profile and the supervisor choice.
/// Output: the installed sandbox, or the boundary's refusal.
pub(super) fn check_sandbox(
    engine: &EngineRoot,
    project: &EngineScratch,
    folders: &[PathBuf; 2],
    reach: CheckReach<'_>,
    profile: &Path,
    calls: LinuxSupervisor,
    strict: LinuxStrict,
) -> Result<InstalledSandbox, SandboxError> {
    let [home, tmp] = folders;
    ProjectSandbox::in_engine_scratch(
        &crate::sandbox::PROFILE_HOOKS,
        project,
        home,
        tmp,
        reach.network,
    )
    .map(ProjectSandbox::as_job_folder)
    .and_then(|sandbox| sandbox.keep_ports(reach.kept))
    .and_then(|sandbox| sandbox.guard_engine(engine))
    .and_then(|sandbox| sandbox.allow_read(reach.reads))
    .and_then(|sandbox| match reach.install {
        Some(install) => sandbox.allow_read(install),
        None => Ok(sandbox),
    })
    .and_then(|sandbox| InstalledSandbox::install(sandbox, profile, calls, strict))
}

/// Checks an approved command server inside the boundary agents run it in, running what an agent
/// launch runs once the default pack's context-mode has its shared install
/// ([`crate::context_mode::for_check`]). That spec never runs as npx here, nor does one only shaped
/// like it whose npx the tool resolver does not find: while its install runs, after a recent
/// failure, without npm beside npx, for a version the pack does not pin or for such an npx, or for
/// a Windows command that is no program, npx.cmd mapped ([`crate::plugins::without_cmd_exe`]), the
/// check is not run and says why. Its own project, home and temp folders under `mcp-checks/<id>` in
/// the engine folder, reads of system paths, the command's folder and that shared install only,
/// open network without binding the owner's ports, and only its own secrets, under the owner's call
/// supervisor choice on Linux. Inputs: the engine folder, server id, approved command, arguments,
/// secret values and the configured local model ports to keep. Output: the tool names, or a plain
/// rejection code, or for a boundary that cannot hold the check the boundary's own reason
/// ([`crate::plugins::check_refused`]).
pub(super) fn boundary_check(
    engine: &EngineRoot,
    id: &str,
    command: &str,
    args: &[String],
    secrets: &[(String, Vec<u8>)],
    kept: &[u16],
    network: kernel_sandbox::net::SandboxNetwork,
) -> Result<Vec<String>, String> {
    let root = engine.path();
    use kernel_sandbox::error::SandboxError;
    assert!(valid_id(id));
    use crate::context_mode::ForCheck;
    let approved = ServerSpec::Stdio {
        command: command.to_owned(),
        args: args.to_vec(),
    };
    let launched = match crate::context_mode::for_check(engine, approved) {
        ForCheck::Run(spec) => spec,
        ForCheck::SettingUp => return Err("server_setting_up".into()),
        ForCheck::Failed(left) => {
            let most = crate::plugins::INSTALL_RETRY_MINUTES_MAX;
            let minutes = left.as_secs().div_ceil(60).clamp(1, most);
            return Err(crate::plugins::install_failed(minutes));
        }
        ForCheck::Refused("context_mode_npm_missing") => return Err("server_npm_missing".into()),
        ForCheck::Refused("context_mode_integrity_unpinned") => {
            return Err("server_version_unpinned".into());
        }
        ForCheck::Refused("context_mode_installs_busy") => {
            return Err("server_installs_busy".into());
        }
        ForCheck::Refused("context_mode_node_too_old") => {
            return Err("server_node_too_old".into());
        }
        ForCheck::Refused("context_mode_npx_not_found") => {
            return Err("server_npx_not_found".into());
        }
        ForCheck::Refused("context_mode_node_folder_unreadable") => {
            return Err("server_node_folder_unreadable".into());
        }
        ForCheck::Refused(crate::context_mode::NODE_DRIVE_ROOT_UNREADABLE) => {
            return Err("server_node_drive_root_unreadable".into());
        }
        ForCheck::Refused(code) => {
            eprintln!("plugin_check_install_refused cause={code}");
            return Err("server_cant_start".into());
        }
    };
    if let ServerSpec::Stdio { command, .. } = &launched
        && std::fs::metadata(command)
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
    {
        return Err("server_command_not_found".into());
    }
    let launched = crate::plugins::without_cmd_exe(root, launched).map_err(str::to_owned)?;
    let ServerSpec::Stdio { command, args } = &launched else {
        return Err("server_check_command_only".into());
    };
    let install = crate::context_mode::shared_install(&launched);
    let program = Path::new(command);
    #[cfg(unix)]
    let runnable = |found: &std::fs::Metadata| {
        std::os::unix::fs::PermissionsExt::mode(&found.permissions()) & 0o111 != 0
    };
    #[cfg(windows)]
    let runnable = |_: &std::fs::Metadata| true;
    match std::fs::metadata(program) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err("server_command_not_found".into());
        }
        Ok(found) if found.is_file() && runnable(&found) => {}
        _ => return Err("server_command_not_runnable".into()),
    }
    let refused = |cause: &dyn std::fmt::Display| {
        eprintln!("plugin_check_boundary_refused cause={cause}");
        "server_cant_start"
    };
    let boundary = |error: SandboxError| match error {
        SandboxError::Unavailable(reason) => {
            eprintln!("plugin_check_boundary_refused cause={reason}");
            crate::plugins::check_refused(&reason)
        }
        SandboxError::Unreadable(folder) => {
            let reason = kernel_sandbox::error::unreadable_reason(&folder);
            eprintln!("plugin_check_boundary_refused cause={reason}");
            if reason.len() <= crate::plugins::CHECK_REASON_BYTES_MAX {
                crate::plugins::check_refused(&reason)
            } else {
                "server_cant_start".to_owned()
            }
        }
        other => refused(&other).to_owned(),
    };
    let checks = root.join(CHECK_FOLDER);
    let mut private = std::fs::DirBuilder::new();
    private.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut private, 0o700);
    private.create(&checks).map_err(|error| refused(&error))?;
    let (project, folders) =
        fresh_check_folders(root, &checks, id).map_err(|cause| refused(&cause))?;
    let profiles = checks.join(CHECK_PROFILES);
    private.create(&profiles).map_err(|error| refused(&error))?;
    let reads = program.parent().ok_or("server_command_not_runnable")?;
    #[cfg(target_os = "linux")]
    let (calls, strict) = {
        let settings = crate::sandbox_settings::stored(root).map_err(|error| refused(&error.0))?;
        (settings.linux_supervisor, settings.linux_strict)
    };
    #[cfg(not(target_os = "linux"))]
    let (calls, strict) = (
        kernel_sandbox::settings::LinuxSupervisor::On,
        kernel_sandbox::settings::LinuxStrict::Off,
    );
    let profile = check_profile(&checks, id);
    if let Some(problem) = crate::plugins::check_network_refused(std::env::consts::OS, &network) {
        eprintln!("plugin_check_boundary_refused cause=windows_network_limit");
        return Err(problem);
    }
    let reach = CheckReach {
        network,
        kept,
        reads,
        install,
    };
    let sandbox = check_sandbox(engine, &project, &folders, reach, &profile, calls, strict)
        .map_err(boundary)?;
    let mut server = std::process::Command::new(program);
    server.args(args).current_dir(project.path());
    let mut process = sandbox.wrap(&server).map_err(boundary)?;
    for (name, value) in secrets {
        process.env(name, check::env_value(value)?);
    }
    assert_eq!(process.get_program(), sandbox.launcher().as_os_str());
    check::check_command(process, check::CHECK_TIME, sandbox.lineage_check())
        .map_err(|code| crate::plugins::timed_out_problem(code, program).to_owned())
}
