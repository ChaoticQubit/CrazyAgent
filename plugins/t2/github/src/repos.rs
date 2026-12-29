//! The owner's repositories as last read from GitHub, and the one clone under way.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use sdk::Refusal;
use sdk::generated::github::{CloneState, CloneStatus, Ended, Repo, RepoPage, Work};
use sdk::json::{self, Json};
use sdk::net::{self, Method};
use sdk::secrets::Secret;

use crate::account::{self, Kernel, Live, TOKEN, number, number_of, stored, text_of};
use crate::{FULL_NAME_BYTES_MAX, NAME_BYTES_MAX, OWNER_BYTES_MAX, REPOS_PAGE_MAX};

#[cfg(test)]
mod tests;

const API: &str = "https://api.github.com/";
const ACCEPT: &str = "application/vnd.github+json";
/// The last page of repositories that may be asked for.
pub const PAGES_MAX: u32 = 200;
/// The largest repository that is cloned, in the KiB GitHub counts in; the host's own
/// limit on a clone's bytes.
const SIZE_KIB_MAX: u64 = 8 << 20;
const LIST_KEY: &str = "listing";
const CLONE_KEY: &str = "clone";

pub(crate) const NOT_SIGNED_IN: &str = "github_not_signed_in";
const PAGE_INVALID: &str = "github_repo_page_invalid";
pub(crate) const NAME_INVALID: &str = "github_repo_name_invalid";
pub(crate) const REPLY_INVALID: &str = "github_reply_invalid";
pub(crate) const UNREACHABLE: &str = "github_unreachable";
const RATE_LIMITED: &str = "github_rate_limited";
const TOKEN_REFUSED: &str = "github_token_refused";
pub(crate) const REPO_NOT_FOUND: &str = "github_repo_not_found";
const TOO_LARGE: &str = "github_clone_too_large";
const CLONE_FAILED: &str = "github_clone_failed";
pub(crate) const STALE: &str = "github_job_stale";

/// The kernel calls listing and cloning add to the sign-in's.
pub(crate) trait GitHub: Kernel {
    /// Clones with the kept token into the projects folder. Output: the folder.
    fn clone_repo(&mut self, owner: &str, name: &str, token: Secret) -> Result<String, Refusal>;
}

impl GitHub for Live<'_> {
    fn clone_repo(&mut self, owner: &str, name: &str, token: Secret) -> Result<String, Refusal> {
        self.0
            .git_remote_clone(owner.into(), name.into(), token)
            .map(|cloned| cloned.folder)
    }
}

/// Whether a request waits, runs or is over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Phase {
    Over,
    Queued,
    Running,
}

impl Phase {
    const ALL: [(Phase, &'static str); 3] = [
        (Phase::Over, "over"),
        (Phase::Queued, "queued"),
        (Phase::Running, "running"),
    ];

    pub(crate) fn of(value: &Json) -> Phase {
        let word = text_of(value, "phase");
        Phase::ALL
            .into_iter()
            .find(|(_, known)| *known == word)
            .map_or(Phase::Over, |(phase, _)| phase)
    }

    pub(crate) fn word(self) -> &'static str {
        Phase::ALL[self as usize].1
    }
}

/// The latest request for one page of the list.
struct Listing {
    attempt: u64,
    phase: Phase,
    page: u32,
    login: String,
    problem: String,
}

impl Listing {
    fn load(kernel: &dyn Kernel) -> Result<Option<Listing>, Refusal> {
        Ok(stored(kernel, LIST_KEY)?.map(|value| Listing {
            attempt: number_of(&value, "attempt"),
            phase: Phase::of(&value),
            page: u32::try_from(number_of(&value, "page")).unwrap_or_default(),
            login: text_of(&value, "login"),
            problem: text_of(&value, "problem"),
        }))
    }

    fn save(&self, kernel: &mut dyn Kernel) -> Result<(), Refusal> {
        let value = Json::object([
            ("attempt", number(self.attempt)),
            ("phase", Json::text(self.phase.word())),
            ("page", number(self.page.into())),
            ("login", Json::text(&self.login)),
            ("problem", Json::text(&self.problem)),
        ]);
        kernel.put(LIST_KEY, value.write())
    }
}

/// The latest clone asked for.
struct CloneRow {
    attempt: u64,
    phase: Phase,
    full_name: String,
    folder: String,
    code: String,
}

impl CloneRow {
    fn load(kernel: &dyn Kernel) -> Result<Option<CloneRow>, Refusal> {
        Ok(stored(kernel, CLONE_KEY)?.map(|value| CloneRow {
            attempt: number_of(&value, "attempt"),
            phase: Phase::of(&value),
            full_name: text_of(&value, "full_name"),
            folder: text_of(&value, "folder"),
            code: text_of(&value, "code"),
        }))
    }

    fn save(&self, kernel: &mut dyn Kernel) -> Result<(), Refusal> {
        let value = Json::object([
            ("attempt", number(self.attempt)),
            ("phase", Json::text(self.phase.word())),
            ("full_name", Json::text(&self.full_name)),
            ("folder", Json::text(&self.folder)),
            ("code", Json::text(&self.code)),
        ]);
        kernel.put(CLONE_KEY, value.write())
    }
}

fn page_key(page: u32) -> String {
    format!("repos/{page}")
}

pub(crate) fn rejected(code: &str) -> Refusal {
    Refusal::Rejected { code: code.into() }
}

pub(crate) fn signed_in(kernel: &dyn Kernel) -> Result<String, Refusal> {
    account::account(kernel)?
        .map(|account| account.login)
        .ok_or_else(|| rejected(NOT_SIGNED_IN))
}

fn paged(page: u32) -> Result<(), Refusal> {
    match (1..=PAGES_MAX).contains(&page) {
        true => Ok(()),
        false => Err(rejected(PAGE_INVALID)),
    }
}

pub(crate) fn some(text: String) -> Option<String> {
    (!text.is_empty()).then_some(text)
}

/// Reads one page of the list as last stored for this account. Inputs: the kernel and the
/// page, from 1. Output: the repositories, when they were read, whether that page is being
/// read now and why the last read of it failed.
///
/// # Errors
///
/// `github_repo_page_invalid`, `github_not_signed_in` or the kernel's refusal.
pub(crate) fn repos(kernel: &dyn Kernel, page: u32) -> Result<RepoPage, Refusal> {
    paged(page)?;
    let login = signed_in(kernel)?;
    let mut shown = RepoPage {
        items: Vec::new(),
        more: false,
        read_ms: None,
        loading: false,
        problem: None,
    };
    if let Some(listing) = Listing::load(kernel)?
        && listing.page == page
        && listing.login == login
    {
        shown.loading = listing.phase != Phase::Over;
        shown.problem = some(listing.problem);
    }
    let Some(value) = stored(kernel, &page_key(page))? else {
        return Ok(shown);
    };
    if text_of(&value, "login") != login {
        return Ok(shown);
    }
    shown.read_ms = Some(number_of(&value, "read_ms"));
    shown.more = value.field("more").and_then(Json::as_bool) == Some(true);
    shown.items = value
        .field("items")
        .and_then(Json::items)
        .into_iter()
        .flatten()
        .take(REPOS_PAGE_MAX)
        .map(|item| Repo {
            full_name: text_of(item, "full_name"),
            is_private: item.field("private").and_then(Json::as_bool) == Some(true),
            refused: some(text_of(item, "refused")),
        })
        .collect();
    Ok(shown)
}

/// Queues the read of one page from GitHub. Inputs: the kernel and the page, from 1. Output:
/// nothing; a read of that page already under way is left as it is.
///
/// # Errors
///
/// `github_repo_page_invalid`, `github_not_signed_in` or the kernel's refusal.
pub(crate) fn load(kernel: &mut dyn Kernel, page: u32) -> Result<(), Refusal> {
    paged(page)?;
    let login = signed_in(kernel)?;
    let last = Listing::load(kernel)?;
    if let Some(last) = &last
        && last.phase != Phase::Over
        && last.page == page
        && last.login == login
    {
        return Ok(());
    }
    let attempt = last.map_or(0, |last| last.attempt).saturating_add(1);
    Listing {
        attempt,
        phase: Phase::Queued,
        page,
        login,
        problem: String::new(),
    }
    .save(kernel)?;
    kernel.changed()
}

pub(crate) fn owner_word(word: &str) -> bool {
    !word.is_empty()
        && word.len() <= OWNER_BYTES_MAX
        && !word.starts_with('-')
        && word
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

/// Whether a word is a repository name that is also a safe folder name, the host's own rule.
fn name_word(word: &str) -> bool {
    !word.is_empty()
        && word.len() <= NAME_BYTES_MAX
        && !word.starts_with(['.', '-'])
        && !word.ends_with('.')
        && !word.ends_with(".git")
        && word
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
}

pub(crate) fn split(full_name: &str) -> Option<(&str, &str)> {
    full_name
        .split_once('/')
        .filter(|(owner, name)| owner_word(owner) && name_word(name))
}

/// Queues the clone of one repository. Inputs: the kernel and `owner/name`. Output: nothing.
///
/// # Errors
///
/// `github_repo_name_invalid`, `github_not_signed_in`, `github_clone_busy` while a clone is
/// queued or running, or the kernel's refusal.
pub(crate) fn start_clone(kernel: &mut dyn Kernel, full_name: &str) -> Result<(), Refusal> {
    if split(full_name).is_none() {
        return Err(rejected(NAME_INVALID));
    }
    signed_in(kernel)?;
    let last = CloneRow::load(kernel)?;
    if last.as_ref().is_some_and(|last| last.phase != Phase::Over) {
        return Err(rejected("github_clone_busy"));
    }
    let attempt = last.map_or(0, |last| last.attempt).saturating_add(1);
    CloneRow {
        attempt,
        phase: Phase::Queued,
        full_name: full_name.into(),
        folder: String::new(),
        code: String::new(),
    }
    .save(kernel)?;
    kernel.changed()
}

/// Tells how the latest clone is going. Input: the kernel. Output: its state, a queued one
/// reading as running, with the folder of a finished one and the code of a stopped one.
pub(crate) fn clone_status(kernel: &dyn Kernel) -> Result<CloneStatus, Refusal> {
    let Some(clone) = CloneRow::load(kernel)? else {
        return Ok(CloneStatus {
            state: CloneState::Idle,
            full_name: None,
            folder: None,
            code: None,
        });
    };
    let state = match (clone.phase, clone.code.is_empty()) {
        (Phase::Queued | Phase::Running, _) => CloneState::Running,
        (Phase::Over, true) => CloneState::Done,
        (Phase::Over, false) => CloneState::Stopped,
    };
    Ok(CloneStatus {
        state,
        full_name: some(clone.full_name),
        folder: some(clone.folder),
        code: some(clone.code),
    })
}

/// Drops the stored list and a clone that is not running, for a sign-out. Input: the kernel.
pub(crate) fn forget(kernel: &mut dyn Kernel) -> Result<(), Refusal> {
    kernel.remove(LIST_KEY)?;
    drop_pages_from(kernel, 1)?;
    if CloneRow::load(kernel)?.is_some_and(|clone| clone.phase != Phase::Running) {
        kernel.remove(CLONE_KEY)?;
    }
    Ok(())
}

fn drop_pages_from(kernel: &mut dyn Kernel, first: u32) -> Result<(), Refusal> {
    for page in first..=PAGES_MAX {
        let key = page_key(page);
        if kernel.get(&key)?.is_some() {
            kernel.remove(&key)?;
        }
    }
    Ok(())
}

/// Starts the queued clone or list read. Input: the kernel. Output: the job, none while
/// nothing waits. One thread takes and runs, so a clone still marked running here has no run
/// behind it: its host stopped, and it ends as `github_clone_stopped`. A list read left the
/// same way is run again.
pub(crate) fn take(kernel: &mut dyn Kernel) -> Result<Option<Work>, Refusal> {
    if let Some(mut clone) = CloneRow::load(kernel)? {
        match clone.phase {
            Phase::Over => {}
            Phase::Running => {
                clone.phase = Phase::Over;
                clone.code = "github_clone_stopped".into();
                clone.save(kernel)?;
                kernel.changed()?;
            }
            Phase::Queued => {
                clone.phase = Phase::Running;
                clone.save(kernel)?;
                return Ok(Some(job("clone", clone.attempt)));
            }
        }
    }
    let Some(mut listing) = Listing::load(kernel)?.filter(|listing| listing.phase != Phase::Over)
    else {
        return Ok(None);
    };
    listing.phase = Phase::Running;
    listing.save(kernel)?;
    Ok(Some(job("list", listing.attempt)))
}

fn job(word: &str, attempt: u64) -> Work {
    Work {
        job: format!("{word}.{attempt}"),
        project: None,
    }
}

/// Whether a job id is one of this file's. Input: the id.
pub(crate) fn owns(id: &str) -> bool {
    id.starts_with("clone.") || id.starts_with("list.")
}

pub(crate) fn attempt_of(id: &str, word: &str) -> Option<u64> {
    id.strip_prefix(word)?.strip_prefix('.')?.parse().ok()
}

pub(crate) fn code_of(refusal: Refusal) -> String {
    match refusal {
        Refusal::Failed { code } | Refusal::Rejected { code } => code,
        _ => "github_not_granted".into(),
    }
}

/// The fixed code for a reply that is not a 200. A rate limit is told by GitHub's status or
/// message, which is searched and never kept.
pub(crate) fn status_code(reply: &net::Reply) -> &'static str {
    match reply.status {
        401 => TOKEN_REFUSED,
        429 => RATE_LIMITED,
        403 if limited(reply) => RATE_LIMITED,
        403 => "github_access_refused",
        301 | 404 => REPO_NOT_FOUND,
        _ => UNREACHABLE,
    }
}

/// Whether GitHub refused for having been asked too often.
pub(crate) fn limited(reply: &net::Reply) -> bool {
    reply.status == 429
        || json::read(&reply.body)
            .is_ok_and(|body| text_of(&body, "message").contains("rate limit"))
}

pub(crate) fn token(kernel: &mut dyn Kernel) -> Result<Secret, String> {
    kernel
        .find(TOKEN)
        .map_err(code_of)?
        .ok_or_else(|| NOT_SIGNED_IN.into())
}

/// Sends one request to the API with the kept token. Inputs: the kernel, the method, the path
/// under the API and the JSON to send. Output: the reply, whatever its status, or a fixed code.
pub(crate) fn ask(
    kernel: &mut dyn Kernel,
    method: Method,
    path: &str,
    body: Option<&Json>,
) -> Result<net::Reply, String> {
    let mut asked = account::request(method, &format!("{API}{path}"), ACCEPT);
    asked.bearer = Some(token(kernel)?);
    asked.json = body.map(Json::write);
    kernel.request(asked).map_err(|refusal| {
        let code = code_of(refusal);
        match code.starts_with("net_") {
            true => UNREACHABLE.into(),
            false => code,
        }
    })
}

/// Reads one API address with the kept token. Inputs: the kernel and the path under the API.
/// Output: the JSON of a 200, else a fixed code.
pub(crate) fn read(kernel: &mut dyn Kernel, path: &str) -> Result<Json, String> {
    let reply = ask(kernel, Method::Get, path, None)?;
    if reply.status != 200 {
        return Err(status_code(&reply).into());
    }
    json::read(&reply.body).map_err(|_| REPLY_INVALID.into())
}

/// One repository as stored. A name the clone does not accept is kept only as its plain
/// characters, so it can be shown.
fn entry(listed: &Json) -> Option<Json> {
    let full_name = listed.field("full_name")?.as_text()?;
    let private = listed.field("private")?.as_bool()?;
    let size = listed.field("size")?.as_unsigned()?;
    let (name, refused) = match split(full_name) {
        Some(_) if size > SIZE_KIB_MAX => (full_name.into(), TOO_LARGE),
        Some(_) => (full_name.into(), ""),
        None => (
            full_name
                .chars()
                .filter(char::is_ascii_graphic)
                .take(FULL_NAME_BYTES_MAX)
                .collect::<String>(),
            "github_repo_name_unsupported",
        ),
    };
    Some(Json::object([
        ("full_name", Json::text(&name)),
        ("private", Json::bool(private)),
        ("refused", Json::text(refused)),
    ]))
}

fn run_list(kernel: &mut dyn Kernel, page: u32) -> Result<Json, String> {
    let listed = read(
        kernel,
        &format!(
            "user/repos?per_page={REPOS_PAGE_MAX}&page={page}&sort=pushed\
             &affiliation=owner,collaborator,organization_member"
        ),
    )?;
    let items: Option<Vec<Json>> = listed
        .items()
        .filter(|items| items.len() <= REPOS_PAGE_MAX)
        .and_then(|items| items.map(entry).collect());
    let items = items.ok_or_else(|| String::from(REPLY_INVALID))?;
    let more = items.len() == REPOS_PAGE_MAX && page < PAGES_MAX;
    Ok(Json::object([
        ("more", Json::bool(more)),
        ("items", Json::list(items)),
    ]))
}

/// Clones after GitHub has said the repository is there and not too large. git says only
/// that it failed, so GitHub is asked again to tell a lost network or a rate limit apart.
fn run_clone(kernel: &mut dyn GitHub, full_name: &str) -> Result<Json, String> {
    let (owner, name) = split(full_name).ok_or(NAME_INVALID)?;
    let path = format!("repos/{owner}/{name}");
    let size = read(kernel, &path)?
        .field("size")
        .and_then(Json::as_unsigned)
        .ok_or(REPLY_INVALID)?;
    if size > SIZE_KIB_MAX {
        return Err(TOO_LARGE.into());
    }
    let token = token(kernel)?;
    match kernel.clone_repo(owner, name, token).map_err(code_of) {
        Ok(folder) => Ok(Json::object([("folder", Json::text(&folder))])),
        Err(code) if code == CLONE_FAILED => match read(kernel, &path) {
            Err(why) if [UNREACHABLE, RATE_LIMITED, TOKEN_REFUSED].contains(&why.as_str()) => {
                Err(why)
            }
            _ => Err(code),
        },
        Err(code) => Err(code),
    }
}

/// Runs a taken clone or list read. It writes nothing to the plugin's storage. Inputs: the
/// kernel and the job. Output: what the job learned, never a secret.
pub(crate) fn run(kernel: &mut dyn GitHub, work: Work) -> Result<Ended, Refusal> {
    let login = signed_in(kernel).map_err(code_of);
    let learned = if let Some(attempt) = attempt_of(&work.job, "clone") {
        match CloneRow::load(kernel)?
            .filter(|clone| clone.attempt == attempt && clone.phase == Phase::Running)
        {
            None => Err(STALE.into()),
            Some(clone) => login.and_then(|_| run_clone(kernel, &clone.full_name)),
        }
    } else {
        let attempt = attempt_of(&work.job, "list");
        match Listing::load(kernel)?
            .filter(|listing| Some(listing.attempt) == attempt && listing.phase == Phase::Running)
        {
            None => Err(STALE.into()),
            Some(listing) => login.and_then(|_| run_list(kernel, listing.page)),
        }
    };
    let (code, output) = match learned {
        Ok(output) => (None, output.write()),
        Err(code) => (Some(code), Vec::new()),
    };
    Ok(Ended {
        job: work.job,
        project: work.project,
        code,
        output,
        ended_ms: 0,
    })
}

/// Records how a clone or a list read ended. A job that was replaced or signed out of
/// changes nothing. Inputs: the kernel and the ended job. Output: nothing, or the refusal.
pub(crate) fn finish(kernel: &mut dyn Kernel, ended: Ended) -> Result<(), Refusal> {
    let output = match ended.output.is_empty() {
        true => Json::null(),
        false => json::read(&ended.output)?,
    };
    if let Some(attempt) = attempt_of(&ended.job, "clone") {
        let Some(mut clone) = CloneRow::load(kernel)?
            .filter(|clone| clone.attempt == attempt && clone.phase == Phase::Running)
        else {
            return Ok(());
        };
        clone.phase = Phase::Over;
        clone.folder = text_of(&output, "folder");
        clone.code = ended.code.unwrap_or_default();
        clone.save(kernel)?;
        return kernel.changed();
    }
    let attempt = attempt_of(&ended.job, "list");
    let Some(mut listing) = Listing::load(kernel)?
        .filter(|listing| Some(listing.attempt) == attempt && listing.phase == Phase::Running)
    else {
        return Ok(());
    };
    listing.phase = Phase::Over;
    listing.problem = ended.code.unwrap_or_default();
    if listing.problem.is_empty()
        && let (Some(more), Some(items)) = (output.field("more"), output.field("items"))
    {
        let value = Json::object([
            ("login", Json::text(&listing.login)),
            ("read_ms", number(ended.ended_ms)),
            ("more", more.clone()),
            ("items", items.clone()),
        ]);
        kernel.put(&page_key(listing.page), value.write())?;
        drop_pages_from(kernel, listing.page.saturating_add(1))?;
    }
    listing.save(kernel)?;
    kernel.changed()
}

#[cfg(test)]
mod bounds_tests {
    use super::{NAME_BYTES_MAX, OWNER_BYTES_MAX, name_word, owner_word};

    #[test]
    fn an_owner_and_a_repository_name_keep_to_their_marks() {
        assert!(owner_word("a-9"));
        assert!(owner_word(&"a".repeat(OWNER_BYTES_MAX)));
        assert!(!owner_word(&"a".repeat(OWNER_BYTES_MAX + 1)));
        for word in ["", "-a", "a_b", "a.b", "é"] {
            assert!(!owner_word(word), "{word:?}");
        }
        assert!(name_word("a_b-c.d"));
        assert!(name_word(&"a".repeat(NAME_BYTES_MAX)));
        assert!(!name_word(&"a".repeat(NAME_BYTES_MAX + 1)));
        for word in ["", ".a", "-a", "a.", "a.git", "a b", "a/b", "é"] {
            assert!(!name_word(word), "{word:?}");
        }
    }
}
