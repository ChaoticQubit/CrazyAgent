use super::{TICKETS_MAX, TicketHeld, Tickets};
use std::path::{Path, PathBuf};

/// The target folder a row moves a project to. Output: its path.
fn target() -> PathBuf {
    std::env::temp_dir()
        .join("fs-home-rows")
        .join("home")
        .join("proj-1")
}

#[test]
fn a_ticket_is_held_only_for_its_project_and_target_while_its_guard_lives() {
    let tickets = Tickets::new();
    let target = target();
    let held: TicketHeld<'_> = tickets.hold("proj-1", &target);
    assert!(tickets.held("proj-1", &target), "a held ticket is held");
    assert!(
        !tickets.held("proj-2", &target),
        "a ticket is held for its own project only"
    );
    assert!(
        !tickets.held("proj-1", Path::new("/other")),
        "a ticket is held for its own target only"
    );
    drop(held);
    assert!(
        !tickets.held("proj-1", &target),
        "a dropped ticket is no longer held"
    );
}

#[test]
fn a_ticket_dropped_by_a_panic_is_released() {
    let tickets = Tickets::new();
    let target = target();
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _held = tickets.hold("proj-1", &target);
        panic!("a call holding a ticket panics");
    }));
    assert!(unwound.is_err(), "the call panicked");
    assert!(
        !tickets.held("proj-1", &target),
        "a ticket dropped by a panic is released"
    );
}

#[test]
#[should_panic(expected = "move tickets were never dropped")]
fn the_ticket_table_never_holds_more_than_its_bound() {
    let tickets = Tickets::new();
    let target = target();
    let held = (0..TICKETS_MAX)
        .map(|_| tickets.hold("proj-1", &target))
        .collect::<Vec<_>>();
    assert_eq!(held.len(), TICKETS_MAX, "the table holds its bound");
    let _over = tickets.hold("proj-1", &target);
}

#[test]
fn a_poisoned_ticket_table_still_holds_and_releases() {
    let tickets = Tickets::new();
    std::thread::scope(|scope| {
        let poisoner = scope.spawn(|| {
            let _locked = tickets.lock();
            panic!("a thread panics holding the ticket table");
        });
        assert!(poisoner.join().is_err(), "the thread panicked");
    });
    assert!(tickets.0.is_poisoned(), "the ticket table is poisoned");
    let target = target();
    let held = tickets.hold("proj-1", &target);
    assert!(
        tickets.held("proj-1", &target),
        "a poisoned table still holds a ticket"
    );
    drop(held);
    assert!(
        !tickets.held("proj-1", &target),
        "a poisoned table still releases a ticket"
    );
}

#[test]
#[should_panic(expected = "a held ticket was lost")]
fn a_guard_whose_ticket_was_lost_panics_on_drop() {
    let tickets = Tickets::new();
    let target = target();
    let held = tickets.hold("proj-1", &target);
    tickets.lock().clear();
    drop(held);
}
