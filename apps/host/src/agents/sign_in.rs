use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::DirBuilderExt;
use std::path::PathBuf;
use std::process::Command;
use std::process::Stdio;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crazyagent_plugin_harnesses::spec::harness as known_harness;
use kernel_processes::exec::{Owner, RunId, Runs};
use sdk::Refusal;
use sdk::generated::agents::{SignIn, SignInState};
use serde_json::{Value, json};

use super::account_home::{self, sign_in_home};
use super::codex::Lines;
use super::{AgentCaps, Held, failed, rejected, write_line};

/// The most sign-ins open at once.
const FLOWS_MAX: usize = 4;

/// How long the owner has to finish a sign-in.
const FLOW_TIME: Duration = Duration::from_secs(15 * 60);

/// How long a renewal, a status read or a sign-out may take.
const COMMAND_TIME: Duration = Duration::from_secs(60);

/// How often output is looked at.
const PUMP_EVERY: Duration = Duration::from_millis(20);

/// The most bytes of the code the owner pastes.
const CODE_BYTES_MAX: usize = 4096;

/// The most bytes of a sign-in address.
const URL_BYTES_MAX: usize = 8192;

/// The most bytes read of one vendor command's output.
const OUTPUT_BYTES_MAX: usize = 64 * 1024;

const CODEX_ORIGIN: &str = "https://auth.openai.com";
const CLAUDE_ADDRESS: &str = "https://claude.com/cai/oauth/authorize?";
const CLAUDE_PREFIX: &str = "If the browser didn't open, visit: ";
const CLAUDE_PROMPT: &str = "Paste code here if prompted > ";

/// The one short turn that makes Claude Code renew its own sign-in, with no tool, hook,
/// setting source or memory.
const CLAUDE_RENEWAL: [&str; 18] = [
    "--print",
    "--output-format",
    "text",
    "--strict-mcp-config",
    "--setting-sources",
    "",
    "--settings",
    "{\"autoMemoryEnabled\":false,\"disableAllHooks\":true}",
    "--no-session-persistence",
    "--tools",
    "",
    "--max-turns",
    "1",
    "--model",
    "haiku",
    "--system-prompt",
    "Reply with OK.",
    "OK",
];

const FAILED: &str = "agents_sign_in_failed";

/// A vendor's own command line, run for one account in its sign-in home.
#[derive(Clone)]
pub(super) struct Cli {
    words: Vec<PathBuf>,
    home: PathBuf,
    codex: bool,
}

impl Cli {
    /// The command of some words: the vendor program with an empty environment but its own
    /// home, the system path and the C locale.
    fn command(&self, words: &[&str]) -> Command {
        let (program, first) = self.words.split_first().expect("a program");
        let mut command = Command::new(program);
        command.args(first).args(words).env_clear();
        command
            .env("HOME", &self.home)
            .env("TMPDIR", &self.home)
            .env("PATH", "/usr/bin:/bin")
            .env("LANG", "C")
            .env("LC_ALL", "C")
            .current_dir(&self.home);
        if self.codex {
            command.env("CODEX_HOME", &self.home);
        } else {
            command
                .env("CLAUDE_CONFIG_DIR", &self.home)
                .env("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1");
        }
        command
    }

    /// Starts the vendor program with some words. It runs outside the agent sandbox, as the
    /// vendor's sign-in listens for its browser and writes its own record.
    fn start(&self, runs: &Runs, owner: Owner, words: &[&str]) -> Result<RunId, &'static str> {
        let mut command = self.command(words);
        let program = self.words.first().expect("a program");
        runs.start(owner, &mut command, program, false)
    }

    fn app_server(&self, runs: &Runs, owner: Owner) -> Result<RunId, &'static str> {
        self.start(
            runs,
            owner,
            &[
                "-c",
                "cli_auth_credentials_store=\"file\"",
                "app-server",
                "--listen",
                "stdio://",
            ],
        )
    }

    /// Runs a command to its end with no input. Output: its exit code and output.
    fn finish(
        &self,
        runs: &Runs,
        owner: Owner,
        words: &[&str],
    ) -> Result<(Option<i32>, Vec<u8>), &'static str> {
        let run = self.start(runs, owner, words)?;
        let _ = runs.write(owner, run, &[]);
        let deadline = Instant::now() + COMMAND_TIME;
        let ended = loop {
            let read = runs.read(owner, run, 0)?;
            if read.ended {
                break Ok((read.exit_code, read.data));
            }
            if Instant::now() >= deadline || read.next as usize > OUTPUT_BYTES_MAX {
                break Err(FAILED);
            }
            std::thread::sleep(PUMP_EVERY);
        };
        let _ = runs.stop(owner, run);
        ended
    }
}

/// What the owner is shown of an open sign-in.
#[derive(Debug, Clone)]
struct View {
    state: SignInState,
    url: String,
    code: String,
    wants_code: bool,
    error: String,
}

impl View {
    fn of(state: SignInState) -> Self {
        Self {
            state,
            url: String::new(),
            code: String::new(),
            wants_code: false,
            error: String::new(),
        }
    }

    fn open(&self) -> bool {
        matches!(self.state, SignInState::Starting | SignInState::Waiting)
    }

    fn reply(&self) -> SignIn {
        let shown = self.open();
        SignIn {
            state: self.state,
            url: if shown {
                self.url.clone()
            } else {
                String::new()
            },
            code: if shown {
                self.code.clone()
            } else {
                String::new()
            },
            wants_code: shown && self.wants_code,
            error: self.error.clone(),
        }
    }
}

type Shared = Arc<Mutex<View>>;

fn locked(view: &Shared) -> MutexGuard<'_, View> {
    view.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One open sign-in: the vendor program's run and what it has shown. Dropping it ends the
/// run.
struct Flow {
    view: Shared,
    runs: Arc<Runs>,
    owner: Owner,
    run: RunId,
    codex: bool,
    _alive: mpsc::Sender<()>,
}

impl Drop for Flow {
    fn drop(&mut self) {
        *locked(&self.view) = View::of(SignInState::SignedOut);
        let _ = self.runs.stop(self.owner, self.run);
    }
}

/// Opens an address in the owner's browser. It is only ever given an address this host has
/// checked against the maker's own sign-in origin, never one a caller named.
pub(crate) type Browser = Arc<dyn Fn(&str) + Send + Sync>;

/// The system's own opener, with no shell. A failure is not reported, as the page draws the
/// address as well.
#[cfg(not(test))]
pub(crate) fn system_browser() -> Browser {
    opening(if cfg!(target_os = "macos") {
        "/usr/bin/open"
    } else {
        "/usr/bin/xdg-open"
    })
}

/// A browser that gives an address to `program` as its only argument, with no shell and no
/// terminal, and reaps it on a thread of its own.
pub(super) fn opening(program: &'static str) -> Browser {
    Arc::new(move |url| {
        let mut opener = Command::new(program);
        opener
            .arg(url)
            .stderr(Stdio::null())
            .stdout(Stdio::null())
            .stdin(Stdio::null());
        let Ok(mut opened) = opener.spawn() else {
            return;
        };
        let reaper = std::thread::Builder::new().name("sign-in-browser".into());
        let _ = reaper.spawn(move || opened.wait());
    })
}

/// No test opens a real browser.
#[cfg(test)]
pub(crate) fn system_browser() -> Browser {
    Arc::new(|_| {})
}

/// The open sign-ins, by harness and account, and how long the owner has to finish one.
pub(super) struct SignIns {
    flows: HashMap<(&'static str, u64), Flow>,
    pub(super) time: Duration,
    pub(super) browser: Browser,
}

impl Default for SignIns {
    fn default() -> Self {
        Self {
            flows: HashMap::new(),
            time: FLOW_TIME,
            browser: system_browser(),
        }
    }
}

/// Records a finished sign-in before the owner is shown it.
type Done = Box<dyn FnOnce() + Send>;

/// What a sign-in's thread follows it with: what the owner is shown, the channel that closes
/// when the sign-in ends, how long it has and what records its success.
struct Watch {
    view: Shared,
    ended: mpsc::Receiver<()>,
    time: Duration,
    done: Done,
}

impl SignIns {
    /// How many sign-ins are still waiting on the vendor or the owner.
    pub(super) fn open(&self) -> usize {
        self.flows
            .values()
            .filter(|flow| locked(&flow.view).open())
            .count()
    }
}

/// Starts the vendor's sign-in and the thread that follows it.
fn flow(
    runs: Arc<Runs>,
    owner: Owner,
    cli: Cli,
    device_code: bool,
    time: Duration,
    done: Done,
    browser: Browser,
) -> Result<Flow, &'static str> {
    let codex = cli.codex;
    let run = if codex {
        cli.app_server(&runs, owner)?
    } else {
        cli.start(&runs, owner, &["auth", "login"])?
    };
    let view: Shared = Arc::new(Mutex::new(View::of(SignInState::Starting)));
    let (alive, ended) = mpsc::channel::<()>();
    let watch = Watch {
        view: Arc::clone(&view),
        ended,
        time,
        done,
    };
    let flow = Flow {
        view: Arc::clone(&view),
        runs: Arc::clone(&runs),
        owner,
        run,
        codex,
        _alive: alive,
    };
    if codex {
        let request = json!({
            "id": 2,
            "method": "account/login/start",
            "params": { "type": if device_code { "chatgptDeviceCode" } else { "chatgpt" } },
        });
        initialize(&runs, owner, run)?;
        std::thread::Builder::new()
            .name("codex-sign-in".into())
            .spawn(move || codex_sign_in(&runs, owner, run, &request, watch, &browser))
    } else {
        std::thread::Builder::new()
            .name("claude-sign-in".into())
            .spawn(move || claude_sign_in(&runs, owner, run, &cli, watch))
    }
    .map_err(|_| FAILED)?;
    Ok(flow)
}

fn initialize(runs: &Runs, owner: Owner, run: RunId) -> Result<(), &'static str> {
    write_line(
        runs,
        owner,
        run,
        &json!({
            "id": 1,
            "method": "initialize",
            "params": {
                "clientInfo": { "name": "crazyagent", "version": env!("CARGO_PKG_VERSION") },
                "capabilities": { "experimentalApi": false, "requestAttestation": false },
            },
        }),
    )
}

/// Reads an app server's frames until `each` answers true, the output ends, `ended` closes
/// or the deadline passes. The request is sent once the server has initialized. Output:
/// whether `each` answered true.
fn converse(
    runs: &Runs,
    owner: Owner,
    run: RunId,
    request: &Value,
    ended: &mpsc::Receiver<()>,
    deadline: Instant,
    mut each: impl FnMut(&Value) -> bool,
) -> bool {
    let mut lines = Lines::default();
    let mut from = 0;
    while ended.recv_timeout(PUMP_EVERY) == Err(RecvTimeoutError::Timeout) {
        let Ok(read) = runs.read(owner, run, from) else {
            return false;
        };
        from = read.next;
        for line in lines.push(&read.data, read.dropped > 0) {
            let Ok(frame @ Value::Object(_)) = serde_json::from_slice(&line) else {
                continue;
            };
            if frame["id"] == 1 {
                let sent = write_line(runs, owner, run, &json!({ "method": "initialized" }))
                    .and_then(|()| write_line(runs, owner, run, request));
                if sent.is_err() {
                    return false;
                }
            } else if each(&frame) {
                return true;
            }
        }
        if (read.ended && read.data.is_empty()) || Instant::now() >= deadline {
            return false;
        }
    }
    false
}

/// Takes the address and code of a Codex sign-in, refusing an address off OpenAI's own
/// sign-in origin. Input: the reply. Output: the view that waits for the owner.
fn codex_challenge(result: &Value) -> Option<View> {
    let device = result["type"] == "chatgptDeviceCode";
    let url = result[if device { "verificationUrl" } else { "authUrl" }].as_str()?;
    let rest = url.strip_prefix(CODEX_ORIGIN)?;
    if !(rest.starts_with(['/', '?', '#']) || rest.is_empty()) || !plain_url(url) {
        return None;
    }
    let mut view = View::of(SignInState::Waiting);
    view.url = url.to_owned();
    if device {
        let code = result["userCode"].as_str()?;
        let plain = (1..=64).contains(&code.len())
            && code.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
        view.code = plain.then(|| code.to_owned())?;
    }
    Some(view)
}

fn plain_url(url: &str) -> bool {
    url.len() <= URL_BYTES_MAX && url.bytes().all(|byte| byte.is_ascii_graphic())
}

/// Follows a Codex sign-in. Its app server opens no browser, so the host opens the checked
/// address once, when the sign-in starts to wait on the owner. Claude Code opens its own.
fn codex_sign_in(
    runs: &Runs,
    owner: Owner,
    run: RunId,
    request: &Value,
    watch: Watch,
    browser: &Browser,
) {
    let Watch {
        view,
        ended,
        time,
        done,
    } = watch;
    let deadline = Instant::now() + time;
    let mut signed_in = false;
    converse(runs, owner, run, request, &ended, deadline, |frame| {
        if frame["id"] == 2 {
            let Some(shown) = codex_challenge(&frame["result"]) else {
                return true;
            };
            let url = shown.url.clone();
            let started = {
                let mut view = locked(&view);
                let starting = view.state == SignInState::Starting;
                if view.open() {
                    *view = shown;
                }
                starting
            };
            if started {
                browser(&url);
            }
            return false;
        }
        if frame["method"] == "account/login/completed" {
            signed_in = frame["params"]["success"] == true;
            return true;
        }
        false
    });
    settle(&view, signed_in, done);
    let _ = runs.stop(owner, run);
}

fn settle(view: &Shared, signed_in: bool, done: Done) {
    let mut view = locked(view);
    if !view.open() {
        return;
    }
    if signed_in {
        done();
    }
    *view = View::of(if signed_in {
        SignInState::SignedIn
    } else {
        SignInState::Failed
    });
    if !signed_in {
        view.error = FAILED.to_owned();
    }
}

/// The output of a terminal program as plain text: escape sequences left out.
fn plain(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let mut plain = String::with_capacity(text.len());
    let mut characters = text.chars();
    while let Some(character) = characters.next() {
        if character != '\u{1b}' {
            plain.push(character);
            continue;
        }
        match characters.next() {
            Some('[') => {
                characters.find(|c| ('@'..='~').contains(c));
            }
            Some(']') => {
                characters.find(|c| matches!(c, '\u{7}' | '\\'));
            }
            _ => {}
        }
    }
    plain
}

/// Takes the address Claude Code prints for its sign-in, refusing any address off Claude's
/// own sign-in page. Input: the output so far. Output: the view that waits for the owner.
fn claude_challenge(output: &[u8]) -> Option<View> {
    let text = plain(output);
    let (_, tail) = text.split_once(CLAUDE_PREFIX)?;
    let end = tail.find(['\r', '\n'])?;
    let url = &tail[..end];
    if !url.starts_with(CLAUDE_ADDRESS) || !plain_url(url) {
        return None;
    }
    let mut view = View::of(SignInState::Waiting);
    view.url = url.to_owned();
    view.wants_code = tail[end..].contains(CLAUDE_PROMPT);
    Some(view)
}

fn claude_sign_in(runs: &Runs, owner: Owner, run: RunId, cli: &Cli, watch: Watch) {
    let Watch {
        view,
        ended,
        time,
        done,
    } = watch;
    let deadline = Instant::now() + time;
    let mut exit = None;
    while ended.recv_timeout(PUMP_EVERY) == Err(RecvTimeoutError::Timeout) {
        let Ok(read) = runs.read(owner, run, 0) else {
            return;
        };
        if let Some(shown) = claude_challenge(&read.data) {
            let mut view = locked(&view);
            if view.open() {
                *view = shown;
            }
        }
        if read.ended {
            exit = read.exit_code;
            break;
        }
        if Instant::now() >= deadline || read.next as usize > OUTPUT_BYTES_MAX {
            break;
        }
    }
    let _ = runs.stop(owner, run);
    let signed_in = exit == Some(0) && claude_signed_in(runs, owner, cli);
    settle(&view, signed_in, done);
}

/// What Claude Code's status command reports of its own home, if it answers.
fn claude_status(runs: &Runs, owner: Owner, cli: &Cli) -> Option<Value> {
    let (_, output) = cli.finish(runs, owner, &["auth", "status"]).ok()?;
    let text = plain(&output);
    let (from, to) = (text.find('{')?, text.rfind('}')?);
    serde_json::from_str(text.get(from..=to)?).ok()
}

/// Whether Claude Code reports a claude.ai subscription sign-in of this very home.
fn claude_signed_in(runs: &Runs, owner: Owner, cli: &Cli) -> bool {
    let Some(status) = claude_status(runs, owner, cli) else {
        return false;
    };
    status["loggedIn"] == true
        && status["authMethod"] == "claude.ai"
        && status["apiProvider"] == "firstParty"
        && status["configDirectory"].as_str() == cli.home.to_str()
}

/// Removes the record of a sign-in the vendor no longer holds. Input: the command line.
/// Output: the refusal that says it is gone.
fn gone(cli: &Cli) -> &'static str {
    match account_home::forget(&cli.home, cli.codex) {
        Ok(()) => account_home::MISSING,
        Err(code) => code,
    }
}

/// Has the vendor program renew the sign-in in its own home. Inputs: the run table, an
/// owner for its run and the command line. Output: done, or the refusal: the sign-in is
/// missing only when the vendor says it holds none, else it is expired.
pub(super) fn renew(runs: &Runs, owner: Owner, cli: &Cli) -> Result<(), &'static str> {
    if !cli.codex {
        let (code, _) = cli.finish(runs, owner, &CLAUDE_RENEWAL)?;
        if code == Some(0) {
            return Ok(());
        }
        let out = claude_status(runs, owner, cli).is_some_and(|status| status["loggedIn"] == false);
        return Err(if out {
            gone(cli)
        } else {
            account_home::EXPIRED
        });
    }
    let run = cli.app_server(runs, owner)?;
    let request = json!({ "id": 2, "method": "account/read", "params": { "refreshToken": true } });
    let (_alive, ended) = mpsc::channel();
    let mut renewed = false;
    let mut signed_out = false;
    let sent = initialize(runs, owner, run);
    if sent.is_ok() {
        let deadline = Instant::now() + COMMAND_TIME;
        converse(runs, owner, run, &request, &ended, deadline, |frame| {
            if frame["id"] != 2 {
                return false;
            }
            let result = &frame["result"];
            signed_out = result.get("account").is_some_and(Value::is_null)
                && result["requiresOpenaiAuth"] == true;
            renewed = result.is_object() && !signed_out;
            true
        });
    }
    let _ = runs.stop(owner, run);
    if signed_out {
        return Err(gone(cli));
    }
    renewed.then_some(()).ok_or(account_home::EXPIRED)
}

impl AgentCaps {
    /// The vendor command line of an account, its sign-in home made private. Inputs: the
    /// harness id a caller named and the account. Output: the harness and the command line.
    pub(super) fn cli(&self, harness: &str, account: u64) -> Result<(&'static str, Cli), Refusal> {
        let spec = known_harness(harness).map_err(rejected)?;
        let name = spec.programs.first().expect("a harness names a program");
        let (program, first) = self.exec.found(name).map_err(failed)?;
        let program = fs::canonicalize(program).map_err(|_| failed("agents_program_unreadable"))?;
        let home = sign_in_home(self.layout.state_root(), spec.id, account);
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&home)
            .map_err(|_| failed(FAILED))?;
        let home = fs::canonicalize(home).map_err(|_| failed(FAILED))?;
        let words = std::iter::once(program)
            .chain(first.into_iter().map(PathBuf::from))
            .collect();
        let cli = Cli {
            words,
            home,
            codex: spec.id == "codex",
        };
        Ok((spec.id, cli))
    }

    /// Refuses an account that does not sign in with the harness's maker.
    fn subscribed(&self, harness: &str, account: u64) -> Result<(), Refusal> {
        let spec = known_harness(harness).map_err(rejected)?;
        self.accounts
            .subscription(spec.id, account)
            .map_err(rejected)
    }

    fn next_owner(held: &mut Held) -> Owner {
        held.owners += 1;
        Owner(held.owners)
    }

    /// Starts an account's sign-in, ending any open one of the same account.
    pub(super) fn sign_in_started(
        &self,
        harness: &str,
        account: u64,
        device_code: bool,
    ) -> Result<SignIn, Refusal> {
        self.subscribed(harness, account)?;
        let (id, cli) = self.cli(harness, account)?;
        let mut held = self.held();
        if held.closing {
            return Err(failed("agents_host_stopping"));
        }
        held.sign_ins.flows.remove(&(id, account));
        if held.sign_ins.open() >= FLOWS_MAX {
            return Err(failed("agents_sign_ins_full"));
        }
        #[cfg(target_os = "macos")]
        if !cli.codex {
            kernel_security::keychain::prepare_profile_keychain(&cli.home, true)
                .map_err(|_| failed("agents_sign_in_keychain"))?;
        }
        let owner = Self::next_owner(&mut held);
        let accounts = Arc::clone(&self.accounts);
        let done: Done = Box::new(move || accounts.record_sign_in(account, true));
        let runs = Arc::clone(&self.runs);
        let time = held.sign_ins.time;
        let browser = Arc::clone(&held.sign_ins.browser);
        let started = flow(runs, owner, cli, device_code, time, done, browser).map_err(failed)?;
        let reply = locked(&started.view).reply();
        held.sign_ins.flows.insert((id, account), started);
        Ok(reply)
    }

    /// Where an account's sign-in stands: the open one, else whether its home holds one.
    pub(super) fn sign_in_read(&self, harness: &str, account: u64) -> Result<SignIn, Refusal> {
        let id = known_harness(harness).map_err(rejected)?.id;
        if let Some(flow) = self.held().sign_ins.flows.get(&(id, account)) {
            let view = locked(&flow.view);
            if view.state != SignInState::SignedIn {
                return Ok(view.reply());
            }
        }
        let home = sign_in_home(self.layout.state_root(), id, account);
        let state = if account_home::present(&home, id == "codex") {
            SignInState::SignedIn
        } else {
            SignInState::SignedOut
        };
        Ok(View::of(state).reply())
    }

    /// Gives an open Claude sign-in the code the owner copied from the browser.
    pub(super) fn sign_in_coded(
        &self,
        harness: &str,
        account: u64,
        code: &str,
    ) -> Result<(), Refusal> {
        let code = code.trim();
        if code.is_empty()
            || code.len() > CODE_BYTES_MAX
            || !code.bytes().all(|byte| byte.is_ascii_graphic())
        {
            return Err(rejected("agents_sign_in_code_invalid"));
        }
        let id = known_harness(harness).map_err(rejected)?.id;
        let held = self.held();
        let flow = held
            .sign_ins
            .flows
            .get(&(id, account))
            .filter(|flow| !flow.codex && locked(&flow.view).wants_code)
            .ok_or_else(|| rejected("agents_sign_in_not_waiting"))?;
        let line = format!("{code}\n");
        self.runs
            .write(flow.owner, flow.run, line.as_bytes())
            .map_err(failed)
    }

    /// Ends an open sign-in, if any.
    pub(super) fn sign_in_cancelled(&self, harness: &str, account: u64) -> Result<(), Refusal> {
        let id = known_harness(harness).map_err(rejected)?.id;
        self.held().sign_ins.flows.remove(&(id, account));
        Ok(())
    }

    /// Signs an account out through its vendor program and removes its record.
    pub(super) fn signed_out(&self, harness: &str, account: u64) -> Result<(), Refusal> {
        self.subscribed(harness, account)?;
        let (id, cli) = self.cli(harness, account)?;
        let owner = {
            let mut held = self.held();
            held.sign_ins.flows.remove(&(id, account));
            Self::next_owner(&mut held)
        };
        #[cfg(target_os = "macos")]
        if !cli.codex && cli.home.join("Library/Keychains").is_dir() {
            let _ = kernel_security::keychain::open_profile_keychain(&cli.home);
        }
        let words: &[&str] = if cli.codex {
            &["logout"]
        } else {
            &["auth", "logout"]
        };
        let ran = cli.finish(&self.runs, owner, words);
        account_home::forget(&cli.home, cli.codex).map_err(failed)?;
        self.accounts.record_sign_in(account, false);
        match ran {
            Ok((Some(0), _)) => Ok(()),
            _ => Err(failed("agents_sign_out_unconfirmed")),
        }
    }
}
