#[cfg(unix)]
use std::io;
use std::path::Path;
#[cfg(unix)]
use std::sync::Arc;
#[cfg(unix)]
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
#[cfg(unix)]
use std::time::Instant;

use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[cfg(unix)]
use crate::endpoint;
use crate::listener;
use crate::listener::{ClientLimits, TIMEOUT_MS_BOUNDS};

/// How long a row waits for a stream to end or answer before it fails, far above any limit
/// the rows set.
const WAIT: Duration = Duration::from_secs(10);

/// The limits the serving rows use: the defaults with `clients_max` and `timeout_ms` as given.
/// Inputs: the client bound and the request timeout. Output: the limits.
fn limits(clients_max: usize, timeout_ms: u64) -> ClientLimits {
    ClientLimits {
        clients_max,
        timeout_ms,
        ..ClientLimits::default()
    }
}

/// A folder only this user may enter, as the host's socket folder must be. No input.
/// Output: the folder, removed on drop.
#[cfg(unix)]
fn private_folder() -> tempfile::TempDir {
    use std::os::unix::fs::PermissionsExt;
    let folder = tempfile::tempdir().unwrap();
    std::fs::set_permissions(folder.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    folder
}

/// A root only this user may enter, as a Windows bind judges its root before it publishes: a
/// fresh temp folder spelled as Windows names it, with a private folder made inside it. No
/// input. Output: the temp folder, kept alive by the caller, and the root inside it.
#[cfg(windows)]
fn private_root() -> (tempfile::TempDir, std::path::PathBuf) {
    let folder = tempfile::tempdir().unwrap();
    let full = std::fs::canonicalize(folder.path()).unwrap();
    let plain = std::path::PathBuf::from(full.to_str().unwrap().strip_prefix(r"\\?\").unwrap());
    let root = plain.join("endpoint");
    drop(crazyagent_win_sandbox::private::dir(&root).unwrap());
    (folder, root)
}

/// One request frame: the big-endian length, then the body. Input: the body. Output: the
/// frame bytes.
fn frame(body: &[u8]) -> Vec<u8> {
    let mut bytes = u32::try_from(body.len()).unwrap().to_be_bytes().to_vec();
    bytes.extend_from_slice(body);
    bytes
}

/// Sends one frame and reads the echoed frame back to the end of the stream. Inputs: the
/// socket path and the body. Output: the bytes the host wrote.
#[cfg(unix)]
async fn ask(path: &Path, body: &[u8]) -> Vec<u8> {
    let mut stream = listener::connect(path, WAIT).await.unwrap();
    stream.write_all(&frame(body)).await.unwrap();
    let mut reply = Vec::new();
    tokio::time::timeout(WAIT, stream.read_to_end(&mut reply))
        .await
        .unwrap()
        .unwrap();
    reply
}

/// Sends one frame and reads a reply of the same length back, under `WAIT`, so the row never
/// waits on how a closed pipe end reads. Inputs: the endpoint path and the body. Output: the
/// bytes the host wrote.
#[cfg(windows)]
async fn answered(path: &Path, body: &[u8]) -> Vec<u8> {
    let request = frame(body);
    let mut stream = listener::connect(path, WAIT).await.unwrap();
    stream.write_all(&request).await.unwrap();
    let mut reply = vec![0; request.len()];
    tokio::time::timeout(WAIT, stream.read_exact(&mut reply))
        .await
        .unwrap()
        .unwrap();
    reply
}

/// Reads a stream to its end under `WAIT`. Input: the stream. Output: the bytes left in it.
#[cfg(unix)]
async fn drained(stream: &mut endpoint::Stream) -> Vec<u8> {
    let mut bytes = Vec::new();
    tokio::time::timeout(WAIT, stream.read_to_end(&mut bytes))
        .await
        .unwrap()
        .unwrap();
    bytes
}

/// Whether the host closed a stream without writing a byte, within `WAIT`. A host that
/// closes with the client's bytes unread resets the stream on Linux, which counts as closed.
/// Input: the stream. Output: the answer; false when the stream is still open at `WAIT`.
#[cfg(unix)]
async fn closed_unanswered(stream: &mut endpoint::Stream) -> bool {
    let mut bytes = Vec::new();
    match tokio::time::timeout(WAIT, stream.read_to_end(&mut bytes)).await {
        Ok(Ok(_)) => bytes.is_empty(),
        Ok(Err(error)) => error.kind() == io::ErrorKind::ConnectionReset && bytes.is_empty(),
        Err(_) => false,
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_client_over_clients_max_is_refused() {
    let folder = private_folder();
    let path = folder.path().join("h.sock");
    let limits = limits(2, *TIMEOUT_MS_BOUNDS.end());
    let bound = listener::bind(&path, &limits).await.unwrap();
    let served = tokio::spawn(listener::serve(
        bound,
        limits,
        |request| async move { request },
    ));

    let mut held = Vec::new();
    for _ in 0..limits.clients_max {
        held.push(listener::connect(&path, WAIT).await.unwrap());
    }
    let mut over = listener::connect(&path, WAIT).await.unwrap();
    assert!(
        closed_unanswered(&mut over).await,
        "the client over the bound was kept"
    );

    for (index, stream) in held.iter_mut().enumerate() {
        let body = format!("held-{index}");
        stream.write_all(&frame(body.as_bytes())).await.unwrap();
        assert_eq!(drained(stream).await, frame(body.as_bytes()));
    }
    served.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn a_client_is_read_only_after_the_peer_check() {
    let folder = private_folder();
    let path = folder.path().join("h.sock");
    let limits = limits(2, *TIMEOUT_MS_BOUNDS.end());
    let reads = Arc::new(AtomicUsize::new(0));

    /// The refusing peer check the row serves under: every peer is another user's.
    fn refused(_stream: &endpoint::Stream) -> io::Result<()> {
        Err(io::Error::other("peer_owner_mismatch"))
    }
    let bound = listener::bind(&path, &limits).await.unwrap();
    let counted = Arc::clone(&reads);
    let served = tokio::spawn(listener::serve_checked(
        bound,
        limits,
        move |request| {
            counted.fetch_add(1, Ordering::SeqCst);
            async move { request }
        },
        refused,
    ));
    let mut stream = endpoint::owner_connect(&path).await.unwrap();
    let _ = stream.write_all(&frame(b"unread")).await;
    assert!(
        closed_unanswered(&mut stream).await,
        "a refused peer was kept"
    );
    assert_eq!(
        reads.load(Ordering::SeqCst),
        0,
        "a refused peer's frame was read"
    );
    served.abort();

    let path = folder.path().join("ok.sock");
    let bound = listener::bind(&path, &limits).await.unwrap();
    let counted = Arc::clone(&reads);
    let served = tokio::spawn(listener::serve(bound, limits, move |request| {
        counted.fetch_add(1, Ordering::SeqCst);
        async move { request }
    }));
    assert_eq!(ask(&path, b"read").await, frame(b"read"));
    assert_eq!(reads.load(Ordering::SeqCst), 1);
    served.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn the_socket_folder_is_owner_only() {
    use std::os::unix::fs::PermissionsExt;
    let own = rustix::process::getuid().as_raw();
    endpoint::folder_rule(true, own, 0o700, own).unwrap();
    for (is_dir, uid, mode) in [
        (true, own.wrapping_add(1), 0o700),
        (true, own, 0o750),
        (true, own, 0o701),
        (false, own, 0o700),
    ] {
        let refused = endpoint::folder_rule(is_dir, uid, mode, own).unwrap_err();
        assert_eq!(
            refused.to_string(),
            "runtime_directory_requires_owner_mode_0700"
        );
    }

    let folder = private_folder();
    std::fs::set_permissions(folder.path(), std::fs::Permissions::from_mode(0o750)).unwrap();
    let path = folder.path().join("h.sock");
    let refused = listener::bind(&path, &ClientLimits::default())
        .await
        .unwrap_err();
    assert_eq!(
        refused.to_string(),
        "runtime_directory_requires_owner_mode_0700"
    );
    assert!(!path.exists(), "a socket was bound in a shared folder");
}

#[cfg(unix)]
#[tokio::test]
async fn a_stale_socket_file_is_replaced_and_a_live_one_is_not() {
    let folder = private_folder();
    let limits = limits(2, *TIMEOUT_MS_BOUNDS.end());

    let stale = folder.path().join("stale.sock");
    drop(listener::bind(&stale, &limits).await.unwrap());
    assert!(stale.exists(), "a dropped listener leaves its socket file");
    endpoint::private_socket(&stale).unwrap();
    let bound = listener::bind(&stale, &limits).await.unwrap();
    let served = tokio::spawn(listener::serve(
        bound,
        limits,
        |request| async move { request },
    ));
    assert_eq!(ask(&stale, b"stale").await, frame(b"stale"));
    served.abort();

    let live = folder.path().join("live.sock");
    let bound = listener::bind(&live, &limits).await.unwrap();
    let served = tokio::spawn(listener::serve(
        bound,
        limits,
        |request| async move { request },
    ));
    assert!(listener::bind(&live, &limits).await.is_err());
    assert_eq!(ask(&live, b"live").await, frame(b"live"));
    served.abort();

    let plain = folder.path().join("plain.sock");
    std::fs::write(&plain, b"kept").unwrap();
    assert!(listener::bind(&plain, &limits).await.is_err());
    assert_eq!(std::fs::read(&plain).unwrap(), b"kept");
}

#[cfg(unix)]
#[tokio::test]
async fn a_request_times_out_at_timeout_ms() {
    let folder = private_folder();
    let path = folder.path().join("h.sock");
    let limits = limits(1, 100);
    let bound = listener::bind(&path, &limits).await.unwrap();
    let served = tokio::spawn(listener::serve(
        bound,
        limits,
        |request| async move { request },
    ));

    let started = Instant::now();
    let mut half = listener::connect(&path, WAIT).await.unwrap();
    half.write_all(&[0, 0]).await.unwrap();
    assert!(closed_unanswered(&mut half).await, "a half frame was kept");
    assert!(started.elapsed() >= Duration::from_millis(limits.timeout_ms));

    assert_eq!(ask(&path, b"next").await, frame(b"next"));
    served.abort();
}

#[test]
fn each_client_limit_outside_its_bounds_is_refused() {
    ClientLimits::default().check().unwrap();
    type Set = fn(&mut ClientLimits, u64);
    let fields: [(&str, Set, u64, u64); 5] = [
        (
            "queue_capacity",
            |l, v| l.queue_capacity = v as usize,
            1,
            1024,
        ),
        ("clients_max", |l, v| l.clients_max = v as usize, 1, 128),
        ("timeout_ms", |l, v| l.timeout_ms = v, 10, 30000),
        (
            "events_retained",
            |l, v| l.events_retained = v as usize,
            1,
            256,
        ),
        (
            "bulk_queue_capacity",
            |l, v| l.bulk_queue_capacity = v as usize,
            1,
            1024,
        ),
    ];
    for (name, set, low, high) in fields {
        for (value, inside) in [
            (low - 1, false),
            (low, true),
            (high, true),
            (high + 1, false),
        ] {
            let mut limits = ClientLimits::default();
            set(&mut limits, value);
            match limits.check() {
                Ok(()) => assert!(inside, "{name} = {value} was taken"),
                Err(refused) => {
                    assert!(!inside, "{name} = {value} was refused");
                    assert_eq!(refused.to_string(), "setting exceeds supported bounds");
                }
            }
        }
    }
    assert_eq!(TIMEOUT_MS_BOUNDS, 10..=30000);
}

#[cfg(unix)]
#[tokio::test]
async fn a_bound_socket_is_owner_only_and_sealed() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let folder = private_folder();
    let path = folder.path().join("h.sock");
    let before = std::fs::symlink_metadata(folder.path()).unwrap();
    let bound = listener::bind(&path, &ClientLimits::default())
        .await
        .unwrap();

    let socket = std::fs::symlink_metadata(&path).unwrap();
    assert_eq!(socket.permissions().mode() & 0o7777, 0o600);
    assert_eq!(socket.uid(), rustix::process::getuid().as_raw());
    assert_eq!(socket.nlink(), 1);
    let after = std::fs::symlink_metadata(folder.path()).unwrap();
    assert_eq!((after.dev(), after.ino()), (before.dev(), before.ino()));
    assert_eq!(after.permissions().mode() & 0o7777, 0o700);

    let held = endpoint::SocketFolder::open(folder.path()).unwrap();
    let identity = held.bound(&path).unwrap();
    held.seal(&path, identity).unwrap();
    assert_eq!(
        std::fs::symlink_metadata(&path)
            .unwrap()
            .permissions()
            .mode()
            & 0o7777,
        0o600
    );
    drop(bound);
}

#[cfg(windows)]
#[tokio::test]
async fn windows_bind_checks_the_limits_before_any_pipe() {
    let (_folder, root) = private_root();
    let path = root.join("host");
    let refused = listener::bind(&path, &limits(0, *TIMEOUT_MS_BOUNDS.end()))
        .await
        .unwrap_err();
    assert_eq!(refused.to_string(), "setting exceeds supported bounds");
    assert!(
        !root.join("pipes").exists(),
        "a refused bind published a pipes file"
    );
    assert_eq!(
        std::fs::read_dir(&root).unwrap().count(),
        0,
        "a refused bind left an entry in the root"
    );
}

#[cfg(windows)]
#[tokio::test]
async fn windows_bind_answers_one_owner_client() {
    let (_folder, root) = private_root();
    let path = root.join("host");
    let limits = limits(2, *TIMEOUT_MS_BOUNDS.end());
    let bound = listener::bind(&path, &limits).await.unwrap();
    assert!(
        root.join("pipes").is_file(),
        "a bound listener published no pipes file"
    );
    let served = tokio::spawn(listener::serve(
        bound,
        limits,
        |request| async move { request },
    ));

    assert_eq!(answered(&path, b"owner").await, frame(b"owner"));
    served.abort();
}

#[test]
fn the_host_endpoint_is_the_named_file_in_the_state_root() {
    let root = Path::new("state");
    assert_eq!(listener::host_endpoint(root), root.join("host.sock"));
    assert_eq!(listener::ENDPOINT_NAME, "host.sock");
}

#[cfg(unix)]
#[tokio::test]
async fn an_exchange_returns_the_hosts_whole_reply() {
    let folder = private_folder();
    let path = folder.path().join("h.sock");
    let limits = limits(2, *TIMEOUT_MS_BOUNDS.end());
    let bound = listener::bind(&path, &limits).await.unwrap();
    let served = tokio::spawn(listener::serve(
        bound,
        limits,
        |request| async move { request },
    ));
    let reply = listener::exchange(&path, b"ping", WAIT).await.unwrap();
    assert_eq!(reply, frame(b"ping"));
    served.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn an_exchange_reads_an_empty_reply_as_empty() {
    let folder = private_folder();
    let path = folder.path().join("h.sock");
    let limits = limits(2, *TIMEOUT_MS_BOUNDS.end());
    let bound = listener::bind(&path, &limits).await.unwrap();
    let served = tokio::spawn(listener::serve(bound, limits, |_| async { Vec::new() }));
    let reply = listener::exchange(&path, b"ping", WAIT).await.unwrap();
    assert!(reply.is_empty());
    served.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn an_exchange_refuses_a_reply_over_the_bound() {
    let folder = private_folder();
    let path = folder.path().join("h.sock");
    let limits = limits(2, *TIMEOUT_MS_BOUNDS.end());
    let bound = listener::bind(&path, &limits).await.unwrap();
    let served = tokio::spawn(listener::serve(bound, limits, |_| async {
        vec![7; listener::REPLY_BYTES_MAX + 1]
    }));
    let refused = listener::exchange(&path, b"ping", WAIT).await.unwrap_err();
    assert_eq!(refused.to_string(), "reply_too_long");
    served.abort();
}

#[tokio::test]
async fn an_exchange_refuses_an_empty_or_over_long_body_before_it_connects() {
    let nowhere = Path::new("no-such-host.sock");
    for body in [Vec::new(), vec![1; listener::FRAME_BYTES_MAX + 1]] {
        let refused = listener::exchange(nowhere, &body, WAIT).await.unwrap_err();
        assert_eq!(refused.to_string(), "invalid_frame_length");
    }
}

#[tokio::test]
async fn an_exchange_with_no_host_is_the_connect_error() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("none.sock");
    let refused = listener::exchange(&path, b"ping", WAIT).await.unwrap_err();
    assert_ne!(refused.to_string(), "invalid_frame_length");
}
