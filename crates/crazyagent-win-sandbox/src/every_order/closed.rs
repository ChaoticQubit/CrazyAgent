//! A helper is stopped while the guard of a folder in the guarded one ends, and the owner takes somebody off the
//! guarded folder.
use super::wider::{Edits, LETS_IN, LETS_IN_ABOVE, PLAIN, deep, does, run};
use super::*;

/// The projects these rows are about: one that lets nobody in, one whose guarded folder does, one that lets others in
/// from above, and both kinds of the former whose owner had cut the folder.
const OWNS: [Own; 5] = [
    PLAIN,
    LETS_IN,
    LETS_IN_ABOVE,
    Own {
        cut: true,
        ..LETS_IN
    },
    Own { cut: true, ..PLAIN },
];

/// Every agent that was let into the inner folder is gone in the end, and so is whom its owner took off the one around
/// it: the inner folder has what that one passes on, and nobody is let in there by what it once passed on.
fn outlives(name: &str, edits: Edits) {
    for own in OWNS {
        run(&format!("{name}, {own:?}"), &deep(), own, &[edits], (1, 0));
    }
}

/// An agent's start is stopped once it noted what it guards, and its owner closes the folder before that agent starts
/// again: the folder stays closed, whatever the agent may do there.
#[test]
fn what_its_owner_closes_before_an_agent_starts_again_stays_closed() {
    let twice = [GUARDS, HIDES].map(|plan| [plan, plan]);
    let stories = twice
        .each_ref()
        .map(|twice| Story::of(&[], [&twice[..], &[], &[]]));
    for own in OWNS {
        let name = format!("closed between two starts, {own:?}");
        run(&name, &stories, own, &[does(Kind::Close)], (1, 1));
    }
}

#[test]
fn a_group_the_owner_takes_off_is_off_in_the_folder_below_too() {
    outlives("a group is taken off", does(Kind::TakeOff(&GROUP)));
}

#[test]
fn a_group_the_owner_takes_off_a_folder_it_cut_is_off_in_the_folder_below_too() {
    let cut_and_off = [Kind::Close, Kind::TakeOff(&GROUP)].map(|kind| does(kind)[0]);
    outlives("cut, and a group is taken off", cut_and_off);
}

#[test]
fn what_the_owner_resets_is_reset_in_the_folder_below_too() {
    outlives("reset", does(Kind::Reset));
}

/// The owner had cut the folder and lets one program in, and opens it again while its guard ends: that program is
/// still let in.
#[test]
fn a_cut_folder_its_owner_opens_lets_the_same_in() {
    let own = Own { cut: true, ..PLAIN };
    let opened = [Kind::Close, Kind::Open].map(|kind| does(kind)[0]);
    let changes = [does(Kind::Open), opened];
    run("cut, then opened", &deep(), own, &changes, (1, 0));
}
