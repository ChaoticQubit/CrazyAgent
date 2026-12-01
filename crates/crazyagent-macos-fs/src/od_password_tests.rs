use crate::cf;
use crate::od_password::{OdAnswer, PASSWORD_BYTES_MAX, error_code, own_uid, screen, verify_own};

/// A directory call that left its error out-parameter null reports no error code and
/// releases nothing, as every successful call does.
#[test]
fn no_error_reference_reads_no_code() {
    assert_eq!(error_code(std::ptr::null()), None);
}

/// A password for another uid than the engine's is refused before any directory call, so
/// a client of another user never reaches the owner's record.
#[test]
fn not_the_owner_uid_is_refused_before_od() {
    let own = own_uid();
    assert_eq!(
        screen(own.wrapping_add(1), own, b"anything"),
        Err(OdAnswer::NotOwner)
    );
    assert_eq!(screen(0, own.max(1), b"anything"), Err(OdAnswer::NotOwner));
}

/// An empty, oversized or non-UTF-8 password is a wrong one, refused before any directory
/// call; the longest allowed one passes the screen.
#[test]
fn empty_oversized_and_non_utf8_are_refused_before_od() {
    let own = own_uid();
    let longest = vec![b'a'; PASSWORD_BYTES_MAX];
    let over = vec![b'a'; PASSWORD_BYTES_MAX + 1];
    assert_eq!(screen(own, own, b""), Err(OdAnswer::No));
    assert_eq!(screen(own, own, &over), Err(OdAnswer::No));
    assert_eq!(screen(own, own, &[0xff, 0xfe, 0x41]), Err(OdAnswer::No));
    assert_eq!(screen(own, own, b"pass\0word"), Err(OdAnswer::No));
    assert_eq!(
        screen(own, own, &longest).map(str::len),
        Ok(PASSWORD_BYTES_MAX)
    );
    assert_eq!(screen(own, own, "pässwörd".as_bytes()), Ok("pässwörd"));
}

/// The string handed to the directory borrows the password buffer, is held by nobody else
/// when it is released, and is released before the buffer is zeroed.
#[test]
fn a_borrowed_string_is_released_before_its_buffer() {
    let mut buffer = b"borrowed-row-text".to_vec();
    {
        let text = std::str::from_utf8(&buffer).unwrap();
        let borrowed = cf::borrowed_string(text).expect("the string is made");
        assert_eq!(borrowed.retain_count(), 1);
    }
    buffer.fill(0);
    assert!(buffer.iter().all(|byte| *byte == 0));
}

/// On a farm runner only: the directory refuses a wrong password for the runner account
/// with a no, not unavailable. Never run on an owner's Mac, where a wrong password may
/// count toward the account's lockout.
#[test]
#[ignore = "farm only: a real directory call with a wrong password"]
fn the_runner_account_refuses_a_wrong_password() {
    assert_eq!(
        std::env::var("GITHUB_ACTIONS").as_deref(),
        Ok("true"),
        "this row runs only on a GitHub-hosted runner"
    );
    assert_eq!(
        std::env::var("RUNNER_ENVIRONMENT").as_deref(),
        Ok("github-hosted")
    );
    let own = own_uid();
    assert_eq!(
        verify_own(own, b"crazyagent-farm-row-wrong-password"),
        OdAnswer::No
    );
}
