use crate::net::SandboxNetwork;
use crate::paths::any_case;
use crate::paths::at_or_below;
use crate::policy::AgentFilesRule;
use crate::profile::command::SANDBOX_EXEC;
use crate::profile::seatbelt::{
    hfs_ignored_deny, regranted_denies, sbpl_overlong, seatbelt_pattern,
};
use crate::profile::{ProfileHooks, ProjectSandbox};
use crate::toolchains::{ToolHomes, Toolchains};
use std::fs;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The file in a project's IDE folder that holds the Seatbelt profile of its running server,
/// written by the engine before each launch.
pub const PROFILE: &str = "server.sb";

const PROFILE_BYTES_MAX: usize = 96 * 1024;
const GRANTS_MAX: usize = 8;

/// The places one IDE server launch is given. `data` is the engine data root, denied except
/// for the grants. `root` is the project folder the IDE opens and edits, and `build` the
/// verified build, read and run only. `home` is the server's data folder and `tmp` its short
/// temp folder, both writable; unix sockets are bound only in `tmp`. `writable` are more
/// folders in the project's IDE folder, `read_only` folders there it may read but never
/// write, and `readable` the files there it may read. `locked` are folders inside `home` or
/// a writable folder that the engine writes: the server reads them but never writes, adds,
/// removes or moves anything in them, nor moves a folder between them and their grant.
pub struct Grants<'a> {
    pub data: &'a Path,
    pub root: &'a Path,
    pub build: &'a Path,
    pub home: &'a Path,
    pub tmp: &'a Path,
    pub writable: &'a [&'a Path],
    pub read_only: &'a [&'a Path],
    pub readable: &'a [&'a Path],
    pub locked: &'a [&'a Path],
}

/// Says whether the IDE server can run sandboxed here: Seatbelt on macOS only. Linux and
/// Windows qualify later; until then no IDE server starts there.
pub fn qualified() -> bool {
    cfg!(target_os = "macos") && Path::new(SANDBOX_EXEC).is_file()
}

/// Builds the Seatbelt profile an IDE server process tree runs under. The base is the agent profile
/// for the project folder, with `home` kept as the owner's own
/// ([`ProjectSandbox::keep_owner_config`]): deny by default, system reads, the project writable
/// except its git hooks, git config and context, the owner's secrets and keychain denied, the
/// project's toolchains readable, `home` and `tmp` writable and the build readable. On top, the
/// whole engine data root is denied, then only the grants are given back, with the base write
/// denies in `home` and the writable folders given again after them ([`regranted_denies`]), then
/// every key file directly in a folder of the data root (the owner keys) and the engine database
/// are denied again, then every locked folder is denied for writing, case-insensitively as APFS
/// matches names, with its folders up to its grant kept from being moved, then agent IDE config and
/// agent git folders in the project are denied for reading ([`agent_config`]), then the project's
/// `.git/worktrees`, its agents' admin folders, for writing ([`agent_admin`]), then the owner's
/// agent folders choice is held ([`AgentFilesRule::seatbelt`]), then every path with a name HFS+
/// opens past a name deny ([`hfs_ignored_deny`]). The project's own git index and its lock stay
/// denied: the IDE stages on a private index the engine carries across (the engine's git shim).
/// Network: listen on 127.0.0.1 at `port` and use unix sockets in `tmp`, where the host's
/// [`BRIDGE_SOCKET`] is never removed, moved or replaced by the server, and
/// reach what `network` allows ([`crate::policy::ide_network`]). On the open network it never binds
/// or listens on `kept_ports`, the owner's local model ports. The tool homes are the owner's.
/// Inputs: the engine's hooks, the grants, the server port, the network, the ports kept and the
/// agent folders rule. Output: the profile text, or `ide_sandbox_invalid` for an unsafe place or
/// unreadable owner tool homes.
pub fn profile(
    hooks: &'static ProfileHooks,
    grants: &Grants,
    port: u16,
    network: SandboxNetwork,
    kept_ports: &[u16],
    agent_files: AgentFilesRule,
) -> Result<String, &'static str> {
    let homes = ToolHomes::owner().map_err(|_| "ide_sandbox_invalid")?;
    profile_with(
        hooks,
        &homes,
        grants,
        port,
        network,
        kept_ports,
        agent_files,
    )
}

/// [`profile`] over given tool homes in place of the owner's. Inputs: the hooks, the tool
/// homes, then as [`profile`]. Output: as [`profile`].
pub fn profile_with(
    hooks: &'static ProfileHooks,
    homes: &ToolHomes,
    grants: &Grants,
    port: u16,
    network: SandboxNetwork,
    kept_ports: &[u16],
    agent_files: AgentFilesRule,
) -> Result<String, &'static str> {
    let invalid = |_| "ide_sandbox_invalid";
    let data = grants.data;
    let writes: Vec<&Path> = std::iter::once(grants.home)
        .chain(grants.writable.iter().copied())
        .collect();
    if port == 0
        || !plain(data)
        || crate::paths::canonical(data).ok().as_deref() != Some(data)
        || grants.root.starts_with(data)
        || data.starts_with(grants.root)
        || grants.tmp.starts_with(data)
        || !grants.home.starts_with(data)
        || grants.writable.len() > GRANTS_MAX
        || grants.read_only.len() > GRANTS_MAX
        || grants.readable.len() > GRANTS_MAX
        || grants.locked.len() > GRANTS_MAX
        || grants
            .writable
            .iter()
            .chain(grants.read_only.iter())
            .chain(grants.readable.iter())
            .chain(grants.locked.iter())
            .any(|path| !plain(path) || !path.starts_with(data) || *path == data)
        || grants.read_only.iter().any(|folder| {
            writes
                .iter()
                .any(|write| folder.starts_with(write) || write.starts_with(folder))
        })
    {
        return Err("ide_sandbox_invalid");
    }
    let held = grants
        .locked
        .iter()
        .map(|folder| grant(&writes, folder).map(|within| (*folder, within)))
        .collect::<Option<Vec<_>>>()
        .ok_or("ide_sandbox_invalid")?;
    let closed = matches!(&network, SandboxNetwork::Only(remotes) if remotes.is_empty());
    let sandbox = ProjectSandbox::new(hooks, grants.root, grants.home, grants.tmp, network)
        .and_then(|sandbox| sandbox.keep_ports(kept_ports))
        .and_then(|sandbox| sandbox.allow_read(grants.build))
        .and_then(|sandbox| sandbox.allow_tools(&Toolchains::detect(grants.root, homes)))
        .map(ProjectSandbox::keep_owner_config)
        .map_err(invalid)?;
    let mut text = sandbox.profile();
    let base = text.len();
    text.push_str(&format!(
        "(deny file-read* file-write*\n  (subpath \"{}\"))\n(allow file-read* file-write*",
        data.display()
    ));
    for folder in std::iter::once(&grants.home).chain(grants.writable.iter()) {
        text.push_str(&format!("\n  (subpath \"{}\")", folder.display()));
    }
    let regranted = regranted_denies(hooks, grants.home, grants.writable);
    text.push_str(")\n");
    text.push_str(regranted.trim_end());
    if !grants.readable.is_empty() || !grants.read_only.is_empty() {
        text.push_str("\n(allow file-read*");
        for file in grants.readable {
            text.push_str(&format!("\n  (literal \"{}\")", file.display()));
        }
        for folder in grants.read_only {
            text.push_str(&format!("\n  (subpath \"{}\")", folder.display()));
        }
        text.push(')');
    }
    text.push_str(&format!(
        "\n(allow file-read* file-map-executable\n  (subpath \"{}\"))\n(allow file-read-metadata",
        grants.build.display()
    ));
    for folder in [&grants.home, &grants.build]
        .into_iter()
        .chain(grants.writable.iter())
        .chain(grants.read_only.iter())
    {
        text.push_str(&format!("\n  (path-ancestors \"{}\")", folder.display()));
    }
    let pattern = seatbelt_pattern(data);
    let tmp = grants.tmp.display();
    text.push_str(&format!(
        ")\n(deny file-read* file-write*\n  (regex #\"^{pattern}/[^/]+/[^/]*\\.cap$\")\n  (regex #\"^{pattern}/engine\\.db(-wal|-shm|-journal)?$\"))\n"
    ));
    text.push_str(&locks(&held));
    text.push_str(&agent_config(grants.root));
    text.push_str(&agent_admin(grants.root));
    text.push_str(&agent_files.seatbelt(grants.root));
    let ignored = hfs_ignored_deny();
    text.push_str(&ignored);
    text.push_str(&format!(
        "(allow network-bind network-inbound\n  (local ip \"localhost:{port}\"))\n(allow network-bind\n  (local unix-socket (subpath \"{tmp}\")))\n(allow network-outbound\n  (remote unix-socket (subpath \"{tmp}\")))\n(deny file-write*\n  (literal \"{tmp}/{BRIDGE_SOCKET}\"))\n(allow mach-lookup\n  (global-name \"com.apple.FSEvents\"))\n"
    ));
    assert!(text.starts_with("(version 1)\n(deny default)\n"));
    assert!(text[base..].starts_with(&format!(
        "(deny file-read* file-write*\n  (subpath \"{}\"))",
        data.display()
    )));
    assert!(text.ends_with("(global-name \"com.apple.FSEvents\"))\n"));
    assert!(!closed || !text.contains("(remote ip"));
    assert!(crate::profile::seatbelt::denies_follow_write_allows(
        &text,
        &[regranted.trim_end().to_string(), ignored]
    ));
    if text.len() > PROFILE_BYTES_MAX || !sbpl_overlong(&text).is_empty() {
        return Err("ide_sandbox_invalid");
    }
    Ok(text)
}

/// The name of the host's socket in an IDE server's temp folder.
pub const BRIDGE_SOCKET: &str = "ide.sock";

/// Writes an IDE server's profile to `<folder>/server.sb` with mode 0600, never through a
/// link, replacing the last launch's. The folder is the engine's private IDE folder of the
/// project, which no grant lets the server write. Inputs: the engine's hooks, the folder and
/// the grants with the port, the network, the ports kept and the agent folders rule. Output:
/// the profile path, or `ide_sandbox_invalid` or `ide_state_unavailable`.
pub fn install(
    hooks: &'static ProfileHooks,
    folder: &Path,
    grants: &Grants,
    port: u16,
    network: SandboxNetwork,
    kept_ports: &[u16],
    agent_files: AgentFilesRule,
) -> Result<PathBuf, &'static str> {
    let text = profile(hooks, grants, port, network, kept_ports, agent_files)?;
    let path = folder.join(PROFILE);
    if grants
        .writable
        .iter()
        .chain([&grants.home, &grants.tmp, &grants.root])
        .any(|root| path.starts_with(root))
    {
        return Err("ide_sandbox_invalid");
    }
    fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&path)
        .and_then(|mut file| {
            file.write_all(text.as_bytes())
                .and_then(|()| file.sync_all())
        })
        .map_err(|_| "ide_state_unavailable")?;
    Ok(path)
}

/// A command that runs `program` under an installed IDE profile through `sandbox-exec`; the
/// caller adds the arguments, environment and process group. Inputs: the profile and the
/// absolute program. Output: the command.
pub fn command(profile: &Path, program: &Path) -> Command {
    assert!(profile.is_absolute() && program.is_absolute());
    let mut command = Command::new(SANDBOX_EXEC);
    command.arg("-f").arg(profile).arg(program);
    command
}

/// The writable grant a locked folder lies strictly inside. Inputs: `home` with the writable
/// folders, and the locked folder. Output: the first such grant, or none.
fn grant<'a>(writes: &[&'a Path], folder: &Path) -> Option<&'a Path> {
    writes
        .iter()
        .copied()
        .find(|write| folder.starts_with(write) && folder != *write)
}

/// The rules that keep each locked folder the engine's: no write of any kind to it or in
/// it, matched in any letter case, and no move or removal of a folder from its parent up to
/// and including its grant, so it cannot be set aside and planted again. Input: each locked
/// folder with the grant it lies inside. Output: the rule text, empty without locks.
pub fn locks(held: &[(&Path, &Path)]) -> String {
    if held.is_empty() {
        return String::new();
    }
    let mut writes = String::from("(deny file-write*");
    let mut moves = String::from("(deny file-write-unlink");
    for (folder, within) in held {
        writes.push_str(&format!("\n  {}", at_or_below(&caseless(folder))));
        for above in folder.ancestors().skip(1) {
            moves.push_str(&format!("\n  (regex #\"^{}$\")", caseless(above)));
            if above == *within {
                break;
            }
        }
    }
    format!("{writes})\n{moves})\n")
}

/// The rule that keeps agents from setting the owner's IDE: the server reads no `.vscode` folder
/// anywhere in an agent worktree, no `.code-workspace` file in one, and nothing at or under the
/// `.git` at an agent folder's top, under either agents root a project uses
/// (`.crazyagent/worktrees` or `worktrees`), in any letter case. With the layout's agents root, and
/// the older one while engine-made worktrees stay there, as git's search ceiling (the engine's
/// `GIT_CEILING_DIRECTORIES`), git in an agent folder then finds no repository, whether its `.git`
/// is an agent's own clone, a linked worktree's `gitdir:` file or a planted one, neither runs a
/// program its config or hooks name nor walks up to the project's repository. Seatbelt checks a
/// followed link's own path as well as where it leads, so a link named so is refused too. The
/// engine's workspace file and Remote settings stay the only settings source for agent folders.
/// Input: the project folder. Output: the rule text.
pub fn agent_config(root: &Path) -> String {
    let agents = format!(
        "{}({})?/{}/[^/]+/",
        caseless(root),
        any_case("/.crazyagent"),
        any_case("worktrees")
    );
    let folder = any_case(".vscode");
    let workspace = any_case(".code-workspace");
    let git = any_case(".git");
    format!(
        "(deny file-read*\n  {}\n  (regex #\"^{agents}(.*/)?[^/]*{workspace}$\")\n  {})\n",
        at_or_below(&format!("{agents}(.*/)?{folder}")),
        at_or_below(&format!("{agents}{git}"))
    )
}

/// The rule that keeps the IDE out of its agents' git state (IDE-SANDBOX-AGENT-FOLDERS (a)):
/// nothing it runs writes at or under the project's `.git/worktrees`, in any letter case,
/// where each linked agent's and teammate's admin folder holds its `HEAD`, `index`, refs
/// and reflog, so no shell, real git or alias rewrites an agent's `HEAD` or plants an admin
/// folder. Under an own clone's `.git` the base profile's nested `.git` rule already
/// refuses every write. Input: the project folder. Output: the rule text.
pub fn agent_admin(root: &Path) -> String {
    let admins = at_or_below(&format!(
        "{}/{}/{}",
        caseless(root),
        any_case(".git"),
        any_case("worktrees")
    ));
    format!("(deny file-write*\n  {admins})\n")
}

/// A Seatbelt regex matching `path` in any letter case, as APFS matches names, the Kelvin sign for
/// `k` and the long s for `s` included ([`any_case`]), so a case variant of a locked or denied name
/// cannot be created or written. Input: a plain absolute path. Output: the pattern text, without
/// anchors.
fn caseless(path: &Path) -> String {
    let text = path.display().to_string();
    assert!(text.starts_with('/'));
    let pattern = any_case(&text);
    assert!(pattern.starts_with('/'));
    pattern
}

fn plain(path: &Path) -> bool {
    path.is_absolute()
        && path.to_str().is_some_and(|text| {
            !text
                .chars()
                .any(|c| c.is_control() || matches!(c, '"' | '\\'))
        })
}

#[cfg(all(test, target_os = "macos"))]
mod tests;
