//! Reading how a repository's rules stand on GitHub. Nothing here changes anything there.

use alloc::collections::BTreeSet;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use sdk::generated::github::RuleStanding;
use sdk::json::{self, Json};
use sdk::net::{self, Method};

use super::repo::{feature, fields_live};
use super::rulesets::{NO_CI, WAITING};
use super::{
    Ci, FILE, NEEDS_PULL_REQUESTS, NO_OUTSIDE, PUBLIC_ONLY, Pass, Rule, State, body, refused,
};
use crate::account::{number_of, text_of};
use crate::create::CHANGED;
use crate::repos::{REPLY_INVALID, status_code};

const BRANCH_BYTES_MAX: usize = 255;
const CHECK_RUNS_MAX: usize = 100;

/// How one rule stands on GitHub: whether it is on, none when GitHub does not say, and why it
/// is not as wished.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Seen {
    pub(crate) on: Option<bool>,
    pub(crate) state: State,
}

/// A repository as its rules need it, read once before a pass sets or shows any.
pub(crate) struct Facts {
    repository: Json,
    pub(crate) is_private: bool,
    /// The names the last CI run reported.
    pub(crate) checks: Vec<String>,
    /// GitHub's refusal to show the CI.
    refused: Option<State>,
}

/// Reads a setting from a 200. Inputs: the reply and how to pick the switch from its JSON.
pub(super) fn said(
    reply: &net::Reply,
    pick: impl FnOnce(&Json) -> Option<bool>,
) -> (Option<bool>, State) {
    if reply.status != 200 {
        return (None, refused(reply));
    }
    match json::read(&reply.body).ok().as_ref().and_then(pick) {
        Some(on) => (Some(on), State::applied()),
        None => (None, State::unshown()),
    }
}

/// One segment of an address, with every byte that is not plain escaped.
fn segment(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        match byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            true => out.push(char::from(byte)),
            false => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// Reads every rule. Inputs: a pass that [`Pass::look`] has filled and what it found. Output:
/// one entry a rule, in order, or the code that ended the pass.
pub(crate) fn read(pass: &mut Pass<'_>, facts: &Facts) -> Result<Vec<(Rule, Seen)>, String> {
    let mut rules: Vec<(Rule, Seen)> = Vec::with_capacity(Rule::ALL.len());
    for (rule, _) in Rule::ALL {
        let (on, state) = match rules.last() {
            Some((Rule::PullRequest, pull)) => pass.resolution(&pull.clone())?,
            _ => pass.live(rule, facts)?,
        };
        rules.push((rule, Seen { on, state }));
    }
    Ok(rules)
}

impl Pass<'_> {
    /// Reads the repository and its CI, which setting and showing rules depend on. Input: the
    /// id the repository must have. Output: what was read, or a fixed code, `github_repo_changed`
    /// when another repository has the name now.
    pub(crate) fn look(&mut self, id: u64) -> Result<Facts, String> {
        self.listed = None;
        let reply = self.ask(Method::Get, "", None)?;
        if reply.status != 200 {
            return Err(status_code(&reply).into());
        }
        let repository = json::read(&reply.body).map_err(|_| REPLY_INVALID)?;
        if number_of(&repository, "id") != id {
            return Err(CHANGED.into());
        }
        let is_private = repository.field("private").and_then(Json::as_bool);
        self.is_private = is_private.ok_or(REPLY_INVALID)?;
        let branch = text_of(&repository, "default_branch");
        if branch.is_empty()
            || branch.len() > BRANCH_BYTES_MAX
            || branch.chars().any(char::is_control)
        {
            return Err(REPLY_INVALID.into());
        }
        let refusal = match self.ci(&branch)? {
            Ok(ci) => {
                self.ci = ci;
                None
            }
            Err(state) => Some(state),
        };
        let checks = match &self.ci {
            Ci::Checks(checks) => checks.clone(),
            _ => Vec::new(),
        };
        Ok(Facts {
            repository,
            is_private: self.is_private,
            checks,
            refused: refusal,
        })
    }

    /// Reads whether there are workflows, and the checks the branch's last commit names.
    fn ci(&mut self, branch: &str) -> Result<Result<Ci, State>, String> {
        let reply = self.ask(Method::Get, "actions/workflows?per_page=1", None)?;
        let workflows = match body(&reply)? {
            Ok(workflows) => workflows,
            Err(state) => return Ok(Err(state)),
        };
        match workflows.field("total_count").and_then(Json::as_unsigned) {
            None => return Ok(Err(State::unshown())),
            Some(0) => return Ok(Ok(Ci::None)),
            Some(_) => {}
        }
        let branch = segment(branch);
        let path = format!("commits/{branch}/check-runs?per_page={CHECK_RUNS_MAX}");
        let reply = self.ask(Method::Get, &path, None)?;
        let runs = match body(&reply)? {
            Ok(runs) => runs,
            Err(state) => return Ok(Err(state)),
        };
        let Some(runs) = runs.field("check_runs").and_then(Json::items) else {
            return Ok(Err(State::unshown()));
        };
        if runs.len() > CHECK_RUNS_MAX {
            return Err(REPLY_INVALID.into());
        }
        let names: BTreeSet<String> = runs.map(|run| text_of(run, "name")).collect();
        Ok(Ok(match names.is_empty() {
            true => Ci::Waiting,
            false => Ci::Checks(names.into_iter().collect()),
        }))
    }

    fn live(&mut self, rule: Rule, facts: &Facts) -> Result<(Option<bool>, State), String> {
        let shown = |on: Option<bool>| match on {
            Some(_) => (on, State::applied()),
            None => (None, State::unshown()),
        };
        let status = |name: &str| match feature(&facts.repository, name) {
            Some("enabled") => shown(Some(true)),
            Some("disabled") => shown(Some(false)),
            _ => shown(None),
        };
        let off = |reason: &str| Ok((Some(false), State::not_applicable(reason)));
        Ok(match rule {
            Rule::SquashOnly
            | Rule::DeleteHeadBranches
            | Rule::IssuesOn
            | Rule::WikiOff
            | Rule::ProjectsOff
            | Rule::AutoMergeOff => shown(fields_live(rule, &facts.repository)),
            Rule::RequiredChecks => self.checks_live(facts)?,
            Rule::PullRequest
            | Rule::NoForcePush
            | Rule::NoDeletion
            | Rule::LinearHistory
            | Rule::SignedCommits
            | Rule::TagProtection => self.ruleset_live(rule)?,
            Rule::ConversationResolution => return off(NEEDS_PULL_REQUESTS),
            Rule::DependabotAlerts => {
                let reply = self.ask(Method::Get, "vulnerability-alerts", None)?;
                match reply.status {
                    204 => shown(Some(true)),
                    404 => shown(Some(false)),
                    _ => (None, refused(&reply)),
                }
            }
            Rule::DependabotSecurityUpdates => {
                let reply = self.ask(Method::Get, "automated-security-fixes", None)?;
                match reply.status {
                    404 => shown(Some(false)),
                    _ => said(&reply, |body| body.field("enabled")?.as_bool()),
                }
            }
            Rule::SecretScanning => status("secret_scanning"),
            Rule::PushProtection => status("secret_scanning_push_protection"),
            Rule::PrivateVulnerabilityReporting if self.is_private => return off(PUBLIC_ONLY),
            Rule::PrivateVulnerabilityReporting => {
                let reply = self.ask(Method::Get, "private-vulnerability-reporting", None)?;
                said(&reply, |body| body.field("enabled")?.as_bool())
            }
            Rule::ActionsVerifiedOnly => self.verified_live()?,
            Rule::ActionsReadOnlyToken => {
                let reply = self.ask(Method::Get, "actions/permissions/workflow", None)?;
                said(&reply, |body| {
                    let may = body.field("default_workflow_permissions")?.as_text()?;
                    let approves = body.field("can_approve_pull_request_reviews")?.as_bool()?;
                    Some(may == "read" && !approves)
                })
            }
            Rule::ActionsOutsidePrApproval if self.is_private => return off(NO_OUTSIDE),
            Rule::ActionsOutsidePrApproval => {
                let path = "actions/permissions/fork-pr-contributor-approval";
                let reply = self.ask(Method::Get, path, None)?;
                said(&reply, |body| {
                    let policy = body.field("approval_policy")?.as_text()?;
                    Some(policy == "all_external_contributors")
                })
            }
            Rule::CodeqlDefaultSetup => {
                let reply = self.ask(Method::Get, "code-scanning/default-setup", None)?;
                said(&reply, |body| {
                    Some(body.field("state")?.as_text()? == "configured")
                })
            }
            Rule::DependabotVersionUpdates | Rule::SecurityPolicy => return off(FILE),
        })
    }

    /// Conversation resolution is part of the app's pull request ruleset, so it reads as that
    /// one does while there is none.
    fn resolution(&mut self, pull: &Seen) -> Result<(Option<bool>, State), String> {
        match pull.on {
            None => Ok((None, pull.state.clone())),
            Some(false) => Ok((Some(false), State::not_applicable(NEEDS_PULL_REQUESTS))),
            Some(true) => self.resolution_live(),
        }
    }

    /// Required checks are on while the app's ruleset is enforced, else they say what they
    /// wait for.
    fn checks_live(&mut self, facts: &Facts) -> Result<(Option<bool>, State), String> {
        let (on, state) = self.ruleset_live(Rule::RequiredChecks)?;
        if on != Some(false) || !state.is_applied() {
            return Ok((on, state));
        }
        let state = match (&facts.refused, &self.ci) {
            (Some(state), _) => state.clone(),
            (None, Ci::None) => State::not_applicable(NO_CI),
            (None, Ci::Waiting) => State::new(RuleStanding::Waiting, WAITING),
            (None, Ci::Checks(_)) => State::applied(),
        };
        Ok((Some(false), state))
    }

    /// On while actions are on and only GitHub's own and verified ones may run.
    fn verified_live(&mut self) -> Result<(Option<bool>, State), String> {
        let reply = self.ask(Method::Get, "actions/permissions", None)?;
        let (selected, state) = said(&reply, |body| {
            let enabled = body.field("enabled")?.as_bool()?;
            Some(enabled && text_of(body, "allowed_actions") == "selected")
        });
        if selected != Some(true) {
            return Ok((selected, state));
        }
        let reply = self.ask(Method::Get, "actions/permissions/selected-actions", None)?;
        Ok(said(&reply, |body| {
            let owned = body.field("github_owned_allowed")?.as_bool()?;
            let verified = body.field("verified_allowed")?.as_bool()?;
            let patterns = body.field("patterns_allowed")?.length()?;
            Some(owned && verified && patterns == 0)
        }))
    }
}
