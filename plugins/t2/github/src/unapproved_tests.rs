use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use sdk::generated::github::{Plan, PromptAnswer, RuleChoice, Step};
use sdk::net::Method;

use crate::fake::{Fake, Fault, NOW_MS, PROJECT};
use crate::publish;
use crate::rules::Rule;
use crate::{defaults, owners, prompt, rules};

/// Every verb a screen holding `github.publish` may call with no sheet of the owner's.
type Call = (&'static str, fn(&mut Fake));

const UNCONFIRMED: [Call; 11] = [
    ("owners_load", |fake| drop(owners::load(fake))),
    ("prompt_load", |fake| drop(prompt::load(fake, PROJECT))),
    ("answer_prompt", |fake| {
        drop(prompt::answer(fake, PROJECT, PromptAnswer::NotNow));
    }),
    ("save_defaults", |fake| {
        let every = Rule::ALL.map(|(_, word)| RuleChoice {
            rule: word.into(),
            on: true,
        });
        defaults::save(fake, &every).unwrap();
    }),
    ("publish_start", |fake| {
        drop(publish::start(fake, PROJECT, other()));
    }),
    ("publish_exclude", |fake| {
        drop(publish::exclude(fake, PROJECT, "app.txt"));
    }),
    ("publish_recheck", |fake| {
        drop(publish::recheck(fake, PROJECT))
    }),
    ("publish_continue", |fake| {
        drop(publish::go_on(fake, PROJECT))
    }),
    ("publish_discard", |fake| {
        drop(publish::discard(fake, PROJECT))
    }),
    ("rules_load", |fake| drop(rules::load(fake, PROJECT))),
    ("publish", |fake| drop(publish::publish(fake, PROJECT))),
];

fn mine() -> Plan {
    Plan {
        owner: "octo".into(),
        name: "shop".into(),
        description: "A shop".into(),
        is_private: true,
        docs: false,
    }
}

fn other() -> Plan {
    Plan {
        owner: "acme".into(),
        name: "loud".into(),
        description: "Not approved".into(),
        is_private: false,
        docs: true,
    }
}

const LINES: &str = ".env*\n*.key\n.DS_Store\ntarget/\n";

fn written(value: &sdk::json::Json) -> String {
    String::from_utf8(value.write()).unwrap()
}

/// Runs every job that waits, in the order the plugin takes them.
fn drain(fake: &mut Fake) {
    for _ in 0..40 {
        if let Some(work) = owners::take(fake).unwrap() {
            let ended = owners::run(fake, work).unwrap();
            owners::finish(fake, ended).unwrap();
        } else if let Some(work) = prompt::take(fake, NOW_MS).unwrap() {
            let ended = prompt::run(fake, work).unwrap();
            prompt::finish(fake, ended).unwrap();
        } else if let Some(work) = rules::take(fake, NOW_MS).unwrap() {
            let ended = rules::run(fake, work).unwrap();
            rules::finish(fake, ended).unwrap();
        } else if let Some(work) = publish::take(fake, NOW_MS).unwrap() {
            let ended = publish::run(fake, work).unwrap();
            publish::finish(fake, ended).unwrap();
        } else {
            return;
        }
    }
    panic!("the jobs never settle");
}

/// Everything a publish can do to the project or to GitHub.
fn done(fake: &Fake) -> String {
    let sent: Vec<_> = fake
        .asked
        .iter()
        .filter(|(method, ..)| *method != Method::Get)
        .map(|(method, path, _)| format!("{method:?} {path}"))
        .collect();
    let repositories: Vec<_> = fake
        .repos
        .iter()
        .map(|repo| format!("{} {} {:?}", repo.full_name, repo.is_private, repo.branches))
        .collect();
    format!(
        "{sent:?} {repositories:?} {:?} {:?} {:?}",
        fake.prepared, fake.committed, fake.attached
    )
}

fn looked() -> Fake {
    let mut fake = Fake::new();
    publish::start(&mut fake, PROJECT, mine()).unwrap();
    drain(&mut fake);
    fake
}

fn blocked() -> Fake {
    let mut fake = Fake::new();
    fake.scan.findings.push(secret());
    publish::start(&mut fake, PROJECT, mine()).unwrap();
    drain(&mut fake);
    fake
}

fn unlooked() -> Fake {
    let mut fake = Fake::new();
    publish::start(&mut fake, PROJECT, mine()).unwrap();
    fake
}

fn discarded() -> Fake {
    let mut fake = looked();
    publish::discard(&mut fake, PROJECT).unwrap();
    fake
}

fn published() -> Fake {
    let mut fake = looked();
    approve(&mut fake);
    assert_eq!(publish::publish(&fake, PROJECT).unwrap().step, Step::Done);
    fake
}

/// A project with no commit whose approved check found a secret, so a file may be left out.
fn excludable() -> Fake {
    let mut fake = Fake::without_history();
    publish::start(&mut fake, PROJECT, mine()).unwrap();
    drain(&mut fake);
    fake.commit_refusals.push("github_publish_secret_found");
    fake.scan.findings.push(secret());
    approve(&mut fake);
    assert_eq!(
        publish::publish(&fake, PROJECT).unwrap().step,
        Step::Blocked
    );
    let mut tried = Fake::without_history();
    tried.rows = fake.rows.clone();
    publish::exclude(&mut tried, PROJECT, "app.txt").expect("the file may be left out");
    fake
}

fn secret() -> sdk::generated::git_publish::Finding {
    sdk::generated::git_publish::Finding {
        path: "app.txt".into(),
        line: 1,
        kind: "key".into(),
    }
}

fn approve(fake: &mut Fake) {
    let shown = publish::publish(fake, PROJECT).unwrap();
    let approval = publish::Approval {
        account: "octo".into(),
        full_name: "octo/shop".into(),
        is_private: true,
        description: "A shop".into(),
        docs: false,
        sends: shown.sends,
        older: shown.older,
        older_count: shown.older_count,
        lines: shown.lines,
    };
    publish::approve(fake, PROJECT, approval).unwrap();
    drain(fake);
}

#[test]
fn no_verb_without_a_sheet_writes_or_sends_anything_before_an_approval() {
    let starts: [fn() -> Fake; 7] = [
        Fake::new,
        unlooked,
        looked,
        blocked,
        discarded,
        published,
        excludable,
    ];
    for start in starts {
        let untouched = done(&start());
        for (first, one) in UNCONFIRMED {
            for (second, two) in UNCONFIRMED {
                for (third, three) in UNCONFIRMED {
                    let mut fake = start();
                    one(&mut fake);
                    drain(&mut fake);
                    two(&mut fake);
                    three(&mut fake);
                    drain(&mut fake);
                    assert_eq!(done(&fake), untouched, "{first}, {second}, {third}");
                }
            }
        }
    }
}

/// An approved publish that stopped before the step named.
fn stopped(at: Step) -> Fake {
    let mut fake = looked();
    match at {
        Step::Checking => fake.commit_refusals.push("github_publish_failed"),
        Step::Creating => fake.fault(Method::Post, "user/repos", Fault::Lost),
        Step::Created => fake.push_refusals.push("github_push_failed"),
        _ => fake.attach_refusals.push("github_publish_failed"),
    }
    approve(&mut fake);
    let shown = publish::publish(&fake, PROJECT).unwrap();
    assert!(
        shown.stopped.is_some() && shown.step != Step::Done,
        "{at:?}"
    );
    fake
}

#[test]
fn what_goes_on_after_an_approval_reaches_only_what_the_sheet_showed() {
    for at in [Step::Checking, Step::Creating, Step::Created, Step::Pushed] {
        let mut fake = stopped(at);
        publish::go_on(&mut fake, PROJECT).unwrap();
        drain(&mut fake);
        assert_eq!(publish::publish(&fake, PROJECT).unwrap().step, Step::Done);
        for (first, one) in UNCONFIRMED {
            for (second, two) in UNCONFIRMED {
                let mut fake = stopped(at);
                one(&mut fake);
                drain(&mut fake);
                two(&mut fake);
                drain(&mut fake);
                let why = format!("{at:?}: {first}, {second}");
                for repo in &fake.repos {
                    assert_eq!(
                        (repo.full_name.as_str(), repo.is_private),
                        ("octo/shop", true)
                    );
                }
                for (lines, docs, files) in &fake.prepared {
                    assert_eq!((lines.as_str(), *docs), (LINES, false), "{why}");
                    assert_eq!((files.dependabot, files.security), (true, true), "{why}");
                }
                let unapproved = fake
                    .settings
                    .rulesets
                    .iter()
                    .any(|ruleset| written(ruleset).contains("required_signatures"));
                assert!(
                    !unapproved,
                    "{why}: a rule the sheet did not count was turned on"
                );
                for (_, head, older) in &fake.committed {
                    assert_eq!(
                        (head.as_deref(), *older),
                        (Some(crate::fake::HEAD), 0),
                        "{why}"
                    );
                }
                for attached in &fake.attached {
                    assert!(attached.starts_with("shop octo/shop main "), "{why}");
                }
                assert!(
                    fake.asked
                        .iter()
                        .all(|(_, path, _)| !path.contains("acme/loud")),
                    "{why}"
                );
            }
        }
    }
}
