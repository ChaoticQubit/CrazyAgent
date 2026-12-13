use crate::plugins::{ContextModeOff, ServerSpec, exact_version};
use base64::Engine;
use kernel_processes::run::InstallError;
use kernel_sandbox::engine_root::EngineRoot;
use kernel_sandbox::engine_scratch::EngineScratch;
use kernel_sandbox::error::SandboxError;
use os::{
    NODE, lock, lock_shared, npm_ready, open_plain, private_folder, run_command, run_quiet,
    runnable, staging_folder, try_lock,
};
use sha2::{Digest, Sha512};
use std::ffi::OsStr;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const PACKAGE: &str = crate::plugins::CONTEXT_MODE_PACKAGE;
const PROGRAM: &str = "cli.bundle.mjs";
const MODULES: &str = "node_modules";
const MANIFEST_BYTES_MAX: u64 = 64 * 1024;
const LOCK_BYTES_MAX: u64 = 1024 * 1024;
const MARKER_BYTES_MAX: u64 = 32;
const PROGRAM_BYTES_MAX: u64 = 16 * 1024 * 1024;
const INSTALL_TIME: Duration = Duration::from_secs(900);
const NODE_CHECK_TIME: Duration = Duration::from_secs(10);
const NODE_OLDEST: (u32, u32) = (22, 5);
const NODE_TOO_OLD: &str = "context_mode_node_too_old";
const NODE_CHECK_FAILED: &str = "context_mode_node_check_failed";
const NODE_FOLDER_UNREADABLE: &str = "context_mode_node_folder_unreadable";
/// The install code for a drive root of the node probe's paths that keeps every app container
/// from reading its attributes, so a boxed Node.js script fails to resolve its own path
/// (V244-WIN-ADMIN-STEP); matched by name where a check reads it.
pub(crate) const NODE_DRIVE_ROOT_UNREADABLE: &str = "context_mode_node_drive_root_unreadable";
const NPX_NOT_FOUND: &str = "context_mode_npx_not_found";
const NODE_CHECK: &str = "node-check";
const NODE_PROFILE: &str = "node.sb";
const NODE_CHECK_LOCK: &str = "node-check.lock";
const INSTALL_BACKOFF: Duration = Duration::from_secs(600);
const INSTALLS_MAX: usize = 16;

const _: () =
    assert!(INSTALL_BACKOFF.as_secs().div_ceil(60) == crate::plugins::INSTALL_RETRY_MINUTES_MAX);

static INSTALLING: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

#[cfg(unix)]
mod unix;
#[cfg(unix)]
use unix as os;
#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
use windows as os;

/// What a server check runs for one approved spec. The check never runs the default pack's
/// pinned context-mode npx launch, nor a spec only shaped like it whose npx the tool resolver
/// does not find ([`crate::plugins::found_context_mode`]): the pinned one runs from the
/// engine's shared install once that is complete, waits while its install runs in this
/// engine, and otherwise says why no install can run, with the time left after a recent
/// failure; the shaped one waits as being set up or is refused. Every other spec runs as
/// approved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ForCheck {
    Run(ServerSpec),
    SettingUp,
    Failed(Duration),
    Refused(&'static str),
}

/// How a request to install the shared copy went: started now, already running in this
/// engine, held back after a recent failure for the time left, or refused with its code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Begin {
    Started,
    Running,
    Failed(Duration),
    Refused(&'static str),
}

/// The folder holding the engine's one shared install of a context-mode version,
/// `<engine root>/setup/npm/context-mode@<version>`. Inputs: the engine root and the
/// version. Output: the path, which may not exist yet.
pub fn install_folder(root: &Path, version: &str) -> PathBuf {
    root.join("setup")
        .join("npm")
        .join(format!("{PACKAGE}@{version}"))
}

/// The spec an agent launch runs for one approved server. The default pack's pinned
/// context-mode launch, `<folder>/npx -y context-mode@<version>`, runs only the engine's
/// shared install of that same version, checked against the pinned hashes, with the `node`
/// beside npx. It never runs the npx spec, which would let npm run dependency install
/// scripts: until the install is complete the launch leaves the server out, says why, and
/// the engine installs the shared copy in the background when it can. A spec only shaped like
/// it, whose npx the tool resolver does not find, is left out too
/// ([`crate::plugins::found_context_mode`]). Every other server is unchanged. Inputs: the
/// engine root and the spec. Output: the spec, or why it is left out.
pub fn for_launch(engine: &EngineRoot, spec: ServerSpec) -> Result<ServerSpec, ContextModeOff> {
    engine.verify().map_err(|_| ContextModeOff::Failed)?;
    let root = engine.path();
    let Some((bin, version)) = crate::plugins::found_context_mode(root, &spec)? else {
        return Ok(spec);
    };
    let folder = install_folder(root, version);
    let node = bin.join(NODE);
    let found = checked(&folder, version);
    if let Some(shared) = found.ok().and_then(|()| run_spec(&folder, &node)) {
        return Ok(shared);
    }
    let mismatch = found.is_err_and(|code| code.ends_with("_mismatch"));
    Err(
        match after_begin(begin_install(engine, bin, version), &folder, &node, version) {
            ForCheck::Run(shared) => return Ok(shared),
            ForCheck::Refused(NODE_TOO_OLD) => ContextModeOff::NodeTooOld,
            ForCheck::Refused(NODE_FOLDER_UNREADABLE) => ContextModeOff::NodeFolderUnreadable,
            ForCheck::Refused(NODE_DRIVE_ROOT_UNREADABLE) => {
                ContextModeOff::NodeDriveRootUnreadable
            }
            _ if mismatch => ContextModeOff::Mismatch,
            ForCheck::SettingUp | ForCheck::Refused("context_mode_installs_busy") => {
                ContextModeOff::SettingUp
            }
            ForCheck::Failed(_) | ForCheck::Refused(_) => ContextModeOff::Failed,
        },
    )
}

/// What a Settings check of one approved server runs ([`ForCheck`]). Like [`for_launch`] it
/// starts the shared install when one can run, but it never hands back the pinned npx spec.
/// A shared install found complete after the start wins, so an install that finished between
/// the two reads still runs. Inputs: the engine root and the approved spec. Output: the run.
pub fn for_check(engine: &EngineRoot, spec: ServerSpec) -> ForCheck {
    let root = engine.path();
    let (bin, version) = match crate::plugins::found_context_mode(root, &spec) {
        Ok(Some(found)) => found,
        Ok(None) => return ForCheck::Run(spec),
        Err(ContextModeOff::SettingUp) => return ForCheck::SettingUp,
        Err(off) => {
            assert_eq!(off, ContextModeOff::NpxNotFound);
            return ForCheck::Refused(NPX_NOT_FOUND);
        }
    };
    let folder = install_folder(root, version);
    let node = bin.join(NODE);
    if let Some(shared) = shared(&folder, &node, version) {
        return ForCheck::Run(shared);
    }
    after_begin(begin_install(engine, bin, version), &folder, &node, version)
}

/// Reads what a check runs once its install request went one way: the shared install when
/// it is complete by now, even if the install was only just started or found running,
/// otherwise being set up, the time left after a failure, or the refusal. Inputs: how the
/// request went, the install folder, the `node` beside npx and the version. Output: the run.
fn after_begin(begin: Begin, folder: &Path, node: &Path, version: &str) -> ForCheck {
    match begin {
        Begin::Started | Begin::Running => {
            shared(folder, node, version).map_or(ForCheck::SettingUp, ForCheck::Run)
        }
        Begin::Failed(left) => {
            assert!(left <= INSTALL_BACKOFF);
            ForCheck::Failed(left)
        }
        Begin::Refused(code) => ForCheck::Refused(code),
    }
}

/// The shared install folder a launch spec from [`for_launch`] runs from, which an agent's
/// sandbox must let it read whole, dependencies included. Input: the launch spec. Output:
/// the install folder, or none for any other spec.
pub fn shared_install(spec: &ServerSpec) -> Option<&Path> {
    let ServerSpec::Stdio { args, .. } = spec else {
        return None;
    };
    let [program] = args.as_slice() else {
        return None;
    };
    let program = Path::new(program);
    let package = program.parent()?;
    let modules = package.parent()?;
    let folder = modules.parent()?;
    let named = program.is_absolute()
        && program.file_name() == Some(PROGRAM.as_ref())
        && package.file_name() == Some(PACKAGE.as_ref())
        && modules.file_name() == Some(MODULES.as_ref())
        && folder.parent().and_then(Path::file_name) == Some("npm".as_ref())
        && folder
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_prefix(PACKAGE))
            .and_then(|name| name.strip_prefix('@'))
            .is_some_and(exact_version);
    named.then_some(folder)
}

/// Installs one context-mode version into the engine's shared folder, once. An exclusive
/// lock on `<folder>.lock` makes a parallel installer wait, then find the finished install.
/// Only a version the default pack pins with a tarball and a program hash installs, and only
/// for a `node` beside npx that is 22.5 or newer, read inside a boundary ([`node_supported`]),
/// which runs it with no dependency built.
/// Under the lock a failure less than [`INSTALL_BACKOFF`] old (`<folder>.failed`) stops a
/// retry, and whatever is left at the install path that is not complete is removed. npm from
/// npx's folder runs in an agent sandbox (HTTPS only, a fresh home and cache) into a staging
/// folder that becomes the install folder only after the package, npm's recorded tarball hash
/// and the program's own hash check out.
/// Inputs: the engine root, npx's folder and the version. Output: the folder, or the code.
pub fn install(engine: &EngineRoot, bin: &Path, version: &str) -> Result<PathBuf, InstallError> {
    engine
        .verify()
        .map_err(|_| InstallError("setup_store_unavailable"))?;
    let root = engine.path();
    if !exact_version(version) {
        return Err(InstallError("context_mode_version_invalid"));
    }
    if pin(version).is_none() || program_pin(version).is_none() {
        return Err(InstallError("context_mode_integrity_unpinned"));
    }
    if !npm_ready(bin) || !runnable(&bin.join(NODE)) {
        return Err(InstallError("context_mode_npm_missing"));
    }
    let folder = install_folder(root, version);
    let parent = folder
        .parent()
        .ok_or(InstallError("setup_store_unavailable"))?;
    private_folder(parent)?;
    let prefix = format!("{PACKAGE}@{version}");
    let _lock = lock(&parent.join(format!("{prefix}.lock")))?;
    if complete(&folder, version) {
        return Ok(folder);
    }
    if !node_supported(engine, bin)? {
        return Err(InstallError(NODE_TOO_OLD));
    }
    let failed = failed_marker(root, version);
    if backoff_left(&failed).is_some() {
        return Err(InstallError("context_mode_install_backoff"));
    }
    let result = replace(engine, &folder, bin, version);
    if result.is_ok() {
        let _ = std::fs::remove_file(&failed);
    } else {
        let _ = std::fs::write(&failed, unix_now().to_string());
    }
    result.map(|()| folder)
}

/// Makes a fresh staging folder for an install in its parent in the engine folder, named
/// with a random suffix and never reused: the scratch the install's npm runs in. Inputs:
/// the engine folder, the parent folder and a name prefix. Output: the scratch, or
/// `setup_store_unavailable`.
pub(super) fn staged_folder(
    root: &Path,
    parent: &Path,
    prefix: &str,
) -> Result<EngineScratch, InstallError> {
    let unavailable = InstallError("setup_store_unavailable");
    private_folder(parent)?;
    let random = crate::engine::owner::random_id().map_err(|_| unavailable)?;
    crate::sandbox::engine_scratch(root, parent, &format!(".{prefix}-{}", &random[..24]))
        .map_err(|_| unavailable)
}

fn replace(
    engine: &EngineRoot,
    folder: &Path,
    bin: &Path,
    version: &str,
) -> Result<(), InstallError> {
    let root = engine.path();
    let parent = folder
        .parent()
        .ok_or(InstallError("setup_store_unavailable"))?;
    let prefix = format!("{PACKAGE}@{version}");
    clear(folder)?;
    remove_staged(parent, &prefix, version);
    let staged = staged_folder(root, parent, &prefix)?;
    let work = work_folder(&staged, &prefix);
    let result = work.and_then(|work| {
        let filled = npm_job(&staged, &work)
            .and_then(|(job, home)| {
                let filled = fill(engine, &staged, &work, bin, version, prefix.as_ref())
                    .and_then(|()| checked(&staged, version).map_err(InstallError));
                let released = os::release(&npm_profile(parent, version), &job, &home);
                filled.and_then(|()| {
                    released
                        .then_some(())
                        .ok_or(InstallError("context_mode_sandbox_unavailable"))
                })
            })
            .and_then(|()| {
                std::fs::rename(staged.path(), folder)
                    .map_err(|_| InstallError("setup_store_unavailable"))
            });
        let _ = std::fs::remove_dir_all(&work);
        filled
    });
    if result.is_err() {
        let _ = std::fs::remove_dir_all(staged.path());
    }
    result
}

fn pack_entry(version: &str) -> Option<crate::setup::pack::PackManifestEntry> {
    let wanted = format!("{PACKAGE}@{version}");
    crate::setup::pack::default_pack()
        .ok()?
        .entries
        .into_iter()
        .find(|entry| {
            entry.id == PACKAGE && entry.install.split_whitespace().any(|word| word == wanted)
        })
}

fn pin(version: &str) -> Option<String> {
    pack_entry(version)?.integrity
}

fn program_pin(version: &str) -> Option<String> {
    pack_entry(version)?.program_integrity
}

fn shared(folder: &Path, node: &Path, version: &str) -> Option<ServerSpec> {
    checked(folder, version).ok()?;
    run_spec(folder, node)
}

/// The spec that runs a shared install's program with a `node`, without checking the install.
/// Inputs: the install folder and the `node`. Output: the spec, or none for a relative folder
/// or a `node` that cannot run.
fn run_spec(folder: &Path, node: &Path) -> Option<ServerSpec> {
    if !folder.is_absolute() || !runnable(node) {
        return None;
    }
    let program = folder.join(MODULES).join(PACKAGE).join(PROGRAM);
    let spec = ServerSpec::Stdio {
        command: node.to_str()?.to_owned(),
        args: vec![program.to_str()?.to_owned()],
    };
    assert!(shared_install(&spec) == Some(folder));
    Some(spec)
}

fn complete(folder: &Path, version: &str) -> bool {
    checked(folder, version).is_ok()
}

fn checked(folder: &Path, version: &str) -> Result<(), &'static str> {
    let package = folder.join(MODULES).join(PACKAGE);
    let real = std::fs::symlink_metadata(folder).is_ok_and(|metadata| metadata.is_dir());
    let program =
        std::fs::symlink_metadata(package.join(PROGRAM)).is_ok_and(|metadata| metadata.is_file());
    let reported = reported_version(&package.join("package.json"));
    if !real || !program || reported.as_deref() != Some(version) {
        return Err("context_mode_install_incomplete");
    }
    let pinned = pin(version).ok_or("context_mode_integrity_unpinned")?;
    if recorded_integrity(folder, version).as_deref() != Some(pinned.as_str()) {
        return Err("context_mode_integrity_mismatch");
    }
    let program = program_pin(version).ok_or("context_mode_integrity_unpinned")?;
    let found = program_hash(&package.join(PROGRAM));
    if found.as_deref() != Some(program.as_str()) && !fixture_program(found.as_deref()) {
        return Err("context_mode_program_mismatch");
    }
    Ok(())
}

/// The `sha512-` hash of the program file, read without following a link and refused past
/// [`PROGRAM_BYTES_MAX`]. Input: the program path. Output: the hash, or none when the path is
/// not a regular file that reads whole.
fn program_hash(path: &Path) -> Option<String> {
    let file = open_plain(path)?;
    let mut bytes = Vec::new();
    file.take(PROGRAM_BYTES_MAX + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > PROGRAM_BYTES_MAX {
        return None;
    }
    let hash = base64::engine::general_purpose::STANDARD.encode(Sha512::digest(&bytes));
    Some(format!("sha512-{hash}"))
}

/// Whether a test build also accepts the empty program its fixtures write in place of the
/// real bundle. Input: the program's hash. Output: true only in a test build, for that hash.
#[cfg(test)]
fn fixture_program(found: Option<&str>) -> bool {
    found
        == Some(
            "sha512-z4PhNX7vuL3xVChQ1m2AB9Yg5AULVxXcg/SpIdNs6c5H0NE8XYXysP+DGNKHfuwvY7kxvUdBeoGlODJ6+SfaPg==",
        )
}

#[cfg(not(test))]
fn fixture_program(_: Option<&str>) -> bool {
    false
}

/// Whether npx's `node` runs the shared install: its `--version`, read in a boundary in a
/// scratch folder ([`node_command`]) under the shared check lock, names 22.5 or newer; the
/// folder and its container ([`os::release`]) go after the run. Inputs: the engine root and
/// npx's folder. Output: false for an older or no version, `context_mode_node_check_failed`
/// when it did not run to an answer, `context_mode_sandbox_unavailable` with no boundary.
fn node_supported(engine: &EngineRoot, bin: &Path) -> Result<bool, InstallError> {
    let root = engine.path();
    let parent = root.join("setup").join("npm");
    private_folder(&parent)?;
    let checks = parent.join(NODE_CHECK_LOCK);
    if let Some(_alone) = try_lock(&checks)? {
        end_left_checks(&parent);
    }
    let _probing = lock_shared(&checks)?;
    let scratch = staging_folder(&parent, NODE_CHECK)?;
    let Ok(base) = kernel_sandbox::paths::canonical(&scratch) else {
        let _ = std::fs::remove_dir_all(&scratch);
        return Err(InstallError("setup_store_unavailable"));
    };
    let supported = node_command(engine, &scratch, bin).and_then(|command| {
        match run_command(command, NODE_CHECK_TIME) {
            Ok((true, output)) if !output.trim_ascii().is_empty() => Ok(supported_node(&output)),
            _ => Err(InstallError(NODE_CHECK_FAILED)),
        }
    });
    end_check(&scratch, &base);
    supported
}

/// Ends one node probe: releases the container named from its canonical scratch folder
/// ([`os::release`]) and removes the scratch folder, after a refused release too, which is
/// logged. Inputs: the scratch folder and its canonical path. Output: none.
fn end_check(scratch: &Path, base: &Path) {
    let profile = scratch.join(NODE_PROFILE);
    let _ = os::release(&profile, &base.join("project"), &base.join("home"));
    let _ = std::fs::remove_dir_all(scratch);
}

/// Ends every node probe scratch folder in `setup/npm`, called only while the caller holds
/// the check lock exclusive, so no live probe in any process owns one: each was left by a
/// probe that crashed before its own end. Input: the `setup/npm` folder. Output: none.
fn end_left_checks(parent: &Path) {
    let Ok(entries) = std::fs::read_dir(parent) else {
        return;
    };
    let left = format!(".{NODE_CHECK}-");
    for entry in entries.flatten() {
        let ours = entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with(&left));
        if !ours || !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        let scratch = entry.path();
        match kernel_sandbox::paths::canonical(&scratch) {
            Ok(base) => end_check(&scratch, &base),
            Err(_) => {
                let _ = std::fs::remove_dir_all(&scratch);
            }
        }
    }
}

/// The `node --version` command of npx's folder in npm's install boundary, no network: the
/// scratch folder's project, home and temp, engine secrets denied, Node's tools, npx's folder
/// and on Unix npm's grant ([`ProjectSandbox::allow_node_for`]) read, a cleared environment
/// (RV-DS241-150), on Linux the owner's call supervisor. Inputs: the engine root, the scratch
/// folder and npx's folder. Output: the command, or the refusal.
fn node_command(
    engine: &EngineRoot,
    scratch: &Path,
    bin: &Path,
) -> Result<std::process::Command, InstallError> {
    let root = engine.path();
    use kernel_sandbox::net::SandboxNetwork;
    use kernel_sandbox::profile::ProjectSandbox;
    use kernel_sandbox::profile::installed::InstalledSandbox;
    use kernel_sandbox::toolchains::{ToolHomes, Toolchain, Toolchains};
    let canonical = |path: &Path| kernel_sandbox::paths::canonical(path).map_err(refused);
    let project = crate::sandbox::engine_scratch(root, scratch, "project").map_err(refused)?;
    let mut folders = vec![project.to_path_buf()];
    for name in ["home", "tmp"] {
        private_folder(&scratch.join(name))?;
        folders.push(canonical(&scratch.join(name))?);
    }
    let homes = ToolHomes::owner().map_err(refused)?;
    let sandbox = ProjectSandbox::in_engine_scratch(
        &crate::sandbox::PROFILE_HOOKS,
        &project,
        &folders[1],
        &folders[2],
        SandboxNetwork::Only(Vec::new()),
    )
    .and_then(|sandbox| sandbox.guard_engine(engine))
    .and_then(|sandbox| sandbox.allow_tools(&Toolchains::grant(&homes, &[Toolchain::Node])))
    .map_err(refused)?;
    let real = canonical(bin)?;
    let sandbox = sandbox.allow_read(&real).map_err(refused)?;
    #[cfg(unix)]
    let sandbox = sandbox
        .allow_node_for(&canonical(&bin.join("npm"))?)
        .map_err(refused)?;
    let settings = os::boundary_settings(root)?;
    let (calls, strict) = (settings.linux_supervisor, settings.linux_strict);
    let profile = scratch.join(NODE_PROFILE);
    let sandbox = InstalledSandbox::install(sandbox, &profile, calls, strict)
        .map_err(|error| boundary_refused(&real, error))?;
    let mut node = std::process::Command::new(bin.join(NODE));
    node.arg("--version").current_dir(&folders[0]);
    sandbox.wrap(&node).map_err(refused)
}

/// Reads one `node --version` output, `v<major>.<minor>.<patch>`. Input: the output.
/// Output: true for 22.5 or newer; anything else counts as too old.
fn supported_node(output: &[u8]) -> bool {
    let Some(version) = std::str::from_utf8(output)
        .ok()
        .and_then(|text| text.trim_end().strip_prefix('v'))
    else {
        return false;
    };
    let number = |part: Option<&str>| {
        part.filter(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|part| part.parse::<u32>().ok())
    };
    let mut parts = version.split('.');
    match (
        number(parts.next()),
        number(parts.next()),
        number(parts.next()),
        parts.next(),
    ) {
        (Some(major), Some(minor), Some(_), None) => (major, minor) >= NODE_OLDEST,
        _ => false,
    }
}

fn recorded_integrity(folder: &Path, version: &str) -> Option<String> {
    let mut text = String::new();
    File::open(folder.join(MODULES).join(".package-lock.json"))
        .ok()?
        .take(LOCK_BYTES_MAX)
        .read_to_string(&mut text)
        .ok()?;
    let lock: serde_json::Value = serde_json::from_str(&text).ok()?;
    let entry = &lock["packages"][format!("{MODULES}/{PACKAGE}")];
    if entry["version"] != version {
        return None;
    }
    entry["integrity"].as_str().map(str::to_owned)
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

fn failed_marker(root: &Path, version: &str) -> PathBuf {
    root.join("setup")
        .join("npm")
        .join(format!("{PACKAGE}@{version}.failed"))
}

fn backoff_left(marker: &Path) -> Option<Duration> {
    let mut text = String::new();
    let read =
        File::open(marker).and_then(|file| file.take(MARKER_BYTES_MAX).read_to_string(&mut text));
    let failed = read.ok().and_then(|_| text.trim().parse::<u64>().ok())?;
    let now = unix_now();
    let backoff = INSTALL_BACKOFF.as_secs();
    let since = now.saturating_sub(failed);
    (failed <= now.saturating_add(backoff) && since < backoff)
        .then(|| Duration::from_secs(backoff - since))
}

fn clear(folder: &Path) -> Result<(), InstallError> {
    let unavailable = InstallError("setup_store_unavailable");
    match std::fs::symlink_metadata(folder) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(unavailable),
        Ok(metadata) if metadata.is_dir() => {
            std::fs::remove_dir_all(folder).map_err(|_| unavailable)
        }
        Ok(_) => std::fs::remove_file(folder).map_err(|_| unavailable),
    }
}

fn reported_version(manifest: &Path) -> Option<String> {
    let mut text = String::new();
    File::open(manifest)
        .ok()?
        .take(MANIFEST_BYTES_MAX)
        .read_to_string(&mut text)
        .ok()?;
    let manifest: serde_json::Value = serde_json::from_str(&text).ok()?;
    if manifest["name"] != PACKAGE {
        return None;
    }
    manifest["version"].as_str().map(str::to_owned)
}

fn running(folder: &Path) -> bool {
    INSTALLING
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .any(|held| held == folder)
}

/// Says whether an install of one version can start now, before it is registered, with the
/// same refusals [`install`] would return at once, and a drive root of the engine root or
/// npx's folder no app container may read ([`NODE_DRIVE_ROOT_UNREADABLE`]). Inputs: the
/// engine root, npx's folder and the version. Output: none, or the refusal.
fn can_install(engine: &EngineRoot, bin: &Path, version: &str) -> Option<Begin> {
    let root = engine.path();
    if pin(version).is_none() || program_pin(version).is_none() {
        return Some(Begin::Refused("context_mode_integrity_unpinned"));
    }
    if !npm_ready(bin) || !runnable(&bin.join(NODE)) {
        return Some(Begin::Refused("context_mode_npm_missing"));
    }
    match node_supported(engine, bin) {
        Ok(true) => {}
        Ok(false) => return Some(Begin::Refused(NODE_TOO_OLD)),
        Err(error) => return Some(Begin::Refused(error.0)),
    }
    if let Some(drive) = os::unreadable_drive_root(&[root, bin]) {
        eprintln!("context_mode_drive_root_refused root={}", drive.display());
        return Some(Begin::Refused(NODE_DRIVE_ROOT_UNREADABLE));
    }
    backoff_left(&failed_marker(root, version)).map(Begin::Failed)
}

/// Starts the shared install of one version in the background unless it runs already or
/// cannot run now. Only an install that can start is registered, so [`for_check`] reads
/// "being set up" only while one really runs. Inputs: the engine root, npx's folder and the
/// version. Output: how it went.
fn begin_install(engine: &EngineRoot, bin: &Path, version: &str) -> Begin {
    let root = engine.path();
    let folder = install_folder(root, version);
    if running(&folder) {
        return Begin::Running;
    }
    if let Some(refused) = can_install(engine, bin, version) {
        return refused;
    }
    {
        let mut installing = INSTALLING.lock().unwrap_or_else(PoisonError::into_inner);
        if installing.contains(&folder) {
            return Begin::Running;
        }
        if installing.len() >= INSTALLS_MAX {
            return Begin::Refused("context_mode_installs_busy");
        }
        installing.push(folder.clone());
        assert!(installing.len() <= INSTALLS_MAX);
    }
    let (engine, bin, version) = (engine.clone(), bin.to_path_buf(), version.to_owned());
    let held = folder.clone();
    let started = std::thread::Builder::new()
        .name("crazyagent-context-mode".into())
        .spawn(move || {
            let _ = install(&engine, &bin, &version);
            finish(&held);
        });
    if started.is_err() {
        finish(&folder);
        return Begin::Refused("context_mode_installs_busy");
    }
    Begin::Started
}

fn finish(folder: &Path) {
    INSTALLING
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .retain(|held| held != folder);
}

/// Makes the work folder npm runs in beside its staging folder, named with the staging
/// folder's random suffix (`.<prefix>-work-<random>`), so a later install can pair a crashed
/// install's two folders. Inputs: the staging folder and the prefix. Output: the new folder,
/// never one that exists, or `setup_store_unavailable`.
fn work_folder(staged: &Path, prefix: &str) -> Result<PathBuf, InstallError> {
    let unavailable = InstallError("setup_store_unavailable");
    let random = staged
        .file_name()
        .and_then(OsStr::to_str)
        .and_then(|name| name.strip_prefix(&format!(".{prefix}-")))
        .ok_or(unavailable)?;
    let work = staged.with_file_name(format!(".{prefix}-work-{random}"));
    if std::fs::symlink_metadata(&work).is_ok() {
        return Err(unavailable);
    }
    private_folder(&work)?;
    Ok(work)
}

/// The canonical job folder and home an install's npm container is named from: the staging
/// folder and the work folder's `home`. Inputs: the staging and work folders. Output: both,
/// or `setup_store_unavailable`.
fn npm_job(staged: &Path, work: &Path) -> Result<(PathBuf, PathBuf), InstallError> {
    kernel_sandbox::paths::canonical(staged)
        .and_then(|folder| Ok((folder, kernel_sandbox::paths::canonical(work)?.join("home"))))
        .map_err(|_| InstallError("setup_store_unavailable"))
}

/// Removes the staging and work folders earlier installs of one version left, called under
/// that version's install lock, so none is live. A staging folder whose paired work folder is
/// left too first has its container released with the version's profile, which refuses a
/// pair it does not name. Inputs: the staging folders' parent, the prefix and the version.
/// Output: none.
fn remove_staged(parent: &Path, prefix: &str, version: &str) {
    let Ok(entries) = std::fs::read_dir(parent) else {
        return;
    };
    let staged = format!(".{prefix}-");
    let left: Vec<PathBuf> = entries
        .flatten()
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.starts_with(&staged))
                && entry.file_type().is_ok_and(|kind| kind.is_dir())
        })
        .map(|entry| entry.path())
        .collect();
    for folder in &left {
        let paired = folder
            .file_name()
            .and_then(OsStr::to_str)
            .and_then(|name| name.strip_prefix(&staged))
            .filter(|random| !random.starts_with("work-"))
            .map(|random| parent.join(format!("{staged}work-{random}")))
            .filter(|work| left.contains(work));
        if let Some((job, home)) = paired.and_then(|work| npm_job(folder, &work).ok()) {
            let _ = os::release(&npm_profile(parent, version), &job, &home);
        }
    }
    for folder in left {
        let _ = std::fs::remove_dir_all(folder);
    }
}

fn refused<E>(_: E) -> InstallError {
    InstallError("context_mode_sandbox_unavailable")
}

/// The install code for a boundary that did not install: a read root no app container may
/// read and this user cannot change, which the boundary logs by folder, is
/// [`NODE_FOLDER_UNREADABLE`] when it is npx's folder; every other refusal is
/// `context_mode_sandbox_unavailable`. Inputs: npx's canonical folder and the refusal.
/// Output: the code.
fn boundary_refused(bin: &Path, error: SandboxError) -> InstallError {
    let SandboxError::Unreadable(folder) = error else {
        return refused(error);
    };
    if folder == bin {
        InstallError(NODE_FOLDER_UNREADABLE)
    } else {
        refused(folder)
    }
}

/// Installs `source` into the staging folder with package scripts off, so no script of the
/// package or any dependency ever runs, then checks npm's record of the tarball hash and the
/// program's own hash against the pins. Inputs: the engine root, staging and work folders,
/// npm's folder, the version and what npm installs. Output: Ok once checked; the caller
/// re-checks before the rename.
fn fill(
    engine: &EngineRoot,
    staged: &EngineScratch,
    work: &Path,
    bin: &Path,
    version: &str,
    source: &OsStr,
) -> Result<(), InstallError> {
    let mut command = npm_command(engine, staged, work, bin, version)?;
    command
        .arg("install")
        .arg("--prefix")
        .arg(staged.as_os_str())
        .args([
            "--no-audit",
            "--no-fund",
            "--no-update-notifier",
            "--loglevel=error",
        ])
        .args([
            OsStr::new("--ignore-scripts"),
            OsStr::new("--no-save"),
            source,
        ]);
    if !run_quiet(command, INSTALL_TIME)? {
        return Err(InstallError("context_mode_install_failed"));
    }
    checked(staged, version).map_err(InstallError)
}

/// The boundary profile npm's install step writes beside its staging folders, one per version.
/// Inputs: the staging folders' parent and the version. Output: its path.
fn npm_profile(parent: &Path, version: &str) -> PathBuf {
    parent.join(format!("{PACKAGE}@{version}.sb"))
}

/// Builds npm's command under the install profile: it reads npm's folder and, on Unix, the
/// npm package `bin/npm` links into and the `node` beside it ([`ProjectSandbox::allow_node_for`]),
/// read only, so an npm laid out as setup-node lays it out starts outside every system root.
/// Inputs: the engine root, staging and work folders, npm's folder and the version. Output:
/// the command, or the refusal.
fn npm_command(
    engine: &EngineRoot,
    staged: &EngineScratch,
    work: &Path,
    bin: &Path,
    version: &str,
) -> Result<std::process::Command, InstallError> {
    use kernel_sandbox::profile::ProjectSandbox;
    use kernel_sandbox::toolchains::{ToolHomes, Toolchain, Toolchains};
    let parent = staged
        .parent()
        .ok_or(InstallError("setup_store_unavailable"))?;
    let home = work.join("home");
    let tmp = work.join("tmp");
    private_folder(&home)?;
    private_folder(&tmp)?;
    let canonical = |path: &Path| kernel_sandbox::paths::canonical(path).map_err(refused);
    let homes = ToolHomes::owner().map_err(refused)?;
    let sandbox = ProjectSandbox::in_engine_scratch(
        &crate::sandbox::PROFILE_HOOKS,
        staged,
        &canonical(&home)?,
        &canonical(&tmp)?,
        os::npm_network(),
    )
    .map(ProjectSandbox::as_job_folder)
    .and_then(|sandbox| sandbox.guard_engine(engine))
    .and_then(|sandbox| sandbox.allow_tools(&Toolchains::grant(&homes, &[Toolchain::Node])))
    .map_err(refused)?;
    let sandbox = sandbox.allow_read(&canonical(bin)?).map_err(refused)?;
    #[cfg(unix)]
    let sandbox = sandbox
        .allow_node_for(&canonical(&bin.join("npm"))?)
        .map_err(refused)?;
    let profile = npm_profile(parent, version);
    os::npm_wrap(
        sandbox,
        engine.path(),
        &profile,
        bin,
        &canonical(staged.path())?,
    )
}

#[cfg(all(test, unix))]
mod tests;
#[cfg(all(test, target_os = "windows"))]
mod windows_tests;
