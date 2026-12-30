use super::{RunBy, may_start, refused};

#[test]
fn only_the_owners_own_account_starts_the_host() {
    assert_eq!(may_start(RunBy::Owner), Ok(()));
    for by in [RunBy::Administrator, RunBy::Unknown] {
        let refusal = may_start(by).expect_err("refused");
        assert!(refused(refusal.code), "{by:?}");
        assert!(refusal.words.contains("administrator"), "{by:?}");
        assert!(refusal.words.contains("Start CrazyAgent as your own user"));
    }
    assert!(!refused("host_already_running"));
}

/// The account Windows reports is an administrator exactly when `whoami` lists the high
/// mandatory level among the groups of the same user's process.
#[cfg(windows)]
#[test]
fn windows_reports_an_administrator_exactly_at_the_high_level() {
    let groups = std::process::Command::new("whoami")
        .arg("/groups")
        .output()
        .expect("whoami runs");
    assert!(groups.status.success());
    let high = String::from_utf8_lossy(&groups.stdout).contains("S-1-16-12288");
    let want = if high {
        RunBy::Administrator
    } else {
        RunBy::Owner
    };
    assert_eq!(super::reported(), want);
}
