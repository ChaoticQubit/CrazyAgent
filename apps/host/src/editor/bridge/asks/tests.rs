use super::*;
use std::sync::Arc;
use std::thread;

const LONG: Duration = Duration::from_secs(20);
const SHORT: Duration = Duration::from_millis(80);

fn asking(
    asks: &Arc<Asks>,
    name: &str,
    wait: Duration,
) -> thread::JoinHandle<Result<(), &'static str>> {
    let (asks, what) = (Arc::clone(asks), json!({ "kind": name }));
    thread::spawn(move || asks.put(what, wait))
}

#[test]
fn an_ask_is_given_once_and_ends_with_its_answer() {
    let asks = Arc::new(Asks::default());
    let first = asking(&asks, "one", LONG);
    let given = asks.take(LONG);
    assert_eq!(given["kind"], "one");
    let left = given["left_ms"].as_u64().unwrap();
    assert!(left > 0 && left <= 20_000, "{left}");
    assert_eq!(asks.take(SHORT), Value::Null, "given to a second taker");
    let id = given["ask"].as_u64().unwrap();
    assert_eq!(asks.answer(id + 1, true), Err(UNKNOWN));
    asks.answer(id, true).unwrap();
    assert_eq!(first.join().unwrap(), Ok(()));
    assert_eq!(asks.answer(id, true), Err(UNKNOWN));

    let second = asking(&asks, "two", LONG);
    let id = asks.take(LONG)["ask"].as_u64().unwrap();
    asks.answer(id, false).unwrap();
    assert_eq!(second.join().unwrap(), Err(NOT_SHOWN));
}

#[test]
fn an_ask_whose_time_is_up_is_never_given_or_answered() {
    let asks = Arc::new(Asks::default());
    assert_eq!(
        asking(&asks, "lost", SHORT).join().unwrap(),
        Err(NOT_LISTENING)
    );
    assert_eq!(asks.take(SHORT), Value::Null);

    let taken = asking(&asks, "slow", SHORT);
    let id = asks.take(LONG)["ask"].as_u64().unwrap();
    assert_eq!(taken.join().unwrap(), Err(UNANSWERED));
    assert_eq!(asks.answer(id, true), Err(UNKNOWN));
}

#[test]
fn only_so_much_is_asked_at_once_and_an_end_lets_everyone_go() {
    let asks = Arc::new(Asks::default());
    let waiting: Vec<_> = (0..ASKS_MAX).map(|_| asking(&asks, "x", LONG)).collect();
    while asks.held().asks.len() < ASKS_MAX {
        thread::yield_now();
    }
    assert_eq!(asks.put(json!({}), LONG), Err(FULL));
    for _ in 0..ASKS_MAX {
        assert_ne!(asks.take(LONG), Value::Null);
    }
    let taker = {
        let asks = Arc::clone(&asks);
        thread::spawn(move || asks.take(LONG))
    };
    let began = Instant::now();
    asks.end();
    assert_eq!(taker.join().unwrap(), Value::Null);
    for one in waiting {
        assert_eq!(one.join().unwrap(), Err(UNANSWERED));
    }
    assert_eq!(asks.put(json!({}), LONG), Err(NOT_LISTENING));
    assert!(began.elapsed() < LONG);
}
