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
const LOCALES_MAX: usize = 16;
const VALUE_BYTES_MAX: usize = 16 * 1024;

/// Names the locked-keys file for the built-in extension.
const LOCKED_VARIABLE: &str = "CRAZYAGENT_IDE_LOCKED_FILE";
/// Tells the built-in extension the project's level, which shapes its terminal menu only.
const ACCESS_VARIABLE: &str = "CRAZYAGENT_IDE_ACCESS";

/// The hooks key, last so that a project whose own hooks run can leave it out.
const HOOKS: (&str, &str) = ("core.hooksPath", "/dev/null");
/// What git in a confined editor never does: run a program the repository or the owner names,
/// sign, look into submodules, or expire an agent's history.
const GIT_KEYS: [(&str, &str); 16] = [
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
    let mut env: Vec<(OsString, OsString)> = Vec::new();
    let mut locales = 0;
    for (name, value) in source {
        let Some(text) = name.to_str() else {
            continue;
        };
        let locale = text.strip_prefix("LC_").is_some_and(|rest| {
            !rest.is_empty() && rest.bytes().all(|byte| byte.is_ascii_uppercase())
        });
        if !(ALLOWED.contains(&text) || locale && locales < LOCALES_MAX)
            || value.len() > VALUE_BYTES_MAX
            || env.iter().any(|(known, _)| *known == name)
        {
            continue;
        }
        locales += usize::from(locale);
        env.push((name, value));
    }
    let level = match access {
        AgentAccess::Sandboxed => "sandboxed",
        AgentAccess::OwnBranch => "own_branch",
        AgentAccess::Full => "full",
    };
    let mut set = |name: &str, value: &OsStr| env.push((name.into(), value.to_owned()));
    set(LOCKED_VARIABLE, locked.as_os_str());
    set(ACCESS_VARIABLE, OsStr::new(level));
    if let Some(git) = git {
        set("GIT_CEILING_DIRECTORIES", git.ceiling);
        set("GIT_CONFIG_GLOBAL", git.config.as_os_str());
        set("GIT_CONFIG_NOSYSTEM", OsStr::new("1"));
        let keys: Vec<_> = GIT_KEYS
            .into_iter()
            .chain((!git.hooks).then_some(HOOKS))
            .collect();
        set("GIT_CONFIG_COUNT", OsStr::new(&keys.len().to_string()));
        for (index, (key, value)) in keys.into_iter().enumerate() {
            set(&format!("GIT_CONFIG_KEY_{index}"), OsStr::new(key));
            set(&format!("GIT_CONFIG_VALUE_{index}"), OsStr::new(value));
        }
    }
    env
}
