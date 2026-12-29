use std::path::PathBuf;
use std::process::Command;

use super::*;
use crate::session::{DESKTOP_SLOT, TERMINAL_SLOT};
use crate::sidecar::tests::{fixture_env, host_binary};

/// Starts `program` as a background host of a throwaway home. Output: its sidecar and link.
fn start_in(program: &Path, base: &Path) -> (Option<Sidecar>, Link) {
    let mut command = Command::new(program);
    command.arg("--background").envs(fixture_env(base));
    let sidecar = Sidecar::launch(command).unwrap();
    let link = Link::Serving(sidecar.endpoint().to_path_buf());
    (Some(sidecar), link)
}

/// Replaces a real running host of another build with this build's. The other host is built
/// beforehand with another `CRAZYAGENT_COMMIT` and named in `CRAZYAGENT_OTHER_HOST`.
#[test]
#[ignore = "needs a second host build named in CRAZYAGENT_OTHER_HOST"]
fn a_real_idle_host_of_another_build_is_replaced_by_this_builds() {
    let other = PathBuf::from(std::env::var_os("CRAZYAGENT_OTHER_HOST").unwrap());
    let home = tempfile::tempdir().unwrap();
    let home = home.path().canonicalize().unwrap();
    let (_old, old_link) = start_in(&other, &home);
    let Link::Serving(endpoint) = &old_link else {
        panic!("the other build serves");
    };
    let endpoint = endpoint.clone();
    let before = block_on(listener::exchange(&endpoint, LOOK, WAIT)).unwrap();
    assert_eq!(block_on(look(&endpoint)), Found::Other(0));
    let (new, link) = settle(
        (None, old_link),
        DESKTOP_SLOT,
        |_| panic!("an idle host is replaced without a question"),
        || start_in(host_binary(), &home),
    );
    let Link::Serving(now) = link else {
        panic!("this build's host serves");
    };
    let after = block_on(listener::exchange(&now, LOOK, WAIT)).unwrap();
    println!(
        "before {}\nafter  {}",
        String::from_utf8_lossy(&before),
        String::from_utf8_lossy(&after)
    );
    assert_eq!(block_on(look(&now)), Found::Same);
    let new = new.expect("this build's host was started");
    block_on(stop(new.endpoint(), DESKTOP_SLOT, false));
}

#[test]
fn a_restart_stops_a_real_host_of_this_build_before_starting_another() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path().canonicalize().unwrap();
    let (old, link) = start_in(host_binary(), &home);
    let Link::Serving(endpoint) = &link else {
        panic!("the host serves");
    };
    let endpoint = endpoint.clone();
    assert_eq!(block_on(running_work(&endpoint)), Some(0));
    let (new, link) = restart(old, &endpoint, DESKTOP_SLOT, || {
        assert_eq!(block_on(look(&endpoint)), Found::Gone);
        start_in(host_binary(), &home)
    });
    let Link::Serving(now) = link else {
        panic!("the new host serves");
    };
    assert_eq!(block_on(look(&now)), Found::Same);
    let new = new.expect("a host was started");
    block_on(stop(new.endpoint(), DESKTOP_SLOT, false));
}

#[test]
fn a_restart_starts_again_when_the_first_start_finds_no_host_serving() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path().canonicalize().unwrap();
    let (old, link) = start_in(host_binary(), &home);
    let Link::Serving(endpoint) = &link else {
        panic!("the host serves");
    };
    let endpoint = endpoint.clone();
    let starts = std::cell::Cell::new(0);
    let (new, link) = restart(old, &endpoint, DESKTOP_SLOT, || {
        starts.set(starts.get() + 1);
        if starts.get() == 1 {
            return (None, Link::Serving(endpoint.clone()));
        }
        start_in(host_binary(), &home)
    });
    let Link::Serving(now) = link else {
        panic!("the new host serves");
    };
    assert_eq!(block_on(look(&now)), Found::Same);
    assert_eq!(starts.get(), 2);
    let new = new.expect("a host was started");
    block_on(stop(new.endpoint(), DESKTOP_SLOT, false));
}

#[test]
fn a_real_host_stopped_for_the_owner_exits_with_success_so_no_service_starts_it_again() {
    for slot in [DESKTOP_SLOT, TERMINAL_SLOT] {
        stopped_by(slot);
    }
}

fn stopped_by(slot: u8) {
    let home = tempfile::tempdir().unwrap();
    let home = home.path().canonicalize().unwrap();
    let mut host = Command::new(host_binary())
        .arg("--stop-with-stdin")
        .envs(fixture_env(&home))
        .stdin(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = std::io::BufRead::lines(std::io::BufReader::new(host.stderr.take().unwrap()));
    let endpoint = lines
        .find_map(|line| crate::sidecar::endpoint_of(&line.unwrap()))
        .unwrap()
        .unwrap();
    let held = host.stdin.take();
    block_on(stop(&endpoint, slot, false));
    let status = host.wait().unwrap();
    drop(held);
    assert!(status.success(), "{status}");
}
