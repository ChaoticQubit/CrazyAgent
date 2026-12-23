use super::{PICKS_MAX, PickKind, PickRefusal, Picks};
use std::path::PathBuf;

const PROJECTS: &str = "projects";
const OTHER: &str = "other";
const EXCHANGE: u64 = 7;

/// The owner path every row mints a pick of. Output: the path.
fn target() -> PathBuf {
    PathBuf::from("/owner/picked/home")
}

#[test]
fn the_plugin_a_pick_was_minted_for_takes_it_and_gets_the_path() {
    let picks = Picks::new();
    let held = picks
        .mint(PROJECTS, PickKind::HomeTarget, EXCHANGE, target())
        .unwrap();
    assert_eq!(
        picks.take(PROJECTS, held.id(), PickKind::HomeTarget, EXCHANGE),
        Ok(target())
    );
}

#[test]
fn another_plugins_pick_is_refused() {
    let picks = Picks::new();
    let held = picks
        .mint(PROJECTS, PickKind::HomeTarget, EXCHANGE, target())
        .unwrap();
    assert_eq!(
        picks.take(OTHER, held.id(), PickKind::HomeTarget, EXCHANGE),
        Err(PickRefusal::Refused)
    );
    assert_eq!(
        picks.take(PROJECTS, held.id(), PickKind::HomeTarget, EXCHANGE),
        Ok(target()),
        "a foreign try leaves the pick for its own plugin"
    );
}

#[test]
fn a_pick_is_taken_once() {
    let picks = Picks::new();
    let held = picks
        .mint(PROJECTS, PickKind::HomeTarget, EXCHANGE, target())
        .unwrap();
    assert!(
        picks
            .take(PROJECTS, held.id(), PickKind::HomeTarget, EXCHANGE)
            .is_ok()
    );
    assert_eq!(
        picks.take(PROJECTS, held.id(), PickKind::HomeTarget, EXCHANGE),
        Err(PickRefusal::Refused)
    );
}

#[test]
fn a_pick_whose_exchange_ended_is_refused() {
    let picks = Picks::new();
    let held = picks
        .mint(PROJECTS, PickKind::HomeTarget, EXCHANGE, target())
        .unwrap();
    let id = held.id();
    drop(held);
    assert_eq!(picks.held(), 0, "the guard removes its pick");
    assert_eq!(
        picks.take(PROJECTS, id, PickKind::HomeTarget, EXCHANGE),
        Err(PickRefusal::Refused)
    );
}

#[test]
fn a_pick_dropped_by_a_panic_is_refused() {
    let picks = Picks::new();
    let table = &picks;
    let id = std::thread::scope(|scope| {
        let (sent, got) = std::sync::mpsc::channel();
        let ended = scope
            .spawn(move || {
                let held = table
                    .mint(PROJECTS, PickKind::HomeTarget, EXCHANGE, target())
                    .unwrap();
                sent.send(held.id()).unwrap();
                panic!("the call unwinds while its pick is held");
            })
            .join();
        assert!(ended.is_err());
        got.recv().unwrap()
    });
    assert_eq!(picks.held(), 0);
    assert_eq!(
        picks.take(PROJECTS, id, PickKind::HomeTarget, EXCHANGE),
        Err(PickRefusal::Refused)
    );
}

#[test]
fn a_pick_of_another_exchange_is_refused() {
    let picks = Picks::new();
    let held = picks
        .mint(PROJECTS, PickKind::HomeTarget, EXCHANGE, target())
        .unwrap();
    assert_eq!(
        picks.take(PROJECTS, held.id(), PickKind::HomeTarget, EXCHANGE + 1),
        Err(PickRefusal::Refused)
    );
}

#[test]
fn an_unknown_id_is_refused() {
    let picks = Picks::new();
    let held = picks
        .mint(PROJECTS, PickKind::HomeTarget, EXCHANGE, target())
        .unwrap();
    assert_eq!(
        picks.take(PROJECTS, held.id() + 1, PickKind::HomeTarget, EXCHANGE),
        Err(PickRefusal::Refused)
    );
}

#[test]
fn the_table_holds_sixteen_picks_and_never_gives_an_id_twice() {
    let picks = Picks::new();
    let mut held = Vec::new();
    for _ in 0..PICKS_MAX {
        held.push(
            picks
                .mint(PROJECTS, PickKind::HomeTarget, EXCHANGE, target())
                .unwrap(),
        );
    }
    assert_eq!(
        picks
            .mint(PROJECTS, PickKind::HomeTarget, EXCHANGE, target())
            .map(|held| held.id()),
        Err(PickRefusal::Full)
    );
    assert_eq!(picks.held(), PICKS_MAX);
    let ids: Vec<u64> = held.iter().map(|held| held.id()).collect();
    let distinct: std::collections::BTreeSet<u64> = ids.iter().copied().collect();
    assert_eq!(distinct.len(), PICKS_MAX);
    let dropped = held.remove(0).id();
    let next = picks
        .mint(PROJECTS, PickKind::HomeTarget, EXCHANGE, target())
        .unwrap();
    assert!(!ids.contains(&next.id()), "{dropped} is never reused");
}

#[test]
fn each_pick_id_is_drawn_and_not_counted() {
    let picks = Picks::new();
    let first = picks
        .mint(PROJECTS, PickKind::HomeTarget, EXCHANGE, target())
        .unwrap();
    let second = picks
        .mint(OTHER, PickKind::HomeTarget, EXCHANGE, target())
        .unwrap();
    assert_ne!(first.id(), second.id());
    assert!(
        first.id() > u64::from(u16::MAX),
        "an id is no small counter"
    );
    assert_eq!(
        picks.take(OTHER, second.id(), PickKind::HomeTarget, EXCHANGE),
        Ok(target())
    );
    assert_eq!(
        picks.take(PROJECTS, first.id(), PickKind::HomeTarget, EXCHANGE),
        Ok(target()),
        "the other plugin's take of id 1 leaves this plugin's id 1"
    );
}

#[test]
fn the_refusal_codes_name_no_path() {
    assert_eq!(PickRefusal::Refused.code(), "fs_pick_refused");
    assert_eq!(PickRefusal::Full.code(), "fs_picks_full");
}
