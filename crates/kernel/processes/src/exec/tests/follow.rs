use super::*;

/// Reads a run to its end as a follower. Inputs: the table, the owner, the run and the
/// position. Output: the bytes, and how many were lost on the way.
fn followed_to_the_end(runs: &Runs, owner: Owner, run: RunId, mut from: u64) -> (Vec<u8>, u64) {
    let (mut all, mut dropped) = (Vec::new(), 0);
    let ended = poll_until(Instant::now() + WAIT, || {
        loop {
            let read = runs.follow(owner, run, from).unwrap();
            from = read.next;
            dropped += read.dropped;
            all.extend_from_slice(&read.data);
            if read.ended || read.data.is_empty() {
                return read.ended;
            }
        }
    });
    assert!(ended, "the run did not end within {WAIT:?}");
    (all, dropped)
}

/// Waits until a run's kept output is full, and sees that none of it is dropped in the time a
/// run that waits for nobody drops all of it.
fn filled(runs: &Runs, owner: Owner, run: RunId) {
    let run = runs.found(owner, run).unwrap();
    let full = poll_until(Instant::now() + WAIT, || {
        locked(&run.output).out.bytes.len() + CHUNK_BYTES > KEPT_BYTES_MAX
    });
    assert!(full, "the run never filled its output");
    let lost = poll_until(Instant::now() + Duration::from_millis(200), || {
        locked(&run.output).out.start > 0
    });
    assert!(!lost, "output its reader has not seen is dropped");
}

#[test]
fn a_run_that_is_followed_waits_for_its_reader_and_loses_nothing() {
    let runs = Runs::default();
    let owner = Owner(1);
    let flood = 3 * KEPT_BYTES_MAX;
    let run = started(&runs, owner, &format!("flood:{flood}"));
    assert_eq!(runs.follow(owner, run, 0).unwrap().dropped, 0);
    filled(&runs, owner, run);
    let held = runs.read(owner, run, 0).unwrap();
    assert_eq!(held.dropped, 0, "nothing its reader has not seen is lost");
    let (all, dropped) = followed_to_the_end(&runs, owner, run, 0);
    assert_eq!(dropped, 0);
    let bytes = &all[after_mark(&all)..];
    assert!(bytes.len() >= flood);
    for (at, byte) in bytes[..flood].iter().enumerate() {
        assert_eq!(*byte, flood_byte(at), "byte {at}");
    }
}

#[test]
fn the_last_output_of_a_followed_run_that_ended_reaches_its_reader() {
    let runs = Runs::default();
    let owner = Owner(1);
    let run = started(&runs, owner, &format!("flood:{}", KEPT_BYTES_MAX + 4096));
    assert_eq!(runs.follow(owner, run, 0).unwrap().dropped, 0);
    filled(&runs, owner, run);
    let (all, dropped) = followed_to_the_end(&runs, owner, run, 0);
    assert_eq!(dropped, 0);
    assert!(all.len() - after_mark(&all) >= KEPT_BYTES_MAX + 4096);
}

#[test]
fn a_run_goes_on_once_its_reader_no_longer_reads() {
    let runs = Runs::default();
    let owner = Owner(1);
    let run = started(&runs, owner, &format!("flood:{}", 3 * KEPT_BYTES_MAX));
    assert_eq!(runs.follow(owner, run, 0).unwrap().dropped, 0);
    let ended = poll_until(Instant::now() + WAIT, || {
        runs.read(owner, run, 0).unwrap().ending.is_some()
    });
    assert!(ended, "the run did not end within {WAIT:?}");
    assert!(runs.read(owner, run, 0).unwrap().dropped >= 2 * KEPT_BYTES_MAX as u64);
}

#[test]
fn a_run_that_waits_for_its_reader_ends_when_it_is_stopped() {
    let runs = Runs::default();
    let owner = Owner(1);
    let run = started(&runs, owner, &format!("flood:{}", 3 * KEPT_BYTES_MAX));
    assert_eq!(runs.follow(owner, run, 0).unwrap().dropped, 0);
    filled(&runs, owner, run);
    let stopping = Instant::now();
    runs.stop(owner, run).unwrap();
    assert!(poll_until(Instant::now() + WAIT, || runs.live_threads() == 0));
    assert!(stopping.elapsed() < FOLLOW_WAIT, "{:?}", stopping.elapsed());
}

#[test]
fn a_run_goes_on_when_its_reader_reads_the_same_output_again_and_again() {
    let runs = Runs::default();
    let owner = Owner(1);
    let run = started(&runs, owner, &format!("flood:{}", 3 * KEPT_BYTES_MAX));
    let ended = poll_until(Instant::now() + WAIT, || {
        runs.follow(owner, run, 0).unwrap().ending.is_some()
    });
    assert!(ended, "the run did not end within {WAIT:?}");
}

#[test]
fn a_reader_that_stays_at_one_position_holds_a_run_only_once() {
    let runs = Runs::default();
    let owner = Owner(1);
    let run = started(&runs, owner, &format!("paced:{KEPT_BYTES_MAX}"));
    let lost_past = |before: u64| {
        let mut dropped = 0;
        let more = poll_until(Instant::now() + WAIT, || {
            dropped = runs.follow(owner, run, 0).unwrap().dropped;
            dropped > before
        });
        assert!(more, "the run did not go on within {WAIT:?}");
        dropped
    };
    let mut dropped = lost_past(0);
    let moved = Instant::now();
    for _ in 0..4 {
        runs.write(owner, run, b".").unwrap();
        dropped = lost_past(dropped);
    }
    assert!(moved.elapsed() < FOLLOW_WAIT, "it was held again");
    runs.stop(owner, run).unwrap();
}
