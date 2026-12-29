//! The standard rules of a published repository: which there are, how each is set on GitHub
//! and how each stands there.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use sdk::generated::github::{RuleStanding, RuleState};
use sdk::json::{self, Json};
use sdk::net::{self, Method};

use crate::account::{Kernel, text_of};
use crate::repos::{self, REPLY_INVALID};

mod actions;
mod read;
mod record;
mod repo;
mod rulesets;
#[cfg(test)]
mod tests;

use self::read::{Seen, read};
pub(crate) use self::record::{
    applied, apply, finish, load, owns, rules, run, set, starting, take, words,
};

const MESSAGE_BYTES_MAX: usize = 300;
const FILE: &str = "a file in the project, written when it is published";
const NEEDS_PULL_REQUESTS: &str = "needs pull requests";
const PUBLIC_ONLY: &str = "public repositories only";
const NO_OUTSIDE: &str = "a private repository runs no outside pull request workflows";
const UNSHOWN: &str = "GitHub's answer did not show this setting";
const NOT_YET: &str = "GitHub took the change and does not show it yet";

/// One standard rule for a published repository. [`Rule::ALL`] lists them in the order they
/// are set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Rule {
    SquashOnly,
    DeleteHeadBranches,
    IssuesOn,
    WikiOff,
    ProjectsOff,
    AutoMergeOff,
    PullRequest,
    ConversationResolution,
    NoForcePush,
    NoDeletion,
    LinearHistory,
    RequiredChecks,
    SignedCommits,
    TagProtection,
    DependabotAlerts,
    DependabotSecurityUpdates,
    SecretScanning,
    PushProtection,
    PrivateVulnerabilityReporting,
    ActionsVerifiedOnly,
    ActionsReadOnlyToken,
    ActionsOutsidePrApproval,
    CodeqlDefaultSetup,
    DependabotVersionUpdates,
    SecurityPolicy,
}

impl Rule {
    pub(crate) const ALL: [(Rule, &'static str); 25] = [
        (Rule::SquashOnly, "squash_only"),
        (Rule::DeleteHeadBranches, "delete_head_branches"),
        (Rule::IssuesOn, "issues_on"),
        (Rule::WikiOff, "wiki_off"),
        (Rule::ProjectsOff, "projects_off"),
        (Rule::AutoMergeOff, "auto_merge_off"),
        (Rule::PullRequest, "pull_request"),
        (Rule::ConversationResolution, "conversation_resolution"),
        (Rule::NoForcePush, "no_force_push"),
        (Rule::NoDeletion, "no_deletion"),
        (Rule::LinearHistory, "linear_history"),
        (Rule::RequiredChecks, "required_checks"),
        (Rule::SignedCommits, "signed_commits"),
        (Rule::TagProtection, "tag_protection"),
        (Rule::DependabotAlerts, "dependabot_alerts"),
        (
            Rule::DependabotSecurityUpdates,
            "dependabot_security_updates",
        ),
        (Rule::SecretScanning, "secret_scanning"),
        (Rule::PushProtection, "push_protection"),
        (
            Rule::PrivateVulnerabilityReporting,
            "private_vulnerability_reporting",
        ),
        (Rule::ActionsVerifiedOnly, "actions_verified_only"),
        (Rule::ActionsReadOnlyToken, "actions_read_only_token"),
        (
            Rule::ActionsOutsidePrApproval,
            "actions_outside_pr_approval",
        ),
        (Rule::CodeqlDefaultSetup, "codeql_default_setup"),
        (Rule::DependabotVersionUpdates, "dependabot_version_updates"),
        (Rule::SecurityPolicy, "security_policy"),
    ];

    pub(crate) fn word(self) -> &'static str {
        Rule::ALL[self as usize].1
    }

    pub(crate) fn of(word: &str) -> Option<Rule> {
        Rule::ALL
            .into_iter()
            .find(|(_, known)| *known == word)
            .map(|(rule, _)| rule)
    }

    /// The rules on for a new repository unless the owner chose others: all but signed commits.
    pub(crate) fn defaults() -> Chosen {
        Rule::ALL
            .into_iter()
            .map(|(rule, _)| rule)
            .filter(|rule| *rule != Rule::SignedCommits)
            .collect()
    }

    /// Whether GitHub's settings hold the rule. The other two are files the publish writes.
    fn on_github(self) -> bool {
        !matches!(self, Rule::DependabotVersionUpdates | Rule::SecurityPolicy)
    }
}

/// The rules that are to be on.
pub(crate) type Chosen = BTreeSet<Rule>;

/// The rules a stored or sent list of words names, without the ones that are not known.
pub(crate) fn chosen(words: &[String]) -> Chosen {
    words.iter().filter_map(|word| Rule::of(word)).collect()
}

/// How one rule stands, with GitHub's own words or the reason when it is not applied.
#[derive(Debug, Clone, PartialEq, Eq)]
struct State {
    standing: RuleStanding,
    message: String,
}

impl State {
    fn new(standing: RuleStanding, message: &str) -> State {
        State {
            standing,
            message: message.into(),
        }
    }

    fn applied() -> State {
        State::new(RuleStanding::Applied, "")
    }

    fn not_applicable(reason: &str) -> State {
        State::new(RuleStanding::NotApplicable, reason)
    }

    fn unshown() -> State {
        State::new(RuleStanding::Unknown, UNSHOWN)
    }

    fn is_applied(&self) -> bool {
        self.standing == RuleStanding::Applied
    }
}

/// A rule's state, or the fixed code that ends the whole pass.
type Answer = Result<State, String>;

/// Text from GitHub as one line the owner can read: no control character and none that turns
/// the direction of the text, cut to [`MESSAGE_BYTES_MAX`] bytes. Input: the text.
fn plain(text: &str) -> String {
    let hidden = |mark: char| {
        mark.is_control()
            || matches!(mark, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
    };
    let mut shown = String::new();
    for mark in text.chars() {
        let mark = if hidden(mark) { ' ' } else { mark };
        if shown.len() + mark.len_utf8() > MESSAGE_BYTES_MAX {
            break;
        }
        shown.push(mark);
    }
    shown.trim().into()
}

/// The refused state for a reply: GitHub's message, or its status when it sent none.
fn refused(reply: &net::Reply) -> State {
    let body = json::read(&reply.body).unwrap_or_else(|_| Json::null());
    let said = plain(&text_of(&body, "message"));
    let message = match said.is_empty() {
        true => format!("GitHub answered {}.", reply.status),
        false => said,
    };
    State::new(RuleStanding::Refused, &message)
}

/// The CI of a repository: no workflows, workflows whose checks are not named yet, or the
/// names its last run reported.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Ci {
    None,
    Waiting,
    Checks(Vec<String>),
}

/// One pass over the rules of one repository. It reads the rulesets at most once and keeps the
/// ids of the ones the app made.
struct Pass<'a> {
    kernel: &'a mut dyn Kernel,
    full_name: &'a str,
    on: Chosen,
    is_private: bool,
    ci: Ci,
    made: BTreeMap<Rule, u64>,
    /// When the first request to make a ruleset went out whose answer was never recorded.
    lost_ms: Option<u64>,
    /// Whether a request to make a ruleset of this pass has no answer.
    unsure: bool,
    listed: Option<Result<Vec<rulesets::Listed>, State>>,
}

impl<'a> Pass<'a> {
    /// A pass that knows nothing of the repository yet. Inputs: the kernel, `owner/name`, the
    /// ids of the app's rulesets and when a request to make one was lost.
    fn new(
        kernel: &'a mut dyn Kernel,
        full_name: &'a str,
        made: BTreeMap<Rule, u64>,
        lost_ms: Option<u64>,
    ) -> Pass<'a> {
        Pass {
            kernel,
            full_name,
            on: Chosen::new(),
            is_private: true,
            ci: Ci::Waiting,
            made,
            lost_ms,
            unsure: false,
            listed: None,
        }
    }

    /// The ids of the app's rulesets, and whether a request to make one has no answer.
    fn made(self) -> (BTreeMap<Rule, u64>, bool) {
        (self.made, self.unsure)
    }

    /// Sends one request for this repository. Inputs: the method, the path under the
    /// repository, empty for itself, and the JSON to send. Output: the reply, or the code of a
    /// lost network, a refused token or a rate limit, which end the pass.
    fn ask(
        &mut self,
        method: Method,
        tail: &str,
        body: Option<&Json>,
    ) -> Result<net::Reply, String> {
        let path = match tail.is_empty() {
            true => format!("repos/{}", self.full_name),
            false => format!("repos/{}/{tail}", self.full_name),
        };
        let reply = repos::ask(self.kernel, method, &path, body)?;
        let over =
            reply.status == 401 || matches!(reply.status, 403 | 429) && repos::limited(&reply);
        match over {
            true => Err(repos::status_code(&reply).into()),
            false => Ok(reply),
        }
    }

    /// Sends one setting. Inputs: as [`Pass::ask`], and the statuses that say it was taken.
    fn send(&mut self, method: Method, tail: &str, body: Option<&Json>, ok: &[u16]) -> Answer {
        let reply = self.ask(method, tail, body)?;
        Ok(match ok.contains(&reply.status) {
            true => State::applied(),
            false => refused(&reply),
        })
    }

    /// Sets rules to their place in `on`, each a request of its own, so a refused one never
    /// stops the rest. Inputs: the rules to set and the ones to be on. Output: what became of
    /// each, or the code that ended the pass.
    fn set(&mut self, rules: &[Rule], on: Chosen) -> Result<BTreeMap<Rule, State>, String> {
        self.on = on;
        let mut states = BTreeMap::new();
        for rule in rules.iter().filter(|rule| rule.on_github()) {
            let together =
                *rule == Rule::ConversationResolution && self.on.contains(&Rule::PullRequest);
            let known = states.get(&Rule::PullRequest).filter(|_| together);
            let state = match known.cloned() {
                Some(state) => state,
                None => self.state(*rule)?,
            };
            states.insert(*rule, state);
        }
        Ok(states)
    }

    /// Sets one rule after checking what it needs: another rule or a public repository.
    fn state(&mut self, rule: Rule) -> Answer {
        let wanted = self.on.contains(&rule);
        match rule {
            Rule::SquashOnly
            | Rule::DeleteHeadBranches
            | Rule::IssuesOn
            | Rule::WikiOff
            | Rule::ProjectsOff
            | Rule::AutoMergeOff => self.fields(rule, wanted),
            Rule::ConversationResolution if !self.on.contains(&Rule::PullRequest) => {
                Ok(match wanted {
                    true => State::not_applicable(NEEDS_PULL_REQUESTS),
                    false => State::applied(),
                })
            }
            Rule::ConversationResolution => self.ruleset(Rule::PullRequest),
            Rule::PullRequest
            | Rule::NoForcePush
            | Rule::NoDeletion
            | Rule::LinearHistory
            | Rule::RequiredChecks
            | Rule::SignedCommits
            | Rule::TagProtection => self.ruleset(rule),
            Rule::DependabotAlerts => self.toggle("vulnerability-alerts", wanted),
            Rule::DependabotSecurityUpdates
                if wanted && !self.on.contains(&Rule::DependabotAlerts) =>
            {
                Ok(State::not_applicable("needs Dependabot alerts"))
            }
            Rule::DependabotSecurityUpdates => self.toggle("automated-security-fixes", wanted),
            Rule::SecretScanning => self.security("secret_scanning", wanted),
            Rule::PushProtection if wanted && !self.on.contains(&Rule::SecretScanning) => {
                Ok(State::not_applicable("needs secret scanning"))
            }
            Rule::PushProtection => self.security("secret_scanning_push_protection", wanted),
            Rule::PrivateVulnerabilityReporting if self.is_private => {
                Ok(State::not_applicable(PUBLIC_ONLY))
            }
            Rule::PrivateVulnerabilityReporting => {
                self.toggle("private-vulnerability-reporting", wanted)
            }
            Rule::ActionsVerifiedOnly => self.allowed_actions(wanted),
            Rule::ActionsReadOnlyToken => self.workflow_token(wanted),
            Rule::ActionsOutsidePrApproval if self.is_private => {
                Ok(State::not_applicable(NO_OUTSIDE))
            }
            Rule::ActionsOutsidePrApproval => self.outside_approval(wanted),
            Rule::CodeqlDefaultSetup => self.codeql(wanted),
            Rule::DependabotVersionUpdates | Rule::SecurityPolicy => {
                Ok(State::not_applicable(FILE))
            }
        }
    }
}

/// How a rule is shown after it was set: as GitHub holds it, with the reason it is not as
/// asked. Inputs: the rule as read back, whether it was to be on, and what became of setting
/// it. Output: the state to show.
fn after(seen: Seen, wanted: bool, set: Option<&State>) -> Seen {
    let Some(set) = set.filter(|_| seen.state.is_applied() && seen.on != Some(wanted)) else {
        return seen;
    };
    let state = match set.is_applied() {
        true => State::new(RuleStanding::Waiting, NOT_YET),
        false => set.clone(),
    };
    Seen { state, ..seen }
}

/// A rule as a page is shown it. Inputs: the rule and how it stands.
fn shown(rule: Rule, seen: Seen) -> RuleState {
    RuleState {
        rule: rule.word().into(),
        on: seen.on,
        state: seen.state.standing,
        message: repos::some(seen.state.message),
    }
}

/// The JSON of a 200, else the refused state. A 200 that is not JSON ends the pass.
fn body(reply: &net::Reply) -> Result<Result<Json, State>, String> {
    match reply.status {
        200 => json::read(&reply.body)
            .map(Ok)
            .map_err(|_| REPLY_INVALID.into()),
        _ => Ok(Err(refused(reply))),
    }
}
