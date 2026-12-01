use super::*;

/// A confined pane command the keeper wraps reads back as the same command, and the
/// boundary program is the sandbox runner.
#[test]
fn a_kept_pane_reads_back_as_the_command_it_wrapped() {
    let plain: Vec<String> = [SANDBOX_EXEC, "-f", "/tmp/agent.sb", "/bin/zsh", "-l"]
        .iter()
        .map(|part| (*part).to_owned())
        .collect();
    let kept = kept_pane(plain.clone(), None).unwrap();
    assert_eq!(kept.len(), KEEPER.len() + PANE_SHIM.len() + plain.len());
    assert_eq!(unkept_pane(&kept), Some(plain));
    assert!(starts_at_boundary(std::ffi::OsStr::new(SANDBOX_EXEC)));
}

/// The warden a session or pane shim forks kills every process in its sandbox again until a
/// kill finds none left, and reports fired only then, so a process forked between two passes
/// cannot outlive a fired warden.
#[test]
fn the_warden_kills_until_none_is_left_and_reports_fired_only_then() {
    for shim in [SESSION_SHIM[3], PANE_SHIM[3]] {
        assert!(
            shim.contains("if (!kill(9, -1))"),
            "the kill repeats: {shim}"
        );
        assert!(
            shim.contains("$!{ESRCH}"),
            "the kill ends on none left: {shim}"
        );
        assert!(
            shim.contains(r#"syswrite($line, "F") if $gone"#),
            "fired is reported only once none is left: {shim}"
        );
        assert!(!shim.contains(r#"syswrite($line, "F"); kill(9, -1)"#));
    }
}

/// A keeper whose warden found signals not confined keeps its pane, as for every report but a
/// fired one, so the engine's stop reads the pane's cleanup as uncertain instead of confirmed.
#[test]
fn a_keeper_whose_warden_found_signals_unconfined_never_confirms_its_pane() {
    assert!(KEEPER[4].contains(r#"POSIX::_exit(0) if $said =~ /\AA[sc]*F\z/ || $why eq "HUP";"#));
    assert!(!KEEPER[4].contains(r#"$said eq "U""#));
}
