use std::io::{Read, Write};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use kernel_processes::version::{VERSION, commit};

use super::*;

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
