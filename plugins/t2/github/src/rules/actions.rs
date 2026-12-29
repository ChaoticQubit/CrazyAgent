//! The rules about GitHub Actions.

use sdk::json::Json;
use sdk::net::Method;

use super::{Answer, Pass};

impl Pass<'_> {
    /// Sets which actions may run: only GitHub's own and verified ones when on, all when off.
    pub(super) fn allowed_actions(&mut self, wanted: bool) -> Answer {
        let allowed = if wanted { "selected" } else { "all" };
        let policy = Json::object([
            ("enabled", Json::bool(true)),
            ("allowed_actions", Json::text(allowed)),
        ]);
        let state = self.send(Method::Put, "actions/permissions", Some(&policy), &[204])?;
        if !wanted || !state.is_applied() {
            return Ok(state);
        }
        let selected = Json::object([
            ("github_owned_allowed", Json::bool(true)),
            ("verified_allowed", Json::bool(true)),
            ("patterns_allowed", Json::list([])),
        ]);
        self.send(
            Method::Put,
            "actions/permissions/selected-actions",
            Some(&selected),
            &[204],
        )
    }

    /// Sets what the token of a workflow may do, and that it approves no pull request.
    pub(super) fn workflow_token(&mut self, wanted: bool) -> Answer {
        let may = if wanted { "read" } else { "write" };
        let sent = Json::object([
            ("default_workflow_permissions", Json::text(may)),
            ("can_approve_pull_request_reviews", Json::bool(false)),
        ]);
        self.send(
            Method::Put,
            "actions/permissions/workflow",
            Some(&sent),
            &[204],
        )
    }

    /// Sets whose pull requests wait for an approval before their workflows run.
    pub(super) fn outside_approval(&mut self, wanted: bool) -> Answer {
        let policy = match wanted {
            true => "all_external_contributors",
            false => "first_time_contributors",
        };
        let sent = Json::object([("approval_policy", Json::text(policy))]);
        self.send(
            Method::Put,
            "actions/permissions/fork-pr-contributor-approval",
            Some(&sent),
            &[204],
        )
    }
}
