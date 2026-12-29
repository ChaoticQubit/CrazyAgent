use std::path::Path;

use kernel_sandbox::policy::{AgentAccess, AgentNetwork, AgentPolicy};
use kernel_sandbox::toolchains::Toolchain;

/// What a running agent or shell was started with: its level, network and toolchains.
pub(super) struct Began {
    access: AgentAccess,
    network: AgentNetwork,
    toolchains: Vec<Toolchain>,
}

impl Began {
    /// What a launch under a policy gets. Inputs: the policy and the project's folder.
    pub(super) fn under(policy: &AgentPolicy, project: &Path) -> Self {
        Self {
            access: policy.access,
            network: policy.network,
            toolchains: policy.allowed(project),
        }
    }

    /// Whether this holds more than a launch would get now. Input: what it would get.
    /// Output: true for a wider level and, unless the level now is Full access, which
    /// neither limits, for a wider network or a toolchain no longer allowed.
    pub(super) fn wider_than(&self, now: &Self) -> bool {
        if self.access.wider_than(now.access) {
            return true;
        }
        let widest = |network| AgentNetwork::ALL.iter().position(|each| *each == network);
        now.access != AgentAccess::Full
            && (widest(self.network) < widest(now.network)
                || self
                    .toolchains
                    .iter()
                    .any(|each| !now.toolchains.contains(each)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_toolchain_turned_off_or_a_narrower_network_is_more_than_now() {
        let folder = tempfile::tempdir().expect("a folder");
        let under = |text: &str| {
            let policy = serde_json::from_str::<AgentPolicy>(text).expect("a policy");
            Began::under(&policy, folder.path())
        };
        let on = r#"{"access":"sandboxed","toolchains":[{"toolchain":"rust","allowed":true}]}"#;
        let off = r#"{"access":"sandboxed","toolchains":[{"toolchain":"rust","allowed":false}]}"#;
        assert!(under(on).wider_than(&under(off)));
        assert!(!under(off).wider_than(&under(on)));
        let https = r#"{"access":"sandboxed","toolchains":[],"network":"https"}"#;
        let open = r#"{"access":"sandboxed","toolchains":[]}"#;
        assert!(under(open).wider_than(&under(https)));
        assert!(!under(https).wider_than(&under(open)));
        let full = r#"{"access":"full","toolchains":[],"network":"none"}"#;
        assert!(!under(on).wider_than(&under(full)));
        assert!(under(full).wider_than(&under(on)));
    }
}
