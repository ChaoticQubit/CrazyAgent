#![cfg(windows)]

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crazyagent_win_sandbox::{boot_id, since_boot};

/// The seconds from the start of the system's clock, in 1601, to 1970, and to 2020.
const TO_1970: u64 = 11_644_473_600;
const TO_2020: u64 = TO_1970 + 1_577_836_800;
const TICKS_IN_A_SECOND: u64 = 10_000_000;

#[test]
fn the_boot_id_stays_the_same_until_a_restart() {
    let first = boot_id().expect("this computer's start is read");
    let started: u64 = first.parse().expect("a time of the system's clock");
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("after 1970");
    let now = (TO_1970 + now.as_secs() + 1) * TICKS_IN_A_SECOND;
    assert!(
        (TO_2020 * TICKS_IN_A_SECOND..now).contains(&started),
        "{started}"
    );
    assert_eq!(boot_id(), Some(first));
}

#[test]
fn the_time_since_the_start_only_grows() {
    let first = since_boot();
    assert!(first > Duration::ZERO);
    assert!(since_boot() >= first);
}
