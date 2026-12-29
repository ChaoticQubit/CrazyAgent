use alloc::format;
use alloc::string::ToString;
use alloc::vec;

use sdk::Refusal;
use sdk::generated::github::{RuleReport, Step};

use super::*;
use crate::fake::{Fake, Fault, NOW_MS, PROJECT};
use crate::publish;

const PULL_ON: &str = r#"{"bypass_actors":[],"conditions":{"ref_name":{"exclude":[],"include":["~DEFAULT_BRANCH"]}},"enforcement":"active","name":"CrazyAgent pull requests","rules":[{"parameters":{"dismiss_stale_reviews_on_push":false,"require_code_owner_review":false,"require_last_push_approval":false,"required_approving_review_count":0,"required_review_thread_resolution":false},"type":"pull_request"}],"target":"branch"}"#;

/// The body of a ruleset on the default branch that has one rule.
fn branch_ruleset(name: &str, rule: &str) -> String {
    format!(
        r#"{{"bypass_actors":[],"conditions":{{"ref_name":{{"exclude":[],"include":["~DEFAULT_BRANCH"]}}}},"enforcement":"active","name":"CrazyAgent {name}","rules":[{rule}],"target":"branch"}}"#
    )
}

/// The requests that change something, as `METHOD path body`.
fn sent(fake: &Fake) -> Vec<String> {
    let asked = fake.asked.iter();
    asked
        .filter(|(method, ..)| *method != Method::Get)
        .map(|(method, path, body)| {
            let tail = path.strip_prefix("repos/octo/shop").expect("this one");
            let tail = tail.trim_start_matches('/');
            let body = body.as_ref().map(Json::write).unwrap_or_default();
            let body = String::from_utf8(body).unwrap();
            format!("{method:?} {tail} {body}").trim().to_string()
        })
        .collect()
}

/// A public repository with CI that named one check.
fn public() -> Fake {
    let mut fake = Fake::new();
    fake.make("octo/shop", false);
    fake.settings.workflows = 1;
    fake.settings.checks = vec!["build".into()];
    fake
}

/// Sets one rule. Output: what became of it and the ids of the app's rulesets.
fn set_one(
    fake: &mut Fake,
    rule: Rule,
    on: &[Rule],
    made: BTreeMap<Rule, u64>,
) -> (State, BTreeMap<Rule, u64>) {
    fake.asked.clear();
    let mut pass = Pass::new(fake, "octo/shop", made, None);
    pass.look(100).unwrap();
    let mut states = pass.set(&[rule], on.iter().copied().collect()).unwrap();
    (states.remove(&rule).expect("its state"), pass.made().0)
}

#[test]
fn each_rule_sends_its_own_request_on_and_off() {
    type R = Rule;
    let tags = r#"Post rulesets {"bypass_actors":[],"conditions":{"ref_name":{"exclude":[],"include":["~ALL"]}},"enforcement":"active","name":"CrazyAgent release tags","rules":[{"type":"deletion"},{"type":"non_fast_forward"},{"parameters":{"update_allows_fetch_and_merge":false},"type":"update"}],"target":"tag"}"#;
    let typed = |name, kind| {
        format!(
            "Post rulesets {}",
            branch_ruleset(name, &format!(r#"{{"type":"{kind}"}}"#))
        )
    };
    let checks = r#"{"parameters":{"required_status_checks":[{"context":"build"}],"strict_required_status_checks_policy":false},"type":"required_status_checks"}"#;
    let gone = "Delete rulesets/41".to_string();
    let text = |text: &str| text.to_string();
    let table: Vec<(Rule, Vec<String>, Vec<String>)> = vec![
        (
            R::SquashOnly,
            vec![text(
                r#"Patch  {"allow_merge_commit":false,"allow_rebase_merge":false,"allow_squash_merge":true}"#,
            )],
            vec![text(
                r#"Patch  {"allow_merge_commit":true,"allow_rebase_merge":true,"allow_squash_merge":true}"#,
            )],
        ),
        (
            R::DeleteHeadBranches,
            vec![text(r#"Patch  {"delete_branch_on_merge":true}"#)],
            vec![text(r#"Patch  {"delete_branch_on_merge":false}"#)],
        ),
        (
            R::IssuesOn,
            vec![text(r#"Patch  {"has_issues":true}"#)],
            vec![text(r#"Patch  {"has_issues":false}"#)],
        ),
        (
            R::WikiOff,
            vec![text(r#"Patch  {"has_wiki":false}"#)],
            vec![text(r#"Patch  {"has_wiki":true}"#)],
        ),
        (
            R::ProjectsOff,
            vec![text(r#"Patch  {"has_projects":false}"#)],
            vec![text(r#"Patch  {"has_projects":true}"#)],
        ),
        (
            R::AutoMergeOff,
            vec![text(r#"Patch  {"allow_auto_merge":false}"#)],
            vec![text(r#"Patch  {"allow_auto_merge":true}"#)],
        ),
        (
            R::PullRequest,
            vec![format!("Post rulesets {PULL_ON}")],
            vec![gone.clone()],
        ),
        (R::ConversationResolution, vec![], vec![]),
        (
            R::NoForcePush,
            vec![typed("no force push", "non_fast_forward")],
            vec![gone.clone()],
        ),
        (
            R::NoDeletion,
            vec![typed("no branch deletion", "deletion")],
            vec![gone.clone()],
        ),
        (
            R::LinearHistory,
            vec![typed("linear history", "required_linear_history")],
            vec![gone.clone()],
        ),
        (
            R::RequiredChecks,
            vec![format!(
                "Post rulesets {}",
                branch_ruleset("required checks", checks)
            )],
            vec![gone.clone()],
        ),
        (
            R::SignedCommits,
            vec![typed("signed commits", "required_signatures")],
            vec![gone.clone()],
        ),
        (R::TagProtection, vec![text(tags)], vec![gone]),
        (
            R::DependabotAlerts,
            vec![text("Put vulnerability-alerts")],
            vec![text("Delete vulnerability-alerts")],
        ),
        (
            R::DependabotSecurityUpdates,
            vec![],
            vec![text("Delete automated-security-fixes")],
        ),
        (
            R::SecretScanning,
            vec![text(
                r#"Patch  {"security_and_analysis":{"secret_scanning":{"status":"enabled"}}}"#,
            )],
            vec![text(
                r#"Patch  {"security_and_analysis":{"secret_scanning":{"status":"disabled"}}}"#,
            )],
        ),
        (
            R::PushProtection,
            vec![],
            vec![text(
                r#"Patch  {"security_and_analysis":{"secret_scanning_push_protection":{"status":"disabled"}}}"#,
            )],
        ),
        (
            R::PrivateVulnerabilityReporting,
            vec![text("Put private-vulnerability-reporting")],
            vec![text("Delete private-vulnerability-reporting")],
        ),
        (
            R::ActionsVerifiedOnly,
            vec![
                text(r#"Put actions/permissions {"allowed_actions":"selected","enabled":true}"#),
                text(
                    r#"Put actions/permissions/selected-actions {"github_owned_allowed":true,"patterns_allowed":[],"verified_allowed":true}"#,
                ),
            ],
            vec![text(
                r#"Put actions/permissions {"allowed_actions":"all","enabled":true}"#,
            )],
        ),
        (
            R::ActionsReadOnlyToken,
            vec![text(
                r#"Put actions/permissions/workflow {"can_approve_pull_request_reviews":false,"default_workflow_permissions":"read"}"#,
            )],
            vec![text(
                r#"Put actions/permissions/workflow {"can_approve_pull_request_reviews":false,"default_workflow_permissions":"write"}"#,
            )],
        ),
        (
            R::ActionsOutsidePrApproval,
            vec![text(
                r#"Put actions/permissions/fork-pr-contributor-approval {"approval_policy":"all_external_contributors"}"#,
            )],
            vec![text(
                r#"Put actions/permissions/fork-pr-contributor-approval {"approval_policy":"first_time_contributors"}"#,
            )],
        ),
        (
            R::CodeqlDefaultSetup,
            vec![text(
                r#"Patch code-scanning/default-setup {"state":"configured"}"#,
            )],
            vec![text(
                r#"Patch code-scanning/default-setup {"state":"not-configured"}"#,
            )],
        ),
    ];
    assert_eq!(table.len() + 2, Rule::ALL.len(), "two rules are files");
    for (rule, on, off) in table {
        let mut fake = public();
        let (state, made) = set_one(&mut fake, rule, &[rule], BTreeMap::new());
        assert_eq!(sent(&fake), on, "{rule:?} on");
        let needs = on.is_empty();
        assert_eq!(
            state.standing == RuleStanding::NotApplicable,
            needs,
            "{rule:?} {state:?}"
        );
        let (state, made) = set_one(&mut fake, rule, &[], made);
        assert_eq!(sent(&fake), off, "{rule:?} off");
        assert!(state.is_applied() && made.is_empty(), "{rule:?} {state:?}");
    }
    let mut fake = public();
    let (_, made) = set_one(
        &mut fake,
        R::PullRequest,
        &[R::PullRequest],
        BTreeMap::new(),
    );
    let both = [R::PullRequest, R::ConversationResolution];
    let (state, _) = set_one(&mut fake, R::ConversationResolution, &both, made);
    assert!(state.is_applied());
    let resolved = PULL_ON.replace(r#"resolution":false"#, r#"resolution":true"#);
    assert_eq!(sent(&fake), [format!("Put rulesets/41 {resolved}")]);
    for (rule, need, path) in [
        (
            R::DependabotSecurityUpdates,
            R::DependabotAlerts,
            "Put automated-security-fixes",
        ),
        (
            R::PushProtection,
            R::SecretScanning,
            r#"Patch  {"security_and_analysis":{"secret_scanning_push_protection":{"status":"enabled"}}}"#,
        ),
    ] {
        let (state, _) = set_one(&mut fake, rule, &[rule, need], BTreeMap::new());
        assert!(state.is_applied());
        assert_eq!(sent(&fake), [path]);
    }
}

#[test]
fn a_refused_rule_shows_what_github_said_and_the_rest_are_still_tried() {
    let mut fake = public();
    fake.settings.refuses = Some(r#"{"message":"Upgrade to\nGitHub Pro\u202e to enable this."}"#);
    let mut pass = Pass::new(&mut fake, "octo/shop", BTreeMap::new(), None);
    pass.look(100).unwrap();
    let every: Vec<Rule> = Rule::ALL.into_iter().map(|(rule, _)| rule).collect();
    let states = pass.set(&every, Rule::defaults()).unwrap();
    assert_eq!(states.len(), 23);
    for (rule, state) in states {
        let refused = rule != Rule::SignedCommits;
        assert_eq!(state.standing == RuleStanding::Refused, refused, "{rule:?}");
        if refused {
            assert_eq!(state.message, "Upgrade to GitHub Pro  to enable this.");
        }
    }
    let long = "\u{e9}".repeat(400);
    assert!(plain(&long).len() <= MESSAGE_BYTES_MAX);
}

impl Fake {
    fn report(&self) -> RuleReport {
        rules(self, PROJECT).unwrap()
    }

    fn one(&self, rule: &str) -> (Option<bool>, RuleStanding, String) {
        let found = self.report().rules.into_iter().find(|one| one.rule == rule);
        let found = found.expect("the rule is shown");
        (found.on, found.state, found.message.unwrap_or_default())
    }

    /// Runs the one waiting job on the rules.
    fn rule_job(&mut self) {
        let work = take(self, NOW_MS).unwrap().expect("a job");
        assert!(self.report().loading);
        let before = self.rows.clone();
        let mut ended = run(self, work).unwrap();
        assert_eq!(self.rows, before, "a run stores nothing");
        ended.ended_ms = 5;
        finish(self, ended).unwrap();
        assert!(!self.report().loading);
    }

    fn change(&mut self, rule: &str, on: bool) {
        self.asked.clear();
        set(self, PROJECT, rule, on).unwrap();
        self.rule_job();
    }
}

fn published() -> Fake {
    let mut fake = Fake::new().started();
    assert_eq!(fake.approved(), (Step::Done, None));
    fake
}

fn code<T: core::fmt::Debug>(result: Result<T, Refusal>) -> String {
    match result {
        Err(Refusal::Failed { code } | Refusal::Rejected { code }) => code,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_publish_sets_the_chosen_rules_and_shows_them_as_github_holds_them() {
    let fake = published();
    let report = fake.report();
    assert_eq!(report.full_name.as_deref(), Some("octo/shop"));
    assert!(report.is_private && !report.loading && report.problem.is_none());
    let order: Vec<_> = report.rules.iter().map(|one| one.rule.as_str()).collect();
    assert_eq!(order, Rule::ALL.map(|(_, word)| word));
    let expected = |rule: &str| match rule {
        "signed_commits" => (Some(false), RuleStanding::Applied),
        "required_checks"
        | "private_vulnerability_reporting"
        | "actions_outside_pr_approval"
        | "dependabot_version_updates"
        | "security_policy" => (Some(false), RuleStanding::NotApplicable),
        _ => (Some(true), RuleStanding::Applied),
    };
    for one in &report.rules {
        assert_eq!((one.on, one.state), expected(&one.rule), "{one:?}");
        assert_eq!(one.message.is_some(), one.state != RuleStanding::Applied);
    }
    assert_eq!(fake.settings.rulesets.len(), 5);
}

#[test]
fn a_rule_reads_as_it_is_and_not_as_asked() {
    let mut fake = Fake::new().started();
    fake.settings.held.insert("has_wiki");
    fake.fault(Method::Patch, "default-setup", Fault::Says(202, "{}"));
    fake.fault(Method::Put, "vulnerability-alerts", Fault::Says(204, ""));
    fake.settings.workflows = 1;
    assert_eq!(fake.approved(), (Step::Done, None));
    let held = "GitHub kept has_wiki from becoming false.";
    assert_eq!(
        fake.one("wiki_off"),
        (Some(false), RuleStanding::Refused, held.into())
    );
    for rule in ["codeql_default_setup", "dependabot_alerts"] {
        let shown = (Some(false), RuleStanding::Waiting, NOT_YET.into());
        assert_eq!(fake.one(rule), shown);
    }
    assert_eq!(fake.one("required_checks").1, RuleStanding::Waiting);
    fake.settings.checks = vec!["build".into(), "a\u{202e}b".into()];
    load(&mut fake, PROJECT).unwrap();
    fake.asked.clear();
    fake.rule_job();
    assert!(sent(&fake).is_empty(), "a read changes nothing");
    assert_eq!(fake.one("required_checks").0, Some(false));
    assert_eq!(fake.report().checks, ["a b", "build"]);
    fake.change("required_checks", true);
    assert_eq!(
        fake.one("required_checks"),
        (Some(true), RuleStanding::Applied, String::new())
    );
    fake.fault(Method::Get, "vulnerability-alerts", Fault::Says(500, "{}"));
    load(&mut fake, PROJECT).unwrap();
    fake.rule_job();
    let unread = (None, RuleStanding::Refused, "GitHub answered 500.".into());
    assert_eq!(fake.one("dependabot_alerts"), unread);
}

#[test]
fn one_change_sends_one_request_and_a_refused_one_is_not_kept_as_wanted() {
    let mut fake = published();
    fake.change("wiki_off", false);
    assert_eq!(sent(&fake), [r#"Patch  {"has_wiki":true}"#]);
    assert_eq!(fake.one("wiki_off").0, Some(false));
    fake.settings.refuses = Some(r#"{"message":"No."}"#);
    fake.change("conversation_resolution", false);
    let shown = (Some(true), RuleStanding::Refused, "No.".into());
    assert_eq!(fake.one("conversation_resolution"), shown);
    fake.settings.refuses = None;
    fake.change("pull_request", false);
    assert_eq!(
        fake.one("conversation_resolution").1,
        RuleStanding::NotApplicable
    );
    fake.change("pull_request", true);
    assert_eq!(
        fake.one("conversation_resolution").0,
        Some(true),
        "still wanted"
    );
    for (rule, why) in [
        ("other", "github_rule_unknown"),
        ("security_policy", "github_rule_is_a_file"),
    ] {
        assert_eq!(code(set(&mut fake, PROJECT, rule, true)), why);
    }
    assert_eq!(
        code(set(&mut fake, "other", "wiki_off", true)),
        "github_rules_not_published"
    );
    set(&mut fake, PROJECT, "wiki_off", true).unwrap();
    assert_eq!(
        code(set(&mut fake, PROJECT, "issues_on", true)),
        "github_rules_busy"
    );
}

#[test]
fn what_the_owner_set_on_github_stays_and_a_ruleset_of_someone_else_is_left_alone() {
    let mut fake = published();
    let ours = |fake: &Fake| {
        let named = |one: &&Json| text_of(one, "name") == "CrazyAgent pull requests";
        fake.settings.rulesets.iter().find(named).unwrap().clone()
    };
    let bypass = Json::list([Json::object([("actor_id", Json::number(5))])]);
    let rules = json::read(br#"[{"type":"creation"},{"type":"pull_request","parameters":{"required_approving_review_count":2,"required_review_thread_resolution":true}}]"#);
    let edited = ours(&fake)
        .with("bypass_actors", bypass.clone())
        .with("rules", rules.unwrap());
    let at = fake
        .settings
        .rulesets
        .iter()
        .position(|one| *one == ours(&fake))
        .unwrap();
    fake.settings.rulesets[at] = edited;
    fake.change("conversation_resolution", false);
    let after = ours(&fake);
    assert_eq!(after.field("bypass_actors"), Some(&bypass));
    let rules = String::from_utf8(after.field("rules").unwrap().write()).unwrap();
    assert_eq!(
        rules,
        r#"[{"type":"creation"},{"parameters":{"required_approving_review_count":2,"required_review_thread_resolution":false},"type":"pull_request"}]"#
    );
    let theirs = Json::object([("name", Json::text("CrazyAgent signed commits"))]);
    fake.settings.add_ruleset(&theirs);
    let before = fake.settings.rulesets.clone();
    for on in [true, false] {
        fake.change("signed_commits", on);
        assert_eq!(fake.settings.rulesets, before);
        let shown = fake.one("signed_commits");
        assert_eq!((shown.0, shown.1), (Some(false), RuleStanding::Refused));
    }
}

#[test]
fn a_lost_answer_or_a_stop_makes_no_second_ruleset() {
    for lost in [
        Fault::LostAfter,
        Fault::Answers(502, "oops"),
        Fault::Answers(201, "{}"),
    ] {
        let mut fake = Fake::new().started();
        fake.fault(Method::Post, "rulesets", lost);
        if fake.approved().0 == Step::Pushed {
            assert_eq!(fake.report().problem.as_deref(), Some("github_unreachable"));
            assert_eq!(fake.continued(), (Step::Done, None));
        } else {
            fake.change("pull_request", true);
        }
        assert_eq!(fake.settings.rulesets.len(), 5);
        assert_eq!(fake.one("pull_request").0, Some(true));
    }
    let mut fake = published();
    set(&mut fake, PROJECT, "signed_commits", true).unwrap();
    let work = take(&mut fake, NOW_MS).unwrap().expect("a job");
    run(&mut fake, work).unwrap();
    assert_eq!(fake.settings.rulesets.len(), 6);
    fake.fault(Method::Get, "octo/shop", Fault::Lost);
    fake.rule_job();
    assert_eq!(fake.report().problem.as_deref(), Some("github_unreachable"));
    fake.change("signed_commits", true);
    assert_eq!(fake.settings.rulesets.len(), 6);
    assert_eq!(fake.one("signed_commits").0, Some(true));

    let mut fake = published();
    fake.settings.made_at = "2026-12-31T23:50:00Z";
    let older = Json::object([("name", Json::text("CrazyAgent signed commits"))]);
    fake.settings.add_ruleset(&older);
    set(&mut fake, PROJECT, "signed_commits", true).unwrap();
    let work = take(&mut fake, NOW_MS).unwrap().expect("a job");
    run(&mut fake, work).unwrap();
    fake.rule_job();
    assert!(fake.one("signed_commits").2.contains("did not make"));
}

#[test]
fn rules_that_cannot_be_set_now_keep_the_push_and_can_be_gone_on_with() {
    for (fault, why) in [
        (Fault::Lost, "github_unreachable"),
        (Fault::Says(401, "{}"), "github_token_refused"),
        (Fault::Says(429, "{}"), "github_rate_limited"),
        (
            Fault::Says(
                403,
                r#"{"message":"You have exceeded a secondary rate limit"}"#,
            ),
            "github_rate_limited",
        ),
    ] {
        let mut fake = Fake::new().started();
        fake.fault(Method::Put, "vulnerability-alerts", fault);
        assert_eq!(fake.approved(), (Step::Pushed, Some(why.into())));
        assert_eq!(fake.report().problem.as_deref(), Some(why));
        assert_eq!(fake.repos[0].branches.len(), 1);
        assert_eq!(fake.continued(), (Step::Done, None));
        assert_eq!((fake.posts(), fake.settings.rulesets.len()), (1, 5));
        assert_eq!(fake.attached.len(), 1);
    }
    let mut fake = Fake::new().started();
    fake.fault(Method::Put, "vulnerability-alerts", Fault::Lost);
    fake.approved();
    fake.start_publish();
    assert_eq!(fake.drain(), (Step::Lines, None), "the push is done");
    let mut fake = Fake::new().started();
    fake.fault(Method::Put, "vulnerability-alerts", Fault::Says(307, "{}"));
    assert_eq!(fake.approved(), (Step::Done, None));
    assert_eq!(fake.one("dependabot_alerts").1, RuleStanding::Refused);
}

#[test]
fn only_the_repository_the_publish_made_and_its_account_are_acted_on() {
    let mut fake = published();
    fake.repos[0].id = 900;
    fake.change("wiki_off", false);
    assert!(sent(&fake).is_empty());
    assert_eq!(
        fake.report().problem.as_deref(),
        Some("github_repo_changed")
    );
    assert_eq!(fake.one("wiki_off").0, Some(true), "as last read");
    fake.repos[0].id = 100;
    fake.sign_in("evil", 9, &[]);
    fake.change("wiki_off", false);
    assert!(fake.asked.is_empty());
    let problem = fake.report().problem;
    assert_eq!(problem.as_deref(), Some("github_publish_other_account"));
}

#[test]
fn the_rules_chosen_before_a_publish_are_the_ones_it_sets() {
    let mut fake = Fake::new();
    let off = |rule: &str| sdk::generated::github::RuleChoice {
        rule: rule.into(),
        on: false,
    };
    let choices = ["security_policy", "wiki_off", "pull_request"].map(off);
    crate::defaults::save(&mut fake, &choices).unwrap();
    let mut fake = fake.started();
    assert!(fake.shown().sends.ends_with(
        "21 of the 25 standard rules are turned on for the repository, where GitHub allows them"
    ));
    crate::defaults::save(&mut fake, &[off("issues_on")]).unwrap();
    assert_eq!(fake.approved(), (Step::Done, None));
    let files = fake.prepared[0].2;
    assert_eq!((files.dependabot, files.security), (true, false));
    assert_eq!(fake.one("wiki_off").0, Some(false));
    assert_eq!(fake.one("pull_request").0, Some(false));
    assert_eq!(fake.one("issues_on").0, Some(true));
}

#[test]
fn the_longest_answers_fit_the_storage() {
    let mut fake = published();
    let long = format!(r#"{{"message":"{}"}}"#, r#"\""#.repeat(5000));
    let long: &'static str = alloc::boxed::Box::leak(long.into_boxed_str());
    fake.settings.workflows = 1;
    fake.settings.checks = (0..100)
        .map(|at| format!("{at:03}{}", "\"".repeat(252)))
        .collect();
    for tail in [
        "vulnerability-alerts",
        "workflow",
        "default-setup",
        "permissions",
    ] {
        fake.fault(Method::Get, tail, Fault::Says(403, long));
    }
    load(&mut fake, PROJECT).unwrap();
    fake.rule_job();
    assert_eq!(fake.report().checks.len(), crate::CHECKS_MAX);
    assert_eq!(fake.one("dependabot_alerts").2.len(), MESSAGE_BYTES_MAX);
    assert!(publish::publish(&fake, PROJECT).is_ok());
}

#[test]
fn a_read_between_a_lost_answer_and_the_next_try_still_knows_the_ruleset() {
    let mut fake = published();
    fake.fault(Method::Post, "rulesets", Fault::LostAfter);
    fake.change("signed_commits", true);
    assert_eq!(fake.report().problem.as_deref(), Some("github_unreachable"));
    load(&mut fake, PROJECT).unwrap();
    fake.rule_job();
    assert_eq!(
        fake.one("signed_commits").0,
        Some(true),
        "as GitHub holds it"
    );
    fake.change("signed_commits", true);
    assert_eq!(fake.one("signed_commits").1, RuleStanding::Applied);
    assert_eq!(fake.settings.rulesets.len(), 6);

    let mut fake = Fake::new().started();
    fake.fault(Method::Post, "rulesets", Fault::LostAfter);
    assert_eq!(fake.approved().0, Step::Pushed);
    load(&mut fake, PROJECT).unwrap();
    fake.rule_job();
    assert_eq!(fake.continued(), (Step::Done, None));
    assert_eq!(fake.one("pull_request").0, Some(true));
    assert_eq!(fake.settings.rulesets.len(), 5);
}

#[test]
fn going_on_keeps_a_rule_the_owner_changed_while_the_publish_was_stopped() {
    let mut fake = Fake::new().started();
    fake.fault(Method::Put, "vulnerability-alerts", Fault::Lost);
    let stopped = (Step::Pushed, Some("github_unreachable".into()));
    assert_eq!(fake.approved(), stopped);
    fake.change("wiki_off", false);
    assert_eq!(fake.one("wiki_off").0, Some(false));
    assert!(fake.settings.fields["has_wiki"]);
    assert_eq!(fake.continued(), (Step::Done, None));
    assert_eq!(fake.one("wiki_off").0, Some(false));
    assert!(fake.settings.fields["has_wiki"]);
    assert_eq!(fake.one("dependabot_alerts").0, Some(true));
    assert_eq!(fake.one("pull_request").0, Some(true));
}

#[test]
fn a_new_publish_takes_the_place_of_the_first_repository_only_once_it_has_its_own() {
    let mut fake = published();
    fake.start_publish();
    let name = |fake: &Fake| fake.report().full_name;
    let first = Some("octo/shop".to_string());
    assert_eq!(name(&fake), first);
    fake.change("wiki_off", false);
    fake.drain();
    assert_eq!(fake.one("wiki_off").0, Some(false));
    publish::discard(&mut fake, PROJECT).unwrap();
    assert_eq!(name(&fake), first);
    assert_eq!(fake.shown().full_name, first);
    assert!(publish::recorded(&fake, PROJECT).unwrap());
    fake.change("wiki_off", true);
    assert_eq!(fake.one("wiki_off").0, Some(true));

    fake.start_named("shop-2");
    fake.drain();
    fake.push_refusals.push("github_push_failed");
    assert_eq!(fake.approved().0, Step::Created);
    assert_eq!(name(&fake), first);
    assert_eq!(fake.continued(), (Step::Done, None));
    assert_eq!(name(&fake), Some("octo/shop-2".into()));
}
