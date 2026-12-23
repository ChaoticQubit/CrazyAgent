use std::io::{Read, Write};
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};

use super::*;
use crate::link::tests::{fixture_env, host_binary};

/// A stand-in host that answers every look with `reply` and records what it was asked.
fn stand_in(folder: &Path, reply: String) -> (PathBuf, Arc<Mutex<Vec<String>>>) {
    let endpoint = folder.join("host.sock");
    let listener = UnixListener::bind(&endpoint).unwrap();
    let heard = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&heard);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut size = [0_u8; 4];
            stream.read_exact(&mut size).unwrap();
            let mut body = vec![0; u32::from_be_bytes(size) as usize];
            stream.read_exact(&mut body).unwrap();
            log.lock().unwrap().push(String::from_utf8(body).unwrap());
            let size = u32::try_from(reply.len()).unwrap().to_be_bytes();
            stream.write_all(&size).unwrap();
            stream.write_all(reply.as_bytes()).unwrap();
        }
    });
    (endpoint, heard)
}

fn reply(version: &str, build: &str, agents: u64) -> String {
    format!(r#"{{"version":"{version}","build":"{build}","agents":{agents}}}"#)
}

/// Settles over a stand-in host, the owner answering no. Output: how the link ended, the
/// agent counts the owner was asked about and the requests the host heard.
fn settled(reply: String) -> (String, Vec<u64>, usize) {
    let folder = tempfile::tempdir().unwrap();
    let (endpoint, heard) = stand_in(folder.path(), reply);
    let asked = Mutex::new(Vec::new());
    let (_, link) = settle(
        (None, Link::Serving(endpoint)),
        |agents| {
            asked.lock().unwrap().push(agents);
            false
        },
        || panic!("no host is started"),
    );
    let link = match link {
        Link::Serving(_) => "serving".to_owned(),
        Link::Failed(reason) => reason.split(':').next().unwrap().to_owned(),
    };
    let heard = heard.lock().unwrap().len();
    (link, asked.into_inner().unwrap(), heard)
}

#[test]
fn a_host_of_this_build_is_used_and_a_newer_one_is_left_alone() {
    assert_eq!(
        settled(reply(VERSION, commit(), 2)),
        ("serving".to_owned(), vec![], 1)
    );
    assert_eq!(
        settled(reply("999.0.0", "abcdef0", 0)),
        ("host_newer_than_app".to_owned(), vec![], 1)
    );
}

#[test]
fn another_build_with_agents_stays_until_the_owner_agrees() {
    for running in [reply("0.0.1", commit(), 3), reply(VERSION, "0000000", 3)] {
        assert_eq!(settled(running), ("serving".to_owned(), vec![3], 1));
    }
}

#[test]
fn a_host_that_names_no_version_is_reported_and_never_used() {
    assert_eq!(
        settled(String::new()),
        ("host_older_than_app".to_owned(), vec![], 1)
    );
}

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
    let before = tauri::async_runtime::block_on(listener::exchange(&endpoint, LOOK, WAIT)).unwrap();
    assert_eq!(
        tauri::async_runtime::block_on(look(&endpoint)),
        Found::Other(0)
    );
    let (new, link) = settle(
        (None, old_link),
        |_| panic!("an idle host is replaced without a question"),
        || start_in(host_binary(), &home),
    );
    let Link::Serving(now) = link else {
        panic!("this build's host serves");
    };
    let after = tauri::async_runtime::block_on(listener::exchange(&now, LOOK, WAIT)).unwrap();
    println!(
        "before {}\nafter  {}",
        String::from_utf8_lossy(&before),
        String::from_utf8_lossy(&after)
    );
    assert_eq!(tauri::async_runtime::block_on(look(&now)), Found::Same);
    let new = new.expect("this build's host was started");
    tauri::async_runtime::block_on(stop(new.endpoint(), false));
}

#[test]
fn a_real_host_stopped_for_the_owner_exits_with_success_so_no_service_starts_it_again() {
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
        .find_map(|line| crate::link::endpoint_of(&line.unwrap()))
        .unwrap()
        .unwrap();
    let held = host.stdin.take();
    tauri::async_runtime::block_on(stop(&endpoint, false));
    let status = host.wait().unwrap();
    drop(held);
    assert!(status.success(), "{status}");
}
