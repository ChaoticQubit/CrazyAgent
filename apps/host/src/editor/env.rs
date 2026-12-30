use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::Path;

use kernel_sandbox::policy::AgentAccess;

#[cfg(test)]
mod tests;

/// Every variable the editor server may inherit from the host, besides the locale's: what an
/// owner's shell needs and nothing a key or the owner's credentials travel in.
const ALLOWED: [&str; 8] = [
    "PATH", "HOME", "USER", "LOGNAME", "SHELL", "LANG", "TERM", "TMPDIR",
];
const VALUE_BYTES_MAX: usize = 16 * 1024;

/// Names the locked-keys file for the built-in extension.
const LOCKED_VARIABLE: &str = "CRAZYAGENT_IDE_LOCKED_FILE";
/// Tells the built-in extension the project's level, which shapes its terminal menu only.
const ACCESS_VARIABLE: &str = "CRAZYAGENT_IDE_ACCESS";

/// The hooks key, last so that a project whose own hooks run can leave it out.
const HOOKS: (&str, &str) = ("core.hooksPath", "/dev/null");
/// What git in a confined editor never does: run a program the repository or the owner names,
/// sign, look into submodules, expire an agent's history, or keep an index in two files, of which
/// it may not write the second.
const GIT_KEYS: [(&str, &str); 17] = [
    ("diff.ignoreSubmodules", "all"),
    ("safe.bareRepository", "explicit"),
    ("core.fsmonitor", "false"),
    ("core.sshCommand", "/usr/bin/false"),
    ("core.pager", "cat"),
    ("credential.helper", ""),
    ("gpg.program", "/usr/bin/false"),
    ("gpg.ssh.program", "/usr/bin/false"),
    ("gpg.x509.program", "/usr/bin/false"),
    ("gc.worktreePruneExpire", "never"),
    ("commit.gpgSign", "false"),
    ("tag.gpgSign", "false"),
    ("tag.forceSignAnnotated", "false"),
    ("gc.reflogExpire", "never"),
    ("gc.reflogExpireUnreachable", "never"),
    ("log.showSignature", "false"),
    ("core.splitIndex", "false"),
];

/// The git settings a confined editor server starts with.
#[derive(Debug, Clone, Copy)]
pub struct Git<'a> {
    /// Where git stops looking for a repository, so an agent's folder has none.
    pub ceiling: &'a OsStr,
    /// The user-level git config the host wrote for this launch.
    pub config: &'a Path,
    /// Whether the project's own hooks run.
    pub hooks: bool,
}

/// The git search ceiling of a project: the folder its agents' worktrees sit in.
///
/// # Errors
///
/// `editor_project_folder_invalid` for a path the list cannot hold.
pub fn ceiling(project: &Path) -> Result<OsString, &'static str> {
    if !project.is_absolute() || project.as_os_str().as_encoded_bytes().contains(&b':') {
        return Err("editor_project_folder_invalid");
    }
    Ok(project
        .join(kernel_common::names::CRAZYAGENT_DIRECTORY)
        .join("worktrees")
        .into_os_string())
}

/// The user-level git config of a confined editor: the owner's commit identity and no file
/// of the owner's own. Input: the name and email, when known.
pub fn git_config(identity: Option<(&str, &str)>) -> String {
    let mut text =
        String::from("[core]\n\texcludesFile = /dev/null\n\tattributesFile = /dev/null\n");
    let quoted = |value: &str| {
        let plain: String = value.chars().filter(|one| !one.is_control()).collect();
        format!("\"{}\"", plain.replace('\\', "\\\\").replace('"', "\\\""))
    };
    if let Some((name, email)) = identity {
        text.push_str(&format!(
            "[user]\n\tname = {}\n\temail = {}\n",
            quoted(name),
            quoted(email)
        ));
    }
    text
}

/// Whether the server may inherit a variable by its name alone.
fn inherited(name: &str) -> bool {
    let locale = |rest: &str| !rest.is_empty() && rest.bytes().all(|c| c.is_ascii_uppercase());
    ALLOWED.contains(&name) || name.strip_prefix("LC_").is_some_and(locale)
}

/// The editor server's whole environment: the allowed variables of the host's own, the
/// locked-keys file and level, and for a confined server its git settings. It names no host
/// socket and no owner key. Inputs: the host's variables, the locked-keys file, the level and
/// the git settings, none at Full access.
pub fn server(
    source: impl IntoIterator<Item = (OsString, OsString)>,
    locked: &Path,
    access: AgentAccess,
    git: Option<Git<'_>>,
) -> Vec<(OsString, OsString)> {
    let kept: BTreeMap<OsString, OsString> = source
        .into_iter()
        .filter(|(_, value)| value.len() <= VALUE_BYTES_MAX)
        .filter(|(name, _)| name.to_str().is_some_and(inherited))
        .collect();
    let level = match access {
        AgentAccess::Sandboxed => "sandboxed",
        AgentAccess::OwnBranch => "own_branch",
        AgentAccess::Full => "full",
    };
    let ours = [
        (LOCKED_VARIABLE.into(), locked.into()),
        (ACCESS_VARIABLE.into(), level.into()),
    ];
    kept.into_iter()
        .chain(ours)
        .chain(git.into_iter().flat_map(confined))
        .collect()
}

/// The variables that hand git its settings: where it stops looking, the config the host
/// wrote in place of the owner's and the system's, no transport to reach a remote with, and each
/// fixed key by its number.
fn confined(git: Git<'_>) -> Vec<(OsString, OsString)> {
    let unhooked = (!git.hooks).then_some(HOOKS);
    let keys: Vec<(&str, &str)> = GIT_KEYS.into_iter().chain(unhooked).collect();
    let numbered = keys.iter().enumerate().flat_map(|(at, (key, value))| {
        [
            (format!("GIT_CONFIG_KEY_{at}").into(), key.into()),
            (format!("GIT_CONFIG_VALUE_{at}").into(), value.into()),
        ]
    });
    let fixed = [
        ("GIT_CEILING_DIRECTORIES".into(), git.ceiling.into()),
        ("GIT_CONFIG_GLOBAL".into(), git.config.into()),
        ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
        ("GIT_ALLOW_PROTOCOL".into(), "".into()),
        ("GIT_CONFIG_COUNT".into(), keys.len().to_string().into()),
    ];
    fixed.into_iter().chain(numbered).collect()
}
