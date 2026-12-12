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

#[tokio::test]
async fn a_frame_read_that_fails_half_way_leaves_no_bytes_in_the_buffer() {
    let (mut client, mut server) = duplex(64);
    client.write_all(&8_u32.to_be_bytes()).await.unwrap();
    client.write_all(b"half").await.unwrap();
    drop(client);
    let mut buffer = Vec::new();
    let refused = endpoint::read_into(&mut server, BYTES_MAX, &mut buffer)
        .await
        .unwrap_err();
    assert_eq!(refused.kind(), std::io::ErrorKind::UnexpectedEof);
    assert!(buffer.is_empty(), "the half-read frame was wiped");
}

#[tokio::test]
async fn a_frame_read_cut_off_by_its_deadline_leaves_no_bytes_in_the_buffer() {
    let (mut client, mut server) = duplex(64);
    client.write_all(&8_u32.to_be_bytes()).await.unwrap();
    client.write_all(b"half").await.unwrap();
    let mut buffer = Vec::new();
    let read = endpoint::read_into(&mut server, BYTES_MAX, &mut buffer);
    let cut = tokio::time::timeout(std::time::Duration::from_millis(20), read).await;
    assert!(cut.is_err(), "the read stalled until its deadline");
    assert!(buffer.is_empty(), "the cancelled read wiped what it held");
    drop(client);
}

#[tokio::test]
async fn a_frame_read_to_the_end_hands_over_the_frame() {
    let (mut client, mut server) = duplex(64);
    client.write_all(&4_u32.to_be_bytes()).await.unwrap();
    client.write_all(b"done").await.unwrap();
    let mut buffer = Vec::new();
    endpoint::read_into(&mut server, BYTES_MAX, &mut buffer)
        .await
        .unwrap();
    assert_eq!(buffer, [&4_u32.to_be_bytes()[..], b"done"].concat());
}

#[tokio::test]
async fn a_reply_is_wiped_after_it_is_written_and_after_a_failed_write() {
    let (mut client, mut server) = duplex(64);
    let mut reply = br#"{"token":"secret"}"#.to_vec();
    endpoint::write_reply(&mut server, &mut reply)
        .await
        .unwrap();
    assert!(reply.is_empty(), "the written reply was wiped");
    drop(server);
    let mut read = Vec::new();
    client.read_to_end(&mut read).await.unwrap();
    assert_eq!(read, br#"{"token":"secret"}"#);
    let (client, mut server) = duplex(64);
    drop(client);
    let mut reply = br#"{"token":"secret"}"#.to_vec();
    assert!(
        endpoint::write_reply(&mut server, &mut reply)
            .await
            .is_err()
    );
    assert!(reply.is_empty(), "the unwritten reply was wiped");
}

#[tokio::test]
async fn a_reply_a_stalled_peer_leaves_unwritten_is_wiped_when_the_write_is_cut_off() {
    let (_client, mut server) = duplex(4);
    let mut reply = vec![b's'; 64];
    let write = endpoint::write_reply(&mut server, &mut reply);
    let cut = tokio::time::timeout(std::time::Duration::from_millis(20), write).await;
    assert!(cut.is_err(), "the write stalled until its deadline");
    assert!(reply.is_empty(), "the cancelled write wiped the reply");
}

#[tokio::test]
#[should_panic(expected = "a frame is read into an empty buffer")]
async fn a_frame_read_into_a_buffer_that_holds_bytes_trips_the_assertion() {
    let (_client, mut server) = duplex(64);
    let mut buffer = b"held".to_vec();
    let _ = endpoint::read_into(&mut server, BYTES_MAX, &mut buffer).await;
}
