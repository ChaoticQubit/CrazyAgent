use alloc::vec;

use sdk::generated::git_publish::Finding as Found;
use sdk::net::Method;

use super::*;
use crate::create;
use crate::fake::{COMMIT, Fake, Fault, HEAD, NOW_MS, PROJECT, Repo, SEEN};
use crate::rules::Rule;

impl Fake {
    pub(crate) fn start_publish(&mut self) {
        self.start_named("shop");
    }

    pub(crate) fn start_named(&mut self, name: &str) {
        let plan = Plan {
            name: name.into(),
            ..plan()
        };
        start(self, PROJECT, plan).unwrap();
    }

    pub(crate) fn shown(&self) -> Publish {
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
    pub(crate) fn drain(&mut self) -> (Step, Option<String>) {
        for _ in 0..20 {
            if !self.step() {
                let shown = self.shown();
                assert!(!shown.busy);
                return (shown.step, shown.stopped);
            }
        }
        panic!("the publish never settles");
    }

    pub(crate) fn started(mut self) -> Fake {
        start(&mut self, PROJECT, plan()).unwrap();
        assert_eq!(self.drain(), (Step::Lines, None));
        self
    }

    /// Approves what is shown and runs as far as it goes.
    pub(crate) fn approved(&mut self) -> (Step, Option<String>) {
        let approval = self.approval();
        approve(self, PROJECT, approval).unwrap();
        self.drain()
    }

    pub(crate) fn continued(&mut self) -> (Step, Option<String>) {
        go_on(self, PROJECT).unwrap();
        self.drain()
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
    type Change = fn(&mut Repo);
    let maybe = (Step::Creating, stop("github_repo_maybe_ours"));
    let older = (Step::Committed, stop(create::NAME_TAKEN));
    let changes: [(Change, (Step, Option<String>)); 4] = [
        (
            |repo| repo.created_at = "2026-12-31T23:54:58Z".into(),
            older,
        ),
        (|repo| repo.is_private = false, maybe.clone()),
        (|repo| repo.description = "Theirs".into(), maybe.clone()),
        (|repo| repo.branches.push("main".into()), maybe),
    ];
    for (at, (change, expected)) in changes.into_iter().enumerate() {
        let mut fake = Fake::new().started();
        fake.fault(Method::Post, "user/repos", Fault::LostAfter);
        fake.approved();
        change(&mut fake.repos[0]);
        let before = fake.repos[0].branches.clone();
        assert_eq!(fake.continued(), expected, "{at}");
        assert_eq!(fake.repos[0].branches, before);
        discard(&mut fake, PROJECT).unwrap();
        let left = (expected.0 == Step::Creating).then(|| "octo/shop".into());
        assert_eq!(fake.shown().left, left, "{at}");
    }
}

#[test]
fn a_repository_github_does_not_show_yet_is_not_taken_for_another_ones() {
    let mut fake = Fake::new().started();
    fake.fault(Method::Post, "user/repos", Fault::LostAfter);
    fake.approved();
    for status in [404, 301] {
        fake.fault(Method::Get, "octo/shop", Fault::Says(status, "{}"));
        let maybe = (Step::Creating, stop("github_repo_maybe_ours"));
        assert_eq!(fake.continued(), maybe, "{status}");
    }
    assert_eq!(fake.continued(), (Step::Done, None));
    assert_eq!(fake.repos.len(), 1);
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

#[test]
fn an_approval_holds_for_what_the_look_saw_also_when_it_goes_on_later() {
    let mut fake = Fake::without_history().started();
    fake.commit_refusals.push("github_publish_index_locked");
    let locked = (Step::Checking, stop("github_publish_index_locked"));
    assert_eq!(fake.approved(), locked);
    assert_eq!(fake.seen, [stop(SEEN)]);
    fake.prepare_refusals.push(HEAD_MOVED);
    assert_eq!(fake.continued(), (Step::Lines, stop(HEAD_MOVED)));
    assert_eq!(fake.seen[1], stop(&format!("{SEEN}+")));
    assert!(fake.shown().ready && fake.committed.is_empty() && fake.asked.is_empty());

    let old = fake.approval();
    fake.local.digest = stop("another look at the same number of files");
    recheck(&mut fake, PROJECT).unwrap();
    fake.drain();
    let code = refused(approve(&mut fake, PROJECT, old));
    assert_eq!(code, "github_publish_approval_differs");
}

#[test]
fn files_that_could_not_be_shown_are_looked_at_again_before_they_are_sent() {
    let mut fake = Fake::without_history();
    fake.local.digest = None;
    fake.local.file_count = None;
    let mut fake = fake.started();
    let sends = fake.shown().sends;
    assert!(sends.contains("so you are asked again before anything is sent"));
    fake.local.digest = stop(SEEN);
    assert_eq!(fake.approved(), (Step::Lines, stop(NOT_SEEN)));
    assert!(fake.committed.is_empty() && fake.asked.is_empty());
    assert_eq!(fake.approved(), (Step::Done, None));
}

#[test]
fn a_file_an_earlier_publish_wrote_is_not_sent_by_a_later_one() {
    let mut fake = Fake::new().started();
    fake.writes = vec![".gitignore", "SECURITY.md"];
    fake.commit_refusals.push("github_publish_index_locked");
    fake.approved();
    discard(&mut fake, PROJECT).unwrap();
    fake.writes = vec![".gitignore"];
    let mut fake = fake.started();
    assert_eq!(fake.approved(), (Step::Done, None));
    assert_eq!(fake.committed[0].0, [".gitignore"]);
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
         1 file before the lines below. The mark of the files and their contents as shown is \
         5ee05ee05ee0. Then 24 of the 25 standard rules are turned on for the \
         repository, where GitHub allows them"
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
    assert_eq!(shown.stopped, stop("github_publish_left_maybe_pushed"));
    assert_eq!(fake.repos.len(), 1, "nothing is deleted");
    start(&mut fake, PROJECT, plan()).unwrap();
    assert_eq!(fake.shown().left, None);

    let mut fake = Fake::new().started();
    fake.approved();
    assert_eq!(refused(discard(&mut fake, PROJECT)), INVALID);
    assert_eq!(refused(go_on(&mut fake, PROJECT)), INVALID);
}

/// A publish whose commit is on GitHub while the project does not name the repository yet.
fn pushed_only() -> Fake {
    let mut fake = Fake::new().started();
    let approval = fake.approval();
    approve(&mut fake, PROJECT, approval).unwrap();
    while fake.shown().step != Step::Pushed {
        assert!(fake.step());
    }
    fake
}

#[test]
fn another_account_after_the_push_leaves_a_way_back_and_a_renamed_one_goes_on() {
    let mut fake = pushed_only();
    fake.sign_in("evil", 9, &[]);
    let stopped = (Step::Pushed, stop("github_publish_other_account"));
    assert_eq!(fake.drain(), stopped);
    assert_eq!(fake.continued(), stopped);
    let code = refused(start(&mut fake, PROJECT, plan()));
    assert_eq!(code, "github_publish_in_progress");
    discard(&mut fake, PROJECT).unwrap();
    let shown = fake.shown();
    assert_eq!(
        (shown.step, shown.left),
        (Step::NotStarted, stop("octo/shop"))
    );
    assert_eq!(shown.stopped, stop("github_publish_left_pushed"));
    assert_eq!(shown.full_name, stop("octo/shop"));
    assert!(fake.attached.is_empty());
    start(&mut fake, PROJECT, plan()).unwrap();

    let mut fake = pushed_only();
    fake.sign_in("octo-renamed", 7, &["repo", "workflow"]);
    assert_eq!(fake.drain(), (Step::Done, None));
    let mut fake = Fake::new().started();
    fake.sign_in("octo-renamed", 7, &["repo", "workflow"]);
    assert_eq!(fake.approved(), (Step::Done, None));
}

#[test]
fn a_repository_is_called_empty_only_while_no_push_can_have_reached_it() {
    let maybe = "github_publish_left_maybe_pushed";
    let empty = "github_publish_left_empty";
    for (code, told) in [("github_push_failed", maybe), (NOT_KEPT, empty)] {
        let mut fake = Fake::new().started();
        fake.push_refusals.push(code);
        fake.approved();
        discard(&mut fake, PROJECT).unwrap();
        assert_eq!(fake.shown().stopped, stop(told), "{code}");
    }

    let mut fake = Fake::new().started();
    fake.push_refusals.push("github_push_failed");
    fake.approved();
    fake.push_refusals.push(NOT_KEPT);
    assert_eq!(fake.continued(), (Step::Lines, stop(NOT_KEPT)));
    discard(&mut fake, PROJECT).unwrap();
    assert_eq!(
        fake.shown().stopped,
        stop(maybe),
        "the first push still counts"
    );

    let mut fake = Fake::new().started();
    let approval = fake.approval();
    approve(&mut fake, PROJECT, approval).unwrap();
    while fake.shown().step != Step::Created {
        assert!(fake.step());
    }
    take(&mut fake, NOW_MS).unwrap().expect("the push");
    assert_eq!(take(&mut fake, NOW_MS).unwrap(), None);
    discard(&mut fake, PROJECT).unwrap();
    assert_eq!(fake.shown().stopped, stop(maybe), "a push cut short");

    let mut fake = Fake::new().started();
    let approval = fake.approval();
    approve(&mut fake, PROJECT, approval).unwrap();
    while fake.shown().step != Step::Created {
        assert!(fake.step());
    }
    fake.repos[0].is_private = false;
    assert_eq!(fake.drain(), (Step::Created, stop("github_repo_changed")));
    discard(&mut fake, PROJECT).unwrap();
    assert_eq!(fake.shown().stopped, stop(empty), "stopped before the push");
}

#[test]
fn a_publish_given_up_has_the_copy_of_its_commit_removed_before_another_one_runs() {
    let mut fake = Fake::new().started();
    discard(&mut fake, PROJECT).unwrap();
    assert!(!fake.step(), "nothing was kept");

    let mut fake = Fake::new().started();
    fake.push_refusals.push("github_push_failed");
    fake.approved();
    discard(&mut fake, PROJECT).unwrap();
    start(&mut fake, PROJECT, plan()).unwrap();
    assert!(fake.dropped.is_empty());
    assert!(fake.step());
    assert_eq!(fake.dropped, [COMMIT]);
    assert_eq!(fake.shown().step, Step::Lines);
    assert_eq!(fake.drain(), (Step::Lines, None));
    assert_eq!(fake.dropped, [COMMIT], "once");
}

#[test]
fn a_job_the_host_ended_itself_counts_the_push_and_never_runs_the_removal_twice() {
    let ended = |job: String, project| Ended {
        job,
        project,
        code: Some("github_publish_stopped".into()),
        output: Default::default(),
        ended_ms: NOW_MS,
    };
    let mut fake = Fake::new().started();
    let approval = fake.approval();
    approve(&mut fake, PROJECT, approval).unwrap();
    while fake.shown().step != Step::Created {
        assert!(fake.step());
    }
    let work = take(&mut fake, NOW_MS).unwrap().expect("the push");
    finish(&mut fake, ended(work.job, work.project)).unwrap();
    assert_eq!(fake.shown().stopped, stop("github_publish_stopped"));
    discard(&mut fake, PROJECT).unwrap();
    let told = stop("github_publish_left_maybe_pushed");
    assert_eq!(fake.shown().stopped, told);

    let work = take(&mut fake, NOW_MS).unwrap().expect("the removal");
    finish(&mut fake, ended(work.job, work.project)).unwrap();
    assert_eq!(take(&mut fake, NOW_MS).unwrap(), None);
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

#[test]
fn a_publish_shows_the_rules_it_will_set_whatever_the_defaults_say_later() {
    let mut fake = Fake::new().started();
    let shown = fake.shown().rules;
    assert_eq!(shown.len(), Rule::defaults().len());
    let off = sdk::generated::github::RuleChoice {
        rule: shown[0].clone(),
        on: false,
    };
    crate::defaults::save(&mut fake, &[off]).unwrap();
    assert_eq!(fake.shown().rules, shown);
    assert!(
        fake.shown()
            .sends
            .contains(&format!("Then {} of", shown.len()))
    );
}
