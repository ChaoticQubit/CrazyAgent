//! The accounts a new repository can go under, as last read from GitHub.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use sdk::Refusal;
use sdk::generated::github::{Ended, OwnerList, Work};
use sdk::json::{self, Json};
use sdk::net::Method;

use crate::OWNERS_MAX;
use crate::account::{Account, Kernel, number, number_of, stored, text_of};
use crate::publish::{flag, signed_in, texts};
use crate::repos::{
    Phase, REPLY_INVALID, STALE, ask, attempt_of, code_of, limited, owner_word, some, status_code,
};

const KEY: &str = "owners";
const PER_PAGE: usize = 100;
const PAGES_MAX: u32 = 10;
/// The scopes that let a token read the owner's organizations.
const READ_ORG: [&str; 3] = ["read:org", "write:org", "admin:org"];
const SCOPE_MISSING: &str = "github_scope_missing_read_org";
const ORGS_REFUSED: &str = "github_orgs_refused";
const ORGS_CUT: &str = "github_orgs_cut";

/// The latest read of the organizations of one account.
struct Row {
    attempt: u64,
    phase: Phase,
    login: String,
    orgs: Vec<String>,
    more: bool,
    read_ms: Option<u64>,
    problem: String,
}

impl Row {
    fn load(kernel: &dyn Kernel) -> Result<Option<Row>, Refusal> {
        Ok(stored(kernel, KEY)?.map(|value| Row {
            attempt: number_of(&value, "attempt"),
            phase: Phase::of(&value),
            login: text_of(&value, "login"),
            orgs: texts(&value, "orgs"),
            more: flag(&value, "more"),
            read_ms: value.field("read_ms").and_then(Json::as_unsigned),
            problem: text_of(&value, "problem"),
        }))
    }

    fn save(&self, kernel: &mut dyn Kernel) -> Result<(), Refusal> {
        let value = Json::object([
            ("attempt", number(self.attempt)),
            ("phase", Json::text(self.phase.word())),
            ("login", Json::text(&self.login)),
            (
                "orgs",
                Json::list(self.orgs.iter().map(|org| Json::text(org))),
            ),
            ("more", Json::bool(self.more)),
            ("read_ms", self.read_ms.map_or_else(Json::null, number)),
            ("problem", Json::text(&self.problem)),
        ]);
        kernel.put(KEY, value.write())
    }
}

/// Reads the accounts as last stored: the signed-in one first, then its organizations.
/// Input: the kernel. Output: the accounts, whether some are left out, when they were read,
/// whether they are being read now and why organizations are missing.
///
/// # Errors
///
/// `github_not_signed_in` or the kernel's refusal.
pub(crate) fn owners(kernel: &dyn Kernel) -> Result<OwnerList, Refusal> {
    let login = signed_in(kernel)?.login;
    let mut shown = OwnerList {
        logins: Vec::from([login.clone()]),
        more: false,
        read_ms: None,
        loading: false,
        problem: None,
    };
    if let Some(row) = Row::load(kernel)?.filter(|row| row.login == login) {
        shown.logins.extend(row.orgs);
        shown.logins.truncate(OWNERS_MAX);
        shown.more = row.more;
        shown.read_ms = row.read_ms;
        shown.loading = row.phase != Phase::Over;
        shown.problem = some(row.problem);
    }
    Ok(shown)
}

/// Queues the read of the organizations from GitHub. Input: the kernel. Output: nothing; a read
/// already under way is left as it is.
///
/// # Errors
///
/// `github_not_signed_in` or the kernel's refusal.
pub(crate) fn load(kernel: &mut dyn Kernel) -> Result<(), Refusal> {
    let login = signed_in(kernel)?.login;
    let last = Row::load(kernel)?;
    let attempt = last.as_ref().map_or(0, |last| last.attempt);
    let mut row = last.filter(|last| last.login == login).unwrap_or(Row {
        attempt,
        phase: Phase::Over,
        login,
        orgs: Vec::new(),
        more: false,
        read_ms: None,
        problem: String::new(),
    });
    if row.phase != Phase::Over {
        return Ok(());
    }
    row.attempt = attempt.saturating_add(1);
    row.phase = Phase::Queued;
    row.save(kernel)?;
    kernel.changed()
}

/// Drops the stored accounts, for a sign-out. Input: the kernel.
pub(crate) fn forget(kernel: &mut dyn Kernel) -> Result<(), Refusal> {
    kernel.remove(KEY)
}

/// Whether a job id is one of this file's. Input: the id.
pub(crate) fn owns(id: &str) -> bool {
    id.starts_with("owners.")
}

/// Starts the queued read. One left running by a host that stopped is run again. Input: the
/// kernel. Output: the job, none while nothing waits.
pub(crate) fn take(kernel: &mut dyn Kernel) -> Result<Option<Work>, Refusal> {
    let Some(mut row) = Row::load(kernel)?.filter(|row| row.phase != Phase::Over) else {
        return Ok(None);
    };
    row.phase = Phase::Running;
    row.save(kernel)?;
    Ok(Some(Work {
        job: format!("owners.{}", row.attempt),
        project: None,
    }))
}

/// Reads the active organizations page by page. Output: what was read, with a fixed code when
/// GitHub or the token's scopes keep some of them out.
fn read(kernel: &mut dyn Kernel, account: &Account) -> Result<(Vec<String>, String), String> {
    let mut orgs: Vec<String> = Vec::new();
    if account.lacks(&READ_ORG) {
        return Ok((orgs, SCOPE_MISSING.into()));
    }
    for page in 1..=PAGES_MAX {
        let path = format!("user/memberships/orgs?state=active&per_page={PER_PAGE}&page={page}");
        let reply = ask(kernel, Method::Get, &path, None)?;
        match reply.status {
            200 => {}
            403 if limited(&reply) => return Err(status_code(&reply).into()),
            403 if account.scopes.is_empty() => return Ok((orgs, SCOPE_MISSING.into())),
            403 => return Ok((orgs, ORGS_REFUSED.into())),
            _ => return Err(status_code(&reply).into()),
        }
        let listed = json::read(&reply.body).map_err(|_| REPLY_INVALID)?;
        let count = listed
            .length()
            .filter(|count| *count <= PER_PAGE)
            .ok_or(REPLY_INVALID)?;
        for membership in listed.items().into_iter().flatten() {
            let role = text_of(membership, "role");
            let member = text_of(membership, "state") == "active"
                && matches!(role.as_str(), "admin" | "member");
            let org = membership
                .field("organization")
                .map(|org| text_of(org, "login"))
                .unwrap_or_default();
            let known = org.eq_ignore_ascii_case(&account.login)
                || orgs.iter().any(|known| known.eq_ignore_ascii_case(&org));
            if member && owner_word(&org) && !known {
                orgs.push(org);
            }
        }
        if count < PER_PAGE {
            return Ok((orgs, String::new()));
        }
    }
    Ok((orgs, ORGS_CUT.into()))
}

/// Runs a taken read. It writes nothing to the plugin's storage. Inputs: the kernel and the
/// job. Output: what it learned.
pub(crate) fn run(kernel: &mut dyn Kernel, work: Work) -> Result<Ended, Refusal> {
    let attempt = attempt_of(&work.job, "owners");
    let row = Row::load(kernel)?
        .filter(|row| Some(row.attempt) == attempt && row.phase == Phase::Running);
    let learned = match (row, signed_in(kernel)) {
        (None, _) => Err(STALE.into()),
        (Some(_), Err(refusal)) => Err(code_of(refusal)),
        (Some(row), Ok(account)) if row.login != account.login => Err(STALE.into()),
        (Some(_), Ok(account)) => read(kernel, &account),
    };
    let (code, output) = match learned {
        Ok((mut orgs, problem)) => {
            let more = orgs.len() >= OWNERS_MAX || problem == ORGS_CUT;
            orgs.truncate(OWNERS_MAX - 1);
            let output = Json::object([
                ("orgs", Json::list(orgs.iter().map(|org| Json::text(org)))),
                ("more", Json::bool(more)),
            ]);
            (some(problem), output.write())
        }
        Err(code) => (Some(code), Vec::new()),
    };
    Ok(Ended {
        job: work.job,
        project: None,
        code,
        output,
        ended_ms: 0,
    })
}

/// Records how a read ended; one that failed keeps what was read before. Inputs: the kernel and
/// the ended job. Output: nothing, or the refusal.
pub(crate) fn finish(kernel: &mut dyn Kernel, ended: Ended) -> Result<(), Refusal> {
    let attempt = attempt_of(&ended.job, "owners");
    let Some(mut row) = Row::load(kernel)?
        .filter(|row| Some(row.attempt) == attempt && row.phase == Phase::Running)
    else {
        return Ok(());
    };
    row.phase = Phase::Over;
    row.problem = ended.code.unwrap_or_default();
    if !ended.output.is_empty() {
        let output = json::read(&ended.output)?;
        row.orgs = texts(&output, "orgs");
        row.more = flag(&output, "more");
        row.read_ms = Some(ended.ended_ms);
    }
    row.save(kernel)?;
    kernel.changed()
}

#[cfg(test)]
mod tests {
    use alloc::string::ToString;
    use alloc::vec;

    use super::*;
    use crate::fake::Fake;

    fn org(login: &str, state: &str, role: &str) -> Json {
        Json::object([
            ("state", Json::text(state)),
            ("role", Json::text(role)),
            ("organization", Json::object([("login", Json::text(login))])),
        ])
    }

    fn drained(fake: &mut Fake) -> OwnerList {
        load(fake).unwrap();
        assert!(owners(fake).unwrap().loading);
        let work = take(fake).unwrap().expect("a read");
        let before = fake.rows.clone();
        let mut ended = run(fake, work).unwrap();
        assert_eq!(fake.rows, before, "a run stores nothing");
        ended.ended_ms = 9;
        finish(fake, ended).unwrap();
        assert!(take(fake).unwrap().is_none());
        owners(fake).unwrap()
    }

    #[test]
    fn the_own_account_comes_first_then_each_active_organization_once() {
        let mut fake = Fake::new();
        fake.sign_in("octo", 7, &["repo", "read:org"]);
        fake.orgs = vec![vec![
            org("acme", "active", "admin"),
            org("ACME", "active", "member"),
            org("Octo", "active", "admin"),
            org("later", "pending", "member"),
            org("billing", "active", "billing_manager"),
            org("bad/name", "active", "member"),
            org("tools", "active", "member"),
        ]];
        assert_eq!(owners(&fake).unwrap().logins, ["octo"]);
        let shown = drained(&mut fake);
        assert_eq!(shown.logins, ["octo", "acme", "tools"]);
        assert_eq!((shown.read_ms, shown.problem), (Some(9), None));
        assert!(!shown.more && !shown.loading);
        assert_eq!(
            fake.asked[0].1,
            "user/memberships/orgs?state=active&per_page=100&page=1"
        );
    }

    #[test]
    fn a_token_that_cannot_read_organizations_still_offers_the_own_account() {
        let mut fake = Fake::new();
        assert_eq!(
            drained(&mut fake).problem.as_deref(),
            Some("github_scope_missing_read_org")
        );
        assert!(fake.asked.is_empty());
        for (scopes, status, body, code) in [
            (&[][..], 403, "{}", "github_scope_missing_read_org"),
            (&["read:org"][..], 403, "{}", "github_orgs_refused"),
            (
                &["read:org"][..],
                403,
                r#"{"message":"API rate limit exceeded"}"#,
                "github_rate_limited",
            ),
            (&["read:org"][..], 401, "{}", "github_token_refused"),
            (&["read:org"][..], 302, "{}", "github_unreachable"),
            (&["read:org"][..], 200, "{}", "github_reply_invalid"),
        ] {
            fake.sign_in("octo", 7, scopes);
            fake.fault(
                Method::Get,
                "page=1",
                crate::fake::Fault::Says(status, body),
            );
            let shown = drained(&mut fake);
            assert_eq!(shown.logins, ["octo"]);
            assert_eq!(shown.problem.as_deref(), Some(code));
        }
    }

    #[test]
    fn a_long_list_is_cut_and_says_so_and_another_account_never_sees_it() {
        let mut fake = Fake::new();
        fake.sign_in("octo", 7, &["admin:org"]);
        let page = |page: usize| {
            (0..PER_PAGE).map(move |at| org(&format!("org-{page}-{at}"), "active", "member"))
        };
        fake.orgs = (0..12).map(|at| page(at).collect()).collect();
        let shown = drained(&mut fake);
        assert_eq!(shown.logins.len(), OWNERS_MAX);
        assert!(shown.more);
        assert_eq!(shown.problem.as_deref(), Some(ORGS_CUT));
        assert_eq!(fake.asked.len(), PAGES_MAX as usize);
        fake.sign_in("other", 8, &[]);
        assert_eq!(owners(&fake).unwrap().logins, ["other".to_string()]);
        forget(&mut fake).unwrap();
        fake.sign_in("octo", 7, &[]);
        assert_eq!(owners(&fake).unwrap().logins, ["octo"]);
    }
}
