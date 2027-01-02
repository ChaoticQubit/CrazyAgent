//! What a helper does from the beginning of a start or a release to its end, in the order of `win/record.rs`.
use super::disk::{AGENTS, Ask, Folder, NONE, PATHS, Told, Values, how, place, record, snapshots};
use crate::back::{Root, walks};
use crate::cuts::{self, Edit, Found, Role, Snapshots, Tries, Wanted};
use crate::grants::{self, Clearing, Record};
use crate::held::Declared;
use crate::order::{Step, steps};
use crate::others::Others;
use crate::plan::{Access, Ace, same, within};
use crate::snapshot::{self, Gone, Snapshot};

/// A start with a plan, or a release.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Act {
    Start(Plan),
    Release,
}

/// How a start or a release ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// The agent runs with all it gets.
    Runs,
    /// The agent runs, and what is in a folder that could not be listed waits for the next start.
    Lacks,
    /// The agent runs, and lacks a folder that a program was deleting while it started, should that one take the
    /// deletion back. Nothing is noted for the next start.
    Misses,
    /// The agent is released.
    Over,
    /// The start was refused, or the release left something for the next one.
    Left,
}

/// What an agent may do in the project.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Plan {
    Writes,
    Reads,
    /// It writes in the project and may only read the guarded folder.
    Guards,
    /// It writes in the project and is kept out of the guarded folder.
    Hides,
    /// It writes in the guarded folder alone.
    WritesInside,
    Nothing,
    /// It writes in the project and may only read the folder in the guarded one.
    GuardsDeep,
    /// It writes in the project and is kept out of the folder in the guarded one.
    HidesDeep,
    /// It may only read the guarded folder and not even that in the one in it.
    HidesIn,
    /// It writes in the guarded folder and may only read the one in it.
    InsideGuardsDeep,
    /// It writes in the guarded folder and reads the whole project.
    WritesInsideAndReads,
}

impl Plan {
    /// Every plan.
    pub const ALL: [Self; 11] = [
        Self::Writes,
        Self::Reads,
        Self::Guards,
        Self::Hides,
        Self::WritesInside,
        Self::Nothing,
        Self::GuardsDeep,
        Self::HidesDeep,
        Self::HidesIn,
        Self::InsideGuardsDeep,
        Self::WritesInsideAndReads,
    ];
}

impl Plan {
    /// The roles in the project, as [`crate::plan::plan`] gives them.
    pub fn roles(self) -> Vec<Ace> {
        use crate::profile::{BoundaryProfile, Capability, Guard, Guarded};
        let [project, guarded, deep] = PATHS.map(str::to_owned);
        let on = |path: &String, guard| Guarded {
            path: path.clone(),
            guard,
        };
        let guards = |guard| {
            vec![Guarded {
                path: guarded.clone(),
                guard,
            }]
        };
        let (mut writes, reads, guarded) = match self {
            Self::Writes => (vec![project], vec![], vec![]),
            Self::Reads => (vec![], vec![project], vec![]),
            Self::Guards => (vec![project], vec![], guards(Guard::ReadOnly)),
            Self::Hides => (vec![project], vec![], guards(Guard::Hidden)),
            Self::WritesInside => (vec![guarded], vec![], vec![]),
            Self::Nothing => (vec![], vec![], vec![]),
            Self::GuardsDeep => (vec![project], vec![], vec![on(&deep, Guard::ReadOnly)]),
            Self::HidesDeep => (vec![project], vec![], vec![on(&deep, Guard::Hidden)]),
            Self::HidesIn => (
                vec![project],
                vec![],
                vec![on(&guarded, Guard::ReadOnly), on(&deep, Guard::Hidden)],
            ),
            Self::InsideGuardsDeep => (vec![guarded], vec![], vec![on(&deep, Guard::ReadOnly)]),
            Self::WritesInsideAndReads => (vec![guarded], vec![project], vec![]),
        };
        writes.push(r"C:\mira\home".into());
        let profile = BoundaryProfile {
            container: "crazyagent.test".into(),
            capabilities: vec![Capability::InternetClient],
            read_roots: reads,
            opened: vec![],
            write_roots: writes,
            guarded,
            active_processes: 8,
            project: None,
            grants: r"C:\mira\state\grants".into(),
        };
        let mut roles = crate::plan::plan(&profile, |_| true).unwrap();
        roles.retain(|role| within(&role.path, PATHS[0]));
        roles
    }

    /// The rights the agent has on each folder.
    pub fn rights(self) -> [u32; 3] {
        let roles = self.roles();
        let role = |at: usize| {
            let role = roles.iter().find(|role| same(&role.path, PATHS[at]));
            role.map(|role| role.access.rights())
        };
        let mut below = 0;
        [0, 1, 2].map(|at| {
            let Some(rights) = role(at) else { return below };
            below = rights.below;
            rights.this
        })
    }
}

/// The record of guarded paths while this helper has the turn (`Shared`).
struct Shared {
    snapshots: Snapshots,
    written: Vec<String>,
}

/// What a withdrawal leaves to do (`Back`).
#[derive(Default)]
struct Back<'a> {
    roots: Vec<Root<'a>>,
    away: Vec<&'a str>,
    ended: Vec<&'a str>,
    failed: Vec<&'a str>,
}

impl<'a> Back<'a> {
    fn undone(&self) -> Vec<&'a str> {
        let roots = self.roots.iter().map(|root| root.path);
        let others = self.failed.iter().chain(&self.away);
        roots.chain(others.copied()).collect()
    }
}

/// One path whose list changed and how what is below follows (`Below`).
struct Below<'a> {
    root: Root<'a>,
    whole: bool,
    strict: bool,
}

/// A helper that was told some things. It goes on as far as they take it, and what it asks next ends it: the
/// same answers always bring it to the same place.
pub struct Helper<'v, 't> {
    pub values: &'v mut Values,
    pub told: &'t [Told],
    pub me: u8,
    saved: Record,
}

type Goes<T> = Result<T, Ask>;

impl<'v, 't> Helper<'v, 't> {
    /// What a helper asks next. Inputs: what is known of texts, the agent, what it does and all it was told.
    /// Output: the next step, or how it ended.
    pub fn next(values: &'v mut Values, me: u8, act: Act, told: &'t [Told]) -> Goes<Ended> {
        let mut helper = Self {
            values,
            told,
            me,
            saved: Record::default(),
        };
        let ended = match act {
            Act::Start(plan) => helper.start(&plan.roles()),
            Act::Release => helper.release(),
        };
        assert!(helper.told.is_empty(), "it was told no more than it asked");
        ended
    }

    fn ask(&mut self, ask: Ask) -> Goes<Told> {
        let Some((first, rest)) = self.told.split_first() else {
            return Err(ask);
        };
        self.told = rest;
        Ok(*first)
    }

    fn done(&mut self, ask: Ask) -> Goes<()> {
        let told = self.ask(ask)?;
        assert_eq!(told, Told::Done);
        Ok(())
    }

    fn sid(&self) -> &'static [u8] {
        &AGENTS[usize::from(self.me)]
    }

    fn record_of(&mut self, agent: u8) -> Goes<Option<Record>> {
        let Told::Text(text) = self.ask(Ask::Record(agent))? else {
            unreachable!("a record is a text");
        };
        let text = (text != NONE).then(|| self.values.records.get(text));
        Ok(text.map(|text| grants::decode(&text).unwrap()))
    }

    /// `acl::away`, which the drive of all folders answers for each of them.
    fn away(&mut self) -> Goes<bool> {
        let told = self.ask(Ask::There)?;
        Ok(told == Told::Yes(false))
    }

    fn save(&mut self, entries: Vec<Ace>, clearing: Vec<Clearing>) -> Goes<()> {
        let wanted = Record { entries, clearing };
        if wanted == self.saved {
            return Ok(());
        }
        let text = self.values.records.number(record(&wanted));
        self.done(Ask::Save(text))?;
        self.saved = wanted;
        Ok(())
    }

    fn take(&mut self) -> Goes<Shared> {
        self.done(Ask::Take)?;
        let Told::Text(text) = self.ask(Ask::Shared)? else {
            unreachable!("a record is a text");
        };
        let text = self.values.records.get(text);
        Ok(Shared {
            snapshots: Snapshots::of(snapshot::decode(&text).unwrap()),
            written: Vec::new(),
        })
    }

    fn save_shared(&mut self, shared: &Shared) -> Goes<()> {
        let text = self
            .values
            .records
            .number(snapshots(shared.snapshots.all()));
        self.done(Ask::SaveShared(text))
    }

    fn keep(&mut self, shared: &mut Shared, path: &str, kept: Option<Snapshot>) -> Goes<()> {
        if shared.snapshots.keep(path, kept) {
            return self.save_shared(shared);
        }
        Ok(())
    }

    fn settle(&mut self, shared: &mut Shared) -> Goes<()> {
        let written = std::mem::take(&mut shared.written);
        if shared.snapshots.settle(&written) {
            return self.save_shared(shared);
        }
        Ok(())
    }

    fn others(&mut self) -> Goes<Others> {
        let mut others = Others::default();
        let me = self.me;
        for agent in (0..3).filter(|agent| *agent != me) {
            let Some(record) = self.record_of(agent)? else {
                continue;
            };
            let Told::Yes(started) = self.ask(Ask::Started(agent))? else {
                unreachable!("a file is there or not");
            };
            others.add(AGENTS[usize::from(agent)].to_vec(), &record, started);
        }
        Ok(others)
    }

    fn folder(&mut self, path: &str) -> Goes<(Folder, Vec<u8>)> {
        let at = u8::try_from(place(path)).unwrap();
        let Told::List(folder) = self.ask(Ask::List(at))? else {
            unreachable!("a folder has a list");
        };
        Ok((folder, self.values.lists.get(folder.0).to_vec()))
    }

    /// `Spot::change` and `list::change`: reads, works out, saves, and writes unless the list is another one by
    /// then, and looks whether what was written is there. Output: whether it wrote, or that a write failed.
    fn change(
        &mut self,
        shared: &mut Shared,
        path: &str,
        mut edit: impl FnMut(Found<'_>, u32) -> Edit,
    ) -> Goes<Result<bool, ()>> {
        let at = u8::try_from(place(path)).unwrap();
        let mut writes = 0;
        for _ in 0..3 {
            let (before, list) = self.folder(path)?;
            let found = Found {
                list: &list,
                cut: before.1,
                folder: true,
            };
            let Edit {
                noted,
                wanted,
                unclear,
            } = edit(found, writes);
            if unclear {
                self.done(Ask::Say)?;
            }
            if noted.is_some() {
                self.keep(shared, path, noted)?;
            }
            let Some(wanted) = wanted else {
                return Ok(Ok(writes > 0));
            };
            let (how, list) = how(wanted);
            let list = self.values.lists.number(list);
            match self.ask(Ask::Write(at, before, how, list))? {
                Told::List(written) => {
                    writes += 1;
                    if self.folder(path)?.0 == written {
                        return Ok(Ok(true));
                    }
                }
                Told::Failed => return Ok(Err(())),
                told => assert_eq!(told, Told::Yes(false)),
            }
        }
        unreachable!("the owner changes the list once")
    }

    /// `Shared::take_off`.
    fn take_off(
        &mut self,
        shared: &mut Shared,
        path: &str,
        wrote: bool,
        others: &Others,
    ) -> Goes<bool> {
        let sid = self.sid();
        let reaches = others.reaches(path, sid, wrote);
        let mut settles = true;
        if let Some(saved) = shared.snapshots.find(path).cloned() {
            let ((_, cut), list) = self.folder(path)?;
            let gone = Gone {
                reaches: &reaches,
                agents: &others.agents(sid),
                private: &[],
            };
            let found = (&list[..], cut);
            if saved.unclear(&list, cut, &gone).unwrap() {
                self.done(Ask::Say)?;
            }
            settles = snapshot::settles(&saved, found, &gone).unwrap();
            let kept = snapshot::without_container(&saved, Some(found), &gone).unwrap();
            if kept.is_some() {
                self.keep(shared, path, kept)?;
            }
        }
        let taken = self.change(shared, path, |found, _| Edit {
            noted: None,
            wanted: reaches[0].without(found.list, 1).unwrap().map(Wanted::Same),
            unclear: false,
        })?;
        if taken.is_ok() && settles {
            shared.written.push(path.to_owned());
        }
        Ok(taken.is_ok())
    }

    /// `Shared::unnamed`.
    fn unnamed(
        &mut self,
        shared: &mut Shared,
        roots: &[Root<'_>],
        guards: &[&str],
        others: &Others,
    ) -> Goes<Vec<String>> {
        let mut failed = Vec::new();
        let all = shared
            .snapshots
            .all()
            .iter()
            .map(|saved| saved.path.clone());
        for path in all.collect::<Vec<_>>() {
            let inside = |root: &&Root<'_>| within(&path, root.path);
            let here = roots.iter().any(|root| inside(&root));
            if !here || guards.iter().any(|guard| same(guard, &path)) {
                continue;
            }
            let wrote = roots.iter().filter(inside).any(|root| root.wrote);
            if !self.take_off(shared, &path, wrote, others)? {
                failed.push(path);
            }
        }
        self.settle(shared)?;
        Ok(failed)
    }

    /// `acl::undo`.
    fn undo(&mut self, shared: &mut Shared, path: &str, tries: Tries) -> Goes<()> {
        let ((_, cut), list) = self.folder(path)?;
        if let Some(known) = tries.undone((list, cut)) {
            self.keep(shared, path, known)?;
        }
        Ok(())
    }

    /// `Shared::guard_back` with `Shared::withdraw` and `acl::withdraw`.
    fn guard_back(
        &mut self,
        shared: &mut Shared,
        path: &str,
        planned: &[Ace],
        (wrote, others): (bool, &Others),
    ) -> Goes<bool> {
        let sid = self.sid();
        let reaches = others.reaches(path, sid, wrote);
        let standing = others.standing(path);
        match shared.snapshots.find(path).cloned() {
            None => {
                let did = self.change(shared, path, |found, _| Edit {
                    noted: None,
                    wanted: crate::dacl::without(found.list, sid)
                        .unwrap()
                        .map(Wanted::Same),
                    unclear: false,
                })?;
                if did.is_err() {
                    return Ok(false);
                }
            }
            Some(saved) => {
                let gone = Gone {
                    reaches: &reaches,
                    agents: &others.agents(sid),
                    private: &[],
                };
                let mut did: Option<cuts::Withdrawal> = None;
                let mut tries = Tries::of(Some(&saved));
                let done = self.change(shared, path, |found, writes| {
                    tries.known(found, writes);
                    let given_back =
                        writes > 0 && did.as_ref().is_some_and(|did| did.snapshot.is_none());
                    let decided =
                        cuts::withdrawing(sid, found, &saved, &gone, standing, given_back);
                    let (edit, now) = decided.unwrap();
                    tries.note(edit.noted.clone());
                    did = Some(now);
                    edit
                })?;
                if done.is_err() {
                    self.undo(shared, path, tries)?;
                    return Ok(false);
                }
                self.keep(shared, path, did.expect("it looked").snapshot)?;
                shared.written.push(path.to_owned());
            }
        }
        let ((_, cut), list) = self.folder(path)?;
        let found = Found {
            list: &list,
            cut,
            folder: true,
        };
        Ok(!cuts::stays(sid, found, grants::granted_around(planned, path)).unwrap())
    }

    /// `Shared::withdraw_all`.
    fn withdraw_all<'a>(
        &mut self,
        shared: &mut Shared,
        recorded: &'a [Ace],
        planned: &[Ace],
        (others, away): (&Others, bool),
    ) -> Goes<Back<'a>> {
        let here = grants::withdrawn(recorded, planned);
        if away {
            return Ok(Back {
                away: here,
                ..Back::default()
            });
        }
        let writes: Vec<&str> = recorded
            .iter()
            .filter(|entry| entry.access.writes_below())
            .map(|entry| entry.path.as_str())
            .collect();
        let wrote = |path: &str| writes.iter().any(|root| same(root, path));
        let wrote_in = |path: &str| writes.iter().any(|root| within(path, root));
        let root = |path: &&'a str| grants::taken_off(recorded, planned, path);
        let guards = grants::guards(recorded, planned, |path| {
            shared.snapshots.find(path).is_some()
        });
        let around: Vec<Root<'a>> = here.iter().filter_map(root).collect();
        let roots: Vec<&str> = around.iter().map(|root| root.path).collect();
        let mut through = Vec::new();
        for path in &here {
            through.push(match root(path) {
                Some(Root { wrote: false, .. }) => {
                    let (_, list) = self.folder(path)?;
                    cuts::may_name(&list, self.sid(), true).unwrap()
                }
                root => root.is_some(),
            });
        }
        let mut back = Back::default();
        for step in steps(&roots, &guards) {
            match step {
                Step::Folder(path) => {
                    self.take_off(shared, path, wrote(path), others)?;
                }
                Step::Guard(path) => {
                    if self.guard_back(shared, path, planned, (wrote_in(path), others))? {
                        back.ended.push(path);
                    } else {
                        back.failed.push(path);
                    }
                }
            }
        }
        let named = self.unnamed(shared, &around, &guards, others)?;
        for (path, through) in here.into_iter().zip(through) {
            if back.failed.iter().any(|failed| same(failed, path)) {
                continue;
            }
            if through || named.iter().any(|saved| within(saved, path)) {
                let wrote = wrote(path);
                back.roots.push(Root { path, wrote });
            }
        }
        Ok(back)
    }

    /// `undo::cleared`, one folder after the other. Output: the roots that are done; what is left counts for the
    /// innermost root around it.
    fn cleared<'a>(&mut self, walk: &[Root<'a>], files: &Declared) -> Goes<Vec<&'a str>> {
        files.covers(walk[0].path);
        let mut done: Vec<&str> = walk.iter().map(|root| root.path).collect();
        for (at, path) in (0..).zip(PATHS) {
            let inside = walk.iter().filter(|root| within(path, root.path));
            let inside: Vec<&Root<'_>> = inside.collect();
            let Some(nearest) = inside.iter().max_by_key(|root| root.path.len()) else {
                continue;
            };
            let wrote = inside.iter().any(|root| root.wrote);
            if self.ask(Ask::Clear(at, wrote))? != Told::Yes(true) {
                done.retain(|path| !same(path, nearest.path));
            }
        }
        Ok(done)
    }

    /// `given::hand_on`. Output: whether the agent may start, the paths with something below that lacks what
    /// it gets, and whether a folder in deletion did not get the agent's entry.
    fn hand_on<'a>(&mut self, below: &[Below<'a>]) -> Goes<(bool, Vec<&'a str>, bool)> {
        let through: Vec<&str> = below.iter().map(|one| one.root.path).collect();
        let files = self.saved.declares(&through);
        let roots: Vec<Root<'a>> = below.iter().map(|one| one.root).collect();
        let (mut strict_holds, mut lacking, mut misses) = (true, Vec::new(), false);
        for walk in walks(&roots, &[]) {
            files.covers(walk[0].path);
            let mut inside = vec![walk[0].path];
            let mut within_root = walk[0].path;
            for (at, path) in (0..).zip(PATHS) {
                let above = path.rsplit_once('\\').unwrap().0;
                if same(path, walk[0].path) || !inside.contains(&above) {
                    continue;
                }
                let root = walk.iter().find(|root| same(root.path, path));
                let around = below.iter().filter(|one| same(one.root.path, within_root));
                let around: Vec<_> = around.collect();
                let whole = around.iter().any(|one| one.whole);
                let strict = root.is_none() && around.iter().any(|one| one.strict);
                let (takes, more) = match self.ask(Ask::Follow(at, whole, strict))? {
                    Told::Follows(takes, more) => (takes, more),
                    Told::Failed => {
                        let root = root.map_or(within_root, |root| root.path);
                        let named = below.iter().map(|one| one.root.path);
                        lacking.extend(named.filter(|one| same(one, root)));
                        (true, strict)
                    }
                    told => {
                        assert!(matches!(told, Told::Yes(false) | Told::Going));
                        if whole || told != Told::Going {
                            strict_holds &= !around.iter().any(|one| one.strict);
                            lacking.push(within_root);
                        } else {
                            misses = true;
                        }
                        continue;
                    }
                };
                strict_holds &= !more;
                if takes || root.is_some() {
                    inside.push(path);
                }
                if let Some(root) = root {
                    within_root = root.path;
                }
            }
        }
        Ok((strict_holds, lacking, misses))
    }

    /// `Record::begin` and `Record::reconcile`.
    fn start(&mut self, aces: &[Ace]) -> Goes<Ended> {
        self.saved = self.record_of(self.me)?.unwrap_or_default();
        self.done(Ask::Starts(true))?;
        let mut shared = self.take()?;
        let Record {
            entries: before,
            clearing: left,
        } = self.saved.clone();
        let is_away = self.away()?;
        let (away, left) = if is_away {
            (left, Vec::new())
        } else {
            (Vec::new(), left)
        };
        let less = left.iter().filter(|root| !grants::given_again(aces, root));
        let less: Vec<_> = less.cloned().collect();
        let mut ending =
            grants::guards(&before, aces, |path| shared.snapshots.find(path).is_some());
        ending.retain(|_| !is_away);
        let both = grants::ended(&grants::union(&before, aces), &ending);
        self.save(both, self.saved.clearing.clone())?;
        let mut others = self.others()?;
        let mut back = self.withdraw_all(&mut shared, &before, aces, (&others, is_away))?;
        let taken_back = grants::taken_back(&before, aces, &back.undone());
        let taken_back = grants::unguarded(taken_back, aces, &back.ended);
        let mut guards = grants::shut(&before, aces);
        guards.retain(|_| !is_away);
        back.roots = grants::to_clear(&[&back.roots[..], &guards].concat(), &less);
        let mut clearing = grants::clearing(&grants::to_clear(&back.roots, &left));
        clearing.extend(away.iter().cloned());
        let guards = grants::to_clear(&guards, &left);
        self.save(grants::with_roots(&before, taken_back), clearing)?;
        if !back.failed.is_empty() {
            self.done(Ask::Give)?;
            return Ok(Ended::Left);
        }
        if !guards.is_empty() {
            self.unnamed(&mut shared, &guards, &[], &others)?;
        }
        if !back.roots.is_empty() {
            self.done(Ask::Give)?;
            let through: Vec<&str> = back.roots.iter().map(|root| root.path).collect();
            let files = self.saved.declares(&through);
            let mut done = Vec::new();
            for walk in walks(&back.roots, &[]) {
                done.extend(self.cleared(&walk, &files)?);
            }
            if done.len() < back.roots.len() {
                return Ok(Ended::Left);
            }
            shared = self.take()?;
            others = self.others()?;
            if !self
                .unnamed(&mut shared, &back.roots, &[], &others)?
                .is_empty()
            {
                self.done(Ask::Give)?;
                return Ok(Ended::Left);
            }
        }
        if is_away && !aces.is_empty() {
            self.done(Ask::Give)?;
            return Ok(Ended::Left);
        }
        let mut opened = Vec::new();
        for ace in aces {
            let ((_, cut), list) = self.folder(&ace.path)?;
            let found = Found {
                list: &list,
                cut,
                folder: true,
            };
            opened.push((ace, cuts::needs(self.role(ace), found).unwrap()));
        }
        let mut handed: Vec<Below<'_>> = ended_guards(&back.ended);
        let mut giving = Vec::new();
        for (ace, needs) in opened {
            let path = ace.path.as_str();
            let ended = grants::has_ended(&before, path);
            let lacks = grants::unfinished(&before, path)
                || grants::lacks_below(&left, path)
                || grants::cleared_below(&back.roots, path);
            let follows = needs.change || ended || lacks;
            giving.push((ace, needs, handed.len(), follows));
            handed.push(Below {
                root: Root {
                    path,
                    wrote: ace.access.writes_below(),
                },
                whole: needs.others || ace.access.cuts() || ended,
                strict: ace.access.shuts(),
            });
        }
        let marked = giving.iter().filter(|(.., follows)| *follows);
        let marked: Vec<&str> = marked.map(|(ace, ..)| ace.path.as_str()).collect();
        self.save(grants::begun(&self.saved.entries, &marked), away.clone())?;
        let mut locked: Vec<&str> = Vec::new();
        for (ace, needs, ..) in &giving {
            let decides = if ace.access.cuts() {
                cuts::cutting
            } else if needs.change {
                cuts::giving
            } else {
                continue;
            };
            let (role, leaving) = (self.role(ace), others.leaving(&ace.path));
            let gone = Gone {
                reaches: &leaving,
                agents: &others.agents(role.sid),
                private: &[],
            };
            let saved = shared.snapshots.find(&ace.path).cloned();
            let mut tries = Tries::of(saved.as_ref());
            let wrote = self.change(&mut shared, &ace.path, |found, writes| {
                let known = tries.known(found, writes);
                let edit = decides(role, (&ace.path, found), known, &gone).unwrap();
                Edit {
                    noted: tries.note(edit.noted),
                    ..edit
                }
            })?;
            let Ok(wrote) = wrote else {
                self.undo(&mut shared, &ace.path, tries)?;
                if ace.access.cuts() && self.stands(ace)? {
                    locked.push(&ace.path);
                    continue;
                }
                self.settle(&mut shared)?;
                self.done(Ask::Give)?;
                return Ok(Ended::Left);
            };
            shared.written.push(ace.path.clone());
            if ace.access == Access::Hidden {
                self.settle(&mut shared)?;
            }
            if wrote && !needs.change {
                self.settle(&mut shared)?;
                self.done(Ask::Give)?;
                return Ok(Ended::Left);
            }
        }
        self.settle(&mut shared)?;
        self.done(Ask::Give)?;
        let strict: Vec<&str> = giving
            .iter()
            .filter(|(ace, .., follows)| *follows && ace.access.shuts())
            .map(|(ace, ..)| ace.path.as_str())
            .collect();
        for (ace, _, at, follows) in giving.iter().rev() {
            if !follows && !strict.iter().any(|guard| within(&ace.path, guard)) {
                handed.remove(*at);
            }
        }
        let (holds, lacks, misses) = self.hand_on(&handed)?;
        if !holds {
            return Ok(Ended::Left);
        }
        self.done(Ask::Ready)?;
        let of = |path: &&str, all: &[&str]| all.iter().any(|one| same(one, path));
        let planned: Vec<&str> = aces.iter().map(|ace| ace.path.as_str()).collect();
        let (mut lacking, mut behind) = (lacks.clone(), lacks);
        lacking.retain(|path| of(path, &planned));
        behind.retain(|path| of(path, &back.ended));
        lacking.extend(locked);
        let done = grants::union(aces, &grants::undone(&before, &back.away));
        let done = grants::ended(&grants::begun(&done, &lacking), &behind);
        self.save(grants::with_roots(&before, done), away)?;
        Ok(match (lacking.is_empty() && behind.is_empty(), misses) {
            (false, _) => Ended::Lacks,
            (true, true) => Ended::Misses,
            (true, false) => Ended::Runs,
        })
    }

    /// `acl::stands`.
    fn stands(&mut self, ace: &Ace) -> Goes<bool> {
        use crate::dacl::{converge, without};
        let ((_, cut), list) = self.folder(&ace.path)?;
        let sid = self.sid();
        let Some(target) = converge(&list, sid, ace.access, true).unwrap() else {
            return Ok(cut);
        };
        let others = |list: &[u8]| without(list, sid).unwrap().unwrap_or_else(|| list.to_vec());
        let same = crate::places::same_entries(&others(&list), &others(&target));
        Ok(cut && same && !crate::handed::beyond(&list, &target, sid, true).unwrap())
    }

    fn role(&self, ace: &Ace) -> Role<'static> {
        Role {
            sid: self.sid(),
            access: ace.access,
        }
    }

    /// `Record::release`.
    fn release(&mut self) -> Goes<Ended> {
        self.saved = self.record_of(self.me)?.unwrap_or_default();
        self.done(Ask::Starts(false))?;
        let Record {
            entries: recorded,
            clearing: unfinished,
        } = self.saved.clone();
        let mut shared = self.take()?;
        let is_away = self.away()?;
        let mut guards =
            grants::guards(&recorded, &[], |path| shared.snapshots.find(path).is_some());
        guards.retain(|_| !is_away);
        let roots = grants::to_clear(&grants::off(&recorded), &unfinished);
        let clearing = grants::clearing(&roots);
        self.save(grants::ended(&recorded, &guards), clearing)?;
        let others = self.others()?;
        let mut back = self.withdraw_all(&mut shared, &recorded, &[], (&others, is_away))?;
        let (away, unfinished) = if is_away {
            (unfinished, Vec::new())
        } else {
            (Vec::new(), unfinished)
        };
        back.roots = grants::to_clear(&back.roots, &unfinished);
        let mut undone = back.undone();
        let behind = std::mem::take(&mut back.ended);
        let still = grants::unguarded(grants::undone(&recorded, &undone), &[], &behind);
        let clearing = grants::still_clearing(&back.roots, &[], &away);
        self.save(grants::with_roots(&recorded, still), clearing)?;
        self.done(Ask::Give)?;
        let mut left_over = !back.failed.is_empty() || !back.away.is_empty() || !away.is_empty();
        let walked = walks(&back.roots, &back.failed);
        let walked: Vec<Root<'_>> = walked.into_iter().flatten().collect();
        let through = walked.iter().map(|root| root.path);
        let through: Vec<&str> = through.chain(behind.iter().copied()).collect();
        let files = self.saved.declares(&through);
        let mut done: Vec<&str> = Vec::new();
        for walk in walks(&back.roots, &back.failed) {
            let here = self.cleared(&walk, &files)?;
            left_over |= here.len() < walk.len();
            done.extend(here);
        }
        let (followed, behind, misses) = self.hand_on(&ended_guards(&behind))?;
        assert!(
            followed && !misses,
            "nothing is strict or the agent's alone at a release"
        );
        left_over |= !behind.is_empty();
        if !walked.is_empty() {
            let mut shared = self.take()?;
            let others = self.others()?;
            for path in self.unnamed(&mut shared, &walked, &back.failed, &others)? {
                left_over = true;
                done.retain(|root| !within(&path, root));
            }
            self.done(Ask::Give)?;
        }
        undone.retain(|path| !done.iter().any(|root| same(root, path)));
        let still = grants::unguarded(grants::undone(&recorded, &undone), &[], &behind);
        let clearing = grants::still_clearing(&back.roots, &done, &away);
        self.save(grants::with_roots(&recorded, still), clearing)?;
        if left_over {
            return Ok(Ended::Left);
        }
        assert!(
            undone.is_empty() && behind.is_empty(),
            "what is left is told"
        );
        self.done(Ask::Forget)?;
        Ok(Ended::Over)
    }
}

/// `follow`.
fn ended_guards<'a>(ended: &[&'a str]) -> Vec<Below<'a>> {
    let below = ended.iter().map(|path| Below {
        root: Root { path, wrote: false },
        whole: true,
        strict: false,
    });
    below.collect()
}
