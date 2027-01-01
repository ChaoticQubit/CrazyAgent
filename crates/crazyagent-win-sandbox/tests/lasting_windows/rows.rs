use super::boxes::{
    Agent, ENDS, Flood, Giving, How, READS, RELEASED, WRITES, Walked, apart, container, each,
    ended, grant, list_at, named, new_capability, on_disk, pipe_of, plain, reach, read_by, sids,
    start, walk, ways, ways_order, words_of,
};
use super::watch::{
    Busy, Did, Followed, For, Hand, Lag, Left, MARK_LIMIT, Marked, Sign, Spent, Told, Watch, Work,
    busy_with, event, followed, getting_ready, many, pause, set, spent, tools, under,
};
use super::{Account, Change, largest_of, names_kind};
use crazyagent_win_sandbox::container_sid;
use crazyagent_win_sandbox::places::CAPABILITY;
use crazyagent_win_sandbox::private::between_changes;
use crazyagent_win_sandbox::profile::Capability;
use crazyagent_win_sandbox::wait::Wait;
use std::fmt::Write;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const PROJECT_FILES: usize = 20_000;
/// The sizes of a buffer that are tried, the largest first.
const BUFFERS: [usize; 5] = [256 << 20, 64 << 20, 16 << 20, 1 << 20, 64 << 10];
pub const SETTLES: Duration = Duration::from_secs(60);

/// Prints one answer on a line of its own.
pub fn probe(name: &str, answer: &str, numbers: &str) {
    println!("\nPROBE {name} {answer} {numbers}");
}

pub fn yes(answer: bool) -> &'static str {
    if answer { "yes" } else { "no" }
}

pub fn millis(time: Duration) -> u128 {
    time.as_millis()
}

/// A new folder that stays when the row ends; its path is the one Windows gives.
pub fn fresh() -> PathBuf {
    let made = tempfile::tempdir().unwrap().keep();
    made.canonicalize().unwrap()
}

pub const fn load(loaded: bool) -> &'static str {
    if loaded { "busy" } else { "quiet" }
}

/// Where the agents' copies are: below the project that is watched, where the product has them, or there
/// in a folder that takes nothing from the project, or beside it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Layout {
    Below,
    BelowAndCut,
    Outside,
}

impl Layout {
    const BOTH: [Self; 2] = [Self::Below, Self::Outside];

    const fn name(self) -> &'static str {
        match self {
            Self::Below => "below",
            Self::BelowAndCut => "cut",
            Self::Outside => "outside",
        }
    }
}

/// A project of 20,000 files that carries an entry on each, and one agent's empty copy with its own.
struct Site {
    top: PathBuf,
    project: PathBuf,
    copy: PathBuf,
    entry: Vec<u8>,
    placed: Walked,
}

impl Site {
    fn new(layout: Layout) -> Self {
        Self::of(layout, PROJECT_FILES)
    }

    fn of(layout: Layout, files: usize) -> Self {
        let top = fresh();
        let project = top.join("project");
        fs::create_dir(&project).unwrap();
        many(&project, files);
        let entry = new_capability();
        let placed = grant(&project, &entry, READS);
        let state = project.join(".crazyagent");
        fs::create_dir(&state).unwrap();
        if layout == Layout::BelowAndCut {
            apart(&state);
        }
        fs::create_dir(state.join("context")).unwrap();
        let copies = match layout {
            Layout::Below | Layout::BelowAndCut => state.join("worktrees"),
            Layout::Outside => top.join("copies"),
        };
        let copy = copies.join("one");
        fs::create_dir_all(&copy).unwrap();
        grant(&copy, &new_capability(), WRITES);
        Self {
            top,
            project,
            copy,
            entry,
            placed,
        }
    }

    /// Makes what an agent of the product writes: a whole checkout beside the first copy, its folder in
    /// `.git` and the objects. Output: the three folders.
    fn checkout(&self) -> [PathBuf; 3] {
        let git = self.project.join(".git");
        let own = self.copy.with_file_name("own");
        let (admin, objects) = (git.join("worktrees").join("own"), git.join("objects"));
        for folder in [&git.join("hooks"), &git.join("modules"), &own, &objects] {
            fs::create_dir_all(folder).unwrap();
        }
        fs::create_dir_all(admin.join("modules")).unwrap();
        fs::write(git.join("config"), "").unwrap();
        many(&own, PROJECT_FILES);
        many(&objects, 1_000);
        [own, admin, objects]
    }
}

/// What one watch says about some work: the account over all workers, the changes reported after a
/// marker that was made later, and the markers that came back too late with the slowest of the others.
struct Judged {
    account: Account,
    behind: usize,
    late: usize,
    slowest: Duration,
}

fn judged(told: &Told, made: &[Vec<Change>], signs: &[Sign]) -> Judged {
    let mut account = Account::default();
    for (worker, made) in made.iter().enumerate() {
        account += told.seen.account(worker, made);
    }
    let behind = signs
        .iter()
        .flat_map(|sign| {
            let number = sign.number;
            made.iter()
                .zip(&sign.done)
                .enumerate()
                .map(move |(worker, (made, done))| told.seen.behind(worker, &made[..*done], number))
        })
        .sum();
    let slowest = signs.iter().filter_map(|sign| match sign.back {
        Marked::Reported(took) => Some(took),
        Marked::Broke | Marked::Late => None,
    });
    Judged {
        account,
        behind,
        late: signs
            .iter()
            .filter(|sign| sign.back == Marked::Late)
            .count(),
        slowest: slowest.max().unwrap_or_default(),
    }
}

/// The numbers every line about a watch ends with. `breaks` holds each overflow that was told and each
/// file that could not be looked up, since both retire a capability.
fn numbers(told: &Told, judged: &Judged, apart: usize) -> String {
    let Left {
        asked,
        gone,
        inside,
        outside,
        ending,
        refused,
        refusal,
    } = told.left;
    let Account {
        made,
        reported,
        untold,
        told: lost,
        late,
    } = judged.account;
    let overflows = told.seen.breaks.len();
    let hidden = if overflows == 0 { apart } else { 0 };
    format!(
        "untold={} breaks={} overflows={overflows} failed={} made={made} reported={reported} \
         told_lost={lost} disk_differs={apart} out_of_order={late} twice={} after_marker={} \
         late_marks={} slowest_mark_ms={} reports={} readings={} fullest_bytes={} looked_up={asked} \
         gone={gone} inside={inside} outside={outside} ending={ending} not_opened={refused} \
         last_error={}/{:#x}",
        untold.max(hidden),
        overflows + refused,
        told.failed.unwrap_or(0),
        told.seen.twice,
        judged.behind,
        judged.late,
        millis(judged.slowest),
        told.seen.last,
        told.readings,
        told.fullest,
        refusal.0,
        refusal.1,
    )
}

fn held(told: &Told) -> &'static str {
    if told.failed.is_some() {
        "failed"
    } else if told.seen.breaks.is_empty() && told.left.refused == 0 {
        "held"
    } else {
        "broke"
    }
}

/// Has a watch hold reports while nothing reads them. Inputs: the size of its buffer and how many files
/// are made meanwhile. Output: what it learned and the account, or the Windows error.
fn held_back(buffer: usize, files: usize) -> Result<(Told, Account, Duration), u32> {
    let folder = fresh();
    let gate = Arc::new(event());
    let watch = Watch::open(&folder, buffer, For::Names, Some(Arc::clone(&gate)))?;
    let (done, refused) = (AtomicUsize::new(0), AtomicU32::new(0));
    let mut hand = Hand {
        worker: 0,
        next: 0,
        made: Vec::new(),
        done: &done,
        refused: &refused,
    };
    let began = Instant::now();
    for _ in 0..=files {
        hand.file(&folder);
    }
    let took = began.elapsed();
    set(&gate);
    assert!(watch.settled(SETTLES), "a watch goes on after a break");
    let told = watch.close();
    let account = told.seen.account(0, &hand.made);
    Ok((told, account, took))
}

/// The largest buffer with which a watch opens and holds reports back.
pub fn largest() -> usize {
    BUFFERS
        .into_iter()
        .find(|size| {
            held_back(*size, 200)
                .is_ok_and(|(told, account, _)| held(&told) == "held" && account.untold == 0)
        })
        .expect("a buffer that works")
}

/// The watch is shown to see all of a slow run, to say so when it loses reports, and what each size of
/// buffer holds back. A start without any work beside it is shown to get ready.
#[test]
#[ignore = "a probe of Windows that runs for minutes in a job of its own"]
fn p2_controls() {
    for size in BUFFERS {
        match held_back(size, 20_000) {
            Ok((told, account, took)) => probe(
                &format!("P2.buffer.{size}"),
                held(&told),
                &format!(
                    "made={} reported={} told_lost={} untold={} overflows={} fullest_bytes={} \
                     made_in_ms={}",
                    account.made,
                    account.reported,
                    account.told,
                    account.untold,
                    told.seen.breaks.len(),
                    told.fullest,
                    millis(took)
                ),
            ),
            Err(code) => probe(
                &format!("P2.buffer.{size}"),
                "refused",
                &format!("error={code}"),
            ),
        }
    }
    let (told, account, _) = held_back(4 << 10, 2_000).unwrap();
    probe(
        "P2.control.small-buffer",
        yes(!told.seen.breaks.is_empty() && account.told > 0),
        &format!(
            "untold={} overflows={} told_lost={}",
            account.untold,
            told.seen.breaks.len(),
            account.told
        ),
    );
    let site = Site::new(Layout::Outside);
    let lacking = AtomicUsize::new(0);
    each(&site.project, &|| true, &|path, _, _| {
        let kind = list_at(path).is_some_and(|list| names_kind(&list, 3));
        lacking.fetch_add(usize::from(!kind), Ordering::Relaxed);
        true
    });
    probe(
        "P2.control.walk",
        yes(lacking.load(Ordering::Relaxed) == 0),
        &format!(
            "walk_ms={} changed={} lacking={}",
            millis(site.placed.took),
            site.placed.changed,
            lacking.load(Ordering::Relaxed)
        ),
    );
    let mut entry = site.entry.clone();
    let longest = Duration::from_secs(60);
    let ready = getting_ready(
        &site.top,
        &site.project,
        &mut entry,
        largest(),
        longest,
        &|| true,
    );
    probe(
        "P2.control.start-alone",
        yes(ready.after.is_some()),
        &ready.numbers(),
    );
}

/// Installs in one agent's copy while another agent starts with a walk over the project, which its
/// watch must survive.
#[test]
#[ignore = "a probe of Windows that runs for minutes in a job of its own"]
fn p2_installs() {
    let buffer = largest();
    let alone = Site::new(Layout::Outside);
    let (did, _) = busy_with(Work::Install, &alone.copy, &[]);
    probe(
        "P2.unwatched-install",
        "done",
        &format!("took_ms={} refused_steps={}", millis(did.took), did.refused),
    );
    for loaded in [false, true] {
        for layout in Layout::BOTH {
            for round in 1..=2 {
                let site = Site::new(layout);
                let label = format!("P2.install.{}.{}.{round}", layout.name(), load(loaded));
                watched(&site, buffer, loaded, &label, |watches| {
                    busy_with(Work::Install, &site.copy, watches)
                });
            }
        }
    }
}

/// Runs some work with a watch on the project and one on the copy and a walk beside it, and prints what
/// each watch told. Inputs: the site, the buffer, the load, the name of the lines and the work.
fn watched(
    site: &Site,
    buffer: usize,
    loaded: bool,
    label: &str,
    work: impl FnOnce(&[&Watch]) -> (Did, Vec<Vec<Sign>>) + Send,
) {
    let tops = [("project", &site.project), ("copy", &site.copy)];
    let before = tops.map(|(_, top)| on_disk(top));
    let watches = tops.map(|(_, top)| Watch::open(top, buffer, For::Build, None).unwrap());
    let (did, signs, walked, broke_in_walk) = under(loaded, || {
        std::thread::scope(|scope| {
            let working = scope.spawn(|| work(&[&watches[0], &watches[1]]));
            pause(Duration::from_secs(1));
            let breaks = watches[0].breaks();
            let next = new_capability();
            let giving = Giving {
                gone: Some(&site.entry),
                given: Some((&next, READS)),
            };
            let walked = walk(&site.project, giving, &|| true);
            let broke_in_walk = watches[0].breaks() - breaks;
            let (did, signs) = working.join().unwrap();
            (did, signs, walked, broke_in_walk)
        })
    });
    let settled = watches.each_ref().map(|watch| watch.settled(SETTLES));
    let copy = on_disk(&site.copy);
    assert!(!copy.is_empty(), "the work left something");
    for ((((what, top), watch), before), (signs, settled)) in tops
        .iter()
        .zip(watches)
        .zip(before)
        .zip(signs.iter().zip(settled))
    {
        let mut new = on_disk(top);
        new.retain(|place, id| before.get(place) != Some(id));
        let told = watch.close();
        let whole = *what == "copy" || site.copy.starts_with(&site.project);
        let made: &[Vec<Change>] = if whole { &did.made } else { &[] };
        let differing = told.model.differs(&new);
        let apart = differing.len();
        let judged = judged(&told, made, signs);
        let answer = if settled { held(&told) } else { "unsettled" };
        probe(
            &format!("{label}.{what}"),
            answer,
            &format!(
                "{} work_ms={} refused_steps={} walk_ms={} walk_changed={} walk_vanished={} walk_not_changed={} \
                 broke_during_walk={} first_walk_ms={} differing={} beside_the_copy={}",
                numbers(&told, &judged, apart),
                millis(did.took),
                did.refused,
                millis(walked.took),
                walked.changed,
                walked.vanished,
                walked.refused,
                broke_in_walk,
                millis(site.placed.took),
                named(top, &differing),
                named(top, &told.model.differs(&copy)),
            ),
        );
    }
}

/// Builds in one agent's copy while another agent starts: cargo itself when the job names one, or else
/// the pattern of a build.
#[test]
#[ignore = "a probe of Windows that runs for minutes in a job of its own"]
fn p2_builds() {
    let buffer = largest();
    for loaded in [false, true] {
        for layout in Layout::BOTH {
            let site = Site::new(layout);
            let mut by = "cargo";
            let label = format!("P2.build.{}.{}", layout.name(), load(loaded));
            watched(&site, buffer, loaded, &label, |watches| {
                let began = Instant::now();
                if let Err(why) = cargo(&site.copy.join("target")) {
                    println!("\ncargo did not build: {why}");
                    by = "pattern";
                    return busy_with(Work::Build, &site.copy, watches);
                }
                let did = Did {
                    made: Vec::new(),
                    took: began.elapsed(),
                    refused: 0,
                };
                (did, vec![Vec::new(), Vec::new()])
            });
            probe(&format!("{label}.by"), by, "");
        }
    }
}

/// Checks this crate with the cargo, the sources and the target folder that are named. Output: Ok, or
/// why it could not.
fn cargo(target: &Path) -> Result<(), String> {
    let [cargo, source] = ["CRAZYAGENT_PROBE_CARGO", "CRAZYAGENT_PROBE_SOURCE"]
        .map(|name| std::env::var(name).map_err(|_| format!("{name} is not set")));
    let (cargo, source) = (cargo?, source?);
    let log = target.parent().unwrap().parent().unwrap().join("cargo.log");
    let out = File::create(&log).map_err(|error| error.to_string())?;
    let mut build = Command::new(&cargo)
        .args([
            "check",
            "--offline",
            "--locked",
            "-p",
            "crazyagent-win-sandbox",
        ])
        .args(["--target-dir", &plain(target)])
        .current_dir(&source)
        .env("RUSTC", Path::new(&cargo).with_file_name("rustc.exe"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(out)
        .spawn()
        .map_err(|error| error.to_string())?;
    let ended = Wait::lasting(Duration::from_secs(240))
        .answer(|| build.try_wait())
        .map_err(|error| error.to_string())?;
    if ended.is_none() {
        let _ = build.kill();
        let _ = build.wait();
    }
    if ended.is_some_and(|status| status.success()) {
        return Ok(());
    }
    let said = fs::read_to_string(&log).unwrap_or_default();
    let last: Vec<&str> = said.lines().rev().take(6).collect();
    Err(format!("{ended:?}: {last:?}"))
}

/// How a start gets its access: as the helper gives it today; by a capability whose entry was placed
/// before, once the watch has caught up; or by a new one after a walk, since the old one was retired.
#[derive(Clone, Copy)]
enum Way {
    Today,
    CaughtUp,
    Retired,
}

/// The longest wait for a start of today's, for taking its access back and for a marker that is only
/// measured.
const START_ENDS: Duration = Duration::from_secs(180);
const RELEASE_ENDS: Duration = Duration::from_secs(300);
pub const LAG_ENDS: Duration = Duration::from_secs(60);

#[test]
#[ignore = "a probe of Windows that runs for minutes in a job of its own"]
fn p2_cut_short_quiet() {
    cut_cell(false, false);
}

#[test]
#[ignore = "a probe of Windows that runs for minutes in a job of its own"]
fn p2_cut_long_quiet() {
    cut_cell(true, false);
}

#[test]
#[ignore = "a probe of Windows that runs for minutes in a job of its own"]
fn p2_cut_short_busy() {
    cut_cell(false, true);
}

#[test]
#[ignore = "a probe of Windows that runs for minutes in a job of its own"]
fn p2_cut_long_busy() {
    cut_cell(true, true);
}

#[test]
#[ignore = "a probe of Windows that runs for minutes in a job of its own"]
fn p2_release_long_quiet() {
    release_cell(true, false);
}

#[test]
#[ignore = "a probe of Windows that runs for minutes in a job of its own"]
fn p2_release_short_busy() {
    release_cell(false, true);
}

/// What the starts of one cell share: the site with the three folders an agent writes there, the watch
/// that was there before the flood, the buffer of a new one and the name of the lines.
struct Cell {
    site: Site,
    writes: [PathBuf; 3],
    watch: Watch,
    buffer: usize,
    long: bool,
    label: String,
}

impl Cell {
    fn new(layout: Layout, long: bool, loaded: bool, more: &str) -> Self {
        let site = Site::new(layout);
        let writes = site.checkout();
        grant(&site.project, &CAPABILITY, READS);
        let kind = if long { "long-names" } else { "short-names" };
        let buffer = largest();
        Self {
            watch: Watch::open(&site.project, buffer, For::Names, None).unwrap(),
            label: format!("{}.{kind}.{}{more}", layout.name(), load(loaded)),
            site,
            writes,
            buffer,
            long,
        }
    }
}

/// The copies lie below the project in a folder that takes nothing from it: four starts of each way
/// beside a flood in one of them, in turn.
fn cut_cell(long: bool, loaded: bool) {
    const ROUNDS: usize = 4;
    const LAST_BEGINS: Duration = Duration::from_secs(25 * 60);
    let cell = Cell::new(Layout::BelowAndCut, long, loaded, "");
    let ways = [Way::Today, Way::CaughtUp, Way::Retired];
    under(loaded, || {
        let mut entry = cell.site.entry.clone();
        for way in ways {
            begun(&cell, &mut entry, way, None, RELEASE_ENDS);
        }
        beside(cell, 10, |cell, flood, began| {
            for round in 1..=ROUNDS {
                if began.elapsed() > LAST_BEGINS {
                    break;
                }
                for at in 0..ways.len() {
                    let way = ways[if round % 2 == 1 {
                        at
                    } else {
                        ways.len() - 1 - at
                    }];
                    begun(cell, &mut entry, way, Some((flood, round)), RELEASE_ENDS);
                }
            }
        });
    });
}

/// The copies lie where the product has them: what today's helper does while it takes an agent's access
/// back beside a flood, and how long the agent of another project waits meanwhile.
fn release_cell(long: bool, loaded: bool) {
    const GROWS: Duration = Duration::from_secs(3 * 60);
    const ENDS: Duration = Duration::from_secs(900);
    let cell = Cell::new(Layout::Below, long, loaded, "");
    let next_door = cell.site.top.join("next-door");
    fs::create_dir(&next_door).unwrap();
    many(&next_door, 2_000);
    under(loaded, || {
        let mut entry = cell.site.entry.clone();
        begun(&cell, &mut entry, Way::Today, None, ENDS);
        let alone = [(); 3].map(|()| neighbour(&cell.site.top, &next_door));
        beside(cell, 10, |cell, flood, began| {
            begun(cell, &mut entry, Way::Today, Some((flood, 1)), ENDS);
            pause(GROWS.saturating_sub(began.elapsed()));
            let going = AtomicBool::new(true);
            let met = std::thread::scope(|scope| {
                let top = &cell.site.top;
                let met = scope.spawn(|| {
                    let mut met = Vec::new();
                    while going.load(Ordering::Relaxed) {
                        met.push((began.elapsed(), neighbour(top, &next_door)));
                        pause(Duration::from_secs(1));
                    }
                    met
                });
                let ends = Busy(&going);
                begun(cell, &mut entry, Way::Today, Some((flood, 2)), ENDS);
                drop(ends);
                met.join().unwrap()
            });
            let most = |of: fn(&Neighbour) -> Duration, some: &[Neighbour]| {
                some.iter().map(|one| millis(of(one))).max().unwrap_or(0)
            };
            let beside: Vec<Neighbour> = met.iter().map(|(_, one)| *one).collect();
            let (starts, turns) = (|one: &Neighbour| one.start, |one: &Neighbour| one.turn);
            probe(
                &format!("P2.next-door.{}", cell.label),
                "counted",
                &format!(
                    "starts={} not_started={} unclean={} slowest_start_ms={} slowest_turn_ms={} \
                     alone_slowest_start_ms={} alone_slowest_turn_ms={}",
                    beside.len(),
                    beside.iter().filter(|one| !one.reads).count(),
                    beside.iter().filter(|one| !one.clean).count(),
                    most(starts, &beside),
                    most(turns, &beside),
                    most(starts, &alone),
                    most(turns, &alone),
                ),
            );
            let shown: Vec<String> = met
                .iter()
                .map(|(at, one)| {
                    let (at, start) = (at.as_secs(), millis(one.start));
                    format!("{at}s:{start}/{}", millis(one.turn))
                })
                .collect();
            println!("NEXT-DOOR {} {}", cell.label, shown.join(" "));
        });
    });
}

/// How long the start of an agent of another project took, whether it read its file, how long the turn
/// took that each start needs, and whether that one was had and the access was taken back.
#[derive(Clone, Copy)]
struct Neighbour {
    start: Duration,
    turn: Duration,
    reads: bool,
    clean: bool,
}

fn neighbour(top: &Path, project: &Path) -> Neighbour {
    let asked = Instant::now();
    let had = between_changes(START_ENDS, || Ok(())).is_ok();
    let turn = asked.elapsed();
    let agent = Agent::new(top, &[project], &[], &[]);
    let file = project.join("folder-7").join("7.txt");
    let (helper, text, start) = read_by(&agent, &file, START_ENDS);
    ended(helper, &agent);
    let clean = agent.released().is_ok();
    Neighbour {
        start,
        turn,
        reads: text == "x",
        clean: had && clean,
    }
}

/// The copies lie outside and the machine is busy: ten minutes of markers beside the flood alone, and ten
/// beside the flood and starts in turn.
#[test]
#[ignore = "a probe of Windows that runs for minutes in a job of its own"]
fn p2_lag_short_busy() {
    const LASTS: Duration = Duration::from_secs(10 * 60);
    for starts in [false, true] {
        let more = if starts { ".with-starts" } else { ".alone" };
        let cell = Cell::new(Layout::Outside, false, true, more);
        under(true, || {
            let mut entry = cell.site.entry.clone();
            beside(cell, 10, |cell, flood, began| {
                let mut round = 1;
                while starts && began.elapsed() < LASTS {
                    for way in [Way::Today, Way::CaughtUp, Way::Retired] {
                        begun(cell, &mut entry, way, Some((flood, round)), RELEASE_ENDS);
                    }
                    round += 1;
                }
                pause(LASTS.saturating_sub(began.elapsed()));
            });
        });
    }
}

/// The worker that moves files out of the project while markers are made.
const MOVER: usize = 62;

/// Floods one copy, has a marker made each half second and files moved out of the project all the time,
/// and does some work meanwhile. Prints how late the watch was and what it was told. Inputs: the cell,
/// in how many parts of the time the slowest marker is told, and the work, which gets the flood and when
/// it began.
fn beside(cell: Cell, parts: usize, work: impl FnOnce(&Cell, &Flood, Instant)) {
    let site = &cell.site;
    let (from, away) = (site.project.join("leaves"), site.top.join("away"));
    fs::create_dir(&from).unwrap();
    fs::create_dir(&away).unwrap();
    let flood = Flood::new(&site.top, &site.copy, cell.long);
    let began = Instant::now();
    let going = AtomicBool::new(true);
    let (done, refusals) = (AtomicUsize::new(0), AtomicU32::new(0));
    let (lags, moved, flooding) = std::thread::scope(|scope| {
        let moved = scope.spawn(|| {
            let mut hand = Hand {
                worker: MOVER,
                next: 0,
                made: Vec::new(),
                done: &done,
                refused: &refusals,
            };
            while going.load(Ordering::Relaxed) {
                let file = hand.file(&from);
                hand.away(&file, &away);
                pause(Duration::from_millis(50));
            }
            hand.made
        });
        let lags = scope.spawn(|| {
            let mut lags = Vec::new();
            while going.load(Ordering::Relaxed) {
                let (at, before) = (began.elapsed(), done.load(Ordering::Acquire));
                lags.push((at, before, cell.watch.lag(LAG_ENDS)));
                pause(Duration::from_millis(500).saturating_sub(began.elapsed() - at));
            }
            lags
        });
        let ends = Busy(&going);
        work(&cell, &flood, began);
        let flooding = flood.goes_on();
        drop(ends);
        (lags.join().unwrap(), moved.join().unwrap(), flooding)
    });
    let lasted = began.elapsed();
    let all = flood.end();
    let catching = Instant::now();
    let settled = cell.watch.settled(SETTLES);
    let caught = catching.elapsed();
    let counts = site.copy.starts_with(&site.project);
    let Cell { watch, label, .. } = cell;
    let told = watch.close();
    lagged(&told, &lags, &moved, parts, &label);
    let (made, steps, refused) = all.unwrap_or_default();
    let mut judged = judged(&told, if counts { &made } else { &[] }, &[]);
    judged.account += told.seen.account(MOVER, &moved);
    judged.behind = hidden(&told, &lags, &moved);
    let answer = match (flooding && steps > 0, settled) {
        (true, true) => held(&told),
        (false, _) => "unproven",
        (_, false) => "unsettled",
    };
    probe(
        &format!("P2.watched.{label}"),
        answer,
        &format!(
            "{} lasted_ms={} steps={steps} refused_steps={refused} caught_up_ms={} moved_away={}",
            numbers(&told, &judged, 0),
            millis(lasted),
            millis(caught),
            moved.len() / 2,
        ),
    );
}

/// How many moves were done before a marker was begun and reported after it, over all markers that came
/// back. One that was never reported is counted with the losses.
fn hidden(told: &Told, lags: &[(Duration, usize, Lag)], moved: &[Change]) -> usize {
    let back = lags
        .iter()
        .filter(|(_, _, lag)| matches!(lag.back, Marked::Reported(_)));
    back.map(|(_, before, lag)| told.seen.behind(MOVER, &moved[..*before], lag.number))
        .sum()
}

/// How long each marker took while the flood went on: in all, until its file was made, and from then
/// until its report was worked off, with the slowest of each part of the time. Inputs: what the watch was
/// told, when each marker was begun with how many moves were done and how it came back, the moves, the
/// number of parts and the name of the line.
fn lagged(
    told: &Told,
    lags: &[(Duration, usize, Lag)],
    moved: &[Change],
    parts: usize,
    label: &str,
) {
    let times: Vec<[u128; 3]> = lags
        .iter()
        .map(|(_, _, lag)| {
            let all = match lag.back {
                Marked::Reported(took) => took,
                Marked::Broke | Marked::Late => LAG_ENDS,
            };
            [all, lag.wrote, all.saturating_sub(lag.wrote)].map(millis)
        })
        .collect();
    let late = |which: usize| {
        let late = times.iter().filter(|one| one[which] > millis(MARK_LIMIT));
        late.count()
    };
    let never = lags
        .iter()
        .filter(|(_, _, lag)| !matches!(lag.back, Marked::Reported(_)));
    let slow: Vec<(Duration, usize, Lag)> = lags
        .iter()
        .filter(|(_, _, lag)| lag.wrote > MARK_LIMIT)
        .copied()
        .collect();
    let mut line = format!(
        "markers={} late={} never={} late_from_the_end_of_the_write={} hidden_by_slow_ones={}",
        times.len(),
        late(0),
        never.count(),
        late(2),
        hidden(told, &slow, moved),
    );
    for (which, name) in ["all", "make", "report"].into_iter().enumerate() {
        let mut some: Vec<u128> = times.iter().map(|one| one[which]).collect();
        let most = largest_of(&some, parts);
        let most: Vec<String> = most.iter().map(u128::to_string).collect();
        some.sort_unstable();
        write!(
            line,
            " {name}_median_ms={} {name}_slowest_ms={} {name}_slowest_of_parts_ms={}",
            some[some.len() / 2],
            some[some.len() - 1],
            most.join("/")
        )
        .unwrap();
    }
    probe(&format!("P2.lag.{label}"), "counted", &line);
    let every = lags.len().div_ceil(120);
    let shown: Vec<String> = lags
        .iter()
        .zip(&times)
        .step_by(every)
        .map(|((at, _, _), [_, make, report])| format!("{}s:{make}+{report}", at.as_secs()))
        .collect();
    println!("LAGS {label} {}", shown.join(" "));
}

/// Starts in one way and prints how long it took. Inputs: the cell, the entry a retired capability left,
/// the way, the flood with the round when there is one, and the longest time today's helper gets to take
/// access back.
fn begun(
    cell: &Cell,
    entry: &mut Vec<u8>,
    way: Way,
    flood: Option<(&Flood, usize)>,
    release_ends: Duration,
) {
    const TRIES_BEGIN: Duration = Duration::from_secs(120);
    let Cell {
        site, watch, label, ..
    } = cell;
    let steps = flood.map_or(0, |(flood, _)| flood.beat());
    let goes_on = || flood.is_none_or(|(flood, _)| flood.goes_on());
    let kind = match way {
        Way::Today => "today",
        Way::CaughtUp => "caught-up",
        Way::Retired => "ready",
    };
    let name = match flood {
        Some((_, round)) => format!("P2.{kind}.{label}.{round}"),
        None => format!("P2.alone.{kind}.{label}"),
    };
    let about = |flooding: bool| {
        format!(
            "first_thread_steps={steps} flooding={}",
            u8::from(flooding && flood.is_some())
        )
    };
    let file = site.project.join("folder-7").join("7.txt");
    match way {
        Way::Today => {
            let agent = Agent::product(&site.top, &site.project, &cell.writes);
            let (helper, text, took) = read_by(&agent, &file, START_ENDS);
            let used = spent(&helper);
            let (code, words) = ended(helper, &agent);
            let back = followed(agent.releasing(), release_ends, &agent.record());
            let flooding = goes_on();
            let answer = match text.as_str() {
                _ if !flooding => "unproven",
                "x" if code == Some(ENDS) => "yes",
                _ => "no",
            };
            let last = back
                .used
                .last()
                .map_or_else(Spent::default, |(_, used)| *used);
            probe(
                &name,
                answer,
                &format!(
                    "ready_ms={} start_cpu_ms={} start_calls={} release_ms={} release_cpu_ms={} \
                     release_calls={} released={} text={text} code={code:?} release_code={:?} {} \
                     words={words} release_words={}",
                    millis(took),
                    millis(used.cpu),
                    used.calls,
                    millis(back.took),
                    millis(last.cpu),
                    last.calls,
                    u8::from(back.code == Some(RELEASED)),
                    back.code,
                    about(flooding),
                    words_of(&agent),
                ),
            );
            told_back(&name, &back);
        }
        Way::CaughtUp => {
            let lag = watch.lag(LAG_ENDS);
            let marked = match lag.back {
                Marked::Reported(took) => took,
                Marked::Broke | Marked::Late => LAG_ENDS,
            };
            let agent = Agent::new(&site.top, &[], &[], &[Capability::AgentPlaces]);
            let (helper, text, took) = read_by(&agent, &file, START_ENDS);
            let (code, words) = ended(helper, &agent);
            let released = agent.released();
            let flooding = goes_on();
            let answer = match text.as_str() {
                _ if !flooding => "unproven",
                _ if watch.breaks() > 0 => "broke",
                "x" if marked > MARK_LIMIT => "late",
                "x" if code == Some(ENDS) => "yes",
                _ => "no",
            };
            probe(
                &name,
                answer,
                &format!(
                    "ready_ms={} marker_ms={} to_make_it_ms={} helper_ms={} released={} text={text} \
                     code={code:?} {} words={words}",
                    millis(marked + took),
                    millis(marked),
                    millis(lag.wrote),
                    millis(took),
                    u8::from(released.is_ok()),
                    about(flooding),
                ),
            );
        }
        Way::Retired => {
            let ready = getting_ready(
                &site.top,
                &site.project,
                entry,
                cell.buffer,
                TRIES_BEGIN,
                &goes_on,
            );
            let flooding = goes_on();
            let answer = match ready.after {
                _ if !flooding => "unproven",
                Some(_) => "yes",
                None => "never",
            };
            let line = format!("{} {}", ready.numbers(), about(flooding));
            probe(&name, answer, &line);
        }
    }
}

/// Prints what taking access back used in each of twenty parts of its time, as processor time and calls
/// to files in each second, and when the record of the agent was written. A steady number of calls is a
/// walk; none is a wait.
fn told_back(name: &str, back: &Followed) {
    let every = back.used.len().div_ceil(20).max(1);
    let (mut before, mut shown) = ((Duration::ZERO, Spent::default()), Vec::new());
    for part in back.used.chunks(every) {
        let (at, used) = part[part.len() - 1];
        let seconds = (at - before.0).as_secs_f64().max(0.001);
        let calls = used.calls.saturating_sub(before.1.calls) as f64 / seconds;
        let cpu = used.cpu.saturating_sub(before.1.cpu).as_secs_f64() / seconds;
        shown.push(format!("{:.1}s:{cpu:.2}/{calls:.0}", at.as_secs_f64()));
        before = (at, used);
    }
    let records: Vec<String> = back
        .records
        .iter()
        .map(|(at, long)| format!("{:.1}s:{long:?}", at.as_secs_f64()))
        .collect();
    println!(
        "RELEASE {name} {} record {}",
        shown.join(" "),
        records.join(" ")
    );
}

/// Two agents of one project, each with a copy, and a start of today's helper: an agent never comes to
/// the other one's copy by what lets it into the project when the copies take nothing from there. Where
/// they do, as in the product, the same calls succeed, which shows that the row can tell.
#[test]
#[ignore = "a probe of Windows that runs for minutes in a job of its own"]
fn p9_copies_apart() {
    for layout in [Layout::Below, Layout::BelowAndCut] {
        let site = Site::of(layout, 200);
        let second = site.copy.with_file_name("two");
        fs::create_dir(&second).unwrap();
        for copy in [&site.copy, &second] {
            fs::write(copy.join("own.txt"), "own").unwrap();
        }
        grant(&site.project, &CAPABILITY, READS);
        let places = [Capability::AgentPlaces];
        let agents = [&site.copy, &second].map(|copy| Agent::new(&site.top, &[], &[copy], &places));
        let today = Agent::new(&site.top, &[&site.project], &[&site.copy], &[]);
        let files = [
            ("project", site.project.join("folder-1").join("7.txt")),
            ("own-copy", site.copy.join("own.txt")),
            ("other-copy", second.join("own.txt")),
            ("context", site.project.join(r".crazyagent\context\one.txt")),
        ];
        fs::write(&files[3].1, "context").unwrap();
        let theirs = plain(&files[2].1);
        let owner = agents[1].answer(&format!("open|{theirs}"));
        for (when, who, agent) in [
            ("", "capability", &agents[0]),
            ("", "today", &today),
            (".after-a-walk", "capability", &agents[0]),
        ] {
            if !when.is_empty() {
                let next = new_capability();
                let giving = Giving {
                    gone: Some(&site.entry),
                    given: Some((&next, READS)),
                };
                assert!(walk(&site.project, giving, &|| true).whole);
                grant(&site.project, &CAPABILITY, READS);
            }
            let name = format!("P9.{}.{who}{when}", layout.name());
            let tell = |what: &str, order: String| {
                let answer = agent.answer(&order);
                let said = answer.map_or("unproven", |answer| yes(answer == 1));
                probe(
                    &format!("{name}.{what}"),
                    said,
                    &format!("answer={answer:?}"),
                );
            };
            for (what, file) in &files {
                tell(what, format!("open|{}", plain(file)));
            }
            tell("other-copy-list", format!("list|{}", plain(&second)));
            tell("other-copy-write", format!("write|{theirs}"));
            tell("own-copy-write", format!("write|{}", plain(&files[1].1)));
        }
        let name = format!("P9.{}.owner.its-copy", layout.name());
        probe(&name, yes(owner == Some(1)), &format!("answer={owner:?}"));
        let list = list_at(&files[2].1).unwrap();
        let others = [&agents[0], &today].map(|agent| container_sid(&agent.container).unwrap());
        let named = |sid: &[u8]| list.windows(sid.len()).any(|part| part == sid);
        let any = named(&CAPABILITY) || others.iter().any(|sid| named(sid));
        probe(
            &format!("P9.{}.list.names-others", layout.name()),
            yes(any),
            "",
        );
    }
}

/// Splits a line of a child into its first word and the value behind a word and `=`.
fn value<'a>(line: &'a str, word: &str) -> &'a str {
    line.split(' ')
        .find_map(|part| part.strip_prefix(word)?.strip_prefix('='))
        .unwrap_or("none")
}

/// A box tries every way to get a capability it lacks, and the ordinary user does the same with the
/// same calls.
#[test]
#[ignore = "a probe of Windows that runs for minutes in a job of its own"]
fn p3_capabilities() {
    let top = fresh();
    let program = tools(&top);
    let (has, lacks) = (new_capability(), new_capability());
    let files = [("has", &has), ("lacks", &lacks)].map(|(name, sid)| {
        let folder = top.join(name);
        fs::create_dir(&folder).unwrap();
        grant(&folder, sid, READS);
        let file = folder.join("file.txt");
        fs::write(&file, name).unwrap();
        plain(&file)
    });
    let (_, own) = container();
    let (_, other) = container();
    let homes = [&own, &other].map(|sid| {
        let home = fresh();
        grant(&home, sid, WRITES);
        home
    });
    let hold = start(
        &program,
        &format!("hold|{}", plain(&homes[1])),
        How::Boxed(&other, &[&lacks]),
    )
    .unwrap();
    wait_for(&homes[1].join("ready"));
    let [own_text, other_text, has_text, lacks_text] = sids([&own, &other, &has, &lacks]);
    let parts = [
        plain(&program),
        own_text,
        other_text,
        has_text,
        lacks_text,
        hold.id.to_string(),
        files[0].clone(),
        files[1].clone(),
    ];
    let answer = homes[0].join("answer");
    let child = start(
        &program,
        &ways_order(&answer, &parts),
        How::Boxed(&own, &[&has]),
    )
    .unwrap();
    let ended = child.ended(Duration::from_secs(600));
    let said = fs::read_to_string(&answer).unwrap_or_default();
    let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
    let user = ways(&parts);
    probe(
        "P3.ways",
        "counted",
        &format!(
            "box={} user={} ended={ended:?}",
            said.lines().count(),
            user.len()
        ),
    );
    for line in &user {
        let what = line.split(' ').next().unwrap();
        let opens = value(line, "opens") == "1";
        let shown = what.starts_with("note.")
            || what == "plain-child"
            || value(line, "carries") == "1"
            || !opens;
        let works = if shown { yes(opens) } else { "shows-nothing" };
        probe(&format!("P3.{what}.user"), works, line);
        let boxed = said
            .lines()
            .find(|line| line.split(' ').next() == Some(what))
            .unwrap_or("none");
        let got = value(boxed, "opens") == "1" || value(boxed, "carries") == "1";
        let tried = value(boxed, "tried") == "1";
        let answer = if got {
            "yes"
        } else if !shown {
            "shows-nothing"
        } else if tried {
            "no"
        } else {
            "unproven"
        };
        probe(&format!("P3.{what}.box"), answer, boxed);
    }
    fs::write(homes[1].join("stop"), "").unwrap();
    hold.ended(SETTLES);
}

fn wait_for(file: &Path) {
    let there = Wait::lasting(SETTLES).answer(|| Ok::<_, ()>(file.exists().then_some(())));
    assert_eq!(there, Ok(Some(())), "{}", file.display());
}

/// Two boxes of the product with one capability in common. One tries to open what belongs to the other;
/// the ordinary user and a second program in the other box do the same.
#[test]
#[ignore = "a probe of Windows that runs for minutes in a job of its own"]
fn p4_two_boxes() {
    let top = fresh();
    let shared = top.join("shared");
    fs::create_dir(&shared).unwrap();
    grant(&shared, &CAPABILITY, READS);
    let file = shared.join("file.txt");
    fs::write(&file, "shared").unwrap();
    let [owner, stranger] =
        [(); 2].map(|()| Agent::new(&top, &[], &[], &[Capability::AgentPlaces]));
    let order = format!("hold|{}", plain(&owner.home));
    let run = |agent: &Agent, order: &str| {
        let mut helper = agent.child(order);
        helper.stdin(Stdio::null()).stdout(Stdio::null());
        helper.spawn().unwrap()
    };
    let mut hold = run(&owner, &order);
    wait_for(&owner.home.join("ready"));
    let said = fs::read_to_string(owner.home.join("ready")).unwrap();
    let numbers: Vec<u32> = said.split(' ').map(|part| part.parse().unwrap()).collect();
    let sid = crazyagent_win_sandbox::container_sid(&owner.container).unwrap();
    let packages = PathBuf::from(std::env::var("LOCALAPPDATA").unwrap())
        .join("Packages")
        .join(&owner.container)
        .join("AC");
    let (pipe, listed) = pipe_of(numbers[1], &sid);
    probe("P4.note.pipe-is-listed", yes(listed), &pipe);
    let parts = [
        numbers[0].to_string(),
        plain(&owner.home),
        plain(&packages),
        pipe,
        plain(&file),
    ];
    probe(
        "P4.holder",
        yes(numbers[2] == 8),
        &format!("session={} pipes={}", numbers[1], numbers[2]),
    );
    let parts_text: Vec<&str> = parts.iter().map(String::as_str).collect();
    let user = reach(&parts_text);
    let asked = |agent: &Agent| {
        let answer = agent.home.join("answer");
        let order = format!("reach|{}|{}", plain(&answer), parts.join("|"));
        run(agent, &order).wait().unwrap();
        fs::read_to_string(&answer).unwrap_or_default()
    };
    let (same, stranger) = (asked(&owner), asked(&stranger));
    for line in &user {
        let words: Vec<&str> = line.split(' ').collect();
        let find = |said: &str| {
            let found = said
                .lines()
                .find(|one| one.split(' ').next() == Some(words[0]));
            found.map_or_else(
                || ("unproven".to_owned(), "error=none".to_owned()),
                |line| {
                    let parts: Vec<&str> = line.split(' ').collect();
                    (parts[1].to_owned(), format!("error={}", parts[2]))
                },
            )
        };
        probe(
            &format!("P4.{}.user", words[0]),
            words[1],
            &format!("error={}", words[2]),
        );
        for (who, said) in [("same-box", &same), ("box", &stranger)] {
            let (answer, error) = find(said);
            probe(&format!("P4.{}.{who}", words[0]), &answer, &error);
        }
    }
    fs::write(owner.home.join("stop"), "").unwrap();
    hold.wait().unwrap();
}

/// A program in a box that has read one project file and waits for its input to end.
struct Waiting {
    agent: Agent,
    helper: Child,
    took: Duration,
}

impl Waiting {
    /// Starts an agent that reads a file below the project. Inputs: the site, whether the capability
    /// opens the project or an entry of its own, and the file. The time runs until the file's text is
    /// back.
    fn new(top: &Path, project: &Path, with: bool, file: &Path) -> Self {
        let (reads, capabilities): (&[&Path], &[Capability]) = if with {
            (&[], &[Capability::AgentPlaces])
        } else {
            (&[project], &[])
        };
        let agent = Agent::new(top, reads, &[], capabilities);
        let (helper, text, took) = read_by(&agent, file, START_ENDS);
        if text != "x" {
            let why = ended(helper, &agent);
            panic!("the box reads {text}, with the capability {with}: {why:?}");
        }
        Self {
            agent,
            helper,
            took,
        }
    }

    fn end(self) -> Agent {
        let (code, words) = ended(self.helper, &self.agent);
        assert_eq!(code, Some(ENDS), "{words}");
        self.agent
    }
}

/// What the three starts of one way took, the walk before the first one apart, and the lists each
/// changed when that was counted.
struct Three {
    walk: Duration,
    took: [Duration; 3],
    lists: [String; 3],
}

/// Starts three boxes over a project: the first, a second one when that has ended, and a third beside
/// the second. Inputs: the folder, the project, whether a lasting capability opens it, the buffer of a
/// watch on its lists when those are counted.
fn three(top: &Path, project: &Path, with: bool, count: Option<usize>) -> Three {
    let file = project.join("folder-77").join("77.txt");
    let whole = |agent: Agent| agent.release();
    let one = || {
        let Some(buffer) = count else {
            return (Waiting::new(top, project, with, &file), String::new());
        };
        let root = list_at(project);
        let watch = Watch::open(project, buffer, For::Lists, None).unwrap();
        let started = Waiting::new(top, project, with, &file);
        let settled = watch.settled(SETTLES);
        let told = watch.close();
        let top = usize::from(list_at(project) != root);
        let named = container_entries(project);
        let line = format!(
            "lists={} root={top} overflows={} settled={} files_naming_a_container={named}",
            told.lists.len(),
            told.seen.breaks.len() + usize::from(told.failed.is_some()),
            u8::from(settled)
        );
        (started, line)
    };
    let walked = with.then(|| grant(project, &CAPABILITY, READS).took);
    let (first, lists_first) = one();
    let took_first = first.took;
    whole(first.end());
    let (second, lists_second) = one();
    let (third, lists_third) = one();
    let took = [took_first, second.took, third.took];
    whole(third.end());
    whole(second.end());
    if with {
        let giving = Giving {
            gone: Some(&CAPABILITY),
            given: None,
        };
        assert!(walk(project, giving, &|| true).whole);
    }
    Three {
        walk: walked.unwrap_or_default(),
        took,
        lists: [lists_first, lists_second, lists_third],
    }
}

/// How many files and folders below a project have an entry of some container.
fn container_entries(project: &Path) -> usize {
    let found = AtomicUsize::new(0);
    each(project, &|| true, &|path, _, _| {
        let named = list_at(path).is_some_and(|list| names_kind(&list, 2));
        found.fetch_add(usize::from(named), Ordering::Relaxed);
        true
    });
    found.into_inner()
}

/// What a start costs over 20,000 files with a lasting capability and without one, in turn, and how
/// many access lists below the project each start changes.
#[test]
#[ignore = "a probe of Windows that runs for minutes in a job of its own"]
fn p5_starts() {
    const ROUNDS: usize = 8;
    const LAST_BEGINS: Duration = Duration::from_secs(34 * 60);
    let began = Instant::now();
    let buffer = largest();
    let top = fresh();
    let project = top.join("project");
    fs::create_dir(&project).unwrap();
    many(&project, PROJECT_FILES);
    let way = |with| if with { "capability" } else { "without" };
    let stranger = Agent::new(&top, &[], &[], &[]);
    grant(&project, &CAPABILITY, READS);
    let file = project.join("folder-77").join("77.txt");
    let (helper, text, _) = read_by(&stranger, &file, START_ENDS);
    let (code, words) = ended(helper, &stranger);
    let line = format!("text={text} code={code:?} words={words}");
    probe("P5.control.box-without-it", yes(text == "x"), &line);
    for loaded in [false, true] {
        for with in [true, false] {
            let counted = under(loaded, || three(&top, &project, with, Some(buffer)));
            for (which, line) in ["first", "second", "beside"].iter().zip(&counted.lists) {
                let name = format!("P5.lists.{}.{}.{which}", way(with), load(loaded));
                probe(&name, yes(value(line, "lists") != "0"), line);
            }
        }
    }
    for loaded in [false, true] {
        for round in 0..ROUNDS {
            if began.elapsed() > LAST_BEGINS {
                break;
            }
            for with in [round % 2 == 0, round % 2 != 0] {
                let Three { walk, took, .. } = under(loaded, || three(&top, &project, with, None));
                probe(
                    &format!("P5.time.{}.{}.{}", way(with), load(loaded), round + 1),
                    "took",
                    &format!(
                        "walk_ms={} first_ms={} second_ms={} beside_ms={}",
                        millis(walk),
                        millis(took[0]),
                        millis(took[1]),
                        millis(took[2])
                    ),
                );
            }
        }
    }
}
