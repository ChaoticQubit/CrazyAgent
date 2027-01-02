#![forbid(unsafe_code)]

use kernel_processes::exec::{Apart, Owner, RunId, Runs, Size};
use kernel_sandbox::error::SandboxError;
use kernel_sandbox::lines::refusal_code;
use kernel_sandbox::net::SandboxRemote;
use kernel_sandbox::profile::env::agent_variable_allowed;
use kernel_sandbox::profile::installed::InstalledSandbox;
use kernel_sandbox::profile::warden;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Command;

/// The boundary runs its commands with no Seatbelt profile, so nothing would confine them.
pub const UNCONFINED_REFUSED: &str = "exec_unconfined_refused";

/// The working folder is not inside the granted folder, or the granted folder is not inside
/// the boundary's project, read after every link is followed.
pub const OUTSIDE_GRANT: &str = "exec_outside_grant";

/// The harness sets a variable that is not on [`ENV_ALLOWED`].
pub const ENV_REFUSED: &str = "exec_env_refused";

/// The boundary refused to wrap the harness command.
pub const WRAP_REFUSED: &str = "exec_wrap_refused";

/// The only variables a harness command may set for a confined launch, on top of the
/// boundary's own environment; a variable it removes is always allowed.
pub const ENV_ALLOWED: [&str; 3] = ["TERM", "COLORTERM", "NO_COLOR"];

/// The git settings a git launch adds on top of the ones every agent process gets: no system
/// attributes file, an empty graft file, and an empty allowed-protocol list, so neither the
/// owner's machine nor a graft file or a `protocol.<name>.allow` left in the repository
/// changes what git reads or which transport it opens. Set after the caller's variables.
pub const GIT_KIND_ENV: [(&str, &str); 3] = [
    ("GIT_ATTR_NOSYSTEM", "1"),
    ("GIT_GRAFT_FILE", "/dev/null"),
    ("GIT_ALLOW_PROTOCOL", ""),
];

/// A harness launch's git identity name or email is blank, over [`IDENTITY_BYTES_MAX`] bytes,
/// or holds a control byte, `<` or `>`.
pub const IDENTITY_REFUSED: &str = "exec_identity_refused";

/// A harness launch's model endpoint is not https, or http to a host other than `127.0.0.1`,
/// `[::1]` or `localhost`, is over [`URL_BYTES_MAX`] bytes, holds a byte outside its shape, or
/// fails the boundary's own endpoint parse.
pub const BASE_URL_REFUSED: &str = "exec_base_url_refused";

/// A harness launch's model id is empty, over [`MODEL_BYTES_MAX`] bytes, or holds a byte
/// outside its shape.
pub const MODEL_REFUSED: &str = "exec_model_refused";

/// The system shell a harness launch with tools gets is not a file on this computer.
pub const SHELL_MISSING: &str = "exec_shell_missing";

/// The one value a harness launch puts in its model key variable: the boundary's keyless
/// placeholder, never a key. The boundary's own key guard accepts this value and no other.
pub const KEY_PLACEHOLDER: &str = "crazyagent-local";

/// The most bytes of a harness launch's git identity name or email.
pub const IDENTITY_BYTES_MAX: usize = 256;

/// The most bytes of a harness launch's model id.
pub const MODEL_BYTES_MAX: usize = 256;

/// The most bytes of a harness launch's model endpoint.
pub const URL_BYTES_MAX: usize = 2048;

/// The harness launch names the boundary's own base sets, so a harness launch sets none of
/// them: its home, temp, path, locale and toolchain variables, in launch order.
pub const HARNESS_BASE_OWNED: [&str; 12] = [
    "HOME",
    "TMPDIR",
    "PATH",
    "LANG",
    "LC_ALL",
    "CARGO_HOME",
    "RUSTUP_HOME",
    "RUSTUP_AUTO_INSTALL",
    "UV_PYTHON_DOWNLOADS",
    "COREPACK_ENABLE_NETWORK",
    "HOMEBREW_NO_AUTO_UPDATE",
    "SDKROOT",
];

/// The harness launch names the launch kind sets itself, from kernel constants, the agent home
/// or checked values, in launch order.
pub const HARNESS_KIND_OWNED: [&str; 24] = [
    "GIT_AUTHOR_NAME",
    "GIT_AUTHOR_EMAIL",
    "GIT_COMMITTER_NAME",
    "GIT_COMMITTER_EMAIL",
    "HTTPS_PROXY",
    "https_proxy",
    "HTTP_PROXY",
    "http_proxy",
    "NO_PROXY",
    "no_proxy",
    "CLAUDE_CONFIG_DIR",
    "CLAUDE_SECURESTORAGE_CONFIG_DIR",
    "CLAUDE_CODE_TMPDIR",
    "TERM",
    "DISABLE_TELEMETRY",
    "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC",
    "CLAUDE_CODE_DISABLE_AUTO_MEMORY",
    "SHELL",
    "CLAUDE_CODE_DISABLE_BACKGROUND_TASKS",
    "MCP_TIMEOUT",
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_BASE_URL",
    "ANTHROPIC_SMALL_FAST_MODEL",
    "CODEX_HOME",
];

/// The system shell a harness launch with tools gets: `/bin/zsh` on macOS, `/bin/sh` on
/// Linux, none elsewhere.
const HARNESS_SHELL: Option<&str> = if cfg!(target_os = "macos") {
    Some("/bin/zsh")
} else if cfg!(target_os = "linux") {
    Some("/bin/sh")
} else {
    None
};

/// The account a Claude harness launch runs as: its own sign-in, or a key the harness reads
/// from a file the kernel never sees, with an optional model endpoint and model id. Only
/// `key_file: false` gets [`KEY_PLACEHOLDER`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClaudeAccount<'a> {
    Subscription,
    Keyed {
        key_file: bool,
        base_url: Option<&'a str>,
        model: Option<&'a str>,
    },
}

/// The harness a harness launch starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Harness<'a> {
    Codex,
    Claude(ClaudeAccount<'a>),
}

/// The caller values of one harness launch: the harness, the tools switch and the git
/// identity. None holds a key or a path; the home folders come from the boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HarnessValues<'a> {
    pub harness: Harness<'a>,
    pub tools: bool,
    pub identity_name: &'a str,
    pub identity_email: &'a str,
    /// The proxy the harness and its tools send their traffic through, none when the
    /// sandbox reaches no proxy.
    pub proxy: Option<Proxy>,
}

/// The proxy of one launch on this computer: its port, and whether programs reach this
/// computer's own names without it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Proxy {
    pub port: u16,
    pub direct_loopback: bool,
}

/// A harness command wrapped to start inside an installed boundary, and the boundary's
/// launcher it starts through. Only [`confined`], [`confined_shell`], [`confined_git`] and [`confined_harness`]
/// make one, so every launch [`start`] takes passed their checks.
#[derive(Debug)]
pub struct ConfinedLaunch {
    command: Command,
    launcher: PathBuf,
    /// Whether its end ends what it started outside its group too, though no sandbox holds it.
    followed: bool,
    /// Keeps the working folder in its place until the run ended.
    #[cfg(windows)]
    held: Option<kernel_cwd_hold::Held>,
}

/// The terminal type of a launch on a pseudo-terminal.
const TERMINAL_TYPE: &str = "xterm-256color";

impl ConfinedLaunch {
    /// Test helper: a launch that skips [`confined`], so a row can show that [`start`]
    /// still refuses a program other than the launcher. Inputs: the command and the
    /// launcher. Output: the launch.
    #[cfg(test)]
    fn unchecked(command: Command, launcher: PathBuf) -> Self {
        Self {
            command,
            launcher,
            followed: false,
            #[cfg(windows)]
            held: None,
        }
    }

    /// Hands the command and its launcher to a start, and on Windows the held working folder to
    /// the run it began, since a program there opens its folder only once it runs. Inputs: the
    /// table, the owner, how a run is named and the start. Output: what the start gave.
    fn begun<T>(
        mut self,
        runs: &Runs,
        owner: Owner,
        id: fn(&T) -> RunId,
        start: impl FnOnce(&mut Command, &Path) -> Result<T, &'static str>,
    ) -> Result<T, &'static str> {
        let started = start(&mut self.command, &self.launcher)?;
        #[cfg(windows)]
        if let Some(held) = self.held {
            runs.keep_while_running(owner, id(&started), held)?;
        }
        #[cfg(not(windows))]
        let _ = (runs, owner, id);
        Ok(started)
    }
}

/// Wraps a harness command to start inside an installed boundary: refuses an unconfined
/// boundary first, then a working folder outside `granted` or a `granted` outside the
/// project, then a variable off [`ENV_ALLOWED`], then whatever the boundary refuses.
/// Inputs: the installed boundary, the caller's granted folder and the harness command.
/// Output: the launch, or the refusal code.
pub fn confined(
    installed: &InstalledSandbox,
    granted: &Path,
    harness: &Command,
) -> Result<ConfinedLaunch, &'static str> {
    let folder = checked(installed, granted, harness)?;
    wrapped(installed, harness, &folder)
}

/// Wraps the owner's own shell of a project as [`confined`] does, with the same checks in the
/// same order, then sets its language, which nothing else overrides, and the variables that send its
/// traffic through a proxy on a copy of the command. Inputs: the installed boundary, the caller's
/// granted folder, the shell's command, its `LANG` and the proxy's port, none when the sandbox
/// reaches no proxy.
///
/// # Errors
///
/// Those of [`confined`].
pub fn confined_shell(
    installed: &InstalledSandbox,
    granted: &Path,
    shell: &Command,
    lang: &str,
    proxy: Option<u16>,
) -> Result<ConfinedLaunch, &'static str> {
    let folder = checked(installed, granted, shell)?;
    let mut shell = copied(shell);
    shell.env("LANG", lang).env_remove("LC_ALL");
    if let Some(port) = proxy {
        shell.envs(kernel_sandbox::model_proxy::variables(port));
    }
    wrapped(installed, &shell, &folder)
}

/// Wraps a git command as [`confined`] does, with the same checks in the same order, then
/// sets [`GIT_KIND_ENV`] on a copy of the command after the caller's variables, so no caller
/// value replaces a fixed pair. Inputs: the installed boundary, the caller's granted folder
/// and the git command. Output: the launch, or the refusal code.
pub fn confined_git(
    installed: &InstalledSandbox,
    granted: &Path,
    harness: &Command,
) -> Result<ConfinedLaunch, &'static str> {
    let folder = checked(installed, granted, harness)?;
    let mut git = copied(harness);
    git.envs(GIT_KIND_ENV);
    assert!(GIT_KIND_ENV.iter().all(|(name, fixed)| {
        git.get_envs()
            .any(|(set, value)| set == *name && value == Some(OsStr::new(fixed)))
    }));
    wrapped(installed, &git, &folder)
}

/// Wraps a harness command as [`confined`] does, with the same checks in the same order, then
/// refuses any of the 36 harness names the caller sets, then sets the kind's own pairs from
/// [`harness_pairs`] on a copy after the caller's variables. The boundary's base keeps
/// [`HARNESS_BASE_OWNED`]. Inputs: the installed boundary, the caller's granted folder, the
/// harness command and its values. Output: the launch, or the refusal code.
pub fn confined_harness(
    installed: &InstalledSandbox,
    granted: &Path,
    harness: &Command,
    values: &HarnessValues<'_>,
) -> Result<ConfinedLaunch, &'static str> {
    sandboxed(installed, granted, harness, values, None)
}

pub use kernel_sandbox::profile::env::ASK_VARIABLE as ASK_TOKEN_ENV;

/// [`confined_harness`] for a run that may ask the owner: its token is also set, in
/// [`ASK_TOKEN_ENV`].
///
/// # Errors
///
/// As [`confined_harness`], and `exec_env_refused` for a token of another shape.
pub fn confined_harness_asking(
    installed: &InstalledSandbox,
    granted: &Path,
    harness: &Command,
    values: &HarnessValues<'_>,
    token: &str,
) -> Result<ConfinedLaunch, &'static str> {
    sandboxed(installed, granted, harness, values, Some(token))
}

/// The one build of both.
fn sandboxed(
    installed: &InstalledSandbox,
    granted: &Path,
    harness: &Command,
    values: &HarnessValues<'_>,
    token: Option<&str>,
) -> Result<ConfinedLaunch, &'static str> {
    let folder = checked(installed, granted, harness)?;
    harnessed(installed, harness, values, &folder, token)
}

/// [`confined_harness`] for a project the owner set to Full access: the boundary must be
/// marked unconfined, so the harness starts with no Seatbelt profile and the owner's
/// permissions, with the same environment rules, folder check and process group.
///
/// # Errors
///
/// Those of [`confined_harness`], and [`UNCONFINED_REFUSED`] for a boundary that is not
/// marked unconfined.
pub fn full_access_harness(
    installed: &InstalledSandbox,
    granted: &Path,
    harness: &Command,
    values: &HarnessValues<'_>,
) -> Result<ConfinedLaunch, &'static str> {
    full_access(installed, granted, harness, values, None)
}

/// [`full_access_harness`] for a run that may ask the owner: its token is also set, in
/// [`ASK_TOKEN_ENV`].
///
/// # Errors
///
/// As [`full_access_harness`], and `exec_env_refused` for a token of another shape.
pub fn full_access_harness_asking(
    installed: &InstalledSandbox,
    granted: &Path,
    harness: &Command,
    values: &HarnessValues<'_>,
    token: &str,
) -> Result<ConfinedLaunch, &'static str> {
    full_access(installed, granted, harness, values, Some(token))
}

/// The one build of both Full access launches.
fn full_access(
    installed: &InstalledSandbox,
    granted: &Path,
    harness: &Command,
    values: &HarnessValues<'_>,
    token: Option<&str>,
) -> Result<ConfinedLaunch, &'static str> {
    if !installed.is_unconfined() {
        return Err(UNCONFINED_REFUSED);
    }
    let folder = inside(installed, granted, harness)?;
    harnessed(installed, harness, values, &folder, token)
}

fn harnessed(
    installed: &InstalledSandbox,
    harness: &Command,
    values: &HarnessValues<'_>,
    folder: &Path,
    token: Option<&str>,
) -> Result<ConfinedLaunch, &'static str> {
    let named = harness.get_envs().any(|(name, value)| {
        value.is_some()
            && HARNESS_BASE_OWNED
                .iter()
                .chain(HARNESS_KIND_OWNED.iter())
                .any(|known| name == *known)
    });
    if named {
        return Err(ENV_REFUSED);
    }
    let mut pairs = harness_pairs(values, installed.sandbox().agent_home())?;
    if let Some(token) = token {
        if !agent_variable_allowed(OsStr::new(ASK_TOKEN_ENV), OsStr::new(token)) {
            return Err(ENV_REFUSED);
        }
        pairs.push((ASK_TOKEN_ENV, OsString::from(token)));
    }
    let mut command = copied(harness);
    for (name, value) in &pairs {
        command.env(name, value);
    }
    assert!(pairs.iter().all(|(name, value)| {
        command
            .get_envs()
            .any(|(set, held)| set == *name && held == Some(value.as_os_str()))
    }));
    wrapped(installed, &command, folder)
}

/// The pairs a harness launch sets, in launch order: the git identity, then the harness's own
/// home, then for Claude its constants, its shell and switches with tools, then the key
/// placeholder, endpoint and model of a keyed account. Inputs: the values and the absolute
/// agent home. Output: the pairs, or the refusal code of the first value that fails.
fn harness_pairs(
    values: &HarnessValues<'_>,
    home: &Path,
) -> Result<Vec<(&'static str, OsString)>, &'static str> {
    assert!(home.is_absolute());
    if !identity(values.identity_name) || !identity(values.identity_email) {
        return Err(IDENTITY_REFUSED);
    }
    let fixed = |(name, value): (&'static str, &str)| (name, OsString::from(value));
    let mut pairs = vec![
        fixed(("GIT_AUTHOR_NAME", values.identity_name)),
        fixed(("GIT_AUTHOR_EMAIL", values.identity_email)),
        fixed(("GIT_COMMITTER_NAME", values.identity_name)),
        fixed(("GIT_COMMITTER_EMAIL", values.identity_email)),
    ];
    if let Some(proxy) = values.proxy {
        let exempt = if proxy.direct_loopback {
            "localhost,127.0.0.1,::1"
        } else {
            ""
        };
        for (name, value) in kernel_sandbox::model_proxy::variables(proxy.port) {
            let value = if value.is_empty() {
                exempt.to_owned()
            } else {
                value
            };
            pairs.push((name, value.into()));
        }
    }
    let home = home.as_os_str();
    match values.harness {
        Harness::Codex => pairs.push(("CODEX_HOME", home.to_owned())),
        Harness::Claude(account) => {
            for name in [
                "CLAUDE_CONFIG_DIR",
                "CLAUDE_SECURESTORAGE_CONFIG_DIR",
                "CLAUDE_CODE_TMPDIR",
            ] {
                pairs.push((name, home.to_owned()));
            }
            pairs.extend(
                [
                    ("TERM", "dumb"),
                    ("DISABLE_TELEMETRY", "1"),
                    ("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1"),
                    ("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1"),
                ]
                .map(fixed),
            );
            if values.tools {
                if let Some(shell) = HARNESS_SHELL {
                    if !Path::new(shell).is_file() {
                        return Err(SHELL_MISSING);
                    }
                    pairs.push(fixed(("SHELL", shell)));
                }
                pairs.extend(
                    [
                        ("CLAUDE_CODE_DISABLE_BACKGROUND_TASKS", "1"),
                        ("MCP_TIMEOUT", "60000"),
                    ]
                    .map(fixed),
                );
            }
            if let ClaudeAccount::Keyed {
                key_file,
                base_url,
                model,
            } = account
            {
                if !key_file {
                    pairs.push(fixed(("ANTHROPIC_API_KEY", KEY_PLACEHOLDER)));
                }
                if let Some(url) = base_url {
                    if !endpoint(url) {
                        return Err(BASE_URL_REFUSED);
                    }
                    pairs.push(fixed(("ANTHROPIC_BASE_URL", url)));
                }
                if let Some(model) = model {
                    if !model_id(model) {
                        return Err(MODEL_REFUSED);
                    }
                    pairs.push(fixed(("ANTHROPIC_SMALL_FAST_MODEL", model)));
                }
            }
        }
    }
    let order: Vec<usize> = pairs
        .iter()
        .filter_map(|(name, _)| HARNESS_KIND_OWNED.iter().position(|known| known == name))
        .collect();
    assert_eq!(order.len(), pairs.len());
    assert!(order.windows(2).all(|pair| pair[0] < pair[1]));
    Ok(pairs)
}

/// Tells whether a git identity name or email may go to a harness launch: not blank, at most
/// [`IDENTITY_BYTES_MAX`] bytes, no control byte, `<` or `>`. Input: the value. Output: the
/// answer.
fn identity(value: &str) -> bool {
    !value.trim().is_empty()
        && value.len() <= IDENTITY_BYTES_MAX
        && !value
            .chars()
            .any(|character| character.is_control() || character == '<' || character == '>')
}

/// Tells whether a model id may go to a harness launch: 1 to [`MODEL_BYTES_MAX`] bytes, an
/// ASCII letter or digit first, then letters, digits or `-_.:/@+`. Input: the id. Output: the
/// answer.
fn model_id(model: &str) -> bool {
    !model.is_empty()
        && model.len() <= MODEL_BYTES_MAX
        && model.as_bytes()[0].is_ascii_alphanumeric()
        && model
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_.:/@+".contains(&byte))
}

/// Tells whether a model endpoint may go to a harness launch: at most [`URL_BYTES_MAX`]
/// visible ASCII bytes with no quote, backslash, `@`, `?` or `#`; `https://` to a plain host,
/// or `http://` only to exactly `127.0.0.1`, `[::1]` or `localhost`; a port of 1 to 5 digits
/// if any; and the boundary's own endpoint parse accepts it. Input: the URL. Output: the
/// answer.
fn endpoint(text: &str) -> bool {
    let visible = text.len() <= URL_BYTES_MAX
        && text
            .bytes()
            .all(|byte| byte.is_ascii_graphic() && !b"\"'\\@?#".contains(&byte));
    if !visible {
        return false;
    }
    let (secure, rest) = match (text.strip_prefix("https://"), text.strip_prefix("http://")) {
        (Some(rest), _) => (true, rest),
        (None, Some(rest)) => (false, rest),
        (None, None) => return false,
    };
    let authority = rest.split('/').next().unwrap_or_default();
    let (host, port) = match authority.strip_prefix('[') {
        Some(inner) => match inner.split_once(']') {
            Some((address, after)) => (&authority[..address.len() + 2], after),
            None => return false,
        },
        None => match authority.split_once(':') {
            Some((host, _)) => (host, &authority[host.len()..]),
            None => (authority, ""),
        },
    };
    let port_plain = port.is_empty()
        || port.strip_prefix(':').is_some_and(|digits| {
            (1..=5).contains(&digits.len()) && digits.bytes().all(|byte| byte.is_ascii_digit())
        });
    let named = match host.strip_prefix('[') {
        Some(inner) => {
            inner.len() > 1
                && inner
                    .bytes()
                    .take(inner.len() - 1)
                    .all(|byte| byte.is_ascii_hexdigit() || b":.".contains(&byte))
        }
        None => {
            !host.is_empty()
                && host
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b".-".contains(&byte))
        }
    };
    let loopback = matches!(host, "127.0.0.1" | "[::1]" | "localhost");
    port_plain && named && (secure || loopback) && SandboxRemote::for_endpoint(text).is_ok()
}

/// A copy of a command: its program, arguments, working folder when set and every variable
/// it sets or removes. Input: the command. Output: the copy.
fn copied(harness: &Command) -> Command {
    let mut copy = Command::new(harness.get_program());
    copy.args(harness.get_args());
    if let Some(folder) = harness.get_current_dir() {
        copy.current_dir(folder);
    }
    for (name, value) in harness.get_envs() {
        match value {
            Some(value) => copy.env(name, value),
            None => copy.env_remove(name),
        };
    }
    assert_eq!(copy.get_envs().count(), harness.get_envs().count());
    copy
}

/// The checks every launch passes before it is wrapped, in order: an unconfined boundary, a
/// working folder outside `granted` or a `granted` outside the project, then a variable off
/// [`ENV_ALLOWED`]. Inputs: the installed boundary, the granted folder and the command.
/// Output: the working folder with every link followed, or the refusal code.
fn checked(
    installed: &InstalledSandbox,
    granted: &Path,
    harness: &Command,
) -> Result<PathBuf, &'static str> {
    if installed.is_unconfined() {
        return Err(UNCONFINED_REFUSED);
    }
    inside(installed, granted, harness)
}

/// The folder and environment checks of [`checked`], whatever the boundary.
fn inside(
    installed: &InstalledSandbox,
    granted: &Path,
    harness: &Command,
) -> Result<PathBuf, &'static str> {
    let root = installed.sandbox().project_root();
    let project = followed(root)?;
    let granted = followed(granted)?;
    if !granted.starts_with(&project) {
        return Err(OUTSIDE_GRANT);
    }
    let folder = followed(harness.get_current_dir().unwrap_or(root))?;
    if !folder.starts_with(&granted) {
        return Err(OUTSIDE_GRANT);
    }
    let set_off_list = harness.get_envs().any(|(name, value)| {
        value.is_some() && !ENV_ALLOWED.iter().any(|allowed| name == *allowed)
    });
    if set_off_list {
        return Err(ENV_REFUSED);
    }
    Ok(folder)
}

/// Logs why the boundary refused a command and names it. Input: the refusal. Output: the
/// boundary's own code where it has one, else [`WRAP_REFUSED`].
fn wrap_refusal(error: &SandboxError) -> &'static str {
    eprintln!("{WRAP_REFUSED} {error}");
    refusal_code(error).unwrap_or(WRAP_REFUSED)
}

/// Wraps a checked command in the boundary; its child starts in the checked folder by an open
/// handle, which is its folder on macOS and Linux Landlock. Nested Linux bubblewrap enters the
/// folder again by path, so the handle refuses only a swap before launch and Landlock bounds the
/// run; plain bubblewrap refuses confined runs. On Windows the handle keeps the folder and those
/// above it in place until the run ended. Inputs: the boundary, command and folder. Output:
/// the launch, `OUTSIDE_GRANT` when the folder no longer opens as itself, the boundary's own code
/// for a program it cannot hold, or `WRAP_REFUSED`.
fn wrapped(
    installed: &InstalledSandbox,
    harness: &Command,
    folder: &Path,
) -> Result<ConfinedLaunch, &'static str> {
    let held = kernel_cwd_hold::hold(folder).map_err(|_| OUTSIDE_GRANT)?;
    let command = installed
        .wrap(harness)
        .map_err(|error| wrap_refusal(&error))?;
    #[cfg(unix)]
    let command = kernel_cwd_hold::apply(command, held);
    #[cfg(windows)]
    let command = kernel_cwd_hold::apply(command, &held);
    let launcher = installed.launcher().to_path_buf();
    assert!(launcher.is_absolute());
    assert_eq!(command.get_program(), launcher.as_os_str());
    Ok(ConfinedLaunch {
        command,
        launcher,
        followed: installed.is_unconfined(),
        #[cfg(windows)]
        held: Some(held),
    })
}

/// An absolute folder with every link followed. Input: the folder. Output: the real
/// folder, or `OUTSIDE_GRANT` for a relative or unreadable one.
fn followed(folder: &Path) -> Result<PathBuf, &'static str> {
    if !folder.is_absolute() {
        return Err(OUTSIDE_GRANT);
    }
    let real = std::fs::canonicalize(folder).map_err(|_| OUTSIDE_GRANT)?;
    assert!(real.is_absolute());
    Ok(real)
}

/// Starts a confined launch on a new pseudo-terminal of a size, telling it the type of
/// that terminal in place of the headless one. Inputs: the runs, the owner, the launch and
/// the size. Output: the run's id, or a refusal code.
pub fn start_terminal(
    runs: &Runs,
    owner: Owner,
    launch: ConfinedLaunch,
    size: Size,
) -> Result<RunId, &'static str> {
    let id = |run: &RunId| *run;
    let follows = launch.followed;
    launch.begun(runs, owner, id, |command, launcher| {
        command.env("TERM", TERMINAL_TYPE);
        match follows {
            true => {
                runs.start_terminal_by(Some(warden::followed), owner, command, launcher, true, size)
            }
            false => runs.start_terminal(owner, command, launcher, true, size),
        }
    })
}

/// Starts a confined launch in the run table, which refuses any program other than the
/// launch's launcher: confinement is always required. Inputs: the table, the owner and
/// the launch. Output: the run's id, or the table's refusal code.
pub fn start(runs: &Runs, owner: Owner, launch: ConfinedLaunch) -> Result<RunId, &'static str> {
    let id = |run: &RunId| *run;
    let follows = launch.followed;
    launch.begun(runs, owner, id, |command, launcher| match follows {
        true => runs.start_by(Some(warden::followed), owner, command, launcher, true),
        false => runs.start(owner, command, launcher, true),
    })
}

/// Starts a confined launch as [`start`] does, with its stderr kept apart from its output.
/// Inputs: the table, the owner and the launch. Output: the run, or the table's refusal code.
pub fn start_apart(
    runs: &Runs,
    owner: Owner,
    launch: ConfinedLaunch,
) -> Result<Apart, &'static str> {
    let id = |run: &Apart| run.id();
    launch.begun(runs, owner, id, |command, launcher| {
        runs.start_apart(owner, command, launcher, true)
    })
}

#[cfg(all(test, any(target_os = "macos", windows)))]
#[path = "../../../test_support/poll_support/mod.rs"]
mod poll_support;

#[cfg(test)]
mod tests;
