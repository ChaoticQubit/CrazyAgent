//! The standard rules of a published repository.

use alloc::collections::BTreeSet;
use alloc::string::String;

use sdk::json::Json;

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
}

/// The rules that are to be on.
pub(crate) type Chosen = BTreeSet<Rule>;

/// The rules a stored or sent list of words names, without the ones that are not known.
pub(crate) fn chosen(words: &[String]) -> Chosen {
    words.iter().filter_map(|word| Rule::of(word)).collect()
}

/// The words of some rules, in order.
pub(crate) fn words(on: &Chosen) -> Json {
    Json::list(on.iter().map(|rule| Json::text(rule.word())))
}
