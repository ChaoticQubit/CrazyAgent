use std::collections::BTreeSet;

use kernel_sandbox::host::GitGap;

use super::{SANDBOX, unguarded};

/// Each reason has a code of its own and a sentence for it in the words the agents screens show.
#[test]
fn every_reason_a_git_may_not_write_has_its_own_words() {
    let words = include_str!("../../../../../plugins/t3/agents-ui/src/words.ts");
    let gaps = [
        GitGap::SupervisorOff,
        GitGap::Root,
        GitGap::NoLandlock,
        GitGap::SupervisorFails,
    ];
    let codes: BTreeSet<&str> = gaps.map(unguarded).into();
    assert_eq!(codes.len(), gaps.len());
    for code in codes {
        assert_ne!(code, SANDBOX);
        assert!(words.contains(&format!("\n  {code}: \"")), "{code}");
    }
}

/// With the call supervisor off nothing is made in a project: no agent starts, no folder of
/// worktrees and no repository is there after, and what only reads still answers.
#[cfg(target_os = "linux")]
#[test]
fn with_the_supervisor_off_nothing_is_made_in_a_project_and_the_reason_is_told() {
    use crate::agents::tests::{Case, PLUGIN, save};
    use sdk::Refusal;
    use sdk::generated::agents::Provide;
    use sdk::generated::sandbox;
    let case = Case::new();
    save(
        &case.state_root(),
        sandbox::SandboxSettings {
            linux_sockets: sandbox::LinuxSockets::TcpOnly,
            linux_supervisor: sandbox::LinuxSupervisor::Off,
            linux_strict: sandbox::LinuxStrict::Off,
        },
    );
    let told = |refusal: Refusal| match refusal {
        Refusal::Rejected { code } | Refusal::Failed { code } => code,
        other => panic!("{other:?}"),
    };
    let seen = || case.caps.repository(PLUGIN, "p1".into()).expect("seen");
    let started = case.start().expect_err("no agent starts");
    assert_eq!(told(started), "agents_git_supervisor_off");
    assert!(!case.project.join(".crazyagent/worktrees").exists());
    assert_eq!(seen().state, "ready");
    std::fs::remove_dir_all(case.project.join(".git")).expect("no repository");
    let now = seen();
    let made =
        case.caps
            .create_repository(PLUGIN, "p1".into(), now.commit, now.left_out, now.digest);
    let refused = made.expect_err("no repository is made");
    assert_eq!(told(refused), "agents_git_supervisor_off");
    assert!(!case.project.join(".git").exists());
}
