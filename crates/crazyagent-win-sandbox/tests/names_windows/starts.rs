use super::agent_windows::{Agent, user_folder};
use super::{FIRST, ROLE, created, exit_within, inside, printed, show};
use std::collections::HashMap;
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread::JoinHandle;
use std::time::Instant;
use windows_sys::Win32::System::JobObjects::{AssignProcessToJobObject, CreateJobObjectW};
use windows_sys::Win32::System::Threading::{
    CREATE_SUSPENDED, GetCurrentProcess, ResumeThread, TerminateProcess,
};

/// How often each program is started under each load, when the run says more or less than usual.
const COUNT: &str = "CRAZYAGENT_TEST_STARTS";
const COUNT_USUAL: usize = 40;
/// Has a helper built with `test-watch` tell when it met each program.
const TIMES: &str = "CRAZYAGENT_TEST_TIMES";
/// The one program a run is about, or `cmd` for the first program by way of `cmd`; without it every
/// program that is there.
const ONLY: &str = "CRAZYAGENT_TEST_PROGRAM";
/// What the program in the box starts, as [`Cell::told`] writes it.
const CELL: &str = "CRAZYAGENT_TEST_CELL";
/// The line by which `cmd` starts the first program.
const FORM: &str = "CRAZYAGENT_TEST_CMD_LINE";
/// A program that has not ended by then hangs.
const HANGS: u32 = 10_000;
/// How many programs start at the same time while every core is busy.
const AT_ONCE: usize = 8;
/// A start by a child of a child of the agent's program.
const DEEP: usize = 2;
const PER_MILLISECOND: f64 = 10_000.0;

/// Node starts the first program and reads its answer through pipes.
const NODE: &str = "const { spawnSync } = require('child_process');
const began = performance.now();
const done = spawnSync(process.env.CRAZYAGENT_TEST_FIRST, { encoding: 'utf8' });
const out = done.stdout ?? '';
const word = done.error ? done.error.code : out.includes('FIRST ') ? 'ok' : 'no-answer';
console.log(`RUNTIME ${word} ${(performance.now() - began).toFixed(1)}\\n${out}`);";
/// Python sends a word through a pipe of its own, as its pools of processes do.
const PYTHON: &str = "import time, multiprocessing.connection as connection
began = time.perf_counter()
try:
    ours, theirs = connection.Pipe()
    ours.send('word')
    word = 'ok' if theirs.recv() == 'word' else 'no-answer'
except OSError as error:
    word = 'error-%s' % error.winerror
print('RUNTIME %s %.1f\\n' % (word, (time.perf_counter() - began) * 1000), end='', flush=True)";
/// Deno does as Node does.
const DENO: &str = "const began = performance.now();
let [word, out] = ['no-answer', ''];
try {
  const first = new Deno.Command(Deno.env.get('CRAZYAGENT_TEST_FIRST'), { stdin: 'inherit' });
  out = new TextDecoder().decode((await first.output()).stdout);
  if (out.includes('FIRST ')) word = 'ok';
} catch (error) {
  word = error.name;
}
console.log(`RUNTIME ${word} ${(performance.now() - began).toFixed(1)}\\n${out}`);";
/// The other programs: the name, the variable with the program's full path, and its arguments.
pub const RUNTIMES: [(&str, &str, &[&str]); 3] = [
    ("node", "CRAZYAGENT_TEST_NODE_EXE", &["-e", NODE]),
    ("python", "CRAZYAGENT_TEST_PYTHON_EXE", &["-c", PYTHON]),
    (
        "deno",
        "CRAZYAGENT_TEST_DENO_EXE",
        &["eval", "--no-config", DENO],
    ),
];

/// What one program in the box starts: which program, how, how many levels below the agent's own
/// program, how often and how many at once.
#[derive(Clone, Copy)]
pub struct Cell {
    pub program: &'static str,
    pub way: &'static str,
    pub depth: usize,
    pub count: usize,
    pub at_once: usize,
}

impl Cell {
    fn told(&self) -> String {
        let Self {
            program,
            way,
            depth,
            count,
            at_once,
        } = self;
        format!("{program} {way} {depth} {count} {at_once}")
    }
}

/// In the box: starts what the cell says, itself or through a child of a child, and prints the
/// number of each program that hung.
pub fn play() {
    let told = std::env::var(CELL).unwrap();
    let parts: Vec<&str> = told.split(' ').collect();
    let [program, way, depth, count, at_once] = parts[..] else {
        panic!("a cell has five parts, not {told}");
    };
    let [depth, count, at_once] = [depth, count, at_once].map(|part| part.parse().unwrap());
    if depth > 0 {
        let below = format!("{program} {way} {} {count} {at_once}", depth - 1);
        let ended = Command::new(std::env::current_exe().unwrap())
            .args(["plays_a_role", "--exact", "--nocapture"])
            .env(ROLE, "starts")
            .env(CELL, below)
            .status()
            .unwrap();
        assert!(ended.success(), "{ended:?}");
        return;
    }
    if way == "own-job" {
        in_a_job_of_its_own();
    }
    if way == "cmd" {
        let line = line_for_cmd(&std::env::var(FIRST).unwrap());
        // SAFETY: Windows guards its environment itself, so setting a variable is sound there.
        unsafe { std::env::set_var(FORM, line) };
    }
    let next = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..at_once {
            scope.spawn(|| {
                while next.fetch_add(1, Ordering::Relaxed) < count {
                    start(program, way);
                }
            });
        }
    });
}

/// Puts this process in a job inside the box's, as build tools do with what they start.
fn in_a_job_of_its_own() {
    // SAFETY: no name and no security are allowed values, and the handles are live. The job stays
    // open until this process ends.
    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        assert_ne!(AssignProcessToJobObject(job, GetCurrentProcess()), 0);
    }
}

fn start(program: &str, way: &str) {
    let first = std::env::var(FIRST).unwrap();
    let (process, pid) = match (program, way) {
        ("first", "suspended") => {
            let (process, thread, pid) = created(&first, CREATE_SUSPENDED, None).unwrap();
            // SAFETY: the thread is live and was made suspended.
            unsafe { ResumeThread(std::os::windows::io::AsRawHandle::as_raw_handle(&thread)) };
            (process, pid)
        }
        ("first", "cmd") => spawned(&mut by_cmd(&std::env::var(FORM).unwrap())),
        ("first", _) => spawned(&mut Command::new(first)),
        (name, _) => {
            let (_, path, args) = RUNTIMES.iter().find(|(it, ..)| *it == name).unwrap();
            spawned(Command::new(std::env::var(path).unwrap()).args(*args))
        }
    };
    if exit_within(&process, HANGS).is_none() {
        println!("HUNG {pid}");
        // SAFETY: the process is live and was started here.
        unsafe {
            TerminateProcess(
                std::os::windows::io::AsRawHandle::as_raw_handle(&process),
                1,
            )
        };
    }
}

/// The command line's own program, told to run one line.
fn by_cmd(line: &str) -> Command {
    let system = std::env::var("SystemRoot").unwrap();
    let mut command = Command::new(format!(r"{system}\System32\cmd.exe"));
    command.raw_arg(format!("/d /c {line}"));
    command
}

/// Finds a line by which the command line's program starts the first program in this box: by its
/// whole path, by its name in the working folder, or from its own folder. Shows what each gave.
/// Output: the line that worked.
pub fn line_for_cmd(first: &str) -> String {
    let (folder, name) = first.rsplit_once('\\').unwrap();
    std::fs::copy(first, name).unwrap();
    let lines = [
        first.to_owned(),
        name.to_owned(),
        format!(r".\{name}"),
        format!("cd /d {folder} && {name}"),
    ];
    let mut worked = None;
    for line in lines {
        let done = by_cmd(&line).stdin(Stdio::inherit()).output().unwrap();
        let [said, errors] = [&done.stdout, &done.stderr]
            .map(|bytes| String::from_utf8_lossy(bytes).replace(['\r', '\n'], " "));
        let good = said.contains("FIRST ");
        println!(
            "CMD {line}: {:?}, ran it: {good}, {errors}",
            done.status.code()
        );
        if good && worked.is_none() {
            worked = Some(line);
        }
    }
    worked.expect("cmd starts a program of the box in one of these ways")
}

fn spawned(command: &mut Command) -> (OwnedHandle, u32) {
    let child = command.spawn().unwrap();
    let pid = child.id();
    // SAFETY: the child gives its handle away, so it is owned here alone.
    let process = unsafe {
        OwnedHandle::from_raw_handle(std::os::windows::io::IntoRawHandle::into_raw_handle(child))
    };
    (process, pid)
}

/// Keeps every core busy until it is dropped.
pub struct Busy(Arc<AtomicBool>, Vec<JoinHandle<()>>);

impl Busy {
    pub fn every_core() -> Self {
        let over = Arc::new(AtomicBool::new(false));
        let cores = std::thread::available_parallelism().unwrap().get();
        let threads = (0..cores)
            .map(|_| {
                let over = over.clone();
                std::thread::spawn(move || {
                    while !over.load(Ordering::Relaxed) {
                        std::hint::spin_loop();
                    }
                })
            })
            .collect();
        Self(over, threads)
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
        for thread in self.1.drain(..) {
            thread.join().unwrap();
        }
    }
}

/// What the programs of one cell said.
#[derive(Default)]
pub struct Counted {
    pub refused: usize,
    pub late: usize,
    pub hung: usize,
    pub first: usize,
    pub runtimes: usize,
    pub failed: usize,
    without_a_table: usize,
}

/// The smallest, the middle, the one 99 of 100 do not pass, and the largest, in milliseconds.
pub fn spread(mut all: Vec<f64>) -> String {
    all.sort_by(f64::total_cmp);
    if all.is_empty() {
        return "none".into();
    }
    let at = |part: usize| all[(all.len() - 1) * part / 100];
    let [least, middle, most, longest] = [0, 50, 99, 100].map(at);
    format!("{least:.2}/{middle:.2}/{most:.2}/{longest:.2}")
}

/// Reads what a cell printed and shows it in one line. Refused: the first call got an error. Late:
/// it did, and a later one did not. Waited: from the making of the process to its first pipe.
/// Ahead: how long a program had its table before its first call; the time stands on the helper's
/// error output when it was built to tell it. Inputs: the name of the cell, both outputs and the
/// milliseconds it took. Output: the counts.
pub fn counted(name: &str, output: &str, errors: &str, took: u128) -> Counted {
    let mut given: HashMap<u32, Vec<u64>> = HashMap::new();
    for line in errors
        .lines()
        .filter_map(|line| line.strip_prefix("GIVEN "))
    {
        let (pid, at) = line.split_once(' ').unwrap();
        given
            .entry(pid.parse().unwrap())
            .or_default()
            .push(at.parse().unwrap());
    }
    let mut counts = Counted::default();
    let (mut waited, mut calls, mut ahead, mut spans) = (vec![], vec![], vec![], vec![]);
    let mut codes = HashMap::<u32, usize>::new();
    for line in output.lines() {
        let words: Vec<&str> = line.split(' ').collect();
        match words[..] {
            ["HUNG", _] => counts.hung += 1,
            ["CMD", ..] => show(line),
            ["RUNTIME", word, ms] => {
                counts.runtimes += 1;
                counts.failed += usize::from(word != "ok");
                spans.push(ms.parse().unwrap());
                if word != "ok" && counts.failed <= 3 {
                    show(&format!("STARTS {name}: {line}"));
                }
            }
            ["FIRST", ..] => {
                let numbers: Vec<u64> = words[1..]
                    .iter()
                    .map(|word| word.parse().unwrap())
                    .collect();
                let [pid, code, _again, last, made, called, answered, end] = numbers[..] else {
                    panic!("{line}");
                };
                counts.first += 1;
                counts.refused += usize::from(code != 0);
                counts.late += usize::from(code != 0 && last == 0);
                if code != 0 {
                    *codes.entry(code as u32).or_default() += 1;
                }
                let had = if code == 0 { answered } else { end };
                waited.push(had.saturating_sub(made) as f64 / PER_MILLISECOND);
                calls.push((had - called) as f64 / PER_MILLISECOND);
                let own = given
                    .get(&(pid as u32))
                    .and_then(|all| all.iter().rev().find(|at| **at >= made && **at <= end));
                match own {
                    Some(at) => ahead.push((called as f64 - *at as f64) / PER_MILLISECOND),
                    None => counts.without_a_table += 1,
                }
            }
            _ => {}
        }
    }
    let timed = if given.is_empty() {
        "ahead not told".to_owned()
    } else {
        format!(
            "ahead {}, not met {}",
            spread(ahead),
            counts.without_a_table
        )
    };
    show(&format!(
        "STARTS {name}: first programs {}, refused {} (late {}) {codes:?}, hung {}, waited {}, in \
         the call {}, {timed}; runtimes {}, failed {}, in their pipe {}; {took} ms",
        counts.first,
        counts.refused,
        counts.late,
        counts.hung,
        spread(waited),
        spread(calls),
        counts.runtimes,
        counts.failed,
        spread(spans)
    ));
    counts
}

/// The command that plays one cell in the box.
pub fn command(agent: &Agent, cell: &Cell) -> Command {
    let mut command = inside(agent, "starts");
    command
        .env(CELL, cell.told())
        .env(TIMES, "1")
        .env("DENO_DIR", agent.home.join("deno"))
        .env("DENO_NO_PACKAGE_JSON", "1")
        .env("DENO_NO_UPDATE_CHECK", "1");
    command
}

/// Every start of a program that makes a pipe as its first act gets it at the first try: a small
/// program, started by the agent's program and by a child of a child, also suspended, through
/// `cmd /c` and from a job of its own, and Node, Python and Deno. All of it quiet, one at a time, and
/// with every core busy, several at a time.
#[test]
fn a_program_whose_first_act_is_a_pipe_gets_it() {
    let top = user_folder();
    let agent = super::agent("first", top.path());
    let count = std::env::var(COUNT).map_or(COUNT_USUAL, |count| count.parse().unwrap());
    let only = std::env::var(ONLY).ok();
    let mut cells = Vec::new();
    if only.as_deref().is_none_or(|only| only == "first") {
        cells.extend([
            ("first", "plain", 0, count),
            ("first", "plain", DEEP, count),
            ("first", "suspended", 0, count),
            ("first", "own-job", 0, count),
        ]);
    }
    if only
        .as_deref()
        .is_none_or(|only| ["first", "cmd"].contains(&only))
    {
        cells.push(("first", "cmd", 0, count));
    }
    for (name, path, _) in RUNTIMES {
        let there = std::env::var_os(path).is_some();
        match only.as_deref() {
            Some(only) if only != name => continue,
            Some(_) => assert!(there, "{path} names no program"),
            None if !there => {
                show(&format!("STARTS {name} is not here"));
                continue;
            }
            None => {}
        }
        cells.extend([
            (name, "plain", 0, count.div_ceil(2)),
            (name, "plain", DEEP, count.div_ceil(2)),
        ]);
    }
    assert!(!cells.is_empty(), "{only:?} names no program");
    let mut wrong = Vec::new();
    for busy in [false, true] {
        let _load = busy.then(Busy::every_core);
        for (program, way, depth, count) in cells.iter().copied() {
            let cell = Cell {
                program,
                way,
                depth,
                count,
                at_once: if busy { AT_ONCE } else { 1 },
            };
            let load = if busy { "busy" } else { "quiet" };
            let name = format!("{program} {way} {depth} below, {load}");
            let began = Instant::now();
            let done = command(&agent, &cell).output().unwrap();
            let took = began.elapsed().as_millis();
            let errors = String::from_utf8_lossy(&done.stderr);
            let counts = counted(&name, &printed(&done), &errors, took);
            let runtimes = if program == "first" { 0 } else { count };
            let firsts = if program == "python" { 0 } else { count };
            let whole = counts.first == firsts && counts.runtimes == runtimes;
            let met = counts.without_a_table == 0 || !errors.contains("GIVEN ");
            let good = counts.refused + counts.hung + counts.failed == 0;
            if !(done.status.success() && whole && met && good) {
                wrong.push(name);
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}
