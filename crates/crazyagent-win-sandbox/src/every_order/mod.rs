//! Every order in which three helpers and the owner can change the lists of one project.
mod closed;
mod disk;
mod helper;
mod nested;
mod outsider;
mod wider;

use crate::dacl::{ALL_APPLICATION_PACKAGES, entries, reaches, specific};
use crate::marks;
use crate::plan::{same, within};
use disk::{
    AGENTS, Ask, CHILD, Disk, FULL, GUARDED, Map, NOBODY, NONE, OWNER, PATHS, Told, Values, Way,
    entry, parts, passed, rights,
};
use helper::{Act, Ended, Helper, Plan};

const READ: u32 = 0x0012_00a9;
const MODIFY: u32 = 0x0013_01bf;
const ACCOUNT: [u8; 12] = [1, 1, 0, 0, 0, 0, 0, 5, 4, 0, 0, 0];
const GROUP: [u8; 16] = [1, 2, 0, 0, 0, 0, 0, 5, 32, 0, 0, 0, 33, 2, 0, 0];
const STRANGER: [u8; 20] = [1, 3, 0, 0, 0, 0, 0, 15, 2, 0, 0, 0, 99, 0, 0, 0, 1, 0, 0, 0];
const CAPABILITY: [u8; 16] = [1, 2, 0, 0, 0, 0, 0, 15, 3, 0, 0, 0, 77, 0, 0, 0];
const DENIED: u32 = 0x2;
/// Another container, another capability and every restricted packaged program.
const OTHER: [u8; 20] = [1, 3, 0, 0, 0, 0, 0, 15, 2, 0, 0, 0, 98, 0, 0, 0, 1, 0, 0, 0];
const ABLE: [u8; 16] = [1, 2, 0, 0, 0, 0, 0, 15, 3, 0, 0, 0, 78, 0, 0, 0];
const RESTRICTED: [u8; 16] = [1, 2, 0, 0, 0, 0, 0, 15, 2, 0, 0, 0, 2, 0, 0, 0];
const BELOW_ONLY: u8 = 0x08;
const INHERITED: u8 = 0x10;
/// More than any helper asks for from its begin to its end.
const STEPS_MAX: usize = 400;

/// What a program of the owner's does to the list of one folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// It adds an entry for the folder and all below: whether that allows, and for whom.
    Add(bool, &'static [u8]),
    /// It takes all entries of one account or program off that are not inherited.
    TakeOff(&'static [u8]),
    /// It does so at a moment when the folder has such an entry, which the owner sees then.
    TakeOffSeen(&'static [u8]),
    /// It has the folder take nothing from above, with what it has from there as entries of its own.
    Close,
    /// It has the folder take from above.
    Open,
    /// It has the folder take from above and nothing else.
    Reset,
    /// It copies the entry by which an agent's guard tells its list ([`crate::marks`]) onto the folder's.
    Copies(&'static [u8]),
    /// It puts another folder in the place of this one, which an agent guarded where it was, with the list it had.
    Brings(&'static [u8]),
    /// It writes the list again with its first two entries the other way round, where those are such entries.
    Reorders,
}

/// A change of the owner's and the place of its folder among [`PATHS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Edit {
    at: usize,
    kind: Kind,
}

impl Edit {
    const fn add(at: usize, allows: bool, sid: &'static [u8]) -> Self {
        let kind = Kind::Add(allows, sid);
        Self { at, kind }
    }
}

const EDITS: [Edit; 10] = {
    const fn edit(allows: bool, sid: &'static [u8]) -> Edit {
        Edit::add(GUARDED, allows, sid)
    }
    [
        edit(true, &ACCOUNT),
        edit(false, &ACCOUNT),
        edit(true, &GROUP),
        edit(false, &GROUP),
        edit(true, &STRANGER),
        edit(false, &STRANGER),
        edit(true, &CAPABILITY),
        edit(false, &CAPABILITY),
        edit(true, &ALL_APPLICATION_PACKAGES),
        edit(false, &ALL_APPLICATION_PACKAGES),
    ]
};

/// What came before, what each agent's helpers do one after the other, and what may come in between.
#[derive(Debug, Clone, Copy)]
struct Case<'a> {
    before: &'a [(u8, Act)],
    scripts: [&'a [Act]; 3],
    own: Own,
    edits: [Option<Edit>; 2],
    kills: u8,
    /// How many writes Windows does not do.
    fails: u8,
    /// What keeps helpers from a folder from some moment to a later one.
    shut: Option<Way>,
}

/// What the project has by its owner before any agent comes, beside the group that has all rights on the guarded
/// folder.
#[derive(Debug, Clone, Copy, Default)]
struct Own {
    /// The guarded folder takes nothing from above.
    cut: bool,
    /// The place of the folder that lets packaged programs in, each by another kind of entry.
    lets: Option<usize>,
    /// The agent whose entry of [`marks`] another program put onto the guarded folder.
    marked: Option<&'static [u8]>,
    /// The entry of the project's owner is for the project alone, so that no folder in it takes that one from above.
    keeps: bool,
}

/// Where an agent's helper is: which one of its acts, what that one was told, which plan the agent runs by and whether
/// an act was stopped or left something and none came to its end since. How many changes of the owner's there were when
/// the act began goes with it, and with the plan, where one lets a packaged program in. What guards of others that
/// stood since the agent runs leave to everybody in each folder goes with it, too, nothing where one stood before. So
/// does whether it started beside a deletion ([`Ended::Misses`]) since it was released last.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Actor {
    act: u8,
    node: u32,
    began: u8,
    runs: Option<(Plan, u8)>,
    left: [u32; 3],
    stopped: bool,
    misses: bool,
}

/// How many changes the owner has made, a bit for each of them that came while its folder took nothing from
/// above, and one for each that took an entry off there.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
struct Owner {
    done: u8,
    cut: u8,
    took: u8,
}

/// How far what keeps helpers from a folder is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Shut {
    ToCome,
    Now,
    Over,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct State {
    disk: Disk,
    actors: [Actor; 3],
    owner: Owner,
    kills: u8,
    fails: u8,
    shut: Shut,
}

/// One helper after what it was told, and what it does next.
struct Node {
    me: u8,
    act: Act,
    told: Vec<Told>,
    next: Option<Result<Ended, Ask>>,
    after: Map<Told, u32>,
}

/// What is known of lists, texts, plans and helpers, the same in every case.
#[derive(Default)]
struct Known {
    values: Values,
    nodes: Vec<Node>,
    roots: Map<(u8, Act), u32>,
    plans: Map<Plan, Named>,
    rights: Map<(u32, usize), (u32, u32)>,
    clears: Map<u32, bool>,
    leaves: Map<u32, Option<[u32; 3]>>,
}

/// What a plan says of each folder.
#[derive(Debug, Clone, Copy)]
struct Named {
    rights: [u32; 3],
    /// What it gives the agent in all that is below each folder and takes from above.
    passes: [u32; 3],
    guards: bool,
    /// What no program may do more there while the plan's guards stand, with the place of the folder whose guard
    /// says so.
    bounds: [Option<(u32, usize)>; 3],
}

impl Named {
    fn of(plan: Plan) -> Self {
        let roles = plan.roles();
        let passes = PATHS.map(|path| {
            let role = roles.iter().find(|role| same(&role.path, path));
            role.map_or(0, |role| role.access.rights().below)
        });
        let mut around = None;
        let bounds = [0, 1, 2].map(|at| {
            let role = roles.iter().find(|role| same(&role.path, PATHS[at]));
            let Some(access) = role.map(|role| role.access) else {
                return around;
            };
            let bound = |rights| access.narrows_others().then_some((rights, at));
            around = bound(access.rights().below).filter(|_| access.shuts());
            bound(access.rights().this)
        });
        Self {
            rights: plan.rights(),
            passes,
            guards: roles.iter().any(|role| role.access.cuts()),
            bounds,
        }
    }
}

/// One case and what is known of it.
struct Orders<'a> {
    case: Case<'a>,
    known: &'a mut Known,
    /// The folders before the owner's changes and after each of them.
    owners: Vec<[(u32, bool); 3]>,
    counted: Map<State, u128>,
    ends: Map<(Disk, Owner), ()>,
    trace: Vec<String>,
}

impl Drop for Orders<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("{:?}\n{}", self.case, self.trace.join("\n"));
        }
    }
}

impl Known {
    fn root(&mut self, me: u8, act: Act) -> u32 {
        if let Some(node) = self.roots.get(&(me, act)) {
            return *node;
        }
        let node = self.node(me, act, Vec::new());
        self.roots.insert((me, act), node);
        node
    }

    fn node(&mut self, me: u8, act: Act, told: Vec<Told>) -> u32 {
        assert!(told.len() < STEPS_MAX);
        self.nodes.push(Node {
            me,
            act,
            told,
            next: None,
            after: Map::default(),
        });
        u32::try_from(self.nodes.len() - 1).unwrap()
    }

    fn next(&mut self, node: u32) -> Result<Ended, Ask> {
        let node = &mut self.nodes[node as usize];
        let values = &mut self.values;
        *node
            .next
            .get_or_insert_with(|| Helper::next(values, node.me, node.act, &node.told))
    }

    fn after(&mut self, node: u32, told: Told) -> u32 {
        let from = &self.nodes[node as usize];
        if let Some(after) = from.after.get(&told) {
            return *after;
        }
        let (me, act) = (from.me, from.act);
        let all = from.told.iter().copied().chain([told]).collect();
        let after = self.node(me, act, all);
        self.nodes[node as usize].after.insert(told, after);
        after
    }

    fn named(&mut self, plan: Plan) -> Named {
        *self.plans.entry(plan).or_insert_with(|| Named::of(plan))
    }

    /// What a list lets an agent do by entries of its own, and by those of every packaged program, of every
    /// restricted one and of the capabilities it may have.
    fn has(&mut self, list: u32, me: usize) -> (u32, u32) {
        let lists = &self.values.lists;
        let rights = || {
            let (list, own) = (lists.get(list), &AGENTS[me]);
            let others = entries(&list).unwrap().into_iter().filter(|entry| {
                let here = entry.flags & BELOW_ONLY == 0;
                entry.allows && here && entry.sid != own && reaches(entry.sid, own)
            });
            let others = others.fold(0, |rights, entry| rights | specific(entry.mask));
            (rights(&list, own), others)
        };
        *self.rights.entry((list, me)).or_insert_with(rights)
    }

    /// Whether a record says that its agent is being taken off something.
    fn clears(&mut self, record: u32) -> bool {
        if record == NONE {
            return false;
        }
        let records = &self.values.records;
        let clears = || {
            let record = crate::grants::decode(&records.get(record)).unwrap();
            !record.clearing.is_empty()
        };
        *self.clears.entry(record).or_insert_with(clears)
    }
}

/// All there is to be had.
const ALL: [u32; 3] = [u32::MAX; 3];

impl Known {
    /// What the guards a record names leave to everybody in each folder, none when it names no guard.
    fn leaves(&mut self, record: u32) -> Option<[u32; 3]> {
        if record == NONE {
            return None;
        }
        let records = &self.values.records;
        let leaves = || {
            let record = crate::grants::decode(&records.get(record)).unwrap();
            let roles = record.entries.iter();
            let mut left = ALL;
            for role in roles.clone().filter(|role| role.access.narrows_others()) {
                let rights = role.access.rights();
                for (left, path) in left.iter_mut().zip(PATHS) {
                    if same(path, &role.path) {
                        *left &= rights.this;
                    } else if role.access.shuts() && within(path, &role.path) {
                        *left &= rights.below;
                    }
                }
            }
            let guards = roles.clone().any(|role| role.access.cuts());
            guards.then_some(left)
        };
        *self.leaves.entry(record).or_insert_with(leaves)
    }
}

impl Orders<'_> {
    /// Notes for each running agent what the guards of others leave. Inputs: the state and the agent that runs
    /// from now on, if one does.
    fn leaves(&mut self, state: &mut State, begins: Option<u8>) {
        for me in 0..3 {
            let others = (0..3).filter(|other| *other != me);
            let guards: Vec<[u32; 3]> = others
                .filter_map(|other| self.known.leaves(state.disk.records[other]))
                .collect();
            let actor = &mut state.actors[me];
            if actor.runs.is_none() {
                actor.left = ALL;
                continue;
            }
            let before = begins == u8::try_from(me).ok();
            for left in guards {
                for (mine, left) in actor.left.iter_mut().zip(left) {
                    *mine &= if before && left != u32::MAX { 0 } else { left };
                }
            }
        }
    }

    /// Does one act from its beginning to its end with nothing in between. Output: how it ended.
    fn whole(&mut self, disk: &mut Disk, me: u8, act: Act) -> Ended {
        let mut node = self.known.root(me, act);
        loop {
            match self.known.next(node) {
                Ok(ended) => return ended,
                Err(ask) => {
                    let told = disk
                        .step(&mut self.known.values, me, ask)
                        .expect("nobody waits");
                    node = self.known.after(node, told);
                }
            }
        }
    }

    /// How many orders there are from a state on, each of them walked to its end.
    fn walk(&mut self, state: State) -> u128 {
        if let Some(known) = self.counted.get(&state) {
            return *known;
        }
        self.look(&state);
        let mut orders = 0;
        for me in 0..3_u8 {
            let actor = state.actors[usize::from(me)];
            let script = self.case.scripts[usize::from(me)];
            let Some(act) = script.get(usize::from(actor.act)) else {
                continue;
            };
            let asked = self.known.next(actor.node);
            let mut disk = state.disk;
            let mut then = actor;
            if self.known.nodes[actor.node as usize].told.is_empty() && self.case.looks_back() {
                then.began = state.owner.done;
            }
            match asked {
                Ok(ended) => {
                    if state.shut != Shut::ToCome {
                        self.refused_rightly(me, actor.act, ended);
                    }
                    then.runs = runs(*act, ended).map(|plan| (plan, then.began));
                    then.stopped = matches!(ended, Ended::Left | Ended::Lacks);
                    then.misses |= ended == Ended::Misses;
                    then.misses &= ended != Ended::Over;
                    self.advance(me, &mut then);
                    self.trace
                        .push(format!("{me} is done with {act:?}: {ended:?}"));
                }
                Err(ask) => {
                    let Some(told) = disk.step(&mut self.known.values, me, ask) else {
                        continue;
                    };
                    then.runs = None;
                    then.node = self.known.after(actor.node, told);
                    self.trace.push(format!("{me} {ask:?} {told:?}"));
                }
            }
            let mut next = State { disk, ..state };
            next.actors[usize::from(me)] = then;
            let begins = asked.is_ok_and(|ended| runs(Act::Start(Plan::Nothing), ended).is_some());
            let begins = begins.then_some(me);
            self.leaves(&mut next, begins);
            orders += self.walk(next);
            self.trace.pop();
            if state.fails > 0
                && let Err(ask @ (Ask::Write(..) | Ask::Clear(..) | Ask::Follow(..))) = asked
                && disk.folders != state.disk.folders
            {
                let mut next = state;
                next.fails -= 1;
                let failed = &mut next.actors[usize::from(me)];
                failed.runs = None;
                failed.node = self.known.after(actor.node, Told::Failed);
                self.trace.push(format!("{me} {ask:?} is not done"));
                orders += self.walk(next);
                self.trace.pop();
            }
            let begun = !self.known.nodes[actor.node as usize].told.is_empty();
            if state.kills > 0 && begun && asked.is_err() {
                let mut next = state;
                if next.disk.turn == me {
                    next.disk.turn = NOBODY;
                }
                let stopped = &mut next.actors[usize::from(me)];
                stopped.stopped = true;
                self.advance(me, stopped);
                next.kills -= 1;
                self.trace.push(format!("{me} is stopped in {act:?}"));
                orders += self.walk(next);
                self.trace.pop();
            }
        }
        let done = usize::from(state.owner.done);
        if let Some(Some(edit)) = self.case.edits.get(done).copied()
            && self.can_be_done(&state, edit)
        {
            let mut next = state;
            next.owner.cut |= u8::from(state.disk.folders[edit.at].1) << done;
            next.owner.took |= u8::from(self.takes_off(&state, edit)) << done;
            next.owner.done += 1;
            edited(&mut next.disk, &mut self.known.values, edit);
            self.trace.push(format!("the owner does {edit:?}"));
            orders += self.walk(next);
            self.trace.pop();
        }
        let acted = orders > 0;
        if let Some((way, shut)) = self.turns(&state) {
            let mut next = State { shut, ..state };
            next.disk.way = way;
            self.trace.push(format!("the folders are {way:?}"));
            orders += self.walk(next);
            self.trace.pop();
        }
        if !acted {
            self.end(state);
            orders += 1;
        }
        self.counted.insert(state, orders);
        orders
    }

    /// Whether the owner can make a change now: what is taken off as it is seen has to be there.
    fn can_be_done(&self, state: &State, edit: Edit) -> bool {
        !matches!(edit.kind, Kind::TakeOffSeen(_)) || self.takes_off(state, edit)
    }

    /// Whether a change takes an entry off its folder now.
    fn takes_off(&self, state: &State, edit: Edit) -> bool {
        let Some(sid) = edit.takes_off() else {
            return false;
        };
        let held = self.known.values.lists.get(state.disk.folders[edit.at].0);
        parts(&held).iter().any(|entry| own_entry_for(entry, sid))
    }

    /// What may come next of what keeps helpers from a folder. A drive comes and goes while no helper is at work.
    /// Output: what they get to then and how far it is.
    fn turns(&self, state: &State) -> Option<(Way, Shut)> {
        let way = self.case.shut?;
        let works = |(me, actor): (usize, &Actor)| {
            let over = usize::from(actor.act) >= self.case.scripts[me].len();
            !over && !self.known.nodes[actor.node as usize].told.is_empty()
        };
        if way == Way::Away && state.actors.iter().enumerate().any(works) {
            return None;
        }
        match state.shut {
            Shut::ToCome => Some((way, Shut::Now)),
            Shut::Now => Some((Way::Free, Shut::Over)),
            Shut::Over => None,
        }
    }

    fn advance(&mut self, me: u8, actor: &mut Actor) {
        actor.act += 1;
        let script = self.case.scripts[usize::from(me)];
        if let Some(act) = script.get(usize::from(actor.act)) {
            actor.node = self.known.root(me, *act);
        }
    }

    /// Looks at what running agents can do. None ever has more than its profile names by entries of its own, nor
    /// more than its guards leave to everybody by any other entry that counts for it, unless the owner made that one
    /// since or put it on something below the guard. And while every helper came to its end, each has all its
    /// profile names where nobody guards, and where others do, what those leave to everybody of it, unless their
    /// guard stood before it began. Where the owner has a folder take from above since, an agent can do there and
    /// below what it can do in the folders above, too, and nothing else is told of it.
    fn look(&mut self, state: &State) {
        let idle =
            |actor: &Actor| !actor.stopped && self.known.nodes[actor.node as usize].told.is_empty();
        let over = |(me, actor): (usize, &Actor)| {
            usize::from(actor.act) >= self.case.scripts[me].len() && !actor.stopped
        };
        let mut actors = state.actors.iter().enumerate();
        let quiet = actors.all(|(me, actor)| over((me, actor)) || idle(actor));
        let running = state.actors.map(|actor| {
            let runs = actor.runs;
            runs.map(|(plan, began)| (self.known.named(plan), began))
        });
        let guarded = running.iter().flatten().any(|(named, _)| named.guards);
        let done = self.case.edits[..usize::from(state.owner.done)].iter();
        let done: Vec<Edit> = done.copied().flatten().collect();
        let closes = |edit: &Edit| matches!(edit.kind, Kind::Close | Kind::Brings(_));
        let closed = done.iter().any(closes);
        let whole = state.fails == self.case.fails && state.owner.cut == 0 && !self.case.own.cut;
        for (me, runs) in running.iter().enumerate() {
            let Some((named, began)) = runs else { continue };
            let record = state.disk.records[me];
            assert!(!self.known.clears(record), "agent {me} is being cleared");
            let since = done[usize::from(*began)..].iter();
            let opened = since.filter(|edit| edit.opens()).map(|edit| edit.at).min();
            for (at, path) in PATHS.iter().enumerate() {
                let (has, by_others) = self.known.has(state.disk.folders[at].0, me);
                let wanted = named.rights[at];
                let open = opened.is_some_and(|opened| at >= opened);
                let above = named.passes[..at].iter().filter(|_| open);
                let passed = above.fold(wanted, |all, rights| all | rights);
                assert_eq!(has & !passed, 0, "agent {me} can do more in {path}");
                if open {
                    continue;
                }
                if let Some((bound, guard)) = named.bounds[at] {
                    let owners = done.iter().any(|edit| edit.at > guard && edit.lets_in());
                    let since = self.case.lets_in() && *began != state.owner.done;
                    assert!(
                        owners || since || by_others & !bound == 0,
                        "agent {me} can do more in {path} by an entry that is not its own"
                    );
                }
                let misses = at == CHILD && state.actors[me].misses;
                if quiet && whole && !closed && !misses {
                    let left = match guarded {
                        true => wanted & state.actors[me].left[at],
                        false => wanted,
                    };
                    assert_eq!(
                        left & !(has | by_others),
                        0,
                        "agent {me} is locked out of {path}"
                    );
                }
            }
        }
    }

    /// Looks at a start that ended beside a program that holds the guarded folder. It is refused only when the agent
    /// guards something itself, or when its plan lets it do less than one it had before: what it can still do in a
    /// folder that nobody can list is not known then.
    fn refused_rightly(&mut self, me: u8, at: u8, ended: Ended) {
        let script = self.case.scripts[usize::from(me)];
        let now = script[usize::from(at)];
        let (Act::Start(plan), Ended::Left, Some(Way::Held)) = (now, ended, self.case.shut) else {
            return;
        };
        let Named { rights, guards, .. } = self.known.named(plan);
        let before = self.case.before.iter().filter(|(one, _)| *one == me);
        let before: Vec<Act> = before.map(|(_, act)| *act).collect();
        let less = before.iter().chain(&script[..usize::from(at)]).any(|act| {
            let Act::Start(plan) = act else { return false };
            let had = self.known.named(*plan).rights;
            had.iter().zip(rights).any(|(had, now)| had & !now != 0)
        });
        assert!(guards || less, "agent {me} is refused for nothing");
    }

    /// Ends every agent that is left.
    fn release_left(&mut self, disk: &mut Disk) {
        for me in 0..3_u8 {
            if disk.records[usize::from(me)] != NONE || disk.started[usize::from(me)] {
                self.whole(disk, me, Act::Release);
            }
        }
    }

    /// Ends every agent that is left and looks at what the owner has then. While a program holds the guarded
    /// folder or deletes the one in there, all but that one is the owner's again already, whoever else it waits for.
    /// The log says that a list is the owner's only where the owner changed one. Where another program copied the
    /// entry of an agent that guards a folder onto it, or put one with that entry in its place, the folder lets nobody
    /// in but whom its owner did, now or before the agents came, and nobody whom it took off since unless a
    /// helper was stopped or a write failed: whoever may write a list can then have the one before the guard come back.
    fn end(&mut self, state: State) {
        let mut disk = state.disk;
        if self.ends.insert((disk, state.owner), ()).is_some() {
            return;
        }
        if disk.way != Way::Free {
            self.release_left(&mut disk);
            if disk.way != Way::Away && state.owner.cut == 0 {
                let done = usize::from(state.owner.done);
                for at in [0, GUARDED] {
                    let (list, cut) = disk.folders[at];
                    let held = parts(&self.known.values.lists.get(list));
                    let (owners, own_cut) = self.owners[done][at];
                    let owners = parts(&self.known.values.lists.get(owners));
                    assert!(
                        cut == own_cut && held == owners,
                        "{} waits: {held:02x?}",
                        PATHS[at]
                    );
                }
            }
            disk.way = Way::Free;
        }
        for _ in 0..2 {
            self.release_left(&mut disk);
        }
        assert_eq!(disk.records, [NONE; 3]);
        let done = usize::from(state.owner.done);
        let edits = self.case.edits;
        let bare = |(at, list): (usize, u32)| {
            let mut all = parts(&self.known.values.lists.get(list));
            all.retain(|entry| {
                !edits[..done]
                    .iter()
                    .flatten()
                    .any(|edit| edit.at == at && edit.copies(entry))
            });
            all
        };
        let held = [0, 1, 2].map(|at| bare((at, disk.folders[at].0)));
        for (path, held) in PATHS.iter().zip(&held) {
            let ended = held
                .iter()
                .filter(|entry| !self.case.own.marks(entry))
                .any(|entry| AGENTS.iter().any(|sid| entry[8..] == *sid));
            assert!(!ended, "{path} names an ended agent: {held:02x?}");
        }
        let owners = self.owners[done];
        let lists = [0, 1, 2].map(|at| bare((at, owners[at].0)));
        let while_cut = (0..done).filter(|edit| state.owner.cut >> edit & 1 == 1);
        let loose = while_cut.filter_map(|edit| Some(edits[edit]?.at));
        let loose = loose.min();
        let mut changes = edits[..done].iter().flatten();
        let changed = changes.any(|edit| edit.kind != Kind::Reorders);
        assert!(!disk.told || changed, "nobody changed a list");
        let stopped = (state.kills, state.fails) != (self.case.kills, self.case.fails);
        let copied = edits[..done].iter().flatten();
        let copied = copied.filter(|edit| self.copies_a_guards(edit));
        let marked = self.case.own.marked.filter(|sid| self.comes(sid));
        let marked = marked.map(|_| GUARDED).into_iter();
        let copied = copied.map(|edit| edit.at).chain(marked).min();
        let closed = |at: usize| {
            let mut all = (0..done).filter_map(|nth| Some((nth, edits[nth]?)));
            let last =
                all.rfind(|(_, edit)| edit.at == at && (edit.opens() || edit.kind == Kind::Close));
            last.is_some_and(|(nth, edit)| {
                edit.kind == Kind::Close && state.owner.cut >> nth & 1 == 0
            })
        };
        for (at, path) in PATHS.iter().enumerate() {
            let taken = |entry: &[u8]| {
                let taken = (0..done).filter(|edit| state.owner.took >> edit & 1 == 1);
                let mut taken = taken.filter_map(|edit| Some((edit, edits[edit]?)));
                taken.any(|(nth, edit)| {
                    let after = edits[nth + 1..done].iter().flatten();
                    edit.at <= at
                        && edit.takes_off().is_some_and(|sid| entry[8..] == *sid)
                        && !after.clone().any(|later| later.opens() && later.at <= at)
                })
            };
            if copied.is_some_and(|copied| at >= copied) {
                let before = parts(&self.known.values.lists.get(self.owners[0][at].0));
                let mut owners = held[at].iter().filter(|entry| entry[0] == 0);
                let owners = owners.all(|entry| {
                    let mut known = lists[at].iter().chain(&before);
                    (stopped || !taken(entry)) && known.any(|known| no_more(entry, known))
                });
                assert!(
                    owners,
                    "{path} lets in whom its owner never did: {held:02x?}"
                );
                let mut all = edits[..done].iter().flatten();
                let by_edits = all.any(|edit| edit.at == at && self.copies_a_guards(edit));
                let its_own = self.case.own.marked.is_some_and(|sid| self.guards(sid));
                assert!(
                    by_edits || its_own || !closed(at) || disk.folders[at].1,
                    "{path} is open though its owner closed it"
                );
                continue;
            }
            if loose.is_none_or(|loose| at < loose) {
                assert_eq!(disk.folders[at].1, owners[at].1, "{path} stays cut or open");
                assert_eq!(held[at], lists[at], "{path} is not as its owner left it");
                continue;
            }
            let same = |one: &[u8], other: &[u8]| {
                one[0] == other[0]
                    && one[1] & !INHERITED == other[1] & !INHERITED
                    && one[2..] == other[2..]
            };
            for entry in &lists[at] {
                let kept = held[at].iter().any(|held| same(held, entry));
                assert!(
                    kept || taken(entry),
                    "the owner's entry is lost in {path}: {entry:02x?} {held:02x?}"
                );
                assert!(
                    !kept || !taken(entry),
                    "what the owner took off is in {path} again: {entry:02x?}"
                );
            }
            for entry in &held[at] {
                let owners = lists[at].iter().any(|owner| same(owner, entry));
                assert!(owners, "an entry nobody made is in {path}: {entry:02x?}");
            }
            let last = done.checked_sub(1).and_then(|last| edits[last]);
            if last.is_some_and(|last| last.opens() && last.at == at) {
                assert!(
                    !disk.folders[at].1,
                    "{path} is cut though its owner opened it"
                );
            }
        }
        if loose.is_none() {
            let text = self.known.values.records.get(disk.shared);
            assert_eq!(*text, disk::snapshots(&[]), "nothing is kept");
        }
    }

    /// Whether a change puts the entry of an agent that comes to the folder there.
    fn copies_a_guards(&self, edit: &Edit) -> bool {
        let mut all = AGENTS.iter().filter(|sid| self.comes(&sid[..]));
        all.any(|sid| edit.copies(&marks::of(sid)))
    }

    /// Whether an agent guards a folder in this case.
    fn guards(&self, sid: &[u8]) -> bool {
        let before = self.case.before.iter().copied();
        let scripts = (0..3_u8).zip(self.case.scripts);
        let acts = scripts.flat_map(|(me, script)| script.iter().map(move |act| (me, *act)));
        before.chain(acts).any(|(me, act)| {
            let guards = matches!(act, Act::Start(plan) if Named::of(plan).guards);
            guards && AGENTS[usize::from(me)] == *sid
        })
    }

    /// Whether an agent comes to the folder in this case.
    fn comes(&self, sid: &[u8]) -> bool {
        let before = self.case.before.iter().map(|(me, _)| usize::from(*me));
        let scripts = self.case.scripts.iter().enumerate();
        let acts = scripts.filter(|(_, script)| !script.is_empty());
        let mut all = before.chain(acts.map(|(me, _)| me));
        all.any(|me| AGENTS[me] == *sid)
    }
}

/// Whether an entry allows one that another entry allows no more than that.
fn no_more(entry: &[u8], other: &[u8]) -> bool {
    let rights = |entry: &[u8]| u32::from_le_bytes(entry[4..8].try_into().unwrap());
    other[0] == 0 && entry[8..] == other[8..] && rights(entry) & !rights(other) == 0
}

impl Own {
    /// Whether an entry is the one the guarded folder had before any agent came.
    fn marks(&self, entry: &[u8]) -> bool {
        self.marked.is_some_and(|sid| *entry == marks::of(sid))
    }
}

impl Edit {
    /// Whether it has its folder take from above, where that lets an agent do more.
    const fn opens(&self) -> bool {
        matches!(self.kind, Kind::Open | Kind::Reset)
    }

    /// Whether an entry is the one it copied onto its folder, where it may stay or go with the guard of that agent.
    fn copies(&self, entry: &[u8]) -> bool {
        matches!(self.kind, Kind::Copies(sid) | Kind::Brings(sid) if *entry == marks::of(sid))
    }

    /// Whose entries it takes off.
    const fn takes_off(&self) -> Option<&'static [u8]> {
        match self.kind {
            Kind::TakeOff(sid) | Kind::TakeOffSeen(sid) => Some(sid),
            _ => None,
        }
    }

    /// Whether it lets packaged programs in that an agent may count as.
    fn lets_in(&self) -> bool {
        let Kind::Add(true, sid) = self.kind else {
            return false;
        };
        crate::dacl::package(sid) && AGENTS.iter().any(|agent| reaches(sid, agent))
    }
}

impl Case<'_> {
    /// Whether it counts which changes of the owner's came since an agent's start began.
    fn looks_back(&self) -> bool {
        self.lets_in() || self.edits.iter().flatten().any(Edit::opens)
    }

    fn lets_in(&self) -> bool {
        self.edits.iter().flatten().any(Edit::lets_in)
    }
}

/// The plan an agent runs by once an act ended.
fn runs(act: Act, ended: Ended) -> Option<Plan> {
    match act {
        Act::Start(plan) if matches!(ended, Ended::Runs | Ended::Lacks | Ended::Misses) => {
            Some(plan)
        }
        _ => None,
    }
}

/// Whether an entry is for one account or program and the folder did not inherit it.
fn own_entry_for(entry: &[u8], sid: &[u8]) -> bool {
    entry[1] & INHERITED == 0 && entry[8..] == *sid
}

/// Puts the owner's entry where Windows puts it: what is denied first, all before what is inherited, and none
/// beside its equal.
fn add(all: &mut Vec<Vec<u8>>, allows: bool, sid: &[u8]) {
    let (kind, mask) = if allows { (0, READ) } else { (1, DENIED) };
    let entry = entry(kind, 3, mask, sid);
    if all.contains(&entry) {
        return;
    }
    let inherited = |entry: &Vec<u8>| entry[1] & INHERITED != 0;
    let granted = |entry: &Vec<u8>| entry[0] == 0 || inherited(entry);
    let at = if allows {
        all.iter().position(inherited)
    } else {
        all.iter().position(granted)
    };
    all.insert(at.unwrap_or(all.len()), entry);
}

/// Does what a program of the owner's does to one folder, which has all below it follow as Windows does. A folder
/// that takes from above again has what comes from there beside its own entries, also beside equal ones.
fn edited(disk: &mut Disk, values: &mut Values, edit: Edit) {
    let (held, mut cut) = disk.folders[edit.at];
    let mut all = parts(&values.lists.get(held));
    match edit.kind {
        Kind::Add(allows, sid) => add(&mut all, allows, sid),
        Kind::TakeOff(sid) | Kind::TakeOffSeen(sid) => {
            all.retain(|entry| !own_entry_for(entry, sid));
        }
        Kind::Close => {
            for entry in &mut all {
                entry[1] &= !INHERITED;
            }
            cut = true;
        }
        Kind::Open | Kind::Reset if cut => {
            if edit.kind == Kind::Reset {
                all.clear();
            }
            let above = values.lists.get(disk.folders[edit.at - 1].0);
            all.extend(parts(&passed(&above)));
            cut = false;
        }
        Kind::Copies(sid) => {
            if !all.contains(&marks::of(sid)) {
                all.insert(0, marks::of(sid));
            }
        }
        Kind::Brings(sid) => {
            all = vec![
                marks::of(sid),
                entry(0, 3, FULL, &OWNER),
                entry(0, 3, READ, &ACCOUNT),
            ];
            cut = true;
        }
        Kind::Reorders if all.len() > 1 && marks::is(&all[1]) => all.swap(0, 1),
        Kind::Reorders => {}
        Kind::Reset => all.retain(|entry| entry[1] & INHERITED != 0),
        Kind::Open => {}
    }
    disk.changed(values, edit.at, (&all, cut));
}

/// The project as a case has it before any agent comes.
fn project(values: &mut Values, own: Own) -> Disk {
    let lets = [
        entry(0, 3, MODIFY, &OTHER),
        entry(0, 3, FULL, &ABLE),
        entry(0, 3, READ, &ALL_APPLICATION_PACKAGES),
        entry(0, 3, MODIFY, &RESTRICTED),
    ];
    let reads = [&OTHER[..], &ABLE, &ALL_APPLICATION_PACKAGES].map(|sid| entry(0, 3, READ, sid));
    let of = |at: usize| match own.lets {
        Some(0) if at == 0 => reads.to_vec(),
        Some(lets_in) if lets_in == at => lets.to_vec(),
        _ => Vec::new(),
    };
    let marked: Vec<_> = own.marked.map(marks::of).into_iter().collect();
    let guarded = [marked, vec![entry(0, 3, FULL, &GROUP)], of(GUARDED)].concat();
    let owners = entry(0, if own.keeps { 0 } else { 3 }, FULL, &OWNER);
    let mut disk = Disk::found(values, &[vec![owners], of(0)].concat(), &guarded);
    if own.cut {
        let close = Edit {
            at: GUARDED,
            kind: Kind::Close,
        };
        edited(&mut disk, values, close);
        edited(&mut disk, values, Edit::add(GUARDED, true, &STRANGER));
    }
    disk
}

/// Walks every order of a case. Inputs: what is known already and the case. Output: how many orders there are
/// and how many states they have.
fn walked(known: &mut Known, case: Case<'_>) -> (u128, usize) {
    let mut disk = project(&mut known.values, case.own);
    let mut owners = vec![disk.folders];
    let mut alone = disk;
    for edit in case.edits.into_iter().flatten() {
        edited(&mut alone, &mut known.values, edit);
        owners.push(alone.folders);
    }
    let mut orders = Orders {
        case,
        known,
        owners,
        counted: Map::default(),
        ends: Map::default(),
        trace: Vec::new(),
    };
    let mut before: [Option<(Plan, [u32; 3])>; 3] = [None; 3];
    for (me, act) in case.before {
        let ended = orders.whole(&mut disk, *me, *act);
        before[usize::from(*me)] = runs(*act, ended).map(|plan| (plan, ALL));
        for (at, runs) in before.iter_mut().enumerate() {
            let Some((_, left)) = runs else { continue };
            for other in (0..3).filter(|other| *other != at) {
                let guards = orders.known.leaves(disk.records[other]).unwrap_or(ALL);
                let before = at == usize::from(*me);
                for (left, guards) in left.iter_mut().zip(guards) {
                    *left &= if before && guards != u32::MAX {
                        0
                    } else {
                        guards
                    };
                }
            }
        }
    }
    let actors = [0_u8, 1, 2].map(|me| {
        let first = case.scripts[usize::from(me)].first();
        Actor {
            act: 0,
            node: orders.known.root(me, *first.unwrap_or(&Act::Release)),
            began: 0,
            runs: before[usize::from(me)].map(|(plan, _)| (plan, 0)),
            left: before[usize::from(me)].map_or(ALL, |(_, left)| left),
            stopped: false,
            misses: false,
        }
    });
    let count = orders.walk(State {
        disk,
        actors,
        owner: Owner::default(),
        kills: case.kills,
        fails: case.fails,
        shut: Shut::ToCome,
    });
    (count, orders.counted.len())
}

/// What came before and what each agent's helpers do then.
#[derive(Clone)]
struct Story {
    before: Vec<(u8, Act)>,
    scripts: [Vec<Act>; 3],
}

impl Story {
    fn of(before: &[(u8, Act)], scripts: [&[Act]; 3]) -> Self {
        Self {
            before: before.to_vec(),
            scripts: scripts.map(<[Act]>::to_vec),
        }
    }

    /// Whether an agent runs by a plan of some kind at any time.
    fn any(&self, kind: impl Fn(Plan) -> bool) -> bool {
        let scripts = self.scripts.iter().flatten();
        let mut acts = self.before.iter().map(|(_, act)| act).chain(scripts);
        acts.any(|act| matches!(act, Act::Start(plan) if kind(*plan)))
    }

    fn case(&self, edit: Option<Edit>, kills: u8) -> Case<'_> {
        Case {
            before: &self.before,
            scripts: self.scripts.each_ref().map(Vec::as_slice),
            own: Own::default(),
            edits: [edit, None],
            kills,
            fails: 0,
            shut: None,
        }
    }

    /// The story while something keeps helpers from a folder for some time.
    fn shut(&self, way: Way, kills: u8) -> Case<'_> {
        Case {
            shut: Some(way),
            ..self.case(None, kills)
        }
    }
}

const R: u8 = 0;
const Q: u8 = 1;
const WRITES: Act = Act::Start(Plan::Writes);
const READS: Act = Act::Start(Plan::Reads);
const GUARDS: Act = Act::Start(Plan::Guards);
const HIDES: Act = Act::Start(Plan::Hides);
const INSIDE: Act = Act::Start(Plan::WritesInside);
const NOTHING: Act = Act::Start(Plan::Nothing);
const ENDS: Act = Act::Release;

/// Two agents, where a list changes hands most often.
fn two() -> Vec<Story> {
    vec![
        Story::of(&[(R, WRITES)], [&[READS], &[GUARDS, ENDS], &[]]),
        Story::of(&[(R, WRITES), (Q, GUARDS)], [&[], &[GUARDS, ENDS], &[]]),
        Story::of(&[(R, WRITES), (Q, GUARDS)], [&[ENDS], &[ENDS], &[]]),
        Story::of(&[(R, WRITES), (Q, HIDES)], [&[READS], &[ENDS], &[]]),
        Story::of(&[(R, GUARDS)], [&[WRITES, WRITES], &[], &[]]),
        Story::of(&[(R, GUARDS), (Q, GUARDS)], [&[WRITES], &[WRITES], &[]]),
        Story::of(&[(R, INSIDE)], [&[NOTHING], &[GUARDS, ENDS], &[]]),
        Story::of(&[(R, INSIDE), (Q, GUARDS)], [&[GUARDS], &[ENDS], &[]]),
        Story::of(&[(R, HIDES), (Q, INSIDE)], [&[ENDS], &[READS], &[]]),
        Story::of(&[(R, READS)], [&[HIDES], &[GUARDS], &[]]),
        Story::of(&[], [&[GUARDS], &[HIDES], &[]]),
    ]
}

/// Three agents that start, start again and end.
fn three() -> Vec<Story> {
    let both = [(R, WRITES), (Q, GUARDS)];
    vec![
        Story::of(&both, [&[READS], &[ENDS], &[HIDES]]),
        Story::of(&both, [&[READS], &[GUARDS], &[GUARDS]]),
        Story::of(&both, [&[GUARDS], &[WRITES], &[GUARDS]]),
        Story::of(&both, [&[ENDS], &[ENDS], &[GUARDS]]),
    ]
}

/// Agents that go and come again, or start twice, while something may keep them from a folder.
fn twice() -> Vec<Story> {
    vec![
        Story::of(&[(R, WRITES)], [&[ENDS, WRITES], &[GUARDS, ENDS], &[]]),
        Story::of(
            &[(R, WRITES), (Q, GUARDS)],
            [&[ENDS, WRITES], &[ENDS, ENDS], &[]],
        ),
        Story::of(
            &[(R, GUARDS)],
            [&[ENDS, GUARDS, WRITES], &[WRITES, WRITES], &[]],
        ),
        Story::of(
            &[(R, WRITES), (Q, HIDES)],
            [&[READS, READS], &[ENDS, ENDS], &[]],
        ),
        Story::of(&[(R, HIDES)], [&[WRITES, WRITES], &[INSIDE, ENDS], &[]]),
        Story::of(&[(R, INSIDE)], [&[ENDS, INSIDE], &[HIDES, ENDS], &[]]),
        Story::of(&[(R, WRITES)], [&[ENDS, READS], &[], &[]]),
        Story::of(&[(R, WRITES)], [&[READS, READS], &[GUARDS], &[]]),
    ]
}

/// Every order of some cases, on several threads, and says how many there were. Inputs: a name for them and
/// the cases.
fn every_order_of(name: &str, cases: &[Case<'_>]) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    const THREADS: usize = 6;
    const DEEP: usize = 1 << 28;
    let began = std::time::Instant::now();
    let next = AtomicUsize::new(0);
    let walks = || {
        let mut known = Known::default();
        let (mut orders, mut states) = (0, 0);
        while let Some(case) = cases.get(next.fetch_add(1, Ordering::Relaxed)) {
            let walked = walked(&mut known, *case);
            orders += walked.0;
            states += walked.1;
        }
        (orders, states)
    };
    let (orders, states) = std::thread::scope(|scope| {
        let walks = [(); THREADS].map(|()| {
            let thread = std::thread::Builder::new().stack_size(DEEP);
            thread.spawn_scoped(scope, walks).unwrap()
        });
        let walked = walks.map(|walk| walk.join().unwrap());
        let sum = |(orders, states): (u128, usize), (more, other)| (orders + more, states + other);
        walked.into_iter().fold((0, 0), sum)
    });
    assert!(orders > cases.len() as u128);
    println!(
        "{name}: {} cases, {orders} orders through {states} states in {:.2?}",
        cases.len(),
        began.elapsed()
    );
}

/// Two agents, each running by any plan or not at all, start again with any plan or end, in every order.
#[test]
fn two_agents_start_and_end_in_every_order() {
    let starts = [WRITES, READS, GUARDS, HIDES, INSIDE, NOTHING];
    let acts = starts.map(|act| vec![act]).into_iter();
    let acts: Vec<Vec<Act>> = acts.chain([vec![ENDS], vec![GUARDS, ENDS]]).collect();
    let ran = |me: u8, plans: &[Act]| -> Vec<Vec<(u8, Act)>> {
        let ran = plans.iter().map(|act| vec![(me, *act)]);
        ran.chain([vec![]]).collect()
    };
    let mut stories = Vec::new();
    for r in ran(R, &starts) {
        for q in ran(Q, &[GUARDS, HIDES, INSIDE]) {
            for first in &acts {
                for second in &acts {
                    stories.push(Story::of(&[&r[..], &q].concat(), [first, second, &[]]));
                }
            }
        }
    }
    let cases: Vec<Case<'_>> = stories.iter().map(|story| story.case(None, 0)).collect();
    every_order_of("two agents", &cases);
}

/// A helper is stopped after any of its steps, and the next one goes on, while the owner keeps a packaged
/// program out of the folder, or beside a third agent.
#[test]
fn a_helper_is_stopped_at_every_step() {
    let (two, three) = (two(), three());
    let one = two.iter().map(|story| story.case(None, 1));
    let owner = two[1..].iter().map(|story| story.case(Some(EDITS[5]), 1));
    let third = three[..1].iter().map(|story| story.case(None, 1));
    let cases: Vec<Case<'_>> = one.chain(owner).chain(third).collect();
    every_order_of("one helper stopped", &cases);
}

/// The owner lets somebody into the guarded folder or keeps him out, at any moment.
#[test]
fn the_owner_changes_the_folder_at_every_step() {
    let stories = two();
    let cases: Vec<Case<'_>> = stories
        .iter()
        .flat_map(|story| EDITS.map(|edit| story.case(Some(edit), 0)))
        .collect();
    every_order_of("the owner changes the folder", &cases);
}

/// A program holds the guarded folder for itself from any moment to any later one or to the end, also while a
/// helper is stopped.
#[test]
fn a_program_holds_the_folder_at_every_step() {
    let (two, twice) = (two(), twice());
    let held = two.iter().chain(&twice);
    let held = held.map(|story| story.shut(Way::Held, 0));
    let stopped = two[..4].iter().chain(&twice[6..]);
    let stopped = stopped.map(|story| story.shut(Way::Held, 1));
    let cases: Vec<Case<'_>> = held.chain(stopped).collect();
    every_order_of("a program holds the folder", &cases);
}

/// Agents whose guard on a folder ends while another one goes on, or while the owner lets somebody in.
fn unguarding() -> Vec<Story> {
    vec![
        Story::of(&[(R, WRITES), (Q, GUARDS)], [&[], &[ENDS, ENDS], &[]]),
        Story::of(&[(R, WRITES), (Q, HIDES)], [&[], &[ENDS, ENDS], &[]]),
        Story::of(&[(R, GUARDS)], [&[WRITES, WRITES], &[], &[]]),
        Story::of(&[(R, HIDES)], [&[WRITES, WRITES], &[], &[]]),
        Story::of(&[(R, GUARDS), (Q, GUARDS)], [&[WRITES], &[ENDS, ENDS], &[]]),
        Story::of(&[], [&[], &[HIDES, ENDS, ENDS], &[]]),
    ]
}

/// A program is deleting the folder in the guarded one while the guard ends, at any moment, and takes that back
/// at any later one or at the end, also while a helper is stopped or the owner lets somebody in.
#[test]
fn a_program_takes_a_deletion_back_at_any_step() {
    let stories = unguarding();
    let cases: Vec<Case<'_>> = stories
        .iter()
        .flat_map(|story| {
            let edited = Case {
                edits: [Some(EDITS[8]), None],
                ..story.shut(Way::Deleting, 0)
            };
            [0, 1]
                .map(|kills| story.shut(Way::Deleting, kills))
                .into_iter()
                .chain([edited])
        })
        .collect();
    every_order_of("a program takes a deletion back", &cases);
}

/// An agent starts while a program is deleting the folder in the guarded one. Output: what it can do in there once
/// the program took that back, and then after each of some more acts.
fn beside_a_deletion(start: Act, then: &[Act]) -> Vec<u32> {
    let story = Story::of(&[], [&[start], &[], &[]]);
    let mut known = Known::default();
    let mut disk = project(&mut known.values, Own::default());
    let mut orders = Orders {
        case: story.shut(Way::Deleting, 0),
        known: &mut known,
        owners: Vec::new(),
        counted: Map::default(),
        ends: Map::default(),
        trace: Vec::new(),
    };
    disk.way = Way::Deleting;
    assert_eq!(orders.whole(&mut disk, R, start), Ended::Misses, "it runs");
    disk.way = Way::Free;
    let mut has = vec![orders.known.has(disk.folders[CHILD].0, 0).0];
    for act in then {
        assert!(matches!(
            orders.whole(&mut disk, R, *act),
            Ended::Runs | Ended::Over
        ));
        has.push(orders.known.has(disk.folders[CHILD].0, 0).0);
    }
    has
}

/// An agent starts while a program is deleting a folder its profile lets it in, and the program takes that back: the
/// agent is locked out of that folder, also when it starts again, until it is released. Its next start after that
/// lets it in.
#[test]
fn an_agent_that_starts_beside_a_deletion_lacks_that_folder_until_it_is_released() {
    for (start, all) in [(WRITES, MODIFY), (INSIDE, MODIFY), (READS, READ)] {
        let has = beside_a_deletion(start, &[start, ENDS, start]);
        assert_eq!(has, [0, 0, 0, all], "{start:?}");
    }
}

/// An agent starts while a program is deleting the folder in the guarded one, at any moment, and the program takes
/// that back at any later one or at the end, also beside a guard and while a helper is stopped. But for that folder
/// ([`an_agent_that_starts_beside_a_deletion_lacks_that_folder_until_it_is_released`]) it has all its profile names.
#[test]
fn an_agent_starts_beside_a_deletion_at_any_step() {
    let stories = [
        Story::of(&[], [&[WRITES, WRITES], &[], &[]]),
        Story::of(&[], [&[READS, ENDS, READS], &[], &[]]),
        Story::of(&[(R, READS)], [&[WRITES], &[], &[]]),
        Story::of(&[(R, WRITES)], [&[ENDS, INSIDE], &[], &[]]),
        Story::of(&[], [&[WRITES], &[GUARDS, ENDS], &[]]),
        Story::of(&[(Q, GUARDS)], [&[WRITES], &[ENDS], &[]]),
        Story::of(&[(Q, HIDES)], [&[INSIDE], &[ENDS], &[]]),
    ];
    let cases = stories
        .iter()
        .flat_map(|story| [0, 1].map(|kills| story.shut(Way::Deleting, kills)));
    every_order_of("a start beside a deletion", &cases.collect::<Vec<_>>());
}

/// The drive of all folders goes before, between or after what helpers do, and comes back or does not.
#[test]
fn the_drive_goes_between_any_two_helpers() {
    let (two, twice) = (two(), twice());
    let cases: Vec<Case<'_>> = two
        .iter()
        .filter(|story| !story.scripts.iter().any(|script| script.contains(&NOTHING)))
        .chain(&twice)
        .map(|story| story.shut(Way::Away, 1))
        .collect();
    every_order_of("the drive goes", &cases);
}

/// Three agents start, start again and end.
#[test]
fn three_agents_start_and_end_in_every_order() {
    let stories = three();
    let cases: Vec<Case<'_>> = stories.iter().map(|story| story.case(None, 0)).collect();
    every_order_of("three agents", &cases);
}

/// The owner keeps one packaged program out of the guarded folder while three agents start and end.
#[test]
fn the_owner_changes_the_folder_beside_three_agents() {
    let story = &three()[0];
    every_order_of(
        "the owner beside three agents",
        &[story.case(Some(EDITS[5]), 0)],
    );
}
