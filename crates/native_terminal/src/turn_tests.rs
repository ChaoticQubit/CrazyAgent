use super::*;
use crate::a11y;
use crate::host::{Ending, Feeder};
use crate::pane::{Action, Input, UPDATE_WAIT};
use crate::table::tests::entry;
use std::pin::pin;
use std::task::{Context, Poll, Waker};
use std::time::Duration;

/// The most one turn does: its work, the eight costliest sequences that may start in its last
/// part, one that ends in it and the bytes of the part.
const MOST: usize = TURN_WORK + 9 * 2 * 65_535 + 512;

/// Few bytes that are much work: each fills, moves or clears many cells.
const FLOODS: [&str; 7] = [
    "a\x1b[65535b",
    "\u{6a21}\x1b[65535b",
    "\x1b[4ha\x1b[65535b",
    "\x1b[3g\x1b[999C\x1b[65535Z",
    "x\x1b#8\x1b[2J",
    "\x1b[?3h\x1b[?3l\x1b[?1049h\x1b[?1049l",
    "\x1b[H\x1b[65535L\x1b[65535T\x1b[65535S",
];

fn table(views: usize, size: (u16, u16)) -> Table<()> {
    let mut table = Table::default();
    for _ in 0..views {
        let page = table.fresh();
        let mut entry = entry("main");
        assert!(entry.pane.on_attached(size.0, size.1));
        entry.pane.dirty = false;
        table.insert(page, entry);
    }
    table
}

fn output(view: u64, text: &str) -> Fed {
    Fed::Output {
        view,
        bytes: text.as_bytes().to_vec(),
        dropped: 0,
        quiet: false,
    }
}

fn now<T>(waits: impl Future<Output = T>) -> Option<T> {
    match pin!(waits).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(done) => Some(done),
        Poll::Pending => None,
    }
}

fn arrive(table: &mut Table<()>, fed: Fed) {
    let arrived = now(Feeder::default().roomed(fed)).expect("a new feeder has room");
    table.arrive(arrived);
}

fn shown(table: &Table<()>, view: u64) -> Vec<String> {
    let pane = &table.get(view).expect("an open view").pane;
    let grid = a11y::visible(pane.term().expect("an attached view"));
    let text = |row: &Vec<a11y::Glyph>| row.iter().map(|glyph| glyph.text.as_str()).collect();
    grid.rows.iter().map(text).collect()
}

#[test]
fn a_turn_does_a_bounded_work_whatever_is_printed_and_the_rest_follows_in_order() {
    for size in [(200, 50), (300, 200)] {
        for flood in FLOODS {
            for (open, close) in [("", ""), ("\x1b[?2026h", "\x1b[?2026l")] {
                let mut table = table(2, size);
                let text = format!("{open}{}{close}", flood.repeat(60));
                let end = "\x1b[4l\x1b[H\x1b[Jthe end";
                arrive(&mut table, output(1, &text));
                arrive(&mut table, output(1, end));
                let mut ran = 0;
                let mut total = 0;
                while !table.get(1).unwrap().waiting.is_empty() {
                    let turn = table.turn(Instant::now());
                    assert!(turn.work <= MOST, "{flood:?} {}", turn.work);
                    ran += 1;
                    total += turn.work;
                    assert!(ran < 10_000, "{flood:?} ends");
                }
                assert!(ran >= total / MOST, "{flood:?} {ran} {total}");
                let whole = &mut table.get_mut(2).unwrap().pane;
                whole.on_output(text.as_bytes());
                whole.on_output(end.as_bytes());
                assert_eq!(shown(&table, 1), shown(&table, 2), "{flood:?}");
                assert_eq!(shown(&table, 1)[0].trim_end(), "the end");
            }
        }
    }
}

#[test]
fn a_quiet_view_is_read_soon_while_all_others_print_without_end() {
    let mut table = table(VIEWS_MAX, (200, 50));
    let flood = FLOODS[0].repeat(400);
    for view in 1..VIEWS_MAX as u64 {
        arrive(&mut table, output(view, &flood));
    }
    for _ in 0..2 * VIEWS_MAX {
        table.turn(Instant::now());
    }
    let quiet = VIEWS_MAX as u64;
    arrive(&mut table, output(quiet, "$ "));
    let mut ran = 0;
    while !table.get(quiet).unwrap().waiting.is_empty() {
        table.turn(Instant::now());
        ran += 1;
    }
    assert_eq!(ran, 1, "turns until it is read");
    assert!(table.get(quiet).unwrap().pane.dirty, "it is drawn at once");
    assert_eq!(shown(&table, quiet)[0].trim_end(), "$");
    let read: Vec<usize> = (1..quiet)
        .map(|view| table.get(view).unwrap().waiting.read)
        .collect();
    let (least, most) = (read.iter().min().unwrap(), read.iter().max().unwrap());
    assert!(*most <= 3 * least.max(&40), "even shares: {read:?}");
}

#[test]
fn a_feeder_waits_until_its_view_has_read_and_no_longer_than_the_view_is_open() {
    let mut table = table(2, (200, 50));
    let feeders = [Feeder::default(), Feeder::default()];
    let flood = FLOODS[0].repeat(400);
    for _ in 0..VIEW_FEDS_MAX {
        let arrived = now(feeders[0].roomed(output(1, &flood))).expect("room");
        table.arrive(arrived);
    }
    assert!(now(feeders[0].roomed(output(1, "more"))).is_none());
    table.turn(Instant::now());
    assert!(now(feeders[0].roomed(output(1, "more"))).is_none());
    assert!(now(feeders[1].roomed(output(2, "other"))).is_some());
    while table.get(1).unwrap().waiting.feds.len() == VIEW_FEDS_MAX {
        table.turn(Instant::now());
    }
    let arrived = now(feeders[0].roomed(output(1, "more"))).expect("one was read");
    table.arrive(arrived);
    assert!(now(feeders[0].roomed(output(1, "more"))).is_none());
    drop(table.remove(1));
    assert!(now(feeders[0].roomed(output(1, "late"))).is_some());
}

#[test]
fn what_was_lost_the_answers_and_the_end_keep_their_place_in_the_output() {
    let mut table = table(1, (60, 8));
    arrive(&mut table, output(1, "one\x1b[6n\x1b[6n"));
    arrive(
        &mut table,
        Fed::Output {
            view: 1,
            bytes: b"two\x1b[6n".to_vec(),
            dropped: 7,
            quiet: true,
        },
    );
    let ending = Ending::Exited(Some(3));
    arrive(&mut table, Fed::Ended { view: 1, ending });
    let turn = table.turn(Instant::now());
    let answers = Asked::Reply(b"\x1b[1;4R\x1b[1;4R".to_vec());
    let ended = Asked::Ended("terminal_ended".to_owned());
    assert_eq!(turn.asked, [(1, answers), (1, ended)]);
    assert_eq!(turn.views, [1]);
    let rows: Vec<String> = shown(&table, 1);
    let rows: Vec<&str> = rows.iter().map(|row| row.trim_end()).collect();
    let lost = "[7 bytes of earlier output were dropped]";
    assert_eq!(
        rows[..4],
        ["one", lost, "two", "[the program ended with code 3]"]
    );
}

#[test]
fn a_view_is_drawn_when_it_caught_up_and_now_and_then_when_it_never_does() {
    let mut table = table(1, (200, 50));
    arrive(&mut table, output(1, &FLOODS[0].repeat(400)));
    let mut since = 0;
    let mut drawn = 0;
    while !table.get(1).unwrap().waiting.is_empty() {
        since += table.turn(Instant::now()).work;
        let pane = &mut table.get_mut(1).unwrap().pane;
        if std::mem::take(&mut pane.dirty) {
            drawn += 1;
            since = 0;
        }
        assert!(since < FRAME_WORK + MOST, "{since}");
    }
    assert!((2..=14).contains(&drawn), "{drawn}");
}

#[test]
fn a_synchronized_update_is_drawn_whole_or_after_its_longest_wait() {
    let mut table = table(1, (40, 6));
    arrive(&mut table, output(1, "\x1b[?2026hhalf"));
    table.turn(Instant::now());
    let later = Instant::now() + UPDATE_WAIT;
    let pane = &table.get(1).unwrap().pane;
    assert!(pane.dirty && pane.held(Instant::now()) && !pane.held(later));
    arrive(&mut table, output(1, " whole\x1b[?2026l"));
    table.turn(Instant::now());
    let pane = &table.get(1).unwrap().pane;
    assert!(pane.dirty && !pane.held(Instant::now()));
    assert_eq!(shown(&table, 1)[0].trim_end(), "half whole");
}

#[test]
fn updates_that_follow_each_other_without_a_rest_are_drawn_between_two_of_them() {
    let mut table = table(1, (200, 50));
    let update = format!("\x1b[?2026h{}\x1b[?2026l", FLOODS[0].repeat(2));
    arrive(&mut table, output(1, &update.repeat(160)));
    let mut whole = 0;
    while !table.get(1).unwrap().waiting.is_empty() {
        table.turn(Instant::now());
        let pane = &mut table.get_mut(1).unwrap().pane;
        if pane.dirty && !pane.held(Instant::now()) {
            pane.drew();
            whole += 1;
        }
    }
    assert!(whole >= 5, "{whole}");
}

/// The times at which a view is drawn, looked at every 10 ms for 5 s. Input: what is done to the
/// table before each look, given the milliseconds so far.
fn drawn_at(mut before: impl FnMut(&mut Table<()>, u64)) -> Vec<u64> {
    let mut table = table(1, (40, 6));
    let start = Instant::now();
    let mut drawn = Vec::new();
    for at in (0..5_000).step_by(10) {
        before(&mut table, at);
        let now = start + Duration::from_millis(at);
        table.turn(now);
        let pane = &mut table.get_mut(1).unwrap().pane;
        if pane.dirty && !pane.held(now) {
            pane.drew();
            drawn.push(at);
        }
    }
    drawn
}

/// The longest time between two of the times, from 0 to the end of the 5 s.
fn longest_gap(drawn: &[u64]) -> u64 {
    let ends = [&[0], drawn, &[5_000]].concat();
    ends.windows(2).map(|two| two[1] - two[0]).max().unwrap()
}

#[test]
fn an_update_that_starts_as_the_last_one_ends_does_not_keep_a_view_from_being_drawn() {
    for (name, text, dropped) in [
        ("end and start at once", "\x1b[?2026l\x1b[?2026hx", 0),
        (
            "whole updates and a start",
            "\x1b[?2026lx\x1b[?2026h\x1b[?2026l\x1b[?2026h",
            0,
        ),
        ("starts alone", "x\x1b[?2026h", 0),
        ("a reset and a start", "\x1bcx\x1b[?2026h", 0),
        ("output lost and a start", "x\x1b[?2026h", 7),
    ] {
        let drawn = drawn_at(|table, at| {
            if at % 100 == 0 {
                let mut fed = output(1, text);
                if let Fed::Output { dropped: lost, .. } = &mut fed {
                    *lost = dropped;
                }
                arrive(table, fed);
            }
        });
        assert!(longest_gap(&drawn) <= 200, "{name}: {drawn:?}");
    }
}

#[test]
fn scrolling_is_drawn_while_updates_follow_each_other() {
    let up = || Input::Wheel {
        lines: 1,
        cell: (1, 1),
    };
    let mut offsets = Vec::new();
    let drawn = drawn_at(|table, at| {
        if at == 0 {
            arrive(table, output(1, &"line\r\n".repeat(300)));
        }
        if at % 100 == 0 {
            arrive(table, output(1, "\x1b[?2026l\x1b[?2026h"));
        }
        let pane = &mut table.get_mut(1).unwrap().pane;
        if at % 50 == 30 {
            assert_eq!(pane.apply(up()), Action::Local);
        }
        offsets.push(pane.term().unwrap().grid().display_offset());
    });
    assert!(longest_gap(&drawn) <= 200, "{drawn:?}");
    assert_eq!(offsets.last(), Some(&100));
}

#[test]
fn a_whole_update_is_drawn_at_once_and_a_new_one_has_its_whole_wait() {
    let drawn = drawn_at(|table, at| match at {
        1_000 | 1_200 => arrive(table, output(1, "\x1b[?2026hhalf")),
        1_050 => arrive(table, output(1, " whole\x1b[?2026l")),
        3_000 => arrive(table, output(1, "\x1b[?2026l")),
        3_040 => arrive(table, output(1, "\x1b[?2026hlast")),
        _ => {}
    });
    assert_eq!(drawn, [1_050, 1_350, 3_000, 3_190]);
}

#[test]
fn the_views_are_woken_for_the_one_that_is_due_first() {
    let mut table = table(3, (40, 6));
    let start = Instant::now();
    assert_eq!(table.held_for(start), None);
    arrive(&mut table, output(1, "\x1b[?2026ha"));
    table.turn(start);
    assert_eq!(table.held_for(start), Some(UPDATE_WAIT));
    arrive(&mut table, output(2, "\x1b[?2026hb"));
    let later = start + UPDATE_WAIT / 3;
    table.turn(later);
    assert_eq!(table.held_for(later), Some(UPDATE_WAIT * 2 / 3));
    let due = start + UPDATE_WAIT;
    assert!(!table.get(1).unwrap().pane.held(due));
    assert_eq!(table.held_for(due), Some(UPDATE_WAIT / 3));
}
