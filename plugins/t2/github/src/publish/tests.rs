use alloc::collections::BTreeMap;
use alloc::string::ToString;
use alloc::vec;

use sdk::generated::git_publish::Finding as Found;
use sdk::net::{self, Method};

use super::*;
use crate::create;

const PROJECT: &str = "shop";
const HEAD: &str = "1111111111111111111111111111111111111111";
const COMMIT: &str = "2222222222222222222222222222222222222222";
const NOW_MS: u64 = 1_798_761_599_000;
const NOW: &str = "2026-12-31T23:59:59Z";

#[derive(Clone)]
struct Repo {
    full_name: String,
    id: u64,
    is_private: bool,
    description: String,
    created_at: String,
    branches: Vec<String>,
}

/// What goes wrong with one request, by its method and the end of its path.
#[derive(Clone)]
enum Fault {
    /// GitHub answers this and does nothing.
    Says(u16, &'static str),
    /// GitHub does it and the answer is lost.
    LostAfter,
    /// Nothing reaches GitHub.
    Lost,
    /// GitHub does it and answers this.
    Answers(u16, &'static str),
}

struct Fake {
    rows: BTreeMap<String, Vec<u8>>,
    repos: Vec<Repo>,
    faults: Vec<(Method, &'static str, Fault)>,
    asked: Vec<(Method, String, Option<Json>)>,
    local: Local,
    scan: Scan,
    /// The codes the next commits refuse with.
    commit_refusals: Vec<&'static str>,
    push_refusals: Vec<&'static str>,
    prepared: Vec<(String, bool, Files)>,
    committed: Vec<(Vec<String>, Option<String>, u32)>,
    workflows: bool,
    attached: Vec<String>,
    origin: bool,
}

impl Fake {
    fn new() -> Fake {
        let mut fake = Fake {
            rows: BTreeMap::new(),
            repos: Vec::new(),
            faults: Vec::new(),
            asked: Vec::new(),
            local: Local {
                repository: true,
                history: true,
                branch: Some("main".into()),
                remote: None,
                gitignore: b"*.pem\n".to_vec(),
                workflows: false,
                head: Some(HEAD.into()),
                commits: 3,
                files: vec!["app.txt".into()],
                file_count: Some(1),
                ecosystems: vec!["cargo".into()],
            },
            scan: Scan {
                findings: Vec::new(),
                more: false,
                head: Some(HEAD.into()),
                older: Vec::new(),
                older_count: 0,
            },
            commit_refusals: Vec::new(),
            push_refusals: Vec::new(),
            prepared: Vec::new(),
            committed: Vec::new(),
            workflows: false,
            attached: Vec::new(),
            origin: true,
        };
        fake.sign_in("octo", 7, &["repo", "workflow"]);
        fake
    }

    /// A project with files and no commit.
    fn without_history() -> Fake {
        let mut fake = Fake::new();
        fake.local.history = false;
        fake.local.head = None;
        fake.local.commits = 0;
        fake
    }

    fn sign_in(&mut self, login: &str, user_id: u64, scopes: &[&str]) {
        let value = Json::object([
            ("login", Json::text(login)),
            ("user_id", number(user_id)),
            (
                "scopes",
                Json::list(scopes.iter().map(|scope| Json::text(scope))),
            ),
            ("method", Json::text("device")),
        ]);
        self.rows.insert("account".into(), value.write());
    }

    fn fault(&mut self, method: Method, end: &'static str, fault: Fault) {
        self.faults.push((method, end, fault));
    }

    fn posts(&self) -> usize {
        self.asked
            .iter()
            .filter(|(method, ..)| *method == Method::Post)
            .count()
    }

    fn find_repo(&self, full_name: &str) -> Option<usize> {
        self.repos
            .iter()
            .position(|repo| repo.full_name.eq_ignore_ascii_case(full_name))
    }

    fn make(&mut self, full_name: &str, is_private: bool) -> &mut Repo {
        let id = 100 + self.repos.len() as u64;
        self.repos.push(Repo {
            full_name: full_name.into(),
            id,
            is_private,
            description: String::new(),
            created_at: NOW.into(),
            branches: Vec::new(),
        });
        self.repos.last_mut().unwrap()
    }

    fn body_of(repo: &Repo) -> String {
        let description = match repo.description.is_empty() {
            true => Json::null(),
            false => Json::text(&repo.description),
        };
        let value = Json::object([
            ("full_name", Json::text(&repo.full_name)),
            ("id", number(repo.id)),
            ("private", Json::bool(repo.is_private)),
            ("description", description),
            ("created_at", Json::text(&repo.created_at)),
        ]);
        String::from_utf8(value.write()).unwrap()
    }

    /// What GitHub does with a request that reaches it.
    fn github(&mut self, method: Method, path: &str, body: Option<&Json>) -> (u16, String) {
        let taken =
            r#"{"errors":[{"field":"name","message":"name already exists on this account"}]}"#;
        if method == Method::Post {
            let owner = match path.strip_prefix("orgs/") {
                Some(rest) => rest.trim_end_matches("/repos").to_string(),
                None => "octo".into(),
            };
            let body = body.expect("what to make");
            let full_name = format!("{owner}/{}", text_of(body, "name"));
            if self.find_repo(&full_name).is_some() {
                return (422, taken.into());
            }
            let description = text_of(body, "description");
            let repo = self.make(&full_name, flag(body, "private"));
            repo.description = description;
            return (201, Fake::body_of(repo));
        }
        let path = path.strip_prefix("repos/").unwrap_or(path);
        let (name, branches) = match path.split_once("/branches") {
            Some((name, _)) => (name, true),
            None => (path, false),
        };
        match self.find_repo(name) {
            None => (404, r#"{"message":"Not Found"}"#.into()),
            Some(at) if branches => {
                let names = self.repos[at].branches.iter().map(|name| Json::text(name));
                (200, String::from_utf8(Json::list(names).write()).unwrap())
            }
            Some(at) => (200, Fake::body_of(&self.repos[at])),
        }
    }

    fn shown(&self) -> Publish {
        publish(self, PROJECT).unwrap()
    }

    fn approval(&self) -> Approval {
        let shown = self.shown();
        let plan = shown.plan.expect("a plan");
        Approval {
            account: shown.account.expect("an account"),
            full_name: format!("{}/{}", plan.owner, plan.name),
            is_private: plan.is_private,
            description: plan.description,
            docs: plan.docs,
            sends: shown.sends,
            older: shown.older,
            older_count: shown.older_count,
            lines: shown.lines,
        }
    }

    /// Runs one waiting step. Output: whether there was one.
    fn step(&mut self) -> bool {
        let Some(work) = take(self, NOW_MS).unwrap() else {
            return false;
        };
        let before = self.rows.clone();
        let ended = run(self, work).unwrap();
        assert_eq!(self.rows, before, "a run stores nothing");
        finish(self, ended).unwrap();
        true
    }

    /// Runs every waiting step. Output: where the publish stands and why it stopped.
    fn drain(&mut self) -> (Step, Option<String>) {
        for _ in 0..20 {
            if !self.step() {
                let shown = self.shown();
                assert!(!shown.busy);
                return (shown.step, shown.stopped);
            }
        }
        panic!("the publish never settles");
    }

    fn started(mut self) -> Fake {
        start(&mut self, PROJECT, plan()).unwrap();
        assert_eq!(self.drain(), (Step::Lines, None));
        self
    }

    /// Approves what is shown and runs as far as it goes.
    fn approved(&mut self) -> (Step, Option<String>) {
        let approval = self.approval();
        approve(self, PROJECT, approval).unwrap();
        self.drain()
    }

    fn continued(&mut self) -> (Step, Option<String>) {
        go_on(self, PROJECT).unwrap();
        self.drain()
    }
}

impl Kernel for Fake {
    fn get(&self, key: &str) -> Result<Option<Vec<u8>>, Refusal> {
        Ok(self.rows.get(key).cloned())
    }

    fn put(&mut self, key: &str, value: Vec<u8>) -> Result<(), Refusal> {
        assert!(value.len() <= 32_768, "{key} is over one storage value");
        assert!(key.len() <= 256, "{key} is over one storage key");
        self.rows.insert(key.to_string(), value);
        Ok(())
    }

    fn remove(&mut self, key: &str) -> Result<(), Refusal> {
        self.rows.remove(key);
        Ok(())
    }

    fn put_from_owner(&mut self, _: &str) -> Result<Secret, Refusal> {
        unreachable!("a publish stores no secret")
    }

    fn find(&mut self, _: &str) -> Result<Option<Secret>, Refusal> {
        Ok(Some(Secret::from_kernel(7)))
    }

    fn forget(&mut self, _: Secret) -> Result<(), Refusal> {
        unreachable!("a publish deletes no secret")
    }

    fn request(&mut self, request: net::Request) -> Result<net::Reply, Refusal> {
        assert!(request.bearer.is_some() && request.capture.is_empty());
        let path = request.url.strip_prefix("https://api.github.com/");
        let path = path.expect("only GitHub's own address").to_string();
        let body = request.json.map(|body| json::read(&body).unwrap());
        self.asked
            .push((request.method, path.clone(), body.clone()));
        let at = self
            .faults
            .iter()
            .position(|(method, end, _)| *method == request.method && path.ends_with(end));
        let lost = || Refusal::Failed {
            code: "net_failed".into(),
        };
        let (status, body) = match at.map(|at| self.faults.remove(at).2) {
            None => self.github(request.method, &path, body.as_ref()),
            Some(Fault::Says(status, text)) => (status, text.into()),
            Some(Fault::Lost) => return Err(lost()),
            Some(Fault::LostAfter) => {
                self.github(request.method, &path, body.as_ref());
                return Err(lost());
            }
            Some(Fault::Answers(status, text)) => {
                self.github(request.method, &path, body.as_ref());
                (status, text.into())
            }
        };
        Ok(net::Reply {
            status,
            headers: Vec::new(),
            body: body.into_bytes(),
            captured: Vec::new(),
        })
    }

    fn changed(&mut self) -> Result<(), Refusal> {
        Ok(())
    }
}

fn refusal(codes: &mut Vec<&'static str>) -> Result<(), Refusal> {
    match codes.is_empty() {
        true => Ok(()),
        false => Err(Refusal::Failed {
            code: codes.remove(0).into(),
        }),
    }
}

impl Publisher for Fake {
    fn inspect(&mut self, project: &str, _: bool) -> Result<Local, Refusal> {
        assert_eq!(project, PROJECT);
        Ok(self.local.clone())
    }

    fn scan(&mut self, _: &str, _: &[String], _: bool) -> Result<Scan, Refusal> {
        Ok(self.scan.clone())
    }

    fn prepare(
        &mut self,
        _: &str,
        lines: &str,
        docs: bool,
        files: Files,
    ) -> Result<Vec<String>, Refusal> {
        self.prepared.push((lines.into(), docs, files));
        Ok(vec![".gitignore".into()])
    }

    fn commit(
        &mut self,
        _: &str,
        written: &[String],
        _: bool,
        (head, older): (Option<String>, u32),
        account: &Account,
    ) -> Result<Committed, Refusal> {
        assert_eq!((account.login.as_str(), account.user_id), ("octo", 7));
        refusal(&mut self.commit_refusals)?;
        self.committed.push((written.to_vec(), head, older));
        Ok(Committed {
            branch: "main".into(),
            commit: COMMIT.into(),
            workflows: self.workflows,
        })
    }

    fn push(
        &mut self,
        (owner, name): (&str, &str),
        commit: &str,
        branch: &str,
        _: Secret,
    ) -> Result<(), Refusal> {
        refusal(&mut self.push_refusals)?;
        let at = self
            .find_repo(&format!("{owner}/{name}"))
            .expect("a push goes to a repository that is there");
        let branch = format!("{branch} {commit}");
        if !self.repos[at].branches.contains(&branch) {
            self.repos[at].branches.push(branch);
        }
        Ok(())
    }

    fn attach(
        &mut self,
        project: &str,
        (owner, name): (&str, &str),
        branch: &str,
        commit: &str,
    ) -> Result<bool, Refusal> {
        self.attached
            .push(format!("{project} {owner}/{name} {branch} {commit}"));
        Ok(self.origin)
    }
}

fn plan() -> Plan {
    Plan {
        owner: "octo".into(),
        name: "shop".into(),
        description: "A shop".into(),
        is_private: true,
        docs: false,
    }
}

fn refused<T: core::fmt::Debug>(result: Result<T, Refusal>) -> String {
    match result {
        Err(Refusal::Failed { code } | Refusal::Rejected { code }) => code,
        other => panic!("{other:?}"),
    }
}

fn stop(code: &str) -> Option<String> {
    Some(code.into())
}

#[test]
fn an_approved_publish_makes_one_private_repository_and_pushes_the_checked_commit() {
    let mut fake = Fake::new().started();
    let shown = fake.shown();
    assert!(shown.ready && fake.asked.is_empty() && fake.prepared.is_empty());
    assert_eq!(shown.lines, ".env*\n*.key\n.DS_Store\ntarget/\n");
    assert!(
        shown
            .sends
            .starts_with("All 3 commits of the branch main up to 111111111111")
    );
    assert_eq!(fake.approved(), (Step::Done, None));
    assert_eq!(fake.committed, [(vec![".gitignore".into()], stop(HEAD), 0)]);
    let [repo] = &fake.repos[..] else {
        panic!("one repository");
    };
    assert_eq!(
        (repo.full_name.as_str(), repo.is_private),
        ("octo/shop", true)
    );
    assert_eq!(repo.branches, [format!("main {COMMIT}")]);
    assert_eq!(fake.attached, [format!("shop octo/shop main {COMMIT}")]);
    let (_, path, body) = fake.asked[1].clone();
    let body = body.expect("a body");
    assert_eq!(path, "user/repos");
    for (field, on) in [
        ("private", true),
        ("has_issues", true),
        ("has_wiki", false),
        ("has_projects", false),
        ("allow_squash_merge", true),
        ("allow_merge_commit", false),
        ("allow_rebase_merge", false),
        ("delete_branch_on_merge", true),
        ("allow_auto_merge", false),
        ("auto_init", false),
    ] {
        assert_eq!(
            body.field(field).and_then(Json::as_bool),
            Some(on),
            "{field}"
        );
    }
    assert_eq!(fake.shown().full_name, stop("octo/shop"));
}

#[test]
fn an_organization_gets_the_repository_it_is_asked_for() {
    let mut fake = Fake::new();
    let plan = Plan {
        owner: "acme".into(),
        is_private: false,
        ..plan()
    };
    start(&mut fake, PROJECT, plan).unwrap();
    fake.drain();
    assert_eq!(fake.approved(), (Step::Done, None));
    assert_eq!(fake.asked[1].1, "orgs/acme/repos");
    assert_eq!(fake.repos[0].full_name, "acme/shop");
    assert!(!fake.repos[0].is_private);
}

#[test]
fn nothing_is_written_made_or_sent_when_the_sheet_differs_from_what_was_looked_at() {
    let mut fake = Fake::new();
    fake.scan.older = vec![".crazyagent/state".into()];
    fake.scan.older_count = 1;
    let mut fake = fake.started();
    assert_eq!(fake.shown().older, [".crazyagent/state"]);
    let changes: [fn(&mut Approval); 9] = [
        |shown| shown.account = "other".into(),
        |shown| shown.full_name = "octo/other".into(),
        |shown| shown.is_private = false,
        |shown| shown.description = "Other".into(),
        |shown| shown.docs = true,
        |shown| shown.sends = "Nothing".into(),
        |shown| shown.older.clear(),
        |shown| shown.older_count = 0,
        |shown| shown.older = vec![".crazyagent/other".into()],
    ];
    for (at, change) in changes.iter().enumerate() {
        let mut approval = fake.approval();
        change(&mut approval);
        let code = refused(approve(&mut fake, PROJECT, approval));
        assert_eq!(code, "github_publish_approval_differs", "{at}");
    }
    let mut approval = fake.approval();
    approval.lines = "a\rb".into();
    let code = refused(approve(&mut fake, PROJECT, approval));
    assert_eq!(code, "github_publish_ignore_invalid");
    assert!(!fake.step());
    assert!(fake.asked.is_empty() && fake.prepared.is_empty());
    let mut approval = fake.approval();
    approval.lines = "mine\n".into();
    approve(&mut fake, PROJECT, approval).unwrap();
    assert_eq!(fake.drain(), (Step::Done, None));
    assert_eq!(fake.prepared[0].0, "mine\n");
    assert_eq!(fake.committed[0].2, 1);
}

#[test]
fn an_approval_needs_a_finished_look_and_the_account_it_was_made_for() {
    let mut fake = Fake::new();
    start(&mut fake, PROJECT, plan()).unwrap();
    let approval = fake.approval();
    assert_eq!(refused(approve(&mut fake, PROJECT, approval)), RUNNING);
    fake.drain();
    fake.sign_in("octo", 8, &[]);
    let approval = fake.approval();
    let code = refused(approve(&mut fake, PROJECT, approval));
    assert_eq!(code, "github_publish_other_account");
    fake.sign_in("octo", 7, &[]);
    let approval = fake.approval();
    approve(&mut fake, PROJECT, approval).unwrap();
    fake.sign_in("evil", 9, &[]);
    assert_eq!(
        fake.drain(),
        (Step::Checking, stop("github_publish_other_account"))
    );
    assert!(fake.repos.is_empty() && fake.committed.is_empty());
    fake.rows.remove("account");
    assert_eq!(refused(start(&mut fake, "other", plan())), NOT_SIGNED_IN);
}

#[test]
fn a_name_that_is_taken_is_left_alone_and_another_one_may_be_tried() {
    for early in [true, false] {
        let mut fake = Fake::new();
        let theirs = fake.make("Octo/Shop", true);
        theirs.description = "A shop".into();
        if !early {
            fake.fault(Method::Get, "octo/shop", Fault::Says(404, "{}"));
        }
        let mut fake = fake.started();
        assert_eq!(fake.approved(), (Step::Committed, stop(create::NAME_TAKEN)));
        assert!(fake.repos[0].branches.is_empty(), "pushed into theirs");
        assert_eq!(fake.posts(), usize::from(!early));
        let other = Plan {
            name: "shop-2".into(),
            ..plan()
        };
        start(&mut fake, PROJECT, other).unwrap();
        fake.drain();
        assert_eq!(fake.approved(), (Step::Done, None));
        assert!(fake.repos[0].branches.is_empty());
        assert_eq!(fake.repos[1].full_name, "octo/shop-2");
    }
}

#[test]
fn a_name_that_leads_to_a_renamed_repository_is_taken() {
    let mut fake = Fake::new().started();
    fake.fault(Method::Get, "octo/shop", Fault::Says(301, "{}"));
    assert_eq!(fake.approved(), (Step::Committed, stop(create::NAME_TAKEN)));
    assert_eq!(fake.posts(), 0);
}

#[test]
fn a_refused_create_leaves_no_doubt_and_a_lost_one_is_looked_for_before_the_next() {
    for (status, body, code) in [
        (403, "{}", "github_repo_create_refused"),
        (404, "{}", "github_repo_create_refused"),
        (422, "{}", "github_repo_create_refused"),
        (307, "{}", "github_repo_create_refused"),
        (401, "{}", "github_token_refused"),
        (429, "{}", "github_rate_limited"),
        (
            403,
            r#"{"message":"API rate limit exceeded"}"#,
            "github_rate_limited",
        ),
    ] {
        let mut fake = Fake::new().started();
        fake.fault(Method::Post, "user/repos", Fault::Says(status, body));
        assert_eq!(fake.approved(), (Step::Committed, stop(code)), "{status}");
        assert_eq!(fake.continued(), (Step::Done, None));
        assert_eq!(fake.repos.len(), 1);
    }
    for (fault, code) in [
        (Fault::LostAfter, "github_unreachable"),
        (Fault::Lost, "github_unreachable"),
        (Fault::Answers(502, "oops"), "github_unreachable"),
        (Fault::Answers(201, "not json"), "github_reply_invalid"),
        (Fault::Answers(201, "{}"), "github_reply_invalid"),
    ] {
        let mut fake = Fake::new().started();
        fake.fault(Method::Post, "user/repos", fault);
        assert_eq!(fake.approved(), (Step::Creating, stop(code)));
        let code = refused(start(&mut fake, PROJECT, plan()));
        assert_eq!(code, "github_publish_in_progress");
        assert_eq!(fake.continued(), (Step::Done, None));
        assert_eq!(fake.repos.len(), 1, "one repository");
        assert_eq!(fake.repos[0].branches.len(), 1);
    }
}

#[test]
fn a_repository_found_after_a_lost_answer_is_ours_only_when_it_is_new_empty_and_as_asked() {
    let changes: [fn(&mut Repo); 4] = [
        |repo| repo.created_at = "2026-12-31T23:54:58Z".into(),
        |repo| repo.is_private = false,
        |repo| repo.description = "Theirs".into(),
        |repo| repo.branches.push("main".into()),
    ];
    for (at, change) in changes.iter().enumerate() {
        let mut fake = Fake::new().started();
        fake.fault(Method::Post, "user/repos", Fault::LostAfter);
        fake.approved();
        change(&mut fake.repos[0]);
        let before = fake.repos[0].branches.clone();
        let expected = (Step::Committed, stop(create::NAME_TAKEN));
        assert_eq!(fake.continued(), expected, "{at}");
        assert_eq!(fake.repos[0].branches, before);
    }
}

#[test]
fn a_repository_made_with_another_name_or_visibility_is_never_pushed_to() {
    for (body, code) in [
        (
            r#"{"full_name":"octo/shop","id":5,"private":false}"#,
            "github_repo_visibility_mismatch",
        ),
        (
            r#"{"full_name":"octo/other","id":5,"private":true}"#,
            "github_reply_invalid",
        ),
    ] {
        let mut fake = Fake::new().started();
        fake.fault(Method::Post, "user/repos", Fault::Says(201, body));
        assert_eq!(fake.approved(), (Step::Creating, stop(code)));
        assert!(fake.repos.is_empty() && fake.attached.is_empty());
    }
}

#[test]
fn a_failed_push_names_the_repository_and_goes_on_into_the_same_one() {
    let mut fake = Fake::new().started();
    fake.push_refusals.push("github_push_failed");
    assert_eq!(fake.approved(), (Step::Created, stop("github_push_failed")));
    assert_eq!(fake.shown().full_name, stop("octo/shop"));
    let code = refused(start(&mut fake, PROJECT, plan()));
    assert_eq!(code, "github_publish_in_progress");
    assert_eq!(fake.continued(), (Step::Done, None));
    assert_eq!((fake.repos.len(), fake.posts()), (1, 1));
}

#[test]
fn a_repository_that_was_swapped_before_the_push_gets_nothing() {
    let changes: [fn(&mut Repo); 3] = [
        |repo| repo.id += 1,
        |repo| repo.is_private = false,
        |repo| repo.full_name = "octo/moved".into(),
    ];
    for (at, change) in changes.iter().enumerate() {
        let mut fake = Fake::new().started();
        fake.push_refusals.push("github_push_stopped");
        fake.approved();
        change(&mut fake.repos[0]);
        let (step, code) = fake.continued();
        assert_eq!(step, Step::Created, "{at}");
        let expected = ["github_repo_changed", "github_repo_not_found"];
        assert!(expected.contains(&code.expect("a code").as_str()), "{at}");
        assert!(fake.repos[0].branches.is_empty());
    }
}

#[test]
fn a_commit_no_longer_kept_is_approved_again_and_goes_into_the_same_repository() {
    let mut fake = Fake::new().started();
    fake.push_refusals.push(NOT_KEPT);
    assert_eq!(fake.approved(), (Step::Lines, stop(NOT_KEPT)));
    assert!(fake.shown().ready);
    assert_eq!(fake.shown().full_name, stop("octo/shop"));
    assert_eq!(fake.approved(), (Step::Done, None));
    assert_eq!((fake.repos.len(), fake.posts()), (1, 1));
}

#[test]
fn a_host_that_stops_at_any_step_goes_on_to_one_repository() {
    for ran in [true, false] {
        for stop_at in 0..6 {
            let mut fake = Fake::new();
            start(&mut fake, PROJECT, plan()).unwrap();
            let mut steps = 0;
            for _ in 0..30 {
                if let Some(work) = take(&mut fake, NOW_MS).unwrap() {
                    if steps != stop_at {
                        let ended = run(&mut fake, work).unwrap();
                        finish(&mut fake, ended).unwrap();
                    } else if ran {
                        run(&mut fake, work).unwrap();
                    }
                    steps += 1;
                    continue;
                }
                let shown = fake.shown();
                assert!(!shown.busy);
                match shown.step {
                    Step::Done => break,
                    Step::Lines if shown.ready => {
                        let approval = fake.approval();
                        approve(&mut fake, PROJECT, approval).unwrap();
                    }
                    Step::Lines => recheck(&mut fake, PROJECT).unwrap(),
                    _ => {
                        assert_eq!(shown.stopped, stop(STOPPED), "{stop_at}");
                        go_on(&mut fake, PROJECT).unwrap();
                    }
                }
            }
            assert_eq!(fake.shown().step, Step::Done, "{ran} {stop_at}");
            assert_eq!(fake.repos.len(), 1, "{ran} {stop_at}");
            assert_eq!(fake.repos[0].branches, [format!("main {COMMIT}")]);
        }
    }
}

#[test]
fn a_project_that_changed_since_the_approval_asks_again_and_makes_nothing() {
    for code in [HEAD_MOVED, OLDER_FILES] {
        let mut fake = Fake::new().started();
        fake.commit_refusals.push(code);
        assert_eq!(fake.approved(), (Step::Lines, stop(code)));
        assert!(fake.asked.is_empty() && fake.shown().ready);
        assert_eq!(fake.approved(), (Step::Done, None));
    }
    let mut fake = Fake::new();
    fake.scan.head = stop(COMMIT);
    start(&mut fake, PROJECT, plan()).unwrap();
    assert_eq!(fake.drain(), (Step::Lines, stop(HEAD_MOVED)));
    assert!(!fake.shown().ready);
}

fn secret(path: &str) -> Vec<Found> {
    vec![Found {
        path: path.into(),
        line: 3,
        kind: "token".into(),
    }]
}

#[test]
fn a_secret_in_the_commits_blocks_before_the_owner_is_asked() {
    let mut fake = Fake::new();
    fake.scan.findings = secret("old.txt");
    start(&mut fake, PROJECT, plan()).unwrap();
    assert_eq!(fake.drain(), (Step::Blocked, stop(SECRET_FOUND)));
    assert_eq!(fake.shown().findings[0].path, "old.txt");
    let code = refused(exclude(&mut fake, PROJECT, "old.txt"));
    assert_eq!(code, "github_publish_secret_in_history");
    let approval = fake.approval();
    assert_eq!(refused(approve(&mut fake, PROJECT, approval)), INVALID);
    fake.scan.findings.clear();
    recheck(&mut fake, PROJECT).unwrap();
    assert_eq!(fake.drain(), (Step::Lines, None));
    assert!(fake.shown().findings.is_empty());
}

#[test]
fn a_file_with_a_secret_is_left_out_by_a_line_the_owner_approves() {
    let mut fake = Fake::without_history().started();
    assert_eq!(
        fake.shown().sends,
        "Every file the ignore lines do not leave out, as one commit on the branch main: \
         1 file before the lines below"
    );
    fake.commit_refusals.push(SECRET_FOUND);
    fake.scan.findings = secret("conf/my key.txt");
    assert_eq!(fake.approved(), (Step::Blocked, stop(SECRET_FOUND)));
    for path in ["other.txt", "conf/*", ""] {
        let code = refused(exclude(&mut fake, PROJECT, path));
        assert_eq!(code, "github_publish_exclude_invalid");
    }
    exclude(&mut fake, PROJECT, "conf/my key.txt").unwrap();
    assert_eq!(fake.drain(), (Step::Lines, None));
    assert!(fake.asked.is_empty());
    assert!(fake.shown().lines.ends_with("target/\n/conf/my key.txt\n"));
    assert_eq!(fake.approved(), (Step::Done, None));
    assert!(fake.prepared[1].0.ends_with("/conf/my key.txt\n"));
    assert_eq!(fake.committed[0].1, None);
}

#[test]
fn a_workflow_is_not_sent_with_a_token_that_may_not() {
    for (scopes, step) in [
        (&["repo"][..], Step::Committed),
        (&["repo", "workflow"][..], Step::Done),
        (&[][..], Step::Done),
    ] {
        let mut fake = Fake::new();
        fake.workflows = true;
        fake.sign_in("octo", 7, scopes);
        let mut fake = fake.started();
        let (reached, _) = fake.approved();
        assert_eq!(reached, step, "{scopes:?}");
        assert_eq!(fake.repos.len(), usize::from(step == Step::Done));
    }
}

#[test]
fn a_discarded_publish_names_what_it_left_and_a_pushed_one_stays() {
    let mut fake = Fake::new().started();
    discard(&mut fake, PROJECT).unwrap();
    let shown = fake.shown();
    assert_eq!((shown.step, shown.left), (Step::NotStarted, None));
    assert_eq!(
        refused(discard(&mut fake, PROJECT)),
        "github_publish_not_started"
    );

    let mut fake = Fake::new().started();
    fake.fault(Method::Post, "user/repos", Fault::LostAfter);
    fake.approved();
    discard(&mut fake, PROJECT).unwrap();
    let shown = fake.shown();
    assert_eq!(shown.left, stop("octo/shop"));
    assert_eq!(shown.stopped, stop("github_publish_left_maybe"));

    let mut fake = Fake::new().started();
    fake.push_refusals.push("github_push_failed");
    fake.approved();
    discard(&mut fake, PROJECT).unwrap();
    let shown = fake.shown();
    assert_eq!(shown.left, stop("octo/shop"));
    assert_eq!(shown.stopped, stop("github_publish_left_empty"));
    assert_eq!(fake.repos.len(), 1, "nothing is deleted");
    start(&mut fake, PROJECT, plan()).unwrap();
    assert_eq!(fake.shown().left, None);

    let mut fake = Fake::new().started();
    fake.approved();
    assert_eq!(refused(discard(&mut fake, PROJECT)), INVALID);
    assert_eq!(refused(go_on(&mut fake, PROJECT)), INVALID);
}

#[test]
fn a_kept_origin_is_told_and_a_late_job_changes_nothing() {
    let mut fake = Fake::new().started();
    fake.origin = false;
    let done = (Step::Done, stop("github_publish_origin_kept"));
    assert_eq!(fake.approved(), done);

    let mut fake = Fake::new();
    start(&mut fake, PROJECT, plan()).unwrap();
    let work = take(&mut fake, NOW_MS).unwrap().expect("a look");
    assert_eq!(refused(discard(&mut fake, PROJECT)), RUNNING);
    assert_eq!(take(&mut fake, NOW_MS).unwrap(), None);
    assert_eq!(fake.shown().stopped, stop(STOPPED));
    let ended = run(&mut fake, work).unwrap();
    assert_eq!(ended.code, stop("github_job_stale"));
    let before = fake.rows.clone();
    finish(&mut fake, ended).unwrap();
    assert_eq!(fake.rows, before);
}

#[test]
fn a_plan_github_would_not_take_is_refused_before_anything_runs() {
    let mut fake = Fake::new();
    type Change = fn(&mut Plan);
    let changes: [(Change, &str); 5] = [
        (|plan| plan.name = "..".into(), NAME_INVALID),
        (|plan| plan.name = "a/b".into(), NAME_INVALID),
        (|plan| plan.owner = "-x".into(), NAME_INVALID),
        (
            |plan| plan.description = "a\nb".into(),
            "github_repo_description_invalid",
        ),
        (
            |plan| plan.description = "a".repeat(351),
            "github_repo_description_invalid",
        ),
    ];
    for (change, code) in changes {
        let mut plan = plan();
        change(&mut plan);
        assert_eq!(refused(start(&mut fake, PROJECT, plan)), code);
    }
    for project in ["", "a/b", &"a".repeat(129)] {
        let code = refused(start(&mut fake, project, plan()));
        assert_eq!(code, "github_publish_project_invalid");
    }
    assert_eq!(fake.rows.len(), 1);
}

#[test]
fn long_lists_fit_their_storage_and_the_sheet_and_can_still_be_approved() {
    let mut fake = Fake::new();
    let long = format!("{}/é", "\"".repeat(1022));
    fake.scan.older = vec![long; 64];
    fake.scan.older_count = 900;
    fake.local.files = vec!["f\"".repeat(2000); 64];
    fake.local.file_count = Some(20_000);
    let mut fake = fake.started();
    let shown = fake.shown();
    assert!(!shown.older.is_empty() && !shown.files.is_empty());
    assert!(shown.older.iter().all(|path| path.len() <= PATH_BYTES_MAX));
    assert_eq!((shown.older_count, shown.file_count), (900, Some(20_000)));
    assert_eq!(fake.approved(), (Step::Done, None));
    assert_eq!(fake.committed[0].2, 900);
}

#[test]
fn only_so_many_projects_wait_at_once() {
    let mut fake = Fake::new();
    for at in 0..QUEUED_MAX {
        start(&mut fake, &format!("p{at}"), plan()).unwrap();
    }
    let code = refused(start(&mut fake, PROJECT, plan()));
    assert_eq!(code, "github_publish_busy");
}
