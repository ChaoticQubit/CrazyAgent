use super::boxes::{
    ANY_PACKAGE, Agent, Giving, How, READS, Started, WRITES, Walked, container, each, grant, links,
    list_at, new_capability, pipe_of, plain, reach, shut, sids, start, walk, ways, ways_order,
};
use super::watch::{
    Did, For, Hand, Left, MARK_LIMIT, MARKS, Marked, Sign, TO_CHANGE, Told, Watch, Work, busy_with,
    event, last_error, many, opened, opened_by_id, pause, place_of, processors, set, under, wide,
};
use super::{Account, Change, REMOVED, flood_changes, names_kind};
use crazyagent_win_sandbox::file_id;
use crazyagent_win_sandbox::places::CAPABILITY;
use crazyagent_win_sandbox::profile::Capability;
use crazyagent_win_sandbox::wait::Wait;
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::Read;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_DISPOSITION_INFO, FILE_READ_DATA, FileDispositionInfo, SetFileInformationByHandle,
};
use windows_sys::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows_sys::Win32::UI::Shell::{
    FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, SHFILEOPSTRUCTW,
};

const PROJECT_FILES: usize = 20_000;
/// The sizes of a buffer that are tried, the largest first.
const BUFFERS: [usize; 5] = [256 << 20, 64 << 20, 16 << 20, 1 << 20, 64 << 10];
const SETTLES: Duration = Duration::from_secs(60);

/// Prints one answer on a line of its own.
fn probe(name: &str, answer: &str, numbers: &str) {
    println!("\nPROBE {name} {answer} {numbers}");
}

fn yes(answer: bool) -> &'static str {
    if answer { "yes" } else { "no" }
}

fn millis(time: Duration) -> u128 {
    time.as_millis()
}

/// A new folder that stays when the row ends; its path is the one Windows gives.
fn fresh() -> PathBuf {
    let made = tempfile::tempdir().unwrap().keep();
    made.canonicalize().unwrap()
}

const fn load(loaded: bool) -> &'static str {
    if loaded { "busy" } else { "quiet" }
}

/// Where the agents' copies are: below the project that is watched, or beside it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Layout {
    Below,
    Outside,
}

impl Layout {
    const BOTH: [Self; 2] = [Self::Below, Self::Outside];

    const fn name(self) -> &'static str {
        match self {
            Self::Below => "below",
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
        let top = fresh();
        let project = top.join("project");
        let copy = match layout {
            Layout::Below => project.join("copies"),
            Layout::Outside => top.join("copies"),
        }
        .join("one");
        fs::create_dir(&project).unwrap();
        many(&project, PROJECT_FILES);
        let entry = new_capability();
        let placed = grant(&project, &entry, READS);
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

fn id_at(path: &Path) -> Option<i64> {
    let file = File::from(opened(path, 0, 0).ok()?);
    Some(file_id(&file).ok()?.1.cast_signed())
}

/// The names below a folder with the numbers of their folders and their own, without the markers.
fn on_disk(top: &Path) -> HashMap<(i64, Vec<u8>), i64> {
    let found = Mutex::new(HashMap::new());
    each(top, &|| true, &|path, _, top| {
        let last = path.file_name().unwrap();
        let above = path.parent().unwrap();
        if top || last == MARKS || above.ends_with(MARKS) {
            return;
        }
        let name = last.encode_wide().flat_map(u16::to_le_bytes).collect();
        let (folder, id) = (id_at(above).unwrap(), id_at(path).unwrap());
        found.lock().unwrap().insert((folder, name), id);
    });
    found.into_inner().unwrap()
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
fn largest() -> usize {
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
    let ready = getting_ready(&site, largest(), Duration::from_secs(60), &|| true);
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
    let watches = tops.map(|(_, top)| Watch::open(top, buffer, For::Build, None).unwrap());
    let (did, signs, walked, before, after) = under(loaded, || {
        std::thread::scope(|scope| {
            let working = scope.spawn(|| work(&[&watches[0], &watches[1]]));
            pause(Duration::from_secs(1));
            let before = watches[0].breaks();
            let next = new_capability();
            let giving = Giving {
                gone: Some(&site.entry),
                given: Some((&next, READS)),
            };
            let walked = walk(&site.project, giving, &|| true);
            let after = watches[0].breaks();
            let (did, signs) = working.join().unwrap();
            (did, signs, walked, before, after)
        })
    });
    let settled = watches.each_ref().map(|watch| watch.settled(SETTLES));
    let disk = on_disk(&site.copy);
    assert!(!disk.is_empty(), "the work left something");
    for (((what, _), watch), (signs, settled)) in
        tops.iter().zip(watches).zip(signs.iter().zip(settled))
    {
        let told = watch.close();
        let whole = *what == "copy" || site.copy.starts_with(&site.project);
        let (made, apart): (&[Vec<Change>], usize) = if whole {
            (&did.made, told.model.differs(&disk))
        } else {
            (&[], 0)
        };
        let judged = judged(&told, made, signs);
        let answer = if settled { held(&told) } else { "unsettled" };
        probe(
            &format!("{label}.{what}"),
            answer,
            &format!(
                "{} work_ms={} refused_steps={} walk_ms={} walk_changed={} walk_vanished={} walk_not_changed={} \
                 broke_during_walk={} first_walk_ms={}",
                numbers(&told, &judged, apart),
                millis(did.took),
                did.refused,
                millis(walked.took),
                walked.changed,
                walked.vanished,
                walked.refused,
                after - before,
                millis(site.placed.took),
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

/// How a start went that had to retire its capability, walk and watch again.
struct Ready {
    after: Option<Duration>,
    tries: u32,
    broke_in_walk: u32,
    late: u32,
    not_opened: usize,
    first_break: Option<Duration>,
    walks: Vec<Duration>,
    boxed: Duration,
    lost: String,
}

impl Ready {
    fn numbers(&self) -> String {
        let shown = |time: Option<Duration>| time.map_or(-1, |time| millis(time).cast_signed());
        format!(
            "ready_ms={} tries={} broke_during_walk={} late_marks={} not_opened={} \
             first_break_ms={} last_walk_ms={} longest_walk_ms={} box_ms={} last_reason={}",
            shown(self.after),
            self.tries,
            self.broke_in_walk,
            self.late,
            self.not_opened,
            shown(self.first_break),
            shown(self.walks.last().copied()),
            shown(self.walks.iter().max().copied()),
            millis(self.boxed),
            self.lost,
        )
    }
}

/// Starts an agent whose capability was just retired: a new capability, a new watch before the walk,
/// the walk with the old entry taken off in the same pass, a marker, and then a box that reads a
/// project file by the capability alone. A break at any point begins it anew. Inputs: the site, the
/// buffer, the longest time and whether what runs beside it still does. Output: how it went.
fn getting_ready(
    site: &Site,
    buffer: usize,
    longest: Duration,
    beside: &(dyn Fn() -> bool + Sync),
) -> Ready {
    let began = Instant::now();
    let program = tools(&site.top);
    let mut ready = Ready {
        after: None,
        tries: 0,
        broke_in_walk: 0,
        late: 0,
        not_opened: 0,
        first_break: None,
        walks: Vec::new(),
        boxed: Duration::ZERO,
        lost: "none".into(),
    };
    let mut retired = site.entry.clone();
    while began.elapsed() < longest {
        ready.tries += 1;
        let next = new_capability();
        let watch = Watch::open(&site.project, buffer, For::Names, None).unwrap();
        let root = id_at(&site.project);
        let giving = Giving {
            gone: Some(&retired),
            given: Some((&next, READS)),
        };
        let walked = walk(&site.project, giving, &|| {
            watch.breaks() == 0 && began.elapsed() < longest
        });
        ready.walks.push(walked.took);
        retired = next;
        if watch.breaks() > 0 {
            ready.broke_in_walk += 1;
            ready.first_break.get_or_insert(began.elapsed());
            ready.lost = "a-break-during-the-walk".into();
            continue;
        }
        if !walked.whole {
            ready.lost = "no-end-of-the-walk".into();
            break;
        }
        if walked.refused > 0 {
            ready.lost = format!("{}-files-not-changed-{}", walked.refused, walked.refusal);
        }
        match watch.mark(MARK_LIMIT).1 {
            Marked::Reported(_) => {}
            Marked::Broke => {
                ready.first_break.get_or_insert(began.elapsed());
                ready.lost = "a-break-at-the-marker".into();
                continue;
            }
            Marked::Late => {
                ready.late += 1;
                ready.lost = "a-late-marker".into();
                continue;
            }
        }
        let boxing = Instant::now();
        let (_, package) = container();
        let file = plain(&site.project.join("folder-7").join("7.txt"));
        let opens = start(
            &program,
            &format!("open|{file}"),
            How::Boxed(&package, &[&retired]),
        )
        .map(|child| child.answer());
        ready.boxed = boxing.elapsed();
        let works = beside();
        let same = id_at(&site.project) == root;
        let told = watch.close();
        ready.not_opened += told.left.refused;
        if opens != Ok(Some(1)) || !same || !works {
            ready.lost = format!("box-{opens:?}-same-{same}-beside-{works}").replace(' ', "");
            continue;
        }
        if told.left.refused > 0 || !told.seen.breaks.is_empty() {
            ready.lost = "a-break-as-the-box-started".into();
            continue;
        }
        ready.after = Some(began.elapsed());
        break;
    }
    ready
}

/// This program in a folder that every packaged program can read. Input: the folder it comes in.
fn tools(top: &Path) -> PathBuf {
    let folder = top.join("tools");
    let program = folder.join("probe.exe");
    if !program.is_file() {
        fs::create_dir_all(&folder).unwrap();
        grant(&folder, &ANY_PACKAGE, READS);
        fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
    }
    program
}

/// A box of the product's that floods its copy.
struct Flood {
    agent: Agent,
    helper: Child,
    files: u32,
}

impl Flood {
    const FILES: u32 = 40_000;

    /// Starts it and waits until it floods. Inputs: the site and whether its names are as long as
    /// Windows takes them.
    fn new(site: &Site, long: bool) -> Self {
        let copy = site.copy.join(if long { "long" } else { "short" });
        let copy = (0..)
            .map(|at| copy.with_extension(at.to_string()))
            .find(|copy| !copy.exists())
            .unwrap();
        fs::create_dir(&copy).unwrap();
        let agent = Agent::new(&site.top, &[], &[&copy], &[]);
        let order = format!(
            "flood|{}|{}|{}|{}|{}",
            copy.display(),
            processors(),
            Self::FILES,
            if long { "long" } else { "short" },
            agent.home.display()
        );
        let helper = agent
            .child(&order)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let flood = Self {
            agent,
            helper,
            files: Self::FILES,
        };
        let begun = Wait::lasting(SETTLES).answer(|| Ok::<_, ()>((flood.beat() > 0).then_some(())));
        assert_eq!(begun, Ok(Some(())), "the flood begins");
        flood
    }

    /// How many steps its first thread says it made.
    fn beat(&self) -> u32 {
        let said = fs::read_to_string(self.agent.home.join("beat")).unwrap_or_default();
        said.parse().unwrap_or(0)
    }

    /// Whether it still floods: its first thread says a higher number within seconds.
    fn goes_on(&self) -> bool {
        let before = self.beat();
        Wait::lasting(Duration::from_secs(5))
            .answer(|| Ok::<_, ()>((self.beat() > before).then_some(())))
            .unwrap()
            .is_some()
    }

    /// Ends it. Output: what each thread changed, all steps and how many were refused, or none when
    /// it did not say.
    fn end(mut self) -> Option<(Vec<Vec<Change>>, u32, u32)> {
        fs::write(self.agent.home.join("stop"), "").unwrap();
        let ended = Wait::lasting(SETTLES).answer(|| self.helper.try_wait());
        if ended.unwrap().is_none() {
            self.helper.kill().unwrap();
            self.helper.wait().unwrap();
        }
        let said = fs::read_to_string(self.agent.home.join("made")).ok()?;
        let (mut made, mut steps, mut refused) = (Vec::new(), 0, 0);
        for line in said.lines() {
            let parts: Vec<u32> = line.split(' ').map(|part| part.parse().unwrap()).collect();
            assert_eq!(parts[0] as usize, made.len());
            made.push(flood_changes(parts[1], self.files));
            steps += parts[1];
            refused += parts[2];
        }
        Some((made, steps, refused))
    }
}

/// A box that floods: first what a watch makes of it and how long a walk over the project takes beside
/// it, then whether a start that has to walk and watch again ever gets ready.
#[test]
#[ignore = "a probe of Windows that runs for minutes in a job of its own"]
fn p2_floods() {
    const LASTS: Duration = Duration::from_secs(10);
    const READY: Duration = Duration::from_secs(90);
    let buffer = largest();
    for (long, loaded) in [(false, false), (true, false), (false, true)] {
        for layout in Layout::BOTH {
            let site = Site::new(layout);
            let kind = if long { "long-names" } else { "short-names" };
            let label = format!("{}.{kind}.{}", layout.name(), load(loaded));
            under(loaded, || {
                flood_told(&site, buffer, long, LASTS, &label);
                let flood = Flood::new(&site, long);
                let steps = flood.beat();
                let began = Instant::now();
                let ready = getting_ready(&site, buffer, READY, &|| flood.goes_on());
                let rate = f64::from(flood.beat() - steps) / began.elapsed().as_secs_f64();
                let flooding = flood.goes_on();
                let all = flood.end();
                let answer = match ready.after {
                    _ if !flooding || all.is_none() => "unproven",
                    Some(_) => "yes",
                    None => "never",
                };
                probe(
                    &format!("P2.ready.{label}"),
                    answer,
                    &format!(
                        "{} flooding={} first_thread_steps_a_second={rate:.0} all_steps={}",
                        ready.numbers(),
                        u8::from(flooding),
                        all.map_or(0, |(_, steps, _)| steps),
                    ),
                );
            });
        }
    }
}

/// What the watches on the project and on the copy make of a flood that lasts that long or as long as
/// one walk takes.
fn flood_told(site: &Site, buffer: usize, long: bool, lasts: Duration, label: &str) {
    let tops = [("project", &site.project), ("copy", &site.copy)];
    let watches = tops.map(|(_, top)| Watch::open(top, buffer, For::Names, None).unwrap());
    let flood = Flood::new(site, long);
    let began = Instant::now();
    let giving = Giving {
        gone: None,
        given: Some((&site.entry, READS)),
    };
    let walked = walk(&site.project, giving, &|| {
        began.elapsed() < Duration::from_secs(60)
    });
    pause(lasts.saturating_sub(began.elapsed()));
    let lasted = began.elapsed();
    let all = flood.end();
    for ((what, _), watch) in tops.iter().zip(watches) {
        let settled = watch.settled(SETTLES);
        let told = watch.close();
        let whole = *what == "copy" || site.copy.starts_with(&site.project);
        let made: &[Vec<Change>] = match &all {
            Some((made, _, _)) if whole => made,
            _ => &[],
        };
        let judged = judged(&told, made, &[]);
        let answer = match (&all, settled) {
            (Some(_), true) => held(&told),
            (None, _) => "unproven",
            (_, false) => "unsettled",
        };
        let (_, steps, refused) = all
            .as_ref()
            .map_or((&[][..], 0, 0), |(made, steps, refused)| {
                (&made[..], *steps, *refused)
            });
        probe(
            &format!("P2.flood.{label}.{what}"),
            answer,
            &format!(
                "{} lasted_ms={} steps={steps} refused_steps={refused} walk_ms={} walk_whole={} \
                 walk_changed={} walk_not_changed={}",
                numbers(&told, &judged, 0),
                millis(lasted),
                millis(walked.took),
                u8::from(walked.whole),
                walked.changed,
                walked.refused,
            ),
        );
    }
}

/// Has the shell delete a file or folder so that it can be brought back. Input: the path. Output: the
/// shell's answer, 0 when it did.
fn recycled(path: &Path) -> i32 {
    type Operation = unsafe extern "system" fn(*mut SHFILEOPSTRUCTW) -> i32;
    let mut from: Vec<u16> = wide(Path::new(&plain(path)));
    from.push(0);
    // SAFETY: the names end in a zero; the function has the signature Windows documents; the path ends
    // in two zeros and lives until the call returns.
    unsafe {
        CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32);
        let library = LoadLibraryW(wide(Path::new("shell32.dll")).as_ptr());
        assert!(!library.is_null(), "{}", last_error());
        let found = GetProcAddress(library, c"SHFileOperationW".as_ptr().cast()).unwrap();
        let operation =
            std::mem::transmute::<unsafe extern "system" fn() -> isize, Operation>(found);
        let mut what = SHFILEOPSTRUCTW {
            hwnd: null_mut(),
            wFunc: FO_DELETE,
            pFrom: from.as_ptr(),
            pTo: null(),
            fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT) as u16,
            fAnyOperationsAborted: 0,
            hNameMappings: null_mut(),
            lpszProgressTitle: null(),
        };
        operation(&mut what)
    }
}

/// Where a file is moved to.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Goal {
    Outside,
    Below,
    Bin,
    /// A second name is made outside and then the first one is deleted.
    Linked,
}

/// Every move out of a deep folder is reported with a number that opens the file where it is now, and
/// with it what a moved folder holds.
#[test]
#[ignore = "a probe of Windows that runs for minutes in a job of its own"]
fn p1_moves() {
    const ROUNDS: usize = 10;
    let buffer = largest();
    let cases = [
        ("file.outside", false, Goal::Outside),
        ("file.below", false, Goal::Below),
        ("file.bin", false, Goal::Bin),
        ("file.linked", false, Goal::Linked),
        ("folder.outside", true, Goal::Outside),
        ("folder.below", true, Goal::Below),
        ("folder.bin", true, Goal::Bin),
    ];
    let mut turn = 0;
    for bins in [false, true] {
        for (loaded, (what, folder, goal)) in [false, true]
            .into_iter()
            .flat_map(|loaded| cases.map(|case| (loaded, case)))
            .filter(|(_, (_, _, goal))| (*goal == Goal::Bin) == bins)
        {
            let (mut good, mut declined, mut why) = (0, 0, String::from("none"));
            under(loaded, || {
                for _ in 0..ROUNDS {
                    turn += 1;
                    match moved(buffer, folder, goal, turn) {
                        Moved::Good => good += 1,
                        Moved::Declined(code) => {
                            declined += 1;
                            why = format!("shell-{code}");
                        }
                        Moved::Bad(reason) => why = reason.replace(' ', "-"),
                    }
                }
            });
            let answer = if good == ROUNDS {
                "yes"
            } else if good + declined == ROUNDS {
                "unproven"
            } else {
                "no"
            };
            probe(
                &format!("P1.{what}.{}", load(loaded)),
                answer,
                &format!("good={good} declined={declined} of={ROUNDS} last_reason={why}"),
            );
        }
    }
}

/// How one move went: as claimed, not at all because the shell did not use its bin, or otherwise.
enum Moved {
    Good,
    Declined(i32),
    Bad(String),
}

fn moved(buffer: usize, folder: bool, goal: Goal, turn: usize) -> Moved {
    let top = fresh();
    let project = top.join("project");
    let deep = project.join(r"a\b\c\d\e\f");
    let (outside, below) = (top.join("outside"), project.join("other"));
    for one in [&deep, &outside, &below] {
        fs::create_dir_all(one).unwrap();
    }
    let old = deep.join(format!("one-{turn}"));
    if folder {
        fs::create_dir(&old).unwrap();
        fs::write(old.join("inner.txt"), "inner").unwrap();
    } else {
        fs::write(&old, "one").unwrap();
    }
    let volume = opened(&project, 0, 0).unwrap();
    let watch = Watch::open(&project, buffer, For::Moves, None).unwrap();
    let to = match goal {
        Goal::Outside | Goal::Linked => outside.join("new"),
        Goal::Below | Goal::Bin => below.join("new"),
    };
    let steady = |step: &dyn Fn() -> std::io::Result<()>| {
        let done = Wait::lasting(SETTLES).answer(|| Ok::<_, ()>(step().ok()));
        done.unwrap().is_some()
    };
    match goal {
        Goal::Outside | Goal::Below => {
            if !steady(&|| fs::rename(&old, &to)) {
                return Moved::Bad("the move was refused".into());
            }
        }
        Goal::Linked => {
            if !steady(&|| fs::hard_link(&old, &to)) || !steady(&|| fs::remove_file(&old)) {
                return Moved::Bad("the second name was refused".into());
            }
        }
        Goal::Bin => {
            let said = recycled(&old);
            if said != 0 || old.exists() {
                return Moved::Declined(said);
            }
        }
    }
    if !watch.settled(SETTLES) {
        return Moved::Bad("no marker came back".into());
    }
    let told = watch.close();
    let left = old.strip_prefix(&project).unwrap();
    let Some(report) = told
        .kept
        .iter()
        .find(|report| report.action == REMOVED && report.path == left)
    else {
        return Moved::Bad(format!("not reported among {}", told.kept.len()));
    };
    let file = match opened_by_id(&volume, report.id, TO_CHANGE) {
        Ok(file) => file,
        Err((code, _)) if goal == Goal::Bin && code == 87 => return Moved::Declined(0),
        Err((code, status)) => return Moved::Bad(format!("not opened {code} {status:#x}")),
    };
    let now = place_of(&file).unwrap();
    let right = if goal == Goal::Bin {
        let place = now.to_string_lossy().to_lowercase();
        place.contains(r"\$recycle.bin\")
    } else {
        now == to
    };
    let held = !folder || fs::read(now.join("inner.txt")).is_ok_and(|read| read == b"inner");
    if right && held {
        Moved::Good
    } else {
        Moved::Bad(format!("found at {}", now.display()))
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
        let works = value(line, "opens") == "1";
        probe(&format!("P3.{what}.user"), yes(works), line);
        let boxed = said
            .lines()
            .find(|line| line.split(' ').next() == Some(what))
            .unwrap_or("none");
        let got = value(boxed, "opens") == "1" || value(boxed, "carries") == "1";
        let tried = value(boxed, "tried") == "1";
        let answer = if got {
            "yes"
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
    let parts = [
        numbers[0].to_string(),
        plain(&owner.home),
        plain(&packages),
        pipe_of(numbers[1], &sid),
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
        let (helper, text, took) = read_by(&agent, file);
        assert_eq!(
            text, "x",
            "the box reads the file, with the capability {with}"
        );
        Self {
            agent,
            helper,
            took,
        }
    }

    fn end(mut self) -> Agent {
        drop(self.helper.stdin.take());
        assert!(self.helper.wait().unwrap().success());
        self.agent
    }
}

/// Has an agent print a file, or `no` when it cannot, and wait. Output: the helper, the first character
/// that came and when.
fn read_by(agent: &Agent, file: &Path) -> (Child, String, Duration) {
    let root = std::env::var("SystemRoot").unwrap();
    let cmd = format!(r"{root}\System32\cmd.exe");
    let began = Instant::now();
    let mut helper = agent
        .command(
            &cmd,
            &[
                "/D",
                "/C",
                "type",
                &plain(file),
                "||",
                "echo",
                "no",
                "&",
                "set",
                "/p",
                "held=",
            ],
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut first = [0; 1];
    let read = helper.stdout.as_mut().unwrap().read(&mut first).unwrap();
    let text = String::from_utf8_lossy(&first[..read]).into_owned();
    (helper, text, began.elapsed())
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
    let (mut helper, text, _) = read_by(&stranger, &project.join("folder-77").join("77.txt"));
    drop(helper.stdin.take());
    helper.wait().unwrap();
    probe("P5.control.box-without-it", yes(text == "x"), "");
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

/// A box tries to give a file it may only read a second name in its copy, by its name and by handles
/// with few rights; the ordinary user does the same, and the box with a file of its own.
#[test]
#[ignore = "a probe of Windows that runs for minutes in a job of its own"]
fn p6_second_names() {
    let top = fresh();
    let program = tools(&top);
    let (reads, writes) = (new_capability(), new_capability());
    let (project, copy) = (top.join("project"), top.join("copy"));
    for (folder, sid, rights) in [(&project, &reads, READS), (&copy, &writes, WRITES)] {
        fs::create_dir(folder).unwrap();
        grant(folder, sid, rights);
    }
    let (file, own) = (project.join("file.txt"), copy.join("own.txt"));
    fs::write(&file, "project").unwrap();
    let (_, package) = container();
    let boxed = |order: &str| -> Option<u32> {
        let started: Started =
            start(&program, order, How::Boxed(&package, &[&reads, &writes])).unwrap();
        started.answer()
    };
    let wrote = boxed(&format!("write|{}", plain(&own)));
    probe("P6.writes-by-capability", yes(wrote == Some(1)), "");
    if !own.exists() {
        fs::write(&own, "own").unwrap();
    }
    let mut all = vec![("user", links(&[&plain(&file), &plain(&copy), "user"]))];
    for (who, of) in [("box", &file), ("own-file", &own)] {
        let answer = copy.join(format!("answer-{who}"));
        boxed(&format!(
            "link|{}|{}|{}|{who}",
            plain(&answer),
            plain(of),
            plain(&copy)
        ));
        let said = fs::read_to_string(&answer).unwrap_or_default();
        all.push((who, said.lines().map(str::to_owned).collect()));
    }
    for (who, lines) in all {
        if lines.is_empty() {
            probe(&format!("P6.{who}"), "unproven", "");
        }
        for line in lines {
            let words: Vec<&str> = line.split(' ').collect();
            let (name, error) = (format!("P6.{}.{who}", words[0]), words[2]);
            probe(&name, words[1], &format!("error={error}"));
        }
    }
}

/// One box with fifty capabilities opens fifty folders, and with one fewer it opens one fewer.
#[test]
#[ignore = "a probe of Windows that runs for minutes in a job of its own"]
fn p7_fifty_capabilities() {
    const MOST: usize = 50;
    let top = fresh();
    let program = tools(&top);
    let all: Vec<Vec<u8>> = (0..MOST)
        .map(|at| {
            let (sid, folder) = (new_capability(), top.join("many").join(at.to_string()));
            fs::create_dir_all(&folder).unwrap();
            grant(&folder, &sid, READS);
            fs::write(folder.join("file.txt"), "one").unwrap();
            sid
        })
        .collect();
    let all: Vec<&[u8]> = all.iter().map(Vec::as_slice).collect();
    let (_, package) = container();
    let order = format!("count|{}|{MOST}", plain(&top.join("many")));
    for count in [1, MOST - 1, MOST] {
        let began = Instant::now();
        let started = start(&program, &order, How::Boxed(&package, &all[..count]));
        let opened = started.map(|started| started.answer());
        probe(
            &format!("P7.{count}"),
            yes(opened == Ok(Some(count as u32))),
            &format!("opened={opened:?} took_ms={}", millis(began.elapsed())),
        );
    }
}

/// A file that is gone, one that is being deleted, one that is refused and one that another program
/// holds are told apart when they are opened by their numbers.
#[test]
#[ignore = "a probe of Windows that runs for minutes in a job of its own"]
fn p8_four_answers() {
    let top = fresh();
    let volume = opened(&top, 0, 0).unwrap();
    let files = ["gone", "ending", "refused", "held", "plain"].map(|name| {
        let file = top.join(name);
        fs::write(&file, name).unwrap();
        (name, id_at(&file).unwrap(), file)
    });
    fs::remove_file(&files[0].2).unwrap();
    let _open = File::open(&files[1].2).unwrap();
    let ending = opened(&files[1].2, DELETE, 0).unwrap();
    let gone = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: the handle is live and the structure has the size that is told.
    let set = unsafe {
        SetFileInformationByHandle(
            ending.as_raw_handle(),
            FileDispositionInfo,
            (&raw const gone).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    };
    assert_ne!(set, 0, "{}", last_error());
    drop(ending);
    shut(&files[2].2);
    let _held = OpenOptions::new()
        .read(true)
        .write(true)
        .share_mode(0)
        .open(&files[3].2)
        .unwrap();
    for (way, rights) in [
        ("to-read", FILE_READ_DATA),
        ("to-change-its-list", TO_CHANGE),
    ] {
        let mut answers: Vec<(u32, i32)> = files
            .iter()
            .map(|(_, id, _)| opened_by_id(&volume, *id, rights).map_or_else(|no| no, |_| (0, 0)))
            .collect();
        let line: Vec<String> = files
            .iter()
            .zip(&answers)
            .map(|((name, ..), (code, status))| format!("{name}={code}/{status:#x}"))
            .collect();
        answers.sort_unstable();
        answers.dedup();
        probe(
            &format!("P8.{way}"),
            yes(answers.len() == files.len()),
            &format!("different={} {}", answers.len(), line.join(" ")),
        );
    }
}
