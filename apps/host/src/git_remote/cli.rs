//! The GitHub CLI's sign-in, taken only when the owner asks for it: `gh auth token` is run
//! from a fixed install place and what it prints goes straight into the secret store.

use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use kernel_security::secret::SecretString;
use kernel_security::secrets::Secrets;

use super::command;

/// The variables of the owner that tell `gh` where its sign-in is.
const CLI_ENV: [&str; 3] = ["HOME", "XDG_CONFIG_HOME", "GH_CONFIG_DIR"];

/// The longest `gh` is waited for.
const CLI_TIME: Duration = Duration::from_secs(10);

/// The most bytes of a token.
const TOKEN_BYTES_MAX: usize = 255;

/// The hosts the token is kept for.
const HOSTS: [&str; 2] = ["api.github.com", "github.com"];

const NOT_KEPT: &str = "github_token_not_kept";

/// The real file of an installed program that the host's tool finder would start. Input: the
/// place it is installed at. Output: the file, or none for one an agent can change.
fn own(program: &Path) -> Option<PathBuf> {
    let places = crate::search_places::places(&crate::layout::installed_layout()?);
    let found = kernel_processes::finding::resolve_entry(program, &places).ok()?;
    Some(found.program)
}

/// Where the GitHub CLI may be installed and the variables it is run with.
pub struct Cli {
    programs: Vec<PathBuf>,
    started: fn(&Path) -> Option<PathBuf>,
    env: Vec<(&'static str, OsString)>,
}

impl Cli {
    /// The CLI at the given places, run with the given variables and a fixed PATH.
    pub fn at(programs: Vec<PathBuf>, env: Vec<(&'static str, OsString)>) -> Self {
        Self {
            programs,
            started: |program| program.is_file().then(|| program.to_owned()),
            env,
        }
    }

    /// The CLI only as the real file each place leads to, and only where no agent can change
    /// what that is ([`own`]).
    pub(super) fn checked(self) -> Self {
        Self {
            started: own,
            ..self
        }
    }

    /// No CLI at all.
    pub fn none() -> Self {
        Self::at(Vec::new(), Vec::new())
    }

    /// The CLI as Homebrew, the system or its Windows installer puts it, with the owner's
    /// variables that say where its sign-in is. Output: the CLI.
    pub(super) fn of_this_computer() -> Self {
        let programs = if cfg!(windows) {
            std::env::var_os("ProgramFiles")
                .map(|folder| PathBuf::from(folder).join("GitHub CLI").join("gh.exe"))
                .into_iter()
                .collect()
        } else {
            ["/opt/homebrew/bin/gh", "/usr/local/bin/gh", "/usr/bin/gh"]
                .map(PathBuf::from)
                .to_vec()
        };
        let names = CLI_ENV
            .into_iter()
            .chain(cfg!(windows).then_some("APPDATA"))
            .chain(cfg!(windows).then_some("SystemRoot"));
        let env = names
            .filter_map(|name| Some((name, std::env::var_os(name)?)))
            .collect();
        Self::at(programs, env).checked()
    }

    /// The token `gh` is signed in with, or none when there is no `gh`, it is signed out or
    /// it prints anything but one token.
    fn token(&self, stopping: &dyn Fn() -> bool) -> Option<SecretString> {
        let program = &self.programs.iter().find_map(|path| (self.started)(path))?;
        let mut gh = Command::new(program);
        gh.args(["auth", "token", "--hostname", "github.com"])
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .envs(self.env.iter().map(|(name, value)| (name, value)))
            .stdout(Stdio::piped());
        if let Some(root) = program.parent() {
            gh.current_dir(root);
        }
        let mut child = command::start(&mut gh)?;
        let mut stdout = child.stdout.take()?;
        let reader = std::thread::spawn(move || {
            let mut bytes = Vec::with_capacity(TOKEN_BYTES_MAX + 3);
            let room = (TOKEN_BYTES_MAX + 3) as u64;
            let read = stdout.by_ref().take(room).read_to_end(&mut bytes);
            let _ = std::io::copy(&mut stdout, &mut std::io::sink());
            read.ok().map(|_| bytes)
        });
        let since = Instant::now();
        let status = command::wait(child, NOT_KEPT, || {
            command::overdue(since, CLI_TIME, stopping, NOT_KEPT, NOT_KEPT)
        });
        let mut bytes = reader.join().ok()??;
        while bytes.last().is_some_and(u8::is_ascii_whitespace) {
            bytes.pop();
        }
        let one_token = !bytes.is_empty()
            && bytes.len() <= TOKEN_BYTES_MAX
            && bytes.iter().all(u8::is_ascii_graphic);
        if !status.is_ok_and(|status| status.success()) || !one_token {
            bytes.fill(0);
            return None;
        }
        SecretString::new(bytes).ok()
    }

    /// Keeps the CLI's sign-in as the plugin's token, sendable to GitHub only. Inputs: the
    /// secret store, the calling plugin and whether the host is stopping. Output: whether a
    /// token was kept, or `github_token_not_kept` when the store refused it.
    pub(super) fn keep(
        &self,
        secrets: &Secrets<'_>,
        caller: &'static str,
        stopping: &dyn Fn() -> bool,
    ) -> Result<bool, &'static str> {
        let Some(token) = self.token(stopping) else {
            return Ok(false);
        };
        let hosts = HOSTS.map(str::to_owned);
        let (id, fresh) = secrets
            .keep(caller, "token", &token, &hosts)
            .map_err(|_| NOT_KEPT)?;
        if fresh {
            secrets.release(caller, id);
        }
        Ok(true)
    }
}
