use tokio::io::{AsyncReadExt, AsyncWriteExt, duplex};

use crate::endpoint;

/// The frame bound the frame rows read under, far below the engine's own.
const BYTES_MAX: usize = 16;

#[cfg(unix)]
#[test]
fn a_client_of_another_user_is_refused() {
    let own = rustix::process::getuid().as_raw();
    let refused = endpoint::owner_check(own.wrapping_add(1), own).unwrap_err();
    assert_eq!(refused.to_string(), "peer_owner_mismatch");
    endpoint::owner_check(own, own).unwrap();
}

#[tokio::test]
async fn a_frame_over_the_limit_is_refused_before_it_is_read() {
    let (mut client, mut server) = duplex(64);
    let over = u32::try_from(BYTES_MAX + 1).unwrap();
    client.write_all(&over.to_be_bytes()).await.unwrap();
    client.write_all(b"body").await.unwrap();
    let refused = endpoint::read_frame(&mut server, BYTES_MAX)
        .await
        .unwrap_err();
    assert_eq!(refused.to_string(), "invalid_frame_length");
    let mut unread = [0; 4];
    server.read_exact(&mut unread).await.unwrap();
    assert_eq!(&unread, b"body");
}

#[tokio::test]
async fn a_zero_length_frame_is_refused() {
    let (mut client, mut server) = duplex(64);
    client.write_all(&0_u32.to_be_bytes()).await.unwrap();
    client.write_all(b"next").await.unwrap();
    let refused = endpoint::read_frame(&mut server, BYTES_MAX)
        .await
        .unwrap_err();
    assert_eq!(refused.to_string(), "invalid_frame_length");
    let mut unread = [0; 4];
    server.read_exact(&mut unread).await.unwrap();
    assert_eq!(&unread, b"next");
}

#[cfg(unix)]
#[tokio::test]
async fn a_bound_path_is_never_taken_over() {
    let root = tempfile::tempdir().unwrap();
    let left = root.path().join("left.sock");
    drop(endpoint::owner_listener(&left, 1).unwrap());
    assert!(left.exists(), "a dropped listener leaves its socket file");
    let refused = endpoint::owner_listener(&left, 1).unwrap_err();
    assert_eq!(refused.kind(), std::io::ErrorKind::AddrInUse);

    let path = root.path().join("live.sock");
    let live = endpoint::owner_listener(&path, 1).unwrap();
    let refused = endpoint::owner_listener(&path, 1).unwrap_err();
    assert_eq!(refused.kind(), std::io::ErrorKind::AddrInUse);
    let (client, served) = tokio::join!(
        endpoint::owner_connect(&path),
        endpoint::owner_accept(&live)
    );
    let (mut client, mut served) = (client.unwrap(), served.unwrap());
    endpoint::verify_server(&client).unwrap();
    endpoint::verify_client(&served).unwrap();
    client.write_all(b"ping").await.unwrap();
    let mut bytes = [0; 4];
    served.read_exact(&mut bytes).await.unwrap();
    assert_eq!(&bytes, b"ping");
}
