//! A program beside the agents copies the entry by which a guard tells its list, or moves a folder that has one.
use super::wider::{Edits, LETS_IN, LETS_IN_ABOVE, PLAIN, deep, does, run};
use super::*;

const R: &[u8] = &AGENTS[0];
const Q: &[u8] = &AGENTS[1];
/// An agent that comes to none of the folders.
const NEVER: &[u8] = &AGENTS[2];

fn then(first: Kind, second: Kind) -> Edits {
    [first, second].map(|kind| does(kind)[0])
}

/// Walks the stories of two agents, one of them stopped, in projects that let others in or do not.
fn walks(name: &str, edits: &[Edits]) {
    for own in [PLAIN, LETS_IN, LETS_IN_ABOVE] {
        run(name, &two(), own, edits, (1, 0));
    }
}

/// The copied entry may be one of an agent that guards the folder. The folder then lets in some of those its owner
/// lets in or did before the agents came, and never anybody else nor an agent that ended.
#[test]
fn a_copied_entry_lets_nobody_in_whom_the_owner_never_did() {
    let (off, close) = (Kind::TakeOffSeen(&OTHER), Kind::Close);
    let copies = [
        does(Kind::Copies(R)),
        does(Kind::Copies(Q)),
        then(Kind::Copies(R), off),
        then(Kind::Copies(Q), off),
        then(Kind::Copies(R), close),
        then(Kind::Copies(Q), close),
    ];
    walks("copied", &copies);
}

/// A folder guarded elsewhere is put in the place of one that is guarded there.
#[test]
fn a_guarded_folder_that_is_moved_lets_nobody_in_whom_the_owner_never_did() {
    walks("moved", &[R, Q].map(|sid| does(Kind::Brings(sid))));
}

/// The folder that is put there is as an agent wants it that is kept out of it, with that agent's own entry, and the
/// one in it still lets others in: the agent is not started as if it were shut out of both.
#[test]
fn a_folder_with_the_entry_is_gone_through_like_any_other() {
    for own in [LETS_IN, LETS_IN_ABOVE] {
        let brought = [Q, R].map(|sid| does(Kind::Brings(sid)));
        run("moved, nested", &deep(), own, &brought, (1, 0));
    }
}

/// While no helper is stopped, whom the owner took off stays off beside a copied entry, too.
#[test]
fn whom_the_owner_took_off_stays_off_beside_a_copied_entry() {
    let edits = [R, Q].map(|sid| then(Kind::Copies(sid), Kind::TakeOffSeen(&OTHER)));
    for own in [PLAIN, LETS_IN, LETS_IN_ABOVE] {
        run("copied, one taken off", &two(), own, &edits, (0, 0));
    }
}

/// Where no guard of that agent comes to the folder, its entry means nothing there: the folder is as its owner has it
/// in the end, that entry with it. The order in which guards' entries stand means nothing either.
#[test]
fn an_entry_no_guard_here_wrote_means_nothing() {
    let all = [Kind::Copies(NEVER), Kind::Brings(NEVER), Kind::Reorders];
    walks("no guard's", &all.map(does));
}

/// The folder had the entry of an agent before the first guard came to it, and its owner closes it while a helper is
/// stopped or a write fails: it stays closed, also where that agent comes and guards nothing. Where it never comes the
/// folder is as its owner has it in the end, that entry with it. Where the guard is that agent's own nobody is let in
/// whom the owner never let in. Where nothing comes from above, to close the folder changes none of its entries.
#[test]
fn an_entry_from_before_the_first_guard_means_nothing() {
    let first = [
        Story::of(&[], [&[GUARDS], &[READS], &[]]),
        Story::of(&[], [&[HIDES, ENDS], &[WRITES], &[]]),
    ];
    let both = two().split_off(10);
    let changes = [does(Kind::Close), then(Kind::Close, Kind::TakeOff(&GROUP))];
    let alone = [PLAIN, LETS_IN].map(|own| Own { keeps: true, ..own });
    for lets in [PLAIN, LETS_IN_ABOVE].into_iter().chain(alone) {
        for (stories, sid) in [(&first[..], NEVER), (&first, Q), (&both, NEVER), (&both, R)] {
            let own = Own {
                marked: Some(sid),
                ..lets
            };
            let changes = &changes[..if own.keeps { 1 } else { 2 }];
            for stopped in [(1, 0), (0, 1)] {
                run("before the first guard", stories, own, changes, stopped);
            }
        }
    }
}
