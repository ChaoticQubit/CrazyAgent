use std::io::{Read, Write};
use std::os::unix::net::UnixListener;
use std::path::Path;

use super::*;
use crate::link::Sidecar;
use crate::link::tests::{block_on, host_over};

/// A stand-in host that reads one request and answers it with `reply`.
fn stand_in(folder: &Path, reply: &'static str) -> PathBuf {
    let endpoint = folder.join("host.sock");
    let listener = UnixListener::bind(&endpoint).unwrap();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut size = [0_u8; 4];
        stream.read_exact(&mut size).unwrap();
        let mut body = vec![0; u32::from_be_bytes(size) as usize];
        stream.read_exact(&mut body).unwrap();
        if !reply.is_empty() {
            let size = u32::try_from(reply.len()).unwrap().to_be_bytes();
            stream.write_all(&size).unwrap();
            stream.write_all(reply.as_bytes()).unwrap();
        }
    });
    endpoint
}

fn judged(reply: &'static str) -> String {
    let folder = tempfile::tempdir().unwrap();
    let endpoint = stand_in(folder.path(), reply);
    match block_on(judge(endpoint, "kept".to_owned())) {
        Link::Serving(_) => "serving".to_owned(),
        Link::Failed(reason) => reason.split(':').next().unwrap().to_owned(),
    }
}

#[test]
fn a_running_host_of_another_version_is_named_older_or_newer() {
    assert_eq!(judged(r#"{"version":"0.0.1"}"#), "host_older_than_app");
    assert_eq!(judged(r#"{"version":"999.0.0"}"#), "host_newer_than_app");
    assert_eq!(judged(""), "host_older_than_app");
}

#[test]
fn an_unreachable_host_keeps_the_start_failure() {
    let folder = tempfile::tempdir().unwrap();
    let link = block_on(judge(folder.path().join("none.sock"), "kept".to_owned()));
    assert!(matches!(link, Link::Failed(reason) if reason == "kept"));
}

#[test]
fn a_real_running_host_of_this_version_is_used() {
    let base = tempfile::tempdir().unwrap();
    let base = base.path().canonicalize().unwrap();
    let sidecar = Sidecar::launch(host_over(&base)).unwrap();
    let endpoint = sidecar.endpoint().to_path_buf();
    let link = block_on(judge(endpoint.clone(), "kept".to_owned()));
    assert!(matches!(link, Link::Serving(found) if found == endpoint));
}
