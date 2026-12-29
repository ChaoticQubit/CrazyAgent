use std::path::PathBuf;
use std::process::Command;

use super::*;
use crate::session::{DESKTOP_SLOT, TERMINAL_SLOT};
use crate::sidecar::tests::{fixture_env, host_binary};

/// Starts `program` as a background host of a throwaway home. Output: its sidecar and link.
pub(crate) fn start_in(program: &Path, base: &Path) -> (Option<Sidecar>, Link) {
    let mut command = Command::new(program);
    command.arg("--background").envs(fixture_env(base));
    let sidecar = Sidecar::launch(command).unwrap();
    #[cfg(unix)]
    crate::sidecar::tests::ends_with_the_test(&sidecar);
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

/// The version and build a host names.
type Named = (&'static str, &'static str);

/// What a stand-in host with an owner's keys saw of [`settle`]. Inputs: the version and build it
/// names before the first stop and after that many stops. Output: how many stops it was asked
/// for and the link.
fn settled_with(before: Named, after: Named, at: usize) -> (usize, Link) {
    use std::io::Write;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let home = tempfile::tempdir().unwrap();
    let run = home.path().canonicalize().unwrap().join("run");
    std::fs::DirBuilder::new().mode(0o700).create(&run).unwrap();
    for name in bus_gateway::owner_client::KEYS {
        let mut options = std::fs::OpenOptions::new();
        let options = options.write(true).create_new(true).mode(0o600);
        let mut file = options.open(run.join(name)).unwrap();
        file.write_all(&[0xc3; 32]).unwrap();
    }
    let endpoint = listener::host_endpoint(&run);
    let stops = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&stops);
    let answer = move |frame: Vec<u8>| {
        let request: Value = serde_json::from_slice(&frame[4..]).unwrap();
        let asked = match request["op"] == "stop" {
            true => count.fetch_add(1, Ordering::SeqCst) + 1,
            false => count.load(Ordering::SeqCst),
        };
        let (version, build) = if asked < at { &before } else { &after };
        let reply = match (request["op"] == "stop", asked < at) {
            (true, true) => serde_json::json!({ "refused": "host_stop_lapsed" }),
            (true, false) => serde_json::json!({ "stopping": true }),
            (false, _) => serde_json::json!({ "version": version, "build": build, "agents": 0 }),
        };
        async move { reply.to_string().into_bytes() }
    };
    let served = endpoint.clone();
    let (bound, serving) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        block_on(async {
            let limits = listener::ClientLimits::default();
            let host = listener::bind(&served, &limits).await.unwrap();
            bound.send(()).unwrap();
            listener::serve(host, limits, answer).await
        })
    });
    serving.recv().unwrap();
    let link = || (None, Link::Serving(endpoint.clone()));
    let (_, link) = settle(link(), DESKTOP_SLOT, |_| false, link);
    (stops.load(Ordering::SeqCst), link)
}

#[test]
fn an_older_host_that_let_a_stop_lapse_is_asked_again() {
    let (stops, link) = settled_with(("0.0.1", "x"), (VERSION, commit()), 2);
    assert!(matches!(link, Link::Serving(_)));
    assert_eq!(stops, 2);
}

/// The stop was meant for the older host, so one that came in its place is left alone.
#[test]
fn a_newer_host_in_the_older_ones_place_is_never_asked_to_stop() {
    let (stops, link) = settled_with(("0.0.1", "x"), ("999.0.0", "y"), 1);
    assert!(matches!(link, Link::Failed(_)));
    assert_eq!(stops, 1);
}

/// A host that runs and says nothing may be of any build, so it is not called an older one.
#[test]
fn a_host_that_never_answers_is_not_called_older() {
    let home = tempfile::tempdir().unwrap();
    let endpoint = home.path().canonicalize().unwrap().join("s");
    let _held = std::os::unix::net::UnixListener::bind(&endpoint).unwrap();
    let link = || (None, Link::Serving(endpoint.clone()));
    let (_, link) = settle(link(), DESKTOP_SLOT, |_| panic!("nothing to ask"), link);
    let Link::Failed(said) = link else {
        panic!("a silent host is not used");
    };
    assert!(said.starts_with("host_not_answering: "), "{said}");
    assert!(!said.contains("older"), "{said}");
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
