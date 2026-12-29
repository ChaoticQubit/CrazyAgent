//! The rules GitHub holds as rulesets. Each has one of its own, known by the id GitHub gave
//! it; a ruleset of the same name that the app did not make is left alone.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use sdk::generated::github::RuleStanding;
use sdk::json::{self, Json};
use sdk::net::Method;

use super::{Answer, Ci, Pass, Rule, State, body, refused};
use crate::account::{number_of, text_of};
use crate::create::{MADE_SKEW_MS, time_ms};
use crate::repos::REPLY_INVALID;

const PER_PAGE: usize = 100;
const CHECKS_MAX: usize = 100;
const CHECK_BYTES_MAX: usize = 255;
const FOREIGN: &str = "a ruleset with this name exists that CrazyAgent did not make";
const UNSENDABLE: &str = "the check names from the CI run cannot be sent: each needs 1 to 255 bytes with no control character, and there can be at most 100";
pub(super) const NO_CI: &str = "no CI workflows in this repository";
pub(super) const WAITING: &str = "waiting for the first CI run to name its checks";
const WAITING_KEPT: &str =
    "waiting for the first CI run to name its checks; the checks named before stay required";
const ID_UNSAID: &str = "GitHub made the ruleset but did not say its id";
const RESOLUTION: &str = "required_review_thread_resolution";
const CHECKS: &str = "required_status_checks";

/// One of the repository's own rulesets, as GitHub lists it.
#[derive(Debug, Clone)]
pub(super) struct Listed {
    pub(super) id: u64,
    name: String,
    active: bool,
    created_ms: Option<u64>,
}

/// The name of the ruleset that holds a rule. Input: the rule. Output: the name, empty for a
/// rule no ruleset of its own holds.
fn name(rule: Rule) -> &'static str {
    match rule {
        Rule::PullRequest => "CrazyAgent pull requests",
        Rule::NoForcePush => "CrazyAgent no force push",
        Rule::NoDeletion => "CrazyAgent no branch deletion",
        Rule::LinearHistory => "CrazyAgent linear history",
        Rule::RequiredChecks => "CrazyAgent required checks",
        Rule::SignedCommits => "CrazyAgent signed commits",
        Rule::TagProtection => "CrazyAgent release tags",
        _ => "",
    }
}

fn typed(kind: &str) -> Json {
    Json::object([("type", Json::text(kind))])
}

fn with_parameters<'a>(kind: &str, fields: impl IntoIterator<Item = (&'a str, Json)>) -> Json {
    typed(kind).with("parameters", Json::object(fields))
}

fn sendable(checks: &[String]) -> bool {
    let refused = |check: &String| {
        check.is_empty() || check.len() > CHECK_BYTES_MAX || check.contains(char::is_control)
    };
    checks.len() <= CHECKS_MAX && !checks.iter().any(refused)
}

/// The ruleset of the app as GitHub holds it now, with the rule put into it: the bypass list,
/// the branches and every rule the owner set on GitHub stay, and only what the app's switches
/// decide changes. Inputs: the ruleset on GitHub and the app's own. Output: the body to send.
fn kept(live: &Json, ours: &Json) -> Json {
    let mut body = ours.clone();
    for key in ["bypass_actors", "conditions"] {
        if let Some(value) = live.field(key) {
            body = body.with(key, value.clone());
        }
    }
    let list = |ruleset: &Json| -> Vec<Json> {
        let rules = ruleset.field("rules").and_then(Json::items);
        rules.into_iter().flatten().cloned().collect()
    };
    let mut rules = list(live);
    for want in list(ours) {
        let held = rules
            .iter_mut()
            .find(|held| held.field("type") == want.field("type"));
        let Some(held) = held else {
            rules.push(want);
            continue;
        };
        let Some(parameters) = want.field("parameters") else {
            continue;
        };
        let theirs = held.field("parameters").filter(|held| !held.is_null());
        let mut next = theirs.unwrap_or(parameters).clone();
        for key in [RESOLUTION, CHECKS] {
            if let Some(value) = parameters.field(key) {
                next = next.with(key, value.clone());
            }
        }
        *held = held.clone().with("parameters", next);
    }
    body.with("rules", Json::list(rules))
}

impl Pass<'_> {
    /// The repository's own rulesets, read once; GitHub's refusal stands for every rule here.
    fn listed(&mut self) -> Result<Result<&[Listed], State>, String> {
        if self.listed.is_none() {
            let path = format!("rulesets?includes_parents=false&per_page={PER_PAGE}");
            let reply = self.ask(Method::Get, &path, None)?;
            self.listed = Some(match body(&reply)? {
                Err(state) => Err(state),
                Ok(list) => {
                    let items = list.items().filter(|items| items.len() <= PER_PAGE);
                    let own = |item: &&Json| {
                        let source = item.field("source_type").and_then(Json::as_text);
                        source.is_none_or(|source| source == "Repository")
                    };
                    let one = |item: &Json| Listed {
                        id: number_of(item, "id"),
                        name: text_of(item, "name"),
                        active: item
                            .field("enforcement")
                            .and_then(Json::as_text)
                            .is_none_or(|enforcement| enforcement == "active"),
                        created_ms: time_ms(&text_of(item, "created_at")),
                    };
                    let items = items.ok_or(REPLY_INVALID)?;
                    Ok(items.filter(own).map(one).collect())
                }
            });
        }
        Ok(match &self.listed {
            Some(Ok(listed)) => Ok(listed),
            Some(Err(state)) => Err(state.clone()),
            None => Err(State::unshown()),
        })
    }

    /// Finds the app's ruleset for a rule by its recorded id. One made by a request whose
    /// answer was lost is known by its name and by being no older than that request. Output:
    /// the ruleset, none when there is none, or the state when GitHub or a ruleset of someone
    /// else stands in the way.
    fn ours(&mut self, rule: Rule) -> Result<Result<Option<Listed>, State>, String> {
        let recorded = self.made.get(&rule).copied();
        let lost_ms = self.lost_ms;
        let listed = match self.listed()? {
            Ok(listed) => listed,
            Err(state) => return Ok(Err(state)),
        };
        let found = listed.iter().find(|one| Some(one.id) == recorded);
        let since = lost_ms.map(|lost| lost.saturating_sub(MADE_SKEW_MS));
        let lost = |one: &&Listed| {
            one.name == name(rule)
                && since.is_some_and(|since| one.created_ms.is_some_and(|made| made >= since))
        };
        let found = found.or_else(|| listed.iter().find(lost)).cloned();
        let foreign = found.is_none() && listed.iter().any(|one| one.name == name(rule));
        if let Some(one) = &found {
            self.made.insert(rule, one.id);
        }
        Ok(match foreign {
            true => Err(State::new(RuleStanding::Refused, FOREIGN)),
            false => Ok(found),
        })
    }

    /// Makes, updates or deletes the app's ruleset for a rule. Required checks need a CI run
    /// to have named them; while none has, a ruleset from before stays as it is.
    pub(super) fn ruleset(&mut self, rule: Rule) -> Answer {
        let wanted = self.on.contains(&rule);
        let required = wanted && rule == Rule::RequiredChecks;
        let checks = match &self.ci {
            Ci::Checks(checks) => checks.clone(),
            Ci::None | Ci::Waiting => Vec::new(),
        };
        if required && !sendable(&checks) {
            return Ok(State::new(RuleStanding::Refused, UNSENDABLE));
        }
        let ours = match self.ours(rule)? {
            Ok(ours) => ours,
            Err(state) => return Ok(state),
        };
        if ours.is_none() {
            self.made.remove(&rule);
        }
        if required && self.ci == Ci::None {
            let gone = match ours {
                Some(ours) => self.drop_ruleset(rule, ours.id)?,
                None => State::applied(),
            };
            return Ok(match gone.is_applied() {
                true => State::not_applicable(NO_CI),
                false => gone,
            });
        }
        if required && checks.is_empty() {
            let reason = if ours.is_some() {
                WAITING_KEPT
            } else {
                WAITING
            };
            return Ok(State::new(RuleStanding::Waiting, reason));
        }
        match (wanted, ours) {
            (false, None) => Ok(State::applied()),
            (false, Some(ours)) => self.drop_ruleset(rule, ours.id),
            (true, None) => self.make_ruleset(rule, &checks),
            (true, Some(ours)) => {
                let path = format!("rulesets/{}", ours.id);
                let reply = self.ask(Method::Get, &path, None)?;
                let live = match body(&reply)? {
                    Ok(live) => live,
                    Err(state) => return Ok(state),
                };
                let next = kept(&live, &self.ruleset_body(rule, &checks));
                self.send(Method::Put, &path, Some(&next), &[200])
            }
        }
    }

    fn make_ruleset(&mut self, rule: Rule, checks: &[String]) -> Answer {
        let sent = self.ruleset_body(rule, checks);
        let before = self.unsure;
        self.unsure = true;
        let reply = self.ask(Method::Post, "rulesets", Some(&sent))?;
        if reply.status >= 500 {
            return Ok(refused(&reply));
        }
        if reply.status != 201 {
            self.unsure = before;
            return Ok(refused(&reply));
        }
        let made = json::read(&reply.body).map_or(0, |made| number_of(&made, "id"));
        if made == 0 {
            return Ok(State::new(RuleStanding::Refused, ID_UNSAID));
        }
        self.unsure = before;
        self.made.insert(rule, made);
        Ok(State::applied())
    }

    fn drop_ruleset(&mut self, rule: Rule, id: u64) -> Answer {
        let state = self.send(Method::Delete, &format!("rulesets/{id}"), None, &[204])?;
        if state.is_applied() {
            self.made.remove(&rule);
        }
        Ok(state)
    }

    /// The app's ruleset for one rule: active, with no bypass, on the default branch, or on
    /// every tag for release tags.
    fn ruleset_body(&self, rule: Rule, checks: &[String]) -> Json {
        let [on, off] = [true, false].map(Json::bool);
        let (target, covered) = match rule {
            Rule::TagProtection => ("tag", "~ALL"),
            _ => ("branch", "~DEFAULT_BRANCH"),
        };
        let rules = match rule {
            Rule::PullRequest => {
                let resolved = self.on.contains(&Rule::ConversationResolution);
                Vec::from([with_parameters(
                    "pull_request",
                    [
                        ("required_approving_review_count", Json::number(0)),
                        ("dismiss_stale_reviews_on_push", off.clone()),
                        ("require_code_owner_review", off.clone()),
                        ("require_last_push_approval", off),
                        (RESOLUTION, if resolved { on } else { Json::bool(false) }),
                    ],
                )])
            }
            Rule::NoForcePush => Vec::from([typed("non_fast_forward")]),
            Rule::NoDeletion => Vec::from([typed("deletion")]),
            Rule::LinearHistory => Vec::from([typed("required_linear_history")]),
            Rule::RequiredChecks => {
                let named = checks
                    .iter()
                    .map(|check| Json::object([("context", Json::text(check))]));
                Vec::from([with_parameters(
                    CHECKS,
                    [
                        (CHECKS, Json::list(named)),
                        ("strict_required_status_checks_policy", off),
                    ],
                )])
            }
            Rule::SignedCommits => Vec::from([typed("required_signatures")]),
            _ => Vec::from([
                typed("deletion"),
                typed("non_fast_forward"),
                with_parameters("update", [("update_allows_fetch_and_merge", off)]),
            ]),
        };
        let refs = Json::object([
            ("include", Json::list([Json::text(covered)])),
            ("exclude", Json::list([])),
        ]);
        Json::object([
            ("name", Json::text(name(rule))),
            ("target", Json::text(target)),
            ("enforcement", Json::text("active")),
            ("bypass_actors", Json::list([])),
            ("conditions", Json::object([("ref_name", refs)])),
            ("rules", Json::list(rules)),
        ])
    }

    /// How the app's ruleset for a rule stands: whether GitHub enforces it, or what stands in
    /// the way.
    pub(super) fn ruleset_live(&mut self, rule: Rule) -> Result<(Option<bool>, State), String> {
        Ok(match self.ours(rule)? {
            Ok(ours) => (Some(ours.is_some_and(|ours| ours.active)), State::applied()),
            Err(state) if state.message == FOREIGN => (Some(false), state),
            Err(state) => (None, state),
        })
    }

    /// Whether the app's pull request ruleset asks for every conversation to be resolved.
    pub(super) fn resolution_live(&mut self) -> Result<(Option<bool>, State), String> {
        let Some(id) = self.made.get(&Rule::PullRequest).copied() else {
            return Ok((None, State::unshown()));
        };
        let reply = self.ask(Method::Get, &format!("rulesets/{id}"), None)?;
        Ok(super::read::said(&reply, |live| {
            live.field("rules")?
                .items()?
                .find(|rule| text_of(rule, "type") == "pull_request")?
                .field("parameters")?
                .field(RESOLUTION)?
                .as_bool()
        }))
    }
}

#[cfg(test)]
mod bounds_tests {
    use super::{CHECK_BYTES_MAX, CHECKS_MAX, sendable};
    use alloc::string::String;
    use alloc::vec;

    #[test]
    fn checks_are_sent_only_when_each_and_their_count_are_within_bounds() {
        let one = |name: &str| sendable(&[String::from(name)]);
        assert!(sendable(&[]));
        assert!(one("ci / test é"));
        assert!(one(&"a".repeat(CHECK_BYTES_MAX)));
        assert!(!one(&"a".repeat(CHECK_BYTES_MAX + 1)));
        assert!(!one(""));
        assert!(!one("a\n"));
        assert!(sendable(&vec![String::from("a"); CHECKS_MAX]));
        assert!(!sendable(&vec![String::from("a"); CHECKS_MAX + 1]));
    }
}
