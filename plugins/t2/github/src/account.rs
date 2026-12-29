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
const TOKEN: &str = "token";
const DEVICE: &str = "device";
const SIGN_IN_KEY: &str = "signin";
const ACCOUNT_KEY: &str = "account";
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
}

impl Phase {
    const ALL: [(Phase, &'static str); 4] = [
        (Phase::Idle, "idle"),
        (Phase::Start, "start"),
        (Phase::Wait, "wait"),
        (Phase::Check, "check"),
    ];
}

/// One job of the sign-in: its word in the job id and the phase it runs in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Job {
    Start,
    Poll,
    Read,
    Expire,
}

impl Job {
    const ALL: [(Job, &'static str, Phase); 4] = [
        (Job::Start, "start", Phase::Start),
        (Job::Poll, "poll", Phase::Wait),
        (Job::Read, "read", Phase::Check),
        (Job::Expire, "expire", Phase::Wait),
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
}

struct Account {
    login: String,
}

fn text_of(value: &Json, name: &str) -> String {
    value
        .field(name)
        .and_then(Json::as_text)
        .unwrap_or_default()
        .into()
}

fn number_of(value: &Json, name: &str) -> u64 {
    value
        .field(name)
        .and_then(Json::as_unsigned)
        .unwrap_or_default()
}

fn number(value: u64) -> Json {
    Json::number(i64::try_from(value).unwrap_or(i64::MAX))
}

fn stored(kernel: &dyn Kernel, key: &str) -> Result<Option<Json>, Refusal> {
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
        }
    }

    /// The same attempt, over: idle, with the problem that ended it.
    fn over(&self, problem: &str) -> SignIn {
        SignIn {
            problem: problem.into(),
            ..SignIn::new(self.attempt, Phase::Idle)
        }
    }

    /// The earliest time of the next request: one interval after `from_ms`, and never
    /// sooner than already set.
    fn wait_from(&mut self, from_ms: u64) {
        let interval = match self.interval_s {
            0 => INTERVAL_DEFAULT_S,
            given => given,
        };
        let due = from_ms.saturating_add(interval.saturating_mul(1000));
        self.next_ms = self.next_ms.max(due);
    }
}

fn account(kernel: &dyn Kernel) -> Result<Option<Account>, Refusal> {
    Ok(stored(kernel, ACCOUNT_KEY)?.map(|value| Account {
        login: text_of(&value, "login"),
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
        status.method = Some(SignInMethod::Device);
        return Ok(status);
    }
    if !available {
        status.problem = Some("github_sign_in_unavailable".into());
        return Ok(status);
    }
    let sign_in = SignIn::load(kernel)?;
    status.problem = (!sign_in.problem.is_empty()).then_some(sign_in.problem);
    status.state = match sign_in.phase {
        Phase::Idle => SignInState::SignedOut,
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
///
/// # Errors
///
/// `github_sign_in_unavailable` where sign-in is off, `github_already_signed_in` with an
/// account, or the kernel's refusal.
pub(crate) fn sign_in(kernel: &mut dyn Kernel, available: bool) -> Result<(), Refusal> {
    if !available {
        return Err(Refusal::Failed {
            code: "github_sign_in_unavailable".into(),
        });
    }
    if account(kernel)?.is_some() {
        return Err(Refusal::Rejected {
            code: "github_already_signed_in".into(),
        });
    }
    let last = SignIn::load(kernel)?;
    if last.phase != Phase::Idle {
        return Ok(());
    }
    forget_secrets(kernel)?;
    SignIn::new(last.attempt.saturating_add(1), Phase::Start).save(kernel)?;
    kernel.changed()
}

/// Stops the sign-in under way and forgets what it saved. Input: the kernel. Output:
/// nothing; with none under way, nothing changes.
pub(crate) fn cancel(kernel: &mut dyn Kernel) -> Result<(), Refusal> {
    let sign_in = SignIn::load(kernel)?;
    if sign_in.phase == Phase::Idle {
        return Ok(());
    }
    forget_secrets(kernel)?;
    sign_in.over("").save(kernel)?;
    kernel.changed()
}

/// Forgets the token, the device code and the account. Input: the kernel. Output: nothing;
/// a secret the store will not delete refuses, and the account stays shown.
pub(crate) fn sign_out(kernel: &mut dyn Kernel) -> Result<(), Refusal> {
    forget_secrets(kernel)?;
    kernel.remove(ACCOUNT_KEY)?;
    SignIn::load(kernel)?.over("").save(kernel)?;
    kernel.changed()
}

/// Starts the job that is due. Inputs: the kernel, whether this system may sign in and the
/// clock in milliseconds. Output: the job, none while nothing is due.
pub(crate) fn take(
    kernel: &mut dyn Kernel,
    available: bool,
    now_ms: u64,
) -> Result<Option<Work>, Refusal> {
    if !available {
        return Ok(None);
    }
    let mut sign_in = SignIn::load(kernel)?;
    let due = now_ms >= sign_in.next_ms;
    let job = match sign_in.phase {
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

fn field(name: &str, value: &str) -> Field {
    Field {
        name: name.into(),
        value: value.into(),
    }
}

fn request(method: Method, url: &str, accept: &str) -> net::Request {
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

fn read_account(kernel: &mut dyn Kernel) -> Result<Learned, Learned> {
    let token = kernel
        .find(TOKEN)?
        .ok_or_else(|| Learned::not("github_sign_in_lost"))?;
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
    Ok(Learned::done(Json::object([
        ("login", Json::text(&login)),
        ("user_id", number(user_id)),
        ("scopes", Json::list(scopes)),
        ("method", Json::text("device")),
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
        Some((Job::Start, ..)) => start_device(kernel).unwrap_or_else(|not| not),
        Some((Job::Poll, ..)) => poll(kernel).unwrap_or_else(|not| not),
        Some((Job::Read, ..)) => read_account(kernel).unwrap_or_else(|not| not),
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
/// replaced changes nothing, and what it kept is forgotten. Inputs: the kernel and the
/// ended job, `ended_ms` being when its run returned. Output: nothing, or the refusal.
pub(crate) fn finish(kernel: &mut dyn Kernel, ended: Ended) -> Result<(), Refusal> {
    let Some((job, attempt, phase)) = Job::parse(&ended.job) else {
        return Err(Refusal::Rejected {
            code: "github_job_invalid".into(),
        });
    };
    let mut sign_in = SignIn::load(kernel)?;
    if attempt != sign_in.attempt || phase != sign_in.phase {
        let unused = matches!(sign_in.phase, Phase::Idle | Phase::Start);
        if unused && account(kernel)?.is_none() {
            forget_secrets(kernel)?;
        }
        return Ok(());
    }
    let output = match ended.output.is_empty() {
        true => Json::null(),
        false => json::read(&ended.output)?,
    };
    let from_ms = ended.ended_ms.max(sign_in.asked_ms);
    sign_in.problem.clear();
    let before = sign_in.phase;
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
            forget(kernel, DEVICE)?;
            sign_in = sign_in.over("");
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
                forget_secrets(kernel)?;
                sign_in = sign_in.over(code);
            } else {
                sign_in.wait_from(from_ms);
            }
        }
    }
    sign_in.save(kernel)?;
    match sign_in.phase == before {
        true => Ok(()),
        false => kernel.changed(),
    }
}

#[cfg(test)]
mod tests;
