use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::string::ToString;
use alloc::vec;
use alloc::vec::Vec;

use sdk::Refusal;
use sdk::generated::github::{CloneState, Work};
use sdk::net;
use sdk::secrets::Secret;

use super::*;

const PAGE_ONE: &str = r#"[{"full_name":"octocat/hello","private":true,"size":12},{"full_name":"octocat/.github","private":false,"size":1},{"full_name":"octocat/huge","private":false,"size":8388609},{"full_name":"bad owner/x\n","private":false,"size":1}]"#;
type Reply = Result<(u16, &'static str), &'static str>;

const REPO: &str = r#"{"full_name":"octocat/hello","size":12}"#;

#[derive(Default)]
struct Fake {
    rows: BTreeMap<String, Vec<u8>>,
    signed_out: bool,
    replies: Vec<Result<(u16, String), String>>,
    asked: Vec<String>,
    clones: Vec<String>,
    clone_fails: Option<&'static str>,
}

impl Kernel for Fake {
    fn get(&self, key: &str) -> Result<Option<Vec<u8>>, Refusal> {
        Ok(self.rows.get(key).cloned())
    }

    fn put(&mut self, key: &str, value: Vec<u8>) -> Result<(), Refusal> {
        assert!(value.len() <= 32_768, "{key} is over one storage value");
        self.rows.insert(key.to_string(), value);
        Ok(())
    }

    fn remove(&mut self, key: &str) -> Result<(), Refusal> {
        self.rows.remove(key);
        Ok(())
    }

    fn put_from_owner(&mut self, _: &str) -> Result<Secret, Refusal> {
        unreachable!("listing and cloning store no secret")
    }

    fn find(&mut self, _: &str) -> Result<Option<Secret>, Refusal> {
        Ok((!self.signed_out).then(|| Secret::from_kernel(7)))
    }

    fn forget(&mut self, _: Secret) -> Result<(), Refusal> {
        unreachable!("listing and cloning delete no secret")
    }

    fn request(&mut self, request: net::Request) -> Result<net::Reply, Refusal> {
        assert!(request.bearer.is_some() && request.capture.is_empty());
        self.asked.push(request.url);
        match self.replies.remove(0) {
            Ok((status, body)) => Ok(net::Reply {
                status,
                headers: Vec::new(),
                body: body.into_bytes(),
                captured: Vec::new(),
            }),
            Err(code) => Err(Refusal::Failed { code }),
        }
    }

    fn changed(&mut self) -> Result<(), Refusal> {
        Ok(())
    }
}

impl GitHub for Fake {
    fn clone_repo(&mut self, owner: &str, name: &str, _: Secret) -> Result<String, Refusal> {
        self.clones.push(format!("{owner}/{name}"));
        match self.clone_fails {
            Some(code) => Err(Refusal::Failed { code: code.into() }),
            None => Ok(format!("/home/{name}")),
        }
    }
}

fn signed_in() -> Fake {
    let mut fake = Fake::default();
    fake.rows.insert(
        "account".into(),
        br#"{"login":"octocat","method":"device"}"#.to_vec(),
    );
    fake
}

fn answers(fake: &mut Fake, status: u16, body: &str) {
    fake.replies.push(Ok((status, body.into())));
}

fn pass(fake: &mut Fake) -> Option<Work> {
    let work = take(fake).unwrap()?;
    let mut ended = run(fake, work.clone()).unwrap();
    ended.ended_ms = 5_000;
    finish(fake, ended).unwrap();
    Some(work)
}

fn refused<T: core::fmt::Debug>(result: Result<T, Refusal>) -> String {
    match result {
        Err(Refusal::Failed { code } | Refusal::Rejected { code }) => code,
        other => panic!("{other:?}"),
    }
}

fn cloned(fake: &mut Fake) -> (CloneState, Option<String>) {
    let status = clone_status(fake).unwrap();
    (status.state, status.code)
}

#[test]
fn a_loaded_page_is_read_back_with_the_reason_each_repository_cannot_be_cloned() {
    let mut fake = signed_in();
    let empty = repos(&fake, 1).unwrap();
    assert!(empty.items.is_empty() && empty.read_ms.is_none() && !empty.loading);
    load(&mut fake, 1).unwrap();
    load(&mut fake, 1).unwrap();
    assert!(repos(&fake, 1).unwrap().loading);
    answers(&mut fake, 200, PAGE_ONE);
    pass(&mut fake).unwrap();
    assert_eq!(pass(&mut fake), None);
    assert!(fake.asked[0].starts_with("https://api.github.com/user/repos?per_page=50&page=1&"));
    let page = repos(&fake, 1).unwrap();
    assert_eq!(
        (page.read_ms, page.loading, page.more),
        (Some(5_000), false, false)
    );
    let shown: Vec<_> = page
        .items
        .iter()
        .map(|repo| (repo.full_name.as_str(), repo.refused.as_deref()))
        .collect();
    assert_eq!(
        shown,
        vec![
            ("octocat/hello", None),
            ("octocat/.github", Some("github_repo_name_unsupported")),
            ("octocat/huge", Some("github_clone_too_large")),
            ("badowner/x", Some("github_repo_name_unsupported")),
        ]
    );
    assert!(page.items[0].is_private);
}

#[test]
fn a_full_page_of_the_longest_names_fits_and_says_there_is_more() {
    let entry = format!(
        r#"{{"full_name":"{}","private":true,"size":1}}"#,
        "\\\\".repeat(400)
    );
    let mut fake = signed_in();
    load(&mut fake, 1).unwrap();
    answers(
        &mut fake,
        200,
        &format!("[{}]", vec![entry.clone(); 50].join(",")),
    );
    pass(&mut fake).unwrap();
    let page = repos(&fake, 1).unwrap();
    assert_eq!((page.items.len(), page.more), (50, true));
    load(&mut fake, 1).unwrap();
    answers(&mut fake, 200, &format!("[{}]", vec![entry; 51].join(",")));
    pass(&mut fake).unwrap();
    assert_eq!(
        repos(&fake, 1).unwrap().problem.as_deref(),
        Some("github_reply_invalid")
    );
}

#[test]
fn every_way_a_list_fails_has_a_code_and_keeps_what_was_read() {
    let limited = r#"{"message":"API rate limit exceeded for user ID 1."}"#;
    let cases: [(Reply, &str); 8] = [
        (Err("net_unreachable"), "github_unreachable"),
        (Err("net_host_unresolved"), "github_unreachable"),
        (Ok((429, "")), "github_rate_limited"),
        (Ok((403, limited)), "github_rate_limited"),
        (Ok((403, "{}")), "github_access_refused"),
        (Ok((401, "{}")), "github_token_refused"),
        (Ok((502, "")), "github_unreachable"),
        (Ok((200, "{}")), "github_reply_invalid"),
    ];
    let mut fake = signed_in();
    load(&mut fake, 1).unwrap();
    answers(&mut fake, 200, PAGE_ONE);
    pass(&mut fake).unwrap();
    for (reply, code) in cases {
        load(&mut fake, 1).unwrap();
        fake.replies.push(
            reply
                .map(|(status, body)| (status, body.to_string()))
                .map_err(ToString::to_string),
        );
        pass(&mut fake).unwrap();
        let page = repos(&fake, 1).unwrap();
        assert_eq!(page.problem.as_deref(), Some(code));
        assert_eq!((page.items.len(), page.loading), (4, false));
    }
}

#[test]
fn signed_out_and_a_page_out_of_range_are_refused_and_another_account_sees_no_list() {
    let mut fake = Fake::default();
    assert_eq!(refused(repos(&fake, 1)), "github_not_signed_in");
    assert_eq!(refused(load(&mut fake, 1)), "github_not_signed_in");
    assert_eq!(
        refused(start_clone(&mut fake, "a/b")),
        "github_not_signed_in"
    );
    assert!(fake.rows.is_empty());
    let mut fake = signed_in();
    for page in [0, PAGES_MAX + 1] {
        assert_eq!(refused(repos(&fake, page)), "github_repo_page_invalid");
        assert_eq!(refused(load(&mut fake, page)), "github_repo_page_invalid");
    }
    load(&mut fake, 1).unwrap();
    answers(&mut fake, 200, PAGE_ONE);
    pass(&mut fake).unwrap();
    fake.rows.insert(
        "account".into(),
        br#"{"login":"hubot","method":"device"}"#.to_vec(),
    );
    assert!(repos(&fake, 1).unwrap().items.is_empty());
    forget(&mut fake).unwrap();
    assert_eq!(fake.rows.keys().collect::<Vec<_>>(), ["account"]);
}

#[test]
fn an_unsafe_name_is_refused_at_the_verb() {
    let mut fake = signed_in();
    let long = format!("a/{}", "b".repeat(101));
    for name in [
        "a", "a/", "/b", "a/.b", "a/..", "a/b.git", "a/-b", "a/b/c", "a b/c", "-a/b", "a/b?x=1",
        &long,
    ] {
        assert_eq!(
            refused(start_clone(&mut fake, name)),
            "github_repo_name_invalid",
            "{name}"
        );
    }
    assert!(!fake.rows.contains_key("clone"));
}

#[test]
fn a_clone_runs_once_and_says_where_it_went() {
    let mut fake = signed_in();
    assert_eq!(cloned(&mut fake), (CloneState::Idle, None));
    start_clone(&mut fake, "octocat/hello").unwrap();
    assert_eq!(cloned(&mut fake), (CloneState::Running, None));
    assert_eq!(
        refused(start_clone(&mut fake, "octocat/other")),
        "github_clone_busy"
    );
    answers(&mut fake, 200, REPO);
    let work = take(&mut fake).unwrap().unwrap();
    assert_eq!(
        refused(start_clone(&mut fake, "octocat/other")),
        "github_clone_busy"
    );
    let ended = run(&mut fake, work).unwrap();
    finish(&mut fake, ended).unwrap();
    assert_eq!(fake.asked, ["https://api.github.com/repos/octocat/hello"]);
    let status = clone_status(&fake).unwrap();
    assert_eq!(status.state, CloneState::Done);
    assert_eq!(status.full_name.as_deref(), Some("octocat/hello"));
    assert_eq!(status.folder.as_deref(), Some("/home/hello"));
    start_clone(&mut fake, "octocat/other").unwrap();
}

#[test]
fn a_clone_that_cannot_happen_ends_in_its_own_code() {
    let big = r#"{"size":8388609}"#;
    let cases = [
        (200, big, "github_clone_too_large"),
        (404, "{}", "github_repo_not_found"),
        (429, "", "github_rate_limited"),
        (200, "{}", "github_reply_invalid"),
    ];
    for (status, body, code) in cases {
        let mut fake = signed_in();
        start_clone(&mut fake, "octocat/hello").unwrap();
        answers(&mut fake, status, body);
        pass(&mut fake).unwrap();
        assert_eq!(cloned(&mut fake), (CloneState::Stopped, Some(code.into())));
        assert!(fake.clones.is_empty(), "{code}");
    }
    let mut fake = signed_in();
    start_clone(&mut fake, "octocat/hello").unwrap();
    fake.signed_out = true;
    pass(&mut fake).unwrap();
    assert_eq!(cloned(&mut fake).1.as_deref(), Some("github_not_signed_in"));
}

#[test]
fn a_git_that_fails_is_told_apart_from_a_lost_network_and_a_rate_limit() {
    let cases = [
        (Ok((200, REPO)), "github_clone_failed"),
        (Err("net_unreachable"), "github_unreachable"),
        (Ok((429, "")), "github_rate_limited"),
    ];
    for (second, code) in cases {
        let mut fake = signed_in();
        fake.clone_fails = Some("github_clone_failed");
        start_clone(&mut fake, "octocat/hello").unwrap();
        answers(&mut fake, 200, REPO);
        fake.replies.push(
            second
                .map(|(status, body)| (status, body.to_string()))
                .map_err(ToString::to_string),
        );
        pass(&mut fake).unwrap();
        assert_eq!(cloned(&mut fake).1.as_deref(), Some(code));
    }
}

#[test]
fn signing_out_removes_every_page_past_one_never_read() {
    let mut fake = signed_in();
    for page in [2, PAGES_MAX] {
        load(&mut fake, page).unwrap();
        answers(&mut fake, 200, PAGE_ONE);
        pass(&mut fake).unwrap();
    }
    assert!(fake.rows.contains_key("repos/2") && !fake.rows.contains_key("repos/1"));
    forget(&mut fake).unwrap();
    assert!(!fake.rows.keys().any(|key| key.starts_with("repos/")));
}

#[test]
fn a_clone_left_running_is_stopped_at_the_next_take_and_not_run_again() {
    let mut fake = signed_in();
    start_clone(&mut fake, "octocat/hello").unwrap();
    let work = take(&mut fake).unwrap().unwrap();
    assert_eq!(take(&mut fake).unwrap(), None);
    assert_eq!(
        cloned(&mut fake),
        (CloneState::Stopped, Some("github_clone_stopped".into()))
    );
    let late = run(&mut fake, work).unwrap();
    assert_eq!(late.code.as_deref(), Some("github_job_stale"));
    finish(&mut fake, late).unwrap();
    assert_eq!(cloned(&mut fake).1.as_deref(), Some("github_clone_stopped"));
    assert!(fake.clones.is_empty() && fake.asked.is_empty());
}
