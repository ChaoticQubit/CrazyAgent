use std::fs;

use sdk::Refusal;
use sdk::generated::agents::{Agent, Landing, LandingMode, Provide};

use super::{Case, PLUGIN, git};

const INVALID: &str = "agents_commit_message_invalid";

fn finished(case: &Case) -> Agent {
    let agent = case.start().expect("started");
    case.printed(&agent, "ready");
    agent
}

fn accept(case: &Case, agent: &Agent, message: &str) -> Result<String, Refusal> {
    let tree = case
        .caps
        .diff(PLUGIN, agent.id.clone(), 0)
        .expect("a diff")
        .tree;
    case.caps
        .accept(PLUGIN, agent.id.clone(), tree, message.to_owned())
        .map(|accepted| accepted.commit)
}

/// The messages the page's test reads too: the ones to commit and the ones to refuse.
fn table(key: &str) -> Vec<String> {
    let text = include_str!("../../../../desktop-shell/test/commit-messages.json");
    let parsed: serde_json::Value = serde_json::from_str(text).expect("a table");
    let rows = parsed[key].as_array().expect("rows");
    assert!(!rows.is_empty());
    rows.iter()
        .map(|row| row.as_str().expect("a text").to_owned())
        .collect()
}

fn raw(case: &Case) -> (String, String) {
    let commit = git(&case.project, &["cat-file", "commit", "HEAD"]);
    let (headers, body) = commit.split_once("\n\n").expect("a commit");
    (headers.to_owned(), body.to_owned())
}

#[test]
fn a_message_that_may_not_be_committed_is_refused_before_the_agent_is_stopped() {
    let case = Case::new();
    let agent = finished(&case);
    let before = git(&case.project, &["rev-parse", "HEAD"]);
    let mut bad = table("bad");
    bad.push("x".repeat(4097));
    for message in bad {
        assert_eq!(
            accept(&case, &agent, &message).expect_err("refused"),
            Refusal::Rejected {
                code: INVALID.into()
            },
            "{message:?}"
        );
    }
    assert_eq!(git(&case.project, &["rev-parse", "HEAD"]), before);
    let listed = case.caps.list(PLUGIN, "p1".into(), 0).expect("a list");
    assert_eq!(listed.items[0].state, "running");
}

#[test]
fn the_typed_message_is_committed_as_it_is_with_nothing_added() {
    let case = Case::new();
    let agent = finished(&case);
    let mut good = table("good");
    good.push("x".repeat(4096));
    for mode in [LandingMode::Squash, LandingMode::Merge] {
        let landing = Landing { branch: None, mode };
        case.caps
            .save_landing(PLUGIN, "p1".into(), landing)
            .expect("saved");
        for message in &good {
            let commit = accept(&case, &agent, message).expect("accepted");
            assert_eq!(git(&case.project, &["rev-parse", "HEAD"]), commit);
            let (headers, body) = raw(&case);
            assert_eq!(body.trim_end(), message.trim_end(), "{message:?}");
            let person = |role: &str| {
                let line = headers.lines().find_map(|line| line.strip_prefix(role));
                line.and_then(|line| line.rsplitn(3, ' ').nth(2))
                    .expect("a person")
                    .to_owned()
            };
            assert_eq!(person("author "), "Owner <owner@example.invalid>");
            assert_eq!(person("committer "), person("author "));
            case.caps.undo(PLUGIN, agent.id.clone()).expect("undone");
        }
    }
    assert!(fs::metadata(case.worktree(&agent)).is_ok());
}
