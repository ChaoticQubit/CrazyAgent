//! Guards one in the other, writes Windows does not do, each kind of change the owner makes, and a project whose
//! owner lets packaged programs in.
use super::*;

const DEEP: Act = Act::Start(Plan::GuardsDeep);
const HIDES_DEEP: Act = Act::Start(Plan::HidesDeep);
const HIDES_IN: Act = Act::Start(Plan::HidesIn);
const INSIDE_DEEP: Act = Act::Start(Plan::InsideGuardsDeep);
pub(super) const PLAIN: Own = Own {
    cut: false,
    lets: None,
    marked: None,
    keeps: false,
};
/// The guarded folder lets packaged programs in by entries of its own, and by those of the project.
pub(super) const LETS_IN: Own = Own {
    lets: Some(GUARDED),
    ..PLAIN
};
pub(super) const LETS_IN_ABOVE: Own = Own {
    lets: Some(0),
    ..PLAIN
};
const NO_EDIT: Edits = [None; 2];
const LETS_A_STRANGER_IN: Edits = [Some(EDITS[4]), None];

pub(super) type Edits = [Option<Edit>; 2];

pub(super) const fn does(kind: Kind) -> Edits {
    [Some(Edit { at: GUARDED, kind }), None]
}

const fn adds(at: usize, allows: bool, sid: &'static [u8]) -> Edits {
    [Some(Edit::add(at, allows, sid)), None]
}

/// Walks some stories with each of some changes of the owner's. Inputs: a name, the stories, the owner's project,
/// the changes, and how many helpers are stopped and how many writes fail.
pub(super) fn run(
    name: &str,
    stories: &[Story],
    own: Own,
    edits: &[Edits],
    (kills, fails): (u8, u8),
) {
    let cases = stories.iter().flat_map(|story| {
        edits.iter().map(move |edits| Case {
            own,
            edits: *edits,
            fails,
            ..story.case(None, kills)
        })
    });
    every_order_of(name, &cases.collect::<Vec<_>>());
}

/// The stories in which no agent keeps every other one out.
fn nobody_hides() -> Vec<Story> {
    let mut stories = two();
    stories.retain(|story| !story.any(|plan| plan == Plan::Hides));
    stories
}

/// Two agents with guards one in the other.
pub(super) fn deep() -> Vec<Story> {
    vec![
        Story::of(&[(R, WRITES), (Q, HIDES_IN)], [&[READS], &[ENDS], &[]]),
        Story::of(&[(R, WRITES)], [&[READS], &[HIDES_IN, ENDS], &[]]),
        Story::of(&[(R, HIDES_IN)], [&[WRITES], &[DEEP], &[]]),
        Story::of(&[(R, DEEP), (Q, GUARDS)], [&[ENDS], &[ENDS], &[]]),
        Story::of(&[(R, DEEP), (Q, HIDES)], [&[GUARDS], &[DEEP], &[]]),
        Story::of(&[(R, DEEP)], [&[ENDS], &[HIDES], &[]]),
        Story::of(&[(R, INSIDE), (Q, HIDES_DEEP)], [&[NOTHING], &[ENDS], &[]]),
        Story::of(&[(R, HIDES_DEEP), (Q, INSIDE)], [&[ENDS], &[READS], &[]]),
    ]
}

/// As [`deep`], with an agent that writes in the guarded folder and guards the one in it. What such a root itself
/// gives other packaged programs beyond its role is narrowed and does not come back.
fn deep_in_a_root() -> Vec<Story> {
    vec![
        Story::of(
            &[(R, INSIDE_DEEP), (Q, GUARDS)],
            [&[NOTHING], &[HIDES_IN, ENDS], &[]],
        ),
        Story::of(&[(R, INSIDE_DEEP)], [&[DEEP], &[HIDES_DEEP], &[]]),
    ]
}

#[test]
fn guards_stand_one_in_the_other() {
    let all = [deep(), deep_in_a_root()].concat();
    run("nested, one stopped", &all, PLAIN, &[NO_EDIT], (1, 0));
    run("nested, one write fails", &all, PLAIN, &[NO_EDIT], (0, 1));
}

#[test]
fn windows_does_not_do_one_write() {
    run("one write fails", &two(), PLAIN, &[NO_EDIT], (0, 1));
    run(
        "one write fails, let in",
        &two(),
        LETS_IN,
        &[NO_EDIT],
        (0, 1),
    );
}

/// An entry for every packaged program, for every restricted one, for a capability or for another container lets
/// no agent do what its profile hides or guards, also where another agent's guard made it one of the folder's own.
#[test]
fn nobody_gets_in_by_an_entry_for_others() {
    let all = [deep(), deep_in_a_root()].concat();
    run("let in, nested", &deep(), LETS_IN, &[NO_EDIT], (1, 0));
    run(
        "let in above, nested",
        &all,
        LETS_IN_ABOVE,
        &[NO_EDIT],
        (1, 0),
    );
    run("let in", &two(), LETS_IN, &[NO_EDIT], (1, 0));
    run("let in above", &two(), LETS_IN_ABOVE, &[NO_EDIT], (1, 0));
}

/// What the owner does while the folder lets others in is all there is when the last guard ends. An entry a guard
/// took off is not there for the owner to take away.
#[test]
fn what_the_owner_lets_in_outlives_each_change() {
    let kinds = [
        does(Kind::Open),
        does(Kind::Reset),
        does(Kind::Close),
        does(Kind::TakeOff(&GROUP)),
        adds(GUARDED, false, &STRANGER),
        adds(0, true, &ACCOUNT),
        LETS_A_STRANGER_IN,
    ];
    run("let in, each change", &two(), LETS_IN, &kinds, (0, 0));
    let stopped = [LETS_A_STRANGER_IN, does(Kind::Reset)];
    run(
        "let in, one stopped",
        &two()[..6],
        LETS_IN,
        &stopped,
        (1, 0),
    );
    let takes = [
        does(Kind::TakeOff(&OTHER)),
        does(Kind::TakeOff(&ALL_APPLICATION_PACKAGES)),
    ];
    run(
        "let in, taken off",
        &nobody_hides(),
        LETS_IN,
        &takes,
        (0, 0),
    );
    let cut = Own {
        cut: true,
        ..LETS_IN
    };
    let kinds = [NO_EDIT, LETS_A_STRANGER_IN, does(Kind::Open)];
    run("cut by its owner", &two(), cut, &kinds, (0, 0));
}

#[test]
fn what_the_owner_lets_in_outlives_a_change_beside_nested_guards() {
    let changes = [LETS_A_STRANGER_IN, adds(0, true, &STRANGER)];
    run("nested, let in", &deep(), LETS_IN, &changes, (0, 0));
    run(
        "nested, let in above",
        &deep(),
        LETS_IN_ABOVE,
        &changes,
        (0, 0),
    );
    let inner = [adds(CHILD, true, &STRANGER)];
    run("nested, the inner one", &deep(), PLAIN, &inner, (0, 0));
    run(
        "nested, the inner one, let in",
        &deep()[..3],
        LETS_IN,
        &inner,
        (0, 0),
    );
}

#[test]
fn what_the_owner_lets_in_outlives_a_held_folder_and_an_absent_drive() {
    let stories = two();
    for (name, way) in [
        ("let in, a program holds it", Way::Held),
        ("let in, the drive goes", Way::Away),
    ] {
        let cases = stories[..2].iter().map(|story| Case {
            own: LETS_IN,
            edits: LETS_A_STRANGER_IN,
            ..story.shut(way, 0)
        });
        every_order_of(name, &cases.collect::<Vec<_>>());
    }
}

/// The owner lets somebody in and takes him off again. Where an agent hides the folder, the owner can take off only
/// what is there to be seen: one the guard took off meanwhile is let in again when it ends.
#[test]
fn the_owner_changes_the_folder_twice() {
    let twice = |kind| [[LETS_A_STRANGER_IN[0], does(kind)[0]]];
    let seen = twice(Kind::TakeOffSeen(&STRANGER));
    run("two changes", &two(), LETS_IN, &seen, (0, 0));
    let blind = twice(Kind::TakeOff(&STRANGER));
    let stories = nobody_hides();
    run("two changes, unseen", &stories, LETS_IN, &blind, (0, 0));
}

/// A folder its owner cuts stays cut, also where the helper that had given it back was stopped before it noted that.
#[test]
fn a_folder_its_owner_cuts_stays_cut() {
    let closes = [does(Kind::Close)];
    run("the owner cuts", &two(), PLAIN, &closes, (0, 0));
    let alone = [
        Story::of(&[(R, GUARDS)], [&[WRITES, WRITES], &[], &[]]),
        Story::of(&[(R, GUARDS)], [&[ENDS], &[], &[]]),
    ];
    run(
        "the owner cuts, one stopped",
        &alone,
        PLAIN,
        &closes,
        (1, 0),
    );
    run("the owner cuts, let in", &alone, LETS_IN, &closes, (1, 0));
}

/// Two agents that end one beside the other, of which the first guards the folder.
fn ends(first: Act, second: Act) -> Story {
    Story::of(&[(R, first), (Q, second)], [&[ENDS], &[ENDS], &[]])
}

/// The last release is stopped right after it gave the folder its list back, and another agent starts or ends before
/// it is finished. The owner cuts the folder then, and it stays cut. What an agent that hides the folder writes
/// there is the very list the owner makes by that, unless the folder lets others in.
#[test]
fn a_folder_its_owner_cuts_beside_another_agent_stays_cut() {
    let starts = [WRITES, READS, GUARDS];
    let starts = starts.map(|act| Story::of(&[(R, GUARDS)], [&[ENDS], &[act], &[]]));
    let mut all = [ends(GUARDS, WRITES), ends(GUARDS, GUARDS)].to_vec();
    all.extend(starts);
    let closes = [does(Kind::Close)];
    run("cut beside another", &all, PLAIN, &closes, (1, 0));
    all.push(ends(HIDES, WRITES));
    run("cut beside another, let in", &all, LETS_IN, &closes, (1, 0));
    run(
        "cut beside another, let in above",
        &all,
        LETS_IN_ABOVE,
        &closes,
        (1, 0),
    );
}

/// A folder is hidden and lets others in. Its last release is stopped before it gives the folder its list back, and
/// the owner has the folder take from above again while another agent finishes that. What the guard took off is there
/// again: it is not what the owner took off.
#[test]
fn a_folder_its_owner_opens_beside_another_agent_lets_the_same_in() {
    let all = [ENDS, WRITES].map(|act| Story::of(&[(R, HIDES)], [&[act], &[INSIDE], &[]]));
    let opens = [does(Kind::Open)];
    run("opened beside another", &all, LETS_IN, &opens, (1, 0));
}

/// A folder lets others in from above. Its guard is stopped once the folder has its list back, and another agent
/// ends. What the owner takes off after cutting the folder stays off: a copy of what came from above is its own.
#[test]
fn what_the_owner_takes_off_a_folder_it_cut_stays_off() {
    let all = [INSIDE, WRITES].map(|act| ends(GUARDS, act));
    let edits = [Kind::Close, Kind::TakeOffSeen(&OTHER)].map(|kind| does(kind)[0]);
    run("cut and taken off", &all, LETS_IN_ABOVE, &[edits], (1, 0));
}

/// A program is deleting the folder in the guarded one, so the agent whose guard ended goes on with its release
/// later, while another one comes and a helper is stopped. What the owner does to the guarded folder meanwhile
/// stays: what it cut, whom it let in and whom it took off.
#[test]
fn what_the_owner_does_outlives_a_guard_that_ends_beside_a_deletion() {
    let story = |guard, act| Story::of(&[(R, guard)], [&[ENDS], &[act], &[]]);
    let pairs = [
        (GUARDS, GUARDS),
        (GUARDS, HIDES),
        (HIDES, GUARDS),
        (HIDES, HIDES),
    ];
    let mut all = pairs.map(|(guard, act)| story(guard, act)).to_vec();
    let few = [story(GUARDS, HIDES), ends(GUARDS, GUARDS)];
    all.extend(few.clone());
    let (closes, lets_in) = (does(Kind::Close), [Some(EDITS[8]), None]);
    let takes_off = does(Kind::TakeOffSeen(&OTHER));
    let sets = [
        (&all[..], PLAIN, closes, 0),
        (&all, PLAIN, lets_in, 0),
        (&all, LETS_IN, closes, 0),
        (&all, LETS_IN, takes_off, 0),
        (&all, LETS_IN_ABOVE, lets_in, 0),
        (&few, LETS_IN, takes_off, 1),
        (&few, LETS_IN_ABOVE, lets_in, 1),
    ];
    let cases = sets.iter().flat_map(|(stories, own, edits, kills)| {
        stories.iter().map(|story| Case {
            own: *own,
            edits: *edits,
            ..story.shut(Way::Deleting, *kills)
        })
    });
    every_order_of("beside a deletion", &cases.collect::<Vec<_>>());
}

/// The owner changes a folder that is guarded, the last release is stopped, and another agent may end before it is
/// finished. What the owner sees on the folder and takes off then does not come back.
#[test]
fn what_the_owner_takes_off_as_it_is_seen_stays_off() {
    let alone = [
        Story::of(&[(R, GUARDS)], [&[ENDS], &[], &[]]),
        Story::of(&[(R, HIDES)], [&[ENDS], &[], &[]]),
        Story::of(&[(R, HIDES)], [&[WRITES], &[], &[]]),
    ];
    let beside = [
        ends(GUARDS, WRITES),
        ends(HIDES, WRITES),
        ends(GUARDS, GUARDS),
    ];
    let all = [alone, beside].concat();
    let seen = [&OTHER[..], &ALL_APPLICATION_PACKAGES].map(|sid| Edit {
        at: GUARDED,
        kind: Kind::TakeOffSeen(sid),
    });
    let changes = seen.map(|seen| [Some(EDITS[5]), Some(seen)]);
    run("taken off as seen", &all, LETS_IN, &changes, (1, 0));
}

/// What the owner does to the guarded folder at any moment of two agents, in a project that lets nobody in, in one
/// whose guarded folder does and in one that lets others in from above: the owner closes the folder, closes it and
/// takes one off, takes one off as it is seen, or has it take from above again. Inputs: a name, and how many helpers
/// are stopped and how many writes fail.
fn whatever_the_owner_does(name: &str, stopped: (u8, u8)) {
    let (close, seen) = (Kind::Close, Kind::TakeOffSeen(&OTHER));
    let changes = [
        does(close),
        [close, seen].map(|kind| does(kind)[0]),
        does(seen),
        does(Kind::Open),
    ];
    for (own, lets) in [
        (PLAIN, "nobody"),
        (LETS_IN, "others"),
        (LETS_IN_ABOVE, "others from above"),
    ] {
        let name = format!("{name}, lets {lets} in");
        run(&name, &two(), own, &changes, stopped);
    }
}

#[test]
fn what_the_owner_changes_beside_two_agents_stays() {
    whatever_the_owner_does("changed", (0, 0));
}

/// A write of a helper's fails, right before the owner changes the folder or after it.
#[test]
fn what_the_owner_changes_beside_a_write_that_fails_stays() {
    whatever_the_owner_does("changed, one write fails", (0, 1));
}

/// A helper is stopped at any step, so that what it noted and the list on the folder may be apart.
#[test]
fn what_the_owner_changes_beside_a_stopped_helper_stays() {
    whatever_the_owner_does("changed, one stopped", (1, 0));
}

/// The owner had cut the folder before any agent came. It has its list back in the very order it had, or as the
/// owner opened it since.
#[test]
fn a_folder_its_owner_had_cut_comes_back_beside_a_stopped_helper_or_a_failed_write() {
    let changes = [
        NO_EDIT,
        does(Kind::Open),
        [Kind::Close, Kind::Open].map(|kind| does(kind)[0]),
    ];
    for lets in [None, Some(GUARDED)] {
        let own = Own {
            cut: true,
            lets,
            ..PLAIN
        };
        run("had cut, one stopped", &two(), own, &changes, (1, 0));
        run("had cut, one write fails", &two(), own, &changes, (0, 1));
    }
}

/// An agent starts with any profile, then with any other and with any third one, where one of its helpers may be
/// stopped at every step: it can do what the last profile names each time.
#[test]
fn an_agent_has_what_its_profile_names_whatever_it_had_before() {
    let mut stories = Vec::new();
    for first in Plan::ALL {
        for second in Plan::ALL {
            for third in Plan::ALL {
                let [first, second, third] = [first, second, third].map(Act::Start);
                stories.push(Story::of(&[(R, first)], [&[second, third], &[], &[]]));
            }
        }
    }
    run(
        "one agent, any profiles",
        &stories,
        PLAIN,
        &[NO_EDIT],
        (1, 0),
    );
}
