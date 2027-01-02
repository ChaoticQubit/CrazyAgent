use super::*;
use crate::exec::memory;

#[cfg(unix)]
#[test]
fn only_a_limit_on_a_process_that_ended_may_be_left_unset() {
    use rustix::io::Errno;
    assert_eq!(memory::limited(Ok(())), Ok(()));
    assert_eq!(memory::limited(Err(Errno::SRCH)), Ok(()));
    for refused in [Errno::PERM, Errno::INVAL, Errno::NOSYS] {
        assert_eq!(memory::limited(Err(refused)), Err(memory::MEMORY_UNLIMITED));
    }
}

#[cfg(target_os = "macos")]
#[test]
fn a_run_with_a_process_whose_memory_cannot_be_read_holds_too_much() {
    let runs = Runs::default();
    let owner = Owner(7);
    let id = scripted(&runs, owner, "/usr/bin/top -l 0 -s 1 >/dev/null & wait");
    let over = poll_until(Instant::now() + WAIT, || {
        runs.holds_over(owner, id, u64::MAX) == Ok(true)
    });
    assert_eq!(runs.stop(owner, id), Ok(()));
    assert!(over, "a run that cannot be measured went on");
}

#[cfg(target_os = "macos")]
#[test]
fn only_a_process_that_is_not_there_holds_nothing_and_not_for_long() {
    use rustix::io::Errno;
    let now = Instant::now();
    let mut unfound = None;
    assert!(!memory::over(Ok(Some(7)), 7, &mut unfound, now));
    assert!(memory::over(Ok(Some(8)), 7, &mut unfound, now));
    for error in [Errno::PERM, Errno::INVAL, Errno::NOMEM] {
        assert!(
            memory::over(Err(error.into()), 7, &mut unfound, now),
            "{error}"
        );
    }
    let before = memory::UNFOUND_MAX - Duration::from_millis(1);
    assert!(!memory::over(Ok(None), 7, &mut unfound, now));
    assert!(!memory::over(Ok(None), 7, &mut unfound, now + before));
    assert!(memory::over(
        Ok(None),
        7,
        &mut unfound,
        now + memory::UNFOUND_MAX
    ));
    assert!(!memory::over(
        Ok(Some(1)),
        7,
        &mut unfound,
        now + memory::UNFOUND_MAX
    ));
    assert_eq!(unfound, None);
}

/// A run whose leader exits before the wait for its exit begins is no run that holds too much.
#[cfg(target_os = "macos")]
#[test]
fn a_run_that_ends_as_it_starts_does_not_hold_too_much() {
    use crate::exit_wait::tests::hooks;
    let runs = Runs::default();
    let owner = Owner(9);
    hooks::exits_first(true);
    for _ in 0..200 {
        let id = scripted(&runs, owner, "exit 0");
        for _ in 0..20 {
            assert_eq!(runs.holds_over(owner, id, 1 << 30), Ok(false));
        }
        let (_, last) = drained(&runs, owner, id);
        assert_eq!(last.ending, Some(Ending::Code(0)));
    }
    hooks::exits_first(false);
}

/// A limit above the one the program lowered for good is set where this user may raise one, as a shell
/// of its own finds out, and refused in words where it may not.
#[cfg(target_os = "linux")]
#[test]
fn a_run_whose_memory_limit_is_refused_says_so() {
    let mut shell = std::process::Command::new("/bin/bash");
    shell.args(["-c", "ulimit -d 1048576 && ulimit -d 2097152"]);
    let raises = crate::spawn_gate::collected(&mut shell);
    let raises = raises.expect("a shell").status.success();
    let runs = Runs::default();
    let owner = Owner(8);
    let script = "ulimit -d 1048576 && echo lowered-$(ulimit -S -d)-$(ulimit -H -d); sleep 60";
    let id = scripted(&runs, owner, script);
    let told =
        || String::from_utf8_lossy(&runs.read(owner, id, 0).expect("read").data).into_owned();
    let lowered = poll_until(Instant::now() + WAIT, || {
        told().contains("lowered-1048576-1048576")
    });
    assert!(lowered, "the limit was not lowered: {:?}", told());
    let set = runs.limit_memory(owner, id, 2 << 30);
    assert_eq!(runs.stop(owner, id), Ok(()));
    assert_eq!(
        set,
        raises.then_some(()).ok_or(memory::MEMORY_UNLIMITED),
        "raising a hard limit needs rights over it: {:?}",
        rustix::process::geteuid()
    );
}
