//! The GitHub sign-in by device code, the account it belongs to and signing out.

use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use sdk::Refusal;
use sdk::generated::github::{self, Ended, GithubChanged, SignInMethod, SignInState, Status, Work};
use sdk::json::{self, Json};
use sdk::net::{self, Capture, Field, Method, SecretField};
use sdk::secrets::Secret;

/// The public id of the GitHub OAuth app the sign-in is made for.
const CLIENT_ID: &str = "Ov23liHICPRkMyS5sNMV";
const SCOPES: &str = "repo read:user read:org workflow";
const DEVICE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";
const DEVICE_URL: &str = "https://github.com/login/device/code";
const TOKEN_URL: &str = "https://github.com/login/oauth/access_token";
const USER_URL: &str = "https://api.github.com/user";
/// The one address a code is typed at; a reply that names another is refused, so nothing
/// GitHub echoes reaches a row or a page.
const VERIFY_URL: &str = "https://github.com/login/device";
pub(crate) const TOKEN: &str = "token";
const NOT_DELETED: &str = "github_token_not_deleted";
const DEVICE: &str = "device";
const SIGN_IN_KEY: &str = "signin";
const ACCOUNT_KEY: &str = "account";
/// Present from the moment a paste is accepted until its write to the secret store settles.
const PASTE_KEY: &str = "paste";
const BUSY: &str = "github_sign_in_busy";
const INTERVAL_DEFAULT_S: u64 = 5;
const INTERVAL_MAX_S: u64 = 1800;
const EXPIRY_MAX_S: u64 = 1800;
/// The requests in a row that may fail to reach GitHub before the sign-in stops.
const FAILURES_MAX: u64 = 5;
const USER_CODE_BYTES_MAX: usize = 16;
const LOGIN_BYTES_MAX: usize = 39;
const SCOPES_MAX: usize = 32;
const SCOPE_BYTES_MAX: usize = 32;

/// The answers that end a sign-in at once; every other code is retried.
const TERMINAL: [&str; 7] = [
    "github_sign_in_expired",
    "github_sign_in_denied",
    "github_device_flow_refused",
    "github_client_id_refused",
    "github_reply_invalid",
    "github_sign_in_lost",
    "github_token_refused",
];

/// The kernel calls a sign-in makes, each as the `github` plugin.
pub(crate) trait Kernel {
    fn get(&self, key: &str) -> Result<Option<Vec<u8>>, Refusal>;
    fn put(&mut self, key: &str, value: Vec<u8>) -> Result<(), Refusal>;
    fn remove(&mut self, key: &str) -> Result<(), Refusal>;
    fn put_from_owner(&mut self, name: &str) -> Result<Secret, Refusal>;
    fn find(&mut self, name: &str) -> Result<Option<Secret>, Refusal>;
    fn forget(&mut self, secret: Secret) -> Result<(), Refusal>;
    fn request(&mut self, request: net::Request) -> Result<net::Reply, Refusal>;
    /// Tells open pages that what [`status`] shows has changed.
    fn changed(&mut self) -> Result<(), Refusal>;
}

/// The kernel behind the host the gateway bound to this plugin.
pub(crate) struct Live<'a>(pub &'a dyn sdk::Host);

impl Kernel for Live<'_> {
    fn get(&self, key: &str) -> Result<Option<Vec<u8>>, Refusal> {
        self.0.storage_get(key.into())
    }

    fn put(&mut self, key: &str, value: Vec<u8>) -> Result<(), Refusal> {
        self.0.storage_put(key.into(), value)
    }

    fn remove(&mut self, key: &str) -> Result<(), Refusal> {
        self.0.storage_remove(key.into()).map(|_| ())
    }

    fn put_from_owner(&mut self, name: &str) -> Result<Secret, Refusal> {
        self.0.secrets_put_from_owner(name.into())
    }

    fn find(&mut self, name: &str) -> Result<Option<Secret>, Refusal> {
        self.0.secrets_find(name.into())
    }

    fn forget(&mut self, secret: Secret) -> Result<(), Refusal> {
        self.0.secrets_forget(secret)
    }

    fn request(&mut self, request: net::Request) -> Result<net::Reply, Refusal> {
        self.0.net_request(request)
    }

    fn changed(&mut self) -> Result<(), Refusal> {
        github::emit_github_changed(self.0, &GithubChanged { changed: true })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Idle,
    Start,
    Wait,
    Check,
    /// Signed out with the secrets still to be deleted.
    Forget,
}

impl Phase {
    const ALL: [(Phase, &'static str); 5] = [
        (Phase::Idle, "idle"),
        (Phase::Start, "start"),
        (Phase::Wait, "wait"),
        (Phase::Check, "check"),
        (Phase::Forget, "forget"),
    ];
}

/// One job of the sign-in: its word in the job id and the phase it runs in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Job {
    Start,
    Poll,
    Read,
    Expire,
    Forget,
}

impl Job {
    const ALL: [(Job, &'static str, Phase); 5] = [
        (Job::Start, "start", Phase::Start),
        (Job::Poll, "poll", Phase::Wait),
        (Job::Read, "read", Phase::Check),
        (Job::Expire, "expire", Phase::Wait),
        (Job::Forget, "forget", Phase::Forget),
    ];

    fn id(self, attempt: u64) -> String {
        let (_, word, _) = Self::ALL[self as usize];
        format!("{word}.{attempt}")
    }

    fn parse(id: &str) -> Option<(Job, u64, Phase)> {
        let (word, attempt) = id.split_once('.')?;
        let (job, _, phase) = Self::ALL.into_iter().find(|(_, known, _)| *known == word)?;
        Some((job, attempt.parse().ok()?, phase))
    }
}

/// The stored state of the latest sign-in. It never holds the device code or the token.
#[derive(Debug, Clone)]
struct SignIn {
    attempt: u64,
    phase: Phase,
    asked_ms: u64,
    next_ms: u64,
    interval_s: u64,
    expires_ms: u64,
    failures: u64,
    user_code: String,
    url: String,
    problem: String,
    /// Whether the token being checked was pasted by the owner.
    pasted: bool,
}

/// The account signed in: its login and id, how it signed in and what its token may do. No
/// scope is known for a token GitHub names none for.
#[derive(Debug, Clone)]
pub(crate) struct Account {
    pub(crate) login: String,
    pub(crate) user_id: u64,
    pub(crate) scopes: Vec<String>,
    method: SignInMethod,
}

impl Account {
    /// Whether the token is known to lack a scope. Input: the scopes that would do.
    pub(crate) fn lacks(&self, covering: &[&str]) -> bool {
        let held = |scope: &String| covering.contains(&scope.as_str());
        !self.scopes.is_empty() && !self.scopes.iter().any(held)
    }
}

pub(crate) fn text_of(value: &Json, name: &str) -> String {
    value
        .field(name)
        .and_then(Json::as_text)
        .unwrap_or_default()
        .into()
}

pub(crate) fn number_of(value: &Json, name: &str) -> u64 {
    value
        .field(name)
        .and_then(Json::as_unsigned)
        .unwrap_or_default()
}

pub(crate) fn number(value: u64) -> Json {
    Json::number(i64::try_from(value).unwrap_or(i64::MAX))
}

pub(crate) fn stored(kernel: &dyn Kernel, key: &str) -> Result<Option<Json>, Refusal> {
    kernel.get(key)?.map(|bytes| json::read(&bytes)).transpose()
}

impl SignIn {
    fn load(kernel: &dyn Kernel) -> Result<SignIn, Refusal> {
        let Some(value) = stored(kernel, SIGN_IN_KEY)? else {
            return Ok(SignIn::new(0, Phase::Idle));
        };
        let phase = text_of(&value, "phase");
        Ok(SignIn {
            attempt: number_of(&value, "attempt"),
            phase: Phase::ALL
                .into_iter()
                .find(|(_, word)| *word == phase)
                .map_or(Phase::Idle, |(phase, _)| phase),
            asked_ms: number_of(&value, "asked_ms"),
            next_ms: number_of(&value, "next_ms"),
            interval_s: number_of(&value, "interval_s"),
            expires_ms: number_of(&value, "expires_ms"),
            failures: number_of(&value, "failures"),
            user_code: text_of(&value, "user_code"),
            url: text_of(&value, "url"),
            problem: text_of(&value, "problem"),
            pasted: text_of(&value, "method") == "token",
        })
    }

    fn save(&self, kernel: &mut dyn Kernel) -> Result<(), Refusal> {
        let (_, phase) = Phase::ALL[self.phase as usize];
        let value = Json::object([
            ("attempt", number(self.attempt)),
            ("phase", Json::text(phase)),
            ("asked_ms", number(self.asked_ms)),
            ("next_ms", number(self.next_ms)),
            ("interval_s", number(self.interval_s)),
            ("expires_ms", number(self.expires_ms)),
            ("failures", number(self.failures)),
            ("user_code", Json::text(&self.user_code)),
            ("url", Json::text(&self.url)),
            ("problem", Json::text(&self.problem)),
            ("method", Json::text(method_word(self.pasted))),
        ]);
        kernel.put(SIGN_IN_KEY, value.write())
    }

    /// An attempt in `phase` with nothing learned yet.
    fn new(attempt: u64, phase: Phase) -> SignIn {
        SignIn {
            attempt,
            phase,
            asked_ms: 0,
            next_ms: 0,
            interval_s: 0,
            expires_ms: 0,
            failures: 0,
            user_code: String::new(),
            url: String::new(),
            problem: String::new(),
            pasted: false,
        }
    }

    /// The same attempt ending, with its secrets still to delete.
    fn ending(&self, problem: &str) -> SignIn {
        SignIn {
            problem: problem.into(),
            ..SignIn::new(self.attempt, Phase::Forget)
        }
    }

    /// The same attempt, over: idle, with the problem that ended it.
    fn over(&self, problem: &str) -> SignIn {
        SignIn {
            problem: problem.into(),
            ..SignIn::new(self.attempt, Phase::Idle)
        }
    }

    /// The time between two requests.
    fn interval_ms(&self) -> u64 {
        let interval_s = match self.interval_s {
            0 => INTERVAL_DEFAULT_S,
            given => given,
        };
        interval_s.saturating_mul(1000)
    }

    /// The earliest time of the next request: one interval after `from_ms`, and never
    /// sooner than already set.
    fn wait_from(&mut self, from_ms: u64) {
        let due = from_ms.saturating_add(self.interval_ms());
        self.next_ms = self.next_ms.max(due);
    }
}

fn method_word(pasted: bool) -> &'static str {
    match pasted {
        true => "token",
        false => "device",
    }
}

pub(crate) fn account(kernel: &dyn Kernel) -> Result<Option<Account>, Refusal> {
    Ok(stored(kernel, ACCOUNT_KEY)?.map(|value| Account {
        login: text_of(&value, "login"),
        user_id: number_of(&value, "user_id"),
        scopes: value
            .field("scopes")
            .and_then(Json::items)
            .into_iter()
            .flatten()
            .filter_map(|scope| scope.as_text().map(String::from))
            .collect(),
        method: match text_of(&value, "method") == "token" {
            true => SignInMethod::Token,
            false => SignInMethod::Device,
        },
    }))
}

fn forget(kernel: &mut dyn Kernel, name: &str) -> Result<(), Refusal> {
    match kernel.find(name)? {
        Some(secret) => kernel.forget(secret),
        None => Ok(()),
    }
}

fn forget_secrets(kernel: &mut dyn Kernel) -> Result<(), Refusal> {
    forget(kernel, TOKEN)?;
    forget(kernel, DEVICE)
}

/// Tells what the sign-in shows. Inputs: the kernel and whether this system may sign in.
/// Output: the state, never a secret.
pub(crate) fn status(kernel: &dyn Kernel, available: bool) -> Result<Status, Refusal> {
    let mut status = Status {
        state: SignInState::SignedOut,
        login: None,
        method: None,
        user_code: None,
        url: None,
        expires_ms: None,
        problem: None,
    };
    if let Some(account) = account(kernel)? {
        status.state = SignInState::SignedIn;
        status.login = Some(account.login);
        status.method = Some(account.method);
        return Ok(status);
    }
    if !available {
        status.problem = Some("github_sign_in_unavailable".into());
        return Ok(status);
    }
    let sign_in = SignIn::load(kernel)?;
    status.problem = (!sign_in.problem.is_empty()).then_some(sign_in.problem);
    let finishing = match sign_in.phase {
        Phase::Forget => status.problem.is_none() || pasting(kernel)?,
        Phase::Idle => pasting(kernel)?,
        _ => false,
    };
    if finishing {
        status.problem = Some(BUSY.into());
    }
    status.state = match sign_in.phase {
        Phase::Idle | Phase::Forget => SignInState::SignedOut,
        Phase::Start => SignInState::Starting,
        Phase::Check => SignInState::Checking,
        Phase::Wait => {
            status.user_code = Some(sign_in.user_code);
            status.url = Some(sign_in.url);
            status.expires_ms = Some(sign_in.expires_ms);
            SignInState::Waiting
        }
    };
    Ok(status)
}

/// Queues a sign-in by device code. Inputs: the kernel and whether this system may sign
/// in. Output: nothing; a sign-in already under way is left as it is.
/// The secret store is not reached.
///
/// # Errors
///
/// `github_sign_in_unavailable` where sign-in is off, `github_already_signed_in` with an
/// account, `github_sign_in_busy` while a paste is being stored, or the kernel's refusal.
pub(crate) fn sign_in(kernel: &mut dyn Kernel, available: bool) -> Result<(), Refusal> {
    startable(kernel, available)?;
    if pasting(kernel)? {
        return Err(busy());
    }
    let last = SignIn::load(kernel)?;
    if !matches!(last.phase, Phase::Idle | Phase::Forget) {
        return Ok(());
    }
    SignIn::new(last.attempt.saturating_add(1), Phase::Start).save(kernel)?;
    kernel.changed()
}

/// Stops the sign-in under way and queues the deletion of what it saved. Input: the
/// kernel. Output: nothing; with none under way, nothing changes.
pub(crate) fn cancel(kernel: &mut dyn Kernel) -> Result<(), Refusal> {
    let sign_in = SignIn::load(kernel)?;
    if matches!(sign_in.phase, Phase::Idle | Phase::Forget) {
        return Ok(());
    }
    sign_in.ending("").save(kernel)?;
    kernel.changed()
}

/// Forgets the account and queues the deletion of the token and the device code. Input: the
/// kernel. Output: nothing.
pub(crate) fn sign_out(kernel: &mut dyn Kernel) -> Result<(), Refusal> {
    kernel.remove(ACCOUNT_KEY)?;
    SignIn::load(kernel)?.ending("").save(kernel)?;
    kernel.changed()
}

/// Keeps the token the owner pasted and queues the check of whose it is. Inputs: the kernel
/// and whether this system may sign in. Output: nothing.
///
/// # Errors
///
/// `github_sign_in_unavailable` where sign-in is off, `github_already_signed_in` with an
/// account, `github_sign_in_busy` until a sign-in, a deletion or an earlier paste under way
/// has ended, or the kernel's refusal.
pub(crate) fn save_token(kernel: &mut dyn Kernel, available: bool) -> Result<(), Refusal> {
    startable(kernel, available)?;
    let last = SignIn::load(kernel)?;
    if last.phase != Phase::Idle || pasting(kernel)? {
        return Err(busy());
    }
    kernel.put_from_owner(TOKEN)?;
    kernel.put(PASTE_KEY, number(last.attempt).write())?;
    SignIn {
        pasted: true,
        ..SignIn::new(last.attempt.saturating_add(1), Phase::Check)
    }
    .save(kernel)?;
    kernel.changed()
}

fn pasting(kernel: &dyn Kernel) -> Result<bool, Refusal> {
    Ok(kernel.get(PASTE_KEY)?.is_some())
}

fn busy() -> Refusal {
    Refusal::Rejected { code: BUSY.into() }
}

/// Ends the wait for a paste's write and queues the deletion of what no sign-in and no
/// account wants. Inputs: the kernel and whether the write kept the token. Output: nothing.
fn settle_paste(kernel: &mut dyn Kernel, stored_it: bool) -> Result<(), Refusal> {
    let waited = pasting(kernel)?;
    if waited {
        kernel.remove(PASTE_KEY)?;
    }
    let sign_in = SignIn::load(kernel)?;
    let unwanted = match sign_in.phase {
        Phase::Idle => kernel.get(SIGN_IN_KEY)?.is_some() && account(kernel)?.is_none(),
        Phase::Check => !stored_it,
        _ => false,
    };
    if unwanted {
        sign_in.ending(&sign_in.problem).save(kernel)?;
    }
    match waited || unwanted {
        true => kernel.changed(),
        false => Ok(()),
    }
}

fn startable(kernel: &dyn Kernel, available: bool) -> Result<(), Refusal> {
    if !available {
        return Err(Refusal::Failed {
            code: "github_sign_in_unavailable".into(),
        });
    }
    match account(kernel)? {
        Some(_) => Err(Refusal::Rejected {
            code: "github_already_signed_in".into(),
        }),
        None => Ok(()),
    }
}

/// Starts the job that is due. Inputs: the kernel, whether this system may sign in and the
/// clock in milliseconds. Output: the job, none while nothing is due.
pub(crate) fn take(
    kernel: &mut dyn Kernel,
    available: bool,
    now_ms: u64,
) -> Result<Option<Work>, Refusal> {
    let mut sign_in = SignIn::load(kernel)?;
    if pasting(kernel)? || (!available && sign_in.phase != Phase::Forget) {
        return Ok(None);
    }
    let latest_ms = now_ms.saturating_add(sign_in.interval_ms());
    if sign_in.next_ms > latest_ms {
        sign_in.next_ms = latest_ms;
        sign_in.save(kernel)?;
        return Ok(None);
    }
    let due = now_ms >= sign_in.next_ms;
    let job = match sign_in.phase {
        Phase::Forget if due => Job::Forget,
        Phase::Wait if now_ms >= sign_in.expires_ms => Job::Expire,
        Phase::Start if due => Job::Start,
        Phase::Wait if due => Job::Poll,
        Phase::Check if due => Job::Read,
        _ => return Ok(None),
    };
    sign_in.asked_ms = now_ms;
    sign_in.next_ms = 0;
    sign_in.wait_from(now_ms);
    sign_in.save(kernel)?;
    Ok(Some(Work {
        job: job.id(sign_in.attempt),
        project: None,
    }))
}

/// What one job learned: a fixed code when it did not do its work, and the fields
/// [`finish`] stores. Neither ever holds a secret.
struct Learned {
    code: Option<String>,
    output: Option<Json>,
}

impl Learned {
    fn done(output: Json) -> Learned {
        Learned {
            code: None,
            output: Some(output),
        }
    }

    fn not(code: &str) -> Learned {
        Learned {
            code: Some(code.into()),
            output: None,
        }
    }
}

impl From<Refusal> for Learned {
    fn from(refusal: Refusal) -> Learned {
        match refusal {
            Refusal::Failed { code } | Refusal::Rejected { code } => Learned::not(&code),
            _ => Learned::not("github_not_granted"),
        }
    }
}

pub(crate) fn field(name: &str, value: &str) -> Field {
    Field {
        name: name.into(),
        value: value.into(),
    }
}

pub(crate) fn request(method: Method, url: &str, accept: &str) -> net::Request {
    net::Request {
        method,
        url: url.into(),
        headers: vec![field("Accept", accept), field("User-Agent", "CrazyAgent")],
        bearer: None,
        form: Vec::new(),
        secret_form: Vec::new(),
        secret_headers: Vec::new(),
        json: None,
        reply_headers: Vec::new(),
        capture: Vec::new(),
    }
}

fn capture(name: &str, keep_as: &str) -> Vec<Capture> {
    vec![Capture {
        field: name.into(),
        keep_as: Some(keep_as.into()),
    }]
}

fn captured(reply: &net::Reply, name: &str) -> bool {
    reply.captured.iter().any(|captured| captured.field == name)
}

/// The fixed code for an OAuth `error` word. The word itself is never kept.
fn oauth_code(error: &str) -> &'static str {
    match error {
        "authorization_pending" => "github_sign_in_pending",
        "slow_down" => "github_sign_in_slow_down",
        "expired_token" => "github_sign_in_expired",
        "access_denied" => "github_sign_in_denied",
        "device_flow_disabled" => "github_device_flow_refused",
        "incorrect_client_credentials" | "unsupported_grant_type" => "github_client_id_refused",
        "incorrect_device_code" => "github_sign_in_lost",
        _ => "github_reply_invalid",
    }
}

/// Reads an OAuth reply. Input: the reply. Output: its object when it names no error, or
/// what to report; a `slow_down` carries the interval GitHub named.
fn oauth(reply: &net::Reply) -> Result<Json, Learned> {
    if reply.status >= 500 {
        return Err(Learned::not("github_unreachable"));
    }
    let body = json::read(&reply.body).map_err(|_| Learned::not("github_reply_invalid"))?;
    if let Some(error) = body.field("error") {
        let code = oauth_code(error.as_text().unwrap_or_default());
        let interval = number(number_of(&body, "interval"));
        return Err(Learned {
            output: Some(Json::object([("interval", interval)])),
            ..Learned::not(code)
        });
    }
    match reply.status {
        200 => Ok(body),
        _ => Err(Learned::not("github_reply_invalid")),
    }
}

fn plain(text: &str, bytes: usize, also: &str) -> bool {
    !text.is_empty()
        && text.len() <= bytes
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || also.contains(c))
}

fn start_device(kernel: &mut dyn Kernel) -> Result<Learned, Learned> {
    let mut asked = request(Method::Post, DEVICE_URL, "application/json");
    asked.form = vec![field("client_id", CLIENT_ID), field("scope", SCOPES)];
    asked.capture = capture("device_code", DEVICE);
    let reply = kernel.request(asked)?;
    let body = oauth(&reply)?;
    let user_code = text_of(&body, "user_code");
    let url = text_of(&body, "verification_uri");
    let expires_in = number_of(&body, "expires_in").min(EXPIRY_MAX_S);
    let interval = match body.field("interval").and_then(Json::as_unsigned) {
        None => INTERVAL_DEFAULT_S,
        Some(given) => given.clamp(1, INTERVAL_MAX_S),
    };
    let fits = captured(&reply, "device_code")
        && plain(&user_code, USER_CODE_BYTES_MAX, "-")
        && url == VERIFY_URL
        && expires_in > 0;
    if !fits {
        return Err(Learned::not("github_reply_invalid"));
    }
    Ok(Learned::done(Json::object([
        ("user_code", Json::text(&user_code)),
        ("url", Json::text(&url)),
        ("expires_in", number(expires_in)),
        ("interval", number(interval)),
    ])))
}

/// Asks once whether the owner has approved the code. A token already kept, left by a run
/// that stopped before [`finish`], counts as the approval and nothing is asked.
fn poll(kernel: &mut dyn Kernel) -> Result<Learned, Learned> {
    let approved = Learned::done(Json::object([]));
    if kernel.find(TOKEN)?.is_some() {
        return Ok(approved);
    }
    let device = kernel
        .find(DEVICE)?
        .ok_or_else(|| Learned::not("github_sign_in_lost"))?;
    let mut asked = request(Method::Post, TOKEN_URL, "application/json");
    asked.form = vec![
        field("client_id", CLIENT_ID),
        field("grant_type", DEVICE_GRANT),
    ];
    asked.secret_form = vec![SecretField {
        name: "device_code".into(),
        secret: device,
    }];
    asked.capture = capture("access_token", TOKEN);
    let reply = kernel.request(asked)?;
    if captured(&reply, "access_token") {
        return Ok(approved);
    }
    oauth(&reply)?;
    Err(Learned::not("github_reply_invalid"))
}

fn scope(word: &str) -> bool {
    !word.is_empty()
        && word.len() <= SCOPE_BYTES_MAX
        && word
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || matches!(byte, b':' | b'_'))
}

/// Asks GitHub whose the kept token is, then deletes the device code, which has served.
/// A pasted token the store does not hold is looked for again later.
fn read_account(kernel: &mut dyn Kernel, pasted: bool) -> Result<Learned, Learned> {
    let missing = match pasted {
        true => "github_token_unsaved",
        false => "github_sign_in_lost",
    };
    let token = kernel.find(TOKEN)?.ok_or_else(|| Learned::not(missing))?;
    let mut asked = request(Method::Get, USER_URL, "application/vnd.github+json");
    asked.bearer = Some(token);
    asked.reply_headers = vec!["x-oauth-scopes".into()];
    let reply = kernel.request(asked)?;
    match reply.status {
        200 => {}
        401 => return Err(Learned::not("github_token_refused")),
        _ => return Err(Learned::not("github_unreachable")),
    }
    let body = json::read(&reply.body).map_err(|_| Learned::not("github_reply_invalid"))?;
    let login = text_of(&body, "login");
    let user_id = number_of(&body, "id");
    if !plain(&login, LOGIN_BYTES_MAX, "-") || user_id == 0 {
        return Err(Learned::not("github_reply_invalid"));
    }
    let scopes: Vec<Json> = reply
        .headers
        .iter()
        .filter(|header| header.name.eq_ignore_ascii_case("x-oauth-scopes"))
        .flat_map(|header| header.value.split(','))
        .map(str::trim)
        .filter(|word| scope(word))
        .take(SCOPES_MAX)
        .map(Json::text)
        .collect();
    forget(kernel, DEVICE)?;
    Ok(Learned::done(Json::object([
        ("login", Json::text(&login)),
        ("user_id", number(user_id)),
        ("scopes", Json::list(scopes)),
        ("method", Json::text(method_word(pasted))),
    ])))
}

/// Runs a taken job's requests. It writes nothing to the plugin's storage; [`finish`] does.
/// Inputs: the kernel and the job. Output: what the job learned, never a secret.
pub(crate) fn run(kernel: &mut dyn Kernel, work: Work) -> Result<Ended, Refusal> {
    let sign_in = SignIn::load(kernel)?;
    let current = Job::parse(&work.job)
        .filter(|(_, attempt, phase)| *attempt == sign_in.attempt && *phase == sign_in.phase);
    let learned = match current {
        None => Learned::not("github_job_stale"),
        Some((Job::Start, ..)) => forget_secrets(kernel)
            .map_err(Learned::from)
            .and_then(|()| start_device(kernel))
            .unwrap_or_else(|not| not),
        Some((Job::Poll, ..)) => poll(kernel).unwrap_or_else(|not| not),
        Some((Job::Read, ..)) => read_account(kernel, sign_in.pasted).unwrap_or_else(|not| not),
        Some((Job::Forget, ..)) => {
            forget_secrets(kernel).map_or_else(Learned::from, |()| Learned::done(Json::object([])))
        }
        Some((Job::Expire, ..)) => Learned::not("github_sign_in_expired"),
    };
    Ok(Ended {
        job: work.job,
        project: work.project,
        code: learned.code,
        output: learned
            .output
            .map(|output| output.write())
            .unwrap_or_default(),
        ended_ms: 0,
    })
}

/// Records how a job ended. A job of a sign-in that was cancelled, signed out of or
/// replaced changes nothing; with no sign-in and no account left, it queues the deletion of
/// what it may have kept. The job [`crate::PASTE_SETTLED_JOB`] reports a paste's write, its
/// code set when the store refused it. The secret store is not reached. Inputs: the kernel
/// and the ended job, `ended_ms` being when its run returned. Output: nothing, or the refusal.
pub(crate) fn finish(kernel: &mut dyn Kernel, ended: Ended) -> Result<(), Refusal> {
    if ended.job == crate::PASTE_SETTLED_JOB {
        return settle_paste(kernel, ended.code.is_none());
    }
    let Some((job, attempt, phase)) = Job::parse(&ended.job) else {
        return Err(Refusal::Rejected {
            code: "github_job_invalid".into(),
        });
    };
    let mut sign_in = SignIn::load(kernel)?;
    if attempt != sign_in.attempt || phase != sign_in.phase {
        let unwanted = sign_in.phase == Phase::Idle
            && kernel.get(SIGN_IN_KEY)?.is_some()
            && account(kernel)?.is_none();
        if unwanted {
            sign_in.ending(&sign_in.problem).save(kernel)?;
        }
        return Ok(());
    }
    let output = match ended.output.is_empty() {
        true => Json::null(),
        false => json::read(&ended.output)?,
    };
    let from_ms = ended.ended_ms.max(sign_in.asked_ms);
    let before = sign_in.phase;
    let shown = sign_in.problem.clone();
    if job != Job::Forget {
        sign_in.problem.clear();
    }
    match (job, ended.code.as_deref()) {
        (Job::Start, None) => {
            sign_in.phase = Phase::Wait;
            sign_in.failures = 0;
            sign_in.user_code = text_of(&output, "user_code");
            sign_in.url = text_of(&output, "url");
            sign_in.interval_s = number_of(&output, "interval");
            let lasts_ms = number_of(&output, "expires_in").saturating_mul(1000);
            sign_in.expires_ms = sign_in.asked_ms.saturating_add(lasts_ms);
            sign_in.wait_from(from_ms);
        }
        (Job::Poll, None) => {
            sign_in.phase = Phase::Check;
            sign_in.failures = 0;
            sign_in.next_ms = from_ms;
        }
        (Job::Read, None) => {
            kernel.put(ACCOUNT_KEY, ended.output)?;
            sign_in = sign_in.over("");
        }
        (Job::Forget, None) => {
            let problem = match shown == NOT_DELETED {
                true => "",
                false => &shown,
            };
            sign_in = sign_in.over(problem);
        }
        (Job::Forget, Some(_)) => {
            if sign_in.problem.is_empty() {
                sign_in.problem = NOT_DELETED.into();
            }
            sign_in.interval_s = match sign_in.interval_s {
                0 => INTERVAL_DEFAULT_S,
                last => last.saturating_mul(2).min(INTERVAL_MAX_S),
            };
            sign_in.wait_from(from_ms);
        }
        (Job::Poll, Some("github_sign_in_pending")) => {
            sign_in.failures = 0;
            sign_in.wait_from(from_ms);
        }
        (Job::Poll, Some("github_sign_in_slow_down")) => {
            let raised = sign_in.interval_s.saturating_add(INTERVAL_DEFAULT_S);
            let named = number_of(&output, "interval");
            sign_in.interval_s = match named > sign_in.interval_s {
                true => named.min(INTERVAL_MAX_S),
                false => raised.min(INTERVAL_MAX_S),
            };
            sign_in.failures = 0;
            sign_in.wait_from(from_ms);
        }
        (_, code) => {
            let code = code.unwrap_or_default();
            sign_in.failures = sign_in.failures.saturating_add(1);
            if TERMINAL.contains(&code) || sign_in.failures >= FAILURES_MAX {
                sign_in = sign_in.ending(code);
            } else {
                sign_in.wait_from(from_ms);
            }
        }
    }
    sign_in.save(kernel)?;
    match sign_in.phase == before && sign_in.problem == shown {
        true => Ok(()),
        false => kernel.changed(),
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod bounds_tests {
    use super::{SCOPE_BYTES_MAX, scope};

    #[test]
    fn a_scope_is_lowercase_colons_and_underscores() {
        assert!(scope("read:org_x"));
        assert!(scope(&"a".repeat(SCOPE_BYTES_MAX)));
        assert!(!scope(&"a".repeat(SCOPE_BYTES_MAX + 1)));
        for word in ["", "A", "a1", "a b", "a-b", "é"] {
            assert!(!scope(word), "{word:?}");
        }
    }
}
