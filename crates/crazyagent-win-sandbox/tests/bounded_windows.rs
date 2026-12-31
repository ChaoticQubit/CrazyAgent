#![cfg(windows)]
use crazyagent_win_sandbox::private::bounded;
use std::io::Read as _;
use std::time::{Duration, Instant};

const SHARING_VIOLATION: i32 = 32;

#[test]
fn a_call_that_would_wait_without_end_is_ended_and_the_next_ones_are_not() {
    let (mut reader, writer) = std::io::pipe().expect("a pipe");
    let mut byte = [0];
    for _ in 0..2 {
        let began = Instant::now();
        let ended = bounded(|| reader.read(&mut byte)).expect_err("nothing was written");
        let took = began.elapsed();
        assert_eq!(ended.raw_os_error(), Some(SHARING_VIOLATION), "{ended:?}");
        assert!(took >= Duration::from_millis(400), "{took:?}");
        assert!(took < Duration::from_secs(3), "{took:?}");
        let file = std::env::current_exe().expect("this program");
        for _ in 0..2_000 {
            bounded(|| std::fs::metadata(&file)).expect("a quick call is left alone");
        }
    }
    drop(writer);
    assert_eq!(bounded(|| reader.read(&mut byte)).expect("the end"), 0);
}

#[test]
fn calls_of_many_threads_are_each_ended_in_their_time() {
    let began = Instant::now();
    std::thread::scope(|scope| {
        for _ in 0..16 {
            scope.spawn(|| {
                let (mut reader, _writer) = std::io::pipe().expect("a pipe");
                bounded(|| reader.read(&mut [0])).expect_err("nothing was written");
            });
        }
    });
    let took = began.elapsed();
    assert!(took < Duration::from_secs(5), "{took:?}");
}
