//! The rules GitHub holds as settings of the repository itself.

use alloc::format;
use alloc::vec;
use alloc::vec::Vec;

use sdk::generated::github::RuleStanding;
use sdk::json::Json;
use sdk::net::Method;

use super::{Answer, Pass, Rule, State, body, plain};

/// The repository fields a rule sets: its value when on, the opposite when off, except that
/// every merge method is allowed when squash only is off.
fn fields(rule: Rule, wanted: bool) -> Vec<(&'static str, bool)> {
    match rule {
        Rule::SquashOnly => vec![
            ("allow_squash_merge", true),
            ("allow_merge_commit", !wanted),
            ("allow_rebase_merge", !wanted),
        ],
        Rule::DeleteHeadBranches => vec![("delete_branch_on_merge", wanted)],
        Rule::IssuesOn => vec![("has_issues", wanted)],
        Rule::WikiOff => vec![("has_wiki", !wanted)],
        Rule::ProjectsOff => vec![("has_projects", !wanted)],
        Rule::AutoMergeOff => vec![("allow_auto_merge", !wanted)],
        _ => Vec::new(),
    }
}

/// How a rule held as repository fields reads. Inputs: the rule and the repository. Output:
/// whether it is on, none when GitHub's answer does not say.
pub(super) fn fields_live(rule: Rule, repository: &Json) -> Option<bool> {
    let mut on = true;
    for (field, holds) in fields(rule, true) {
        on &= repository.field(field)?.as_bool()? == holds;
    }
    Some(on)
}

/// The status of a security feature in GitHub's answer for the repository.
pub(super) fn feature<'a>(repository: &'a Json, name: &str) -> Option<&'a str> {
    repository
        .field("security_and_analysis")?
        .field(name)?
        .field("status")?
        .as_text()
}

impl Pass<'_> {
    /// Sends repository fields and checks that GitHub kept each, since an organization's policy
    /// can hold one without refusing the request.
    pub(super) fn fields(&mut self, rule: Rule, wanted: bool) -> Answer {
        let fields = fields(rule, wanted);
        let sent = Json::object(
            fields
                .iter()
                .map(|(name, value)| (*name, Json::bool(*value))),
        );
        let reply = self.ask(Method::Patch, "", Some(&sent))?;
        let repository = match body(&reply)? {
            Ok(repository) => repository,
            Err(state) => return Ok(state),
        };
        let kept = fields
            .iter()
            .find(|(name, value)| repository.field(name).and_then(Json::as_bool) != Some(*value));
        Ok(match kept {
            None => State::applied(),
            Some((name, value)) => {
                let message = format!("GitHub kept {name} from becoming {value}.");
                State::new(RuleStanding::Refused, &message)
            }
        })
    }

    /// Turns a security feature on or off and checks the status GitHub answers with.
    pub(super) fn security(&mut self, name: &str, wanted: bool) -> Answer {
        let status = if wanted { "enabled" } else { "disabled" };
        let feature_status = Json::object([("status", Json::text(status))]);
        let analysis = Json::object([(name, feature_status)]);
        let sent = Json::object([("security_and_analysis", analysis)]);
        let reply = self.ask(Method::Patch, "", Some(&sent))?;
        let repository = match body(&reply)? {
            Ok(repository) => repository,
            Err(state) => return Ok(state),
        };
        Ok(match feature(&repository, name) {
            Some(held) if held == status => State::applied(),
            Some(held) => {
                let message = format!("GitHub kept {name} {}.", plain(held));
                State::new(RuleStanding::Refused, &message)
            }
            None => {
                let message = format!("GitHub did not say whether {name} is now {status}.");
                State::new(RuleStanding::Refused, &message)
            }
        })
    }

    /// Turns a feature GitHub switches with PUT and DELETE on or off.
    pub(super) fn toggle(&mut self, tail: &str, wanted: bool) -> Answer {
        let method = if wanted { Method::Put } else { Method::Delete };
        self.send(method, tail, None, &[204])
    }

    /// Turns GitHub's own code scanning on or off.
    pub(super) fn codeql(&mut self, wanted: bool) -> Answer {
        let state = if wanted {
            "configured"
        } else {
            "not-configured"
        };
        let sent = Json::object([("state", Json::text(state))]);
        self.send(
            Method::Patch,
            "code-scanning/default-setup",
            Some(&sent),
            &[200, 202],
        )
    }
}
