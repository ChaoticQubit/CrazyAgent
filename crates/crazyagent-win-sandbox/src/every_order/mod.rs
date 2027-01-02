//! Every order in which three helpers and the owner can change the lists of one project.
mod disk;
mod helper;
mod nested;

use crate::dacl::{ALL_APPLICATION_PACKAGES, package};
use disk::{
    AGENTS, Ask, Disk, FULL, GUARDED, Map, NOBODY, NONE, PATHS, Told, Values, Way, entry, parts,
    rights,
};
use helper::{Act, Ended, Helper, Plan};

const READ: u32 = 0x0012_00a9;
const ACCOUNT: [u8; 12] = [1, 1, 0, 0, 0, 0, 0, 5, 4, 0, 0, 0];
const GROUP: [u8; 16] = [1, 2, 0, 0, 0, 0, 0, 5, 32, 0, 0, 0, 33, 2, 0, 0];
const STRANGER: [u8; 20] = [1, 3, 0, 0, 0, 0, 0, 15, 2, 0, 0, 0, 99, 0, 0, 0, 1, 0, 0, 0];
const CAPABILITY: [u8; 16] = [1, 2, 0, 0, 0, 0, 0, 15, 3, 0, 0, 0, 77, 0, 0, 0];
const DENIED: u32 = 0x2;
/// More than any helper asks for from its begin to its end.
const STEPS_MAX: usize = 400;

/// One entry the owner adds to the guarded folder for it and all below.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Edit {
    allows: bool,
    sid: &'static [u8],
}

impl Edit {
    fn bytes(self) -> Vec<u8> {
        let (kind, mask) = if self.allows { (0, READ) } else { (1, DENIED) };
        entry(kind, 3, mask, self.sid)
    }
}

const EDITS: [Edit; 10] = {
    const fn edit(allows: bool, sid: &'static [u8]) -> Edit {
        Edit { allows, sid }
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
    edit: Option<Edit>,
    kills: u8,
    /// What keeps helpers from a folder from some moment to a later one.
    shut: Option<Way>,
}

/// Where an agent's helper is: which one of its acts, what that one was told, which plan the agent runs by and
/// whether an act was stopped or left something and none came to its end since.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Actor {
    act: u8,
    node: u32,
    runs: Option<Plan>,
    stopped: bool,
}

/// How far the owner's edit is: to come, made while the folder took from above, or made while it did not.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Owner {
    ToCome,
    Whole,
    WhileCut,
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
    plans: Map<Plan, ([u32; 3], bool)>,
    rights: Map<(u32, usize), u32>,
    clears: Map<u32, bool>,
}

/// One case and what is known of it.
struct Orders<'a> {
    case: Case<'a>,
    known: &'a mut Known,
    /// The lists before the owner's edit and after it.
    owners: [[u32; 3]; 2],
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

    /// What a plan lets its agent do in each folder, and whether it guards one.
    fn named(&mut self, plan: Plan) -> ([u32; 3], bool) {
        *self.plans.entry(plan).or_insert_with(|| {
            let guards = plan.roles().iter().any(|role| role.access.cuts());
            (plan.rights(), guards)
        })
    }

    /// What a list lets an agent do by entries of its own.
    fn has(&mut self, list: u32, me: usize) -> u32 {
        let lists = &self.values.lists;
        let rights = || rights(&lists.get(list), &AGENTS[me]);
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

impl Orders<'_> {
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
            match asked {
                Ok(ended) => {
                    if state.shut != Shut::ToCome {
                        self.refused_rightly(me, actor.act, ended);
                    }
                    then.runs = runs(*act, ended);
                    then.stopped = matches!(ended, Ended::Left | Ended::Lacks);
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
            orders += self.walk(next);
            self.trace.pop();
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
        if let (Some(edit), Owner::ToCome) = (self.case.edit, state.owner) {
            let mut next = state;
            next.owner = match state.disk.folders[GUARDED].1 {
                true => Owner::WhileCut,
                false => Owner::Whole,
            };
            let added = |all: &mut Vec<Vec<u8>>| add(all, edit);
            next.disk.changed(&mut self.known.values, added);
            self.trace.push(format!("the owner adds {edit:?}"));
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

    /// Looks at what running agents can do. None ever has more than its profile names; and while every helper
    /// came to its end and nobody guards the folder, each has just that.
    fn look(&mut self, state: &State) {
        let idle =
            |actor: &Actor| !actor.stopped && self.known.nodes[actor.node as usize].told.is_empty();
        let over = |(me, actor): (usize, &Actor)| {
            usize::from(actor.act) >= self.case.scripts[me].len() && !actor.stopped
        };
        let mut actors = state.actors.iter().enumerate();
        let quiet = actors.all(|(me, actor)| over((me, actor)) || idle(actor));
        let running = state
            .actors
            .map(|actor| actor.runs.map(|plan| self.known.named(plan)));
        let guarded = running.iter().flatten().any(|(_, guards)| *guards);
        for (me, named) in running.iter().enumerate() {
            let Some((named, _)) = named else { continue };
            let record = state.disk.records[me];
            assert!(!self.known.clears(record), "agent {me} is being cleared");
            for (at, path) in PATHS.iter().enumerate() {
                let has = self.known.has(state.disk.folders[at].0, me);
                assert_eq!(has & !named[at], 0, "agent {me} can do more in {path}");
                if quiet && !guarded && state.owner != Owner::WhileCut {
                    assert_eq!(has, named[at], "agent {me} is locked out of {path}");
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
        let (named, guards) = self.known.named(plan);
        let before = self.case.before.iter().filter(|(one, _)| *one == me);
        let before: Vec<Act> = before.map(|(_, act)| *act).collect();
        let less = before.iter().chain(&script[..usize::from(at)]).any(|act| {
            let Act::Start(plan) = act else { return false };
            let had = self.known.named(*plan).0;
            had.iter().zip(named).any(|(had, now)| had & !now != 0)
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
    fn end(&mut self, state: State) {
        let mut disk = state.disk;
        if self.ends.insert((disk, state.owner), ()).is_some() {
            return;
        }
        if disk.way != Way::Free {
            self.release_left(&mut disk);
            if disk.way != Way::Away && state.owner != Owner::WhileCut {
                let owners = self.owners[usize::from(state.owner != Owner::ToCome)];
                for at in [0, GUARDED] {
                    let (list, cut) = disk.folders[at];
                    let held = parts(&self.known.values.lists.get(list));
                    let owners = parts(&self.known.values.lists.get(owners[at]));
                    assert!(!cut && held == owners, "{} waits: {held:02x?}", PATHS[at]);
                }
            }
            disk.way = Way::Free;
        }
        self.release_left(&mut disk);
        assert_eq!(disk.records, [NONE; 3]);
        let held = disk
            .folders
            .map(|(list, _)| parts(&self.known.values.lists.get(list)));
        for (path, held) in PATHS.iter().zip(&held) {
            let ended = held
                .iter()
                .any(|entry| AGENTS.iter().any(|sid| entry[8..] == *sid));
            assert!(!ended, "{path} names an ended agent: {held:02x?}");
        }
        let owners = self.owners[usize::from(state.owner != Owner::ToCome)];
        let owners = owners.map(|list| parts(&self.known.values.lists.get(list)));
        if state.owner == Owner::WhileCut {
            for (at, path) in PATHS.iter().enumerate() {
                let same = |one: &[u8], other: &[u8]| one[0] == other[0] && one[4..] == other[4..];
                for entry in &owners[at] {
                    let kept = held[at].iter().any(|held| same(held, entry));
                    let gone = entry[0] == 0 && package(&entry[8..]) && self.case.hides();
                    assert!(
                        kept || gone,
                        "the owner's entry is lost in {path}: {entry:02x?}"
                    );
                }
                for entry in &held[at] {
                    let owners = owners[at].iter().any(|owner| same(owner, entry));
                    assert!(owners, "an entry nobody made is in {path}: {entry:02x?}");
                }
            }
            return;
        }
        for (at, path) in PATHS.iter().enumerate() {
            assert!(!disk.folders[at].1, "{path} stays cut");
            assert_eq!(held[at], owners[at], "{path} is not as its owner left it");
        }
        let text = self.known.values.records.get(disk.shared);
        assert_eq!(*text, disk::snapshots(&[]), "nothing is kept");
    }
}

impl Case<'_> {
    /// Whether an agent's guard keeps every packaged program out of the folder at some time.
    fn hides(&self) -> bool {
        let before = self.before.iter().map(|(_, act)| act);
        let mut acts = before.chain(self.scripts.iter().copied().flatten());
        acts.any(|act| *act == Act::Start(Plan::Hides))
    }
}

/// The plan an agent runs by once an act ended.
fn runs(act: Act, ended: Ended) -> Option<Plan> {
    match act {
        Act::Start(plan) if matches!(ended, Ended::Runs | Ended::Lacks) => Some(plan),
        _ => None,
    }
}

/// Puts the owner's entry where Windows puts it: what is denied first, all before what is inherited.
fn add(all: &mut Vec<Vec<u8>>, edit: Edit) {
    let allows = |entry: &Vec<u8>| entry[0] == 0 || entry[1] & 0x10 != 0;
    let inherited = |entry: &Vec<u8>| entry[1] & 0x10 != 0;
    let at = if edit.allows {
        all.iter().position(inherited)
    } else {
        all.iter().position(allows)
    };
    all.insert(at.unwrap_or(all.len()), edit.bytes());
}

/// Walks every order of a case. Inputs: what is known already and the case. Output: how many orders there are
/// and how many states they have.
fn walked(known: &mut Known, case: Case<'_>) -> (u128, usize) {
    let own = [entry(0, 3, FULL, &GROUP)];
    let mut disk = Disk::found(&mut known.values, &own);
    let before = disk.folders.map(|(list, _)| list);
    let mut edited = disk;
    if let Some(edit) = case.edit {
        edited.changed(&mut known.values, |all| add(all, edit));
    }
    let after = edited.folders.map(|(list, _)| list);
    let mut orders = Orders {
        case,
        known,
        owners: [before, after],
        counted: Map::default(),
        ends: Map::default(),
        trace: Vec::new(),
    };
    let mut before = [None; 3];
    for (me, act) in case.before {
        let ended = orders.whole(&mut disk, *me, *act);
        before[usize::from(*me)] = runs(*act, ended);
    }
    let actors = [0_u8, 1, 2].map(|me| {
        let first = case.scripts[usize::from(me)].first();
        Actor {
            act: 0,
            node: orders.known.root(me, *first.unwrap_or(&Act::Release)),
            runs: before[usize::from(me)],
            stopped: false,
        }
    });
    let count = orders.walk(State {
        disk,
        actors,
        owner: Owner::ToCome,
        kills: case.kills,
        shut: Shut::ToCome,
    });
    (count, orders.counted.len())
}

/// What came before and what each agent's helpers do then.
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

    fn case(&self, edit: Option<Edit>, kills: u8) -> Case<'_> {
        Case {
            before: &self.before,
            scripts: self.scripts.each_ref().map(Vec::as_slice),
            edit,
            kills,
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
                edit: Some(EDITS[8]),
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
