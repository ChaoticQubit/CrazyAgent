use crate::case::{Case, Ran, bounded, exit, short, system, text};
use crate::sys::{
    CREATE_NO_WINDOW, Handle, Launch, acting_as, assign, children, end, exit_code, in_job, job,
    last, launch, open, token_facts, wait,
};
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, PipeReader, PipeWriter, Read, Write};
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::System::Console::{
    CONSOLE_SCREEN_BUFFER_INFO, COORD, ClosePseudoConsole, CreatePseudoConsole,
    ENABLE_PROCESSED_OUTPUT, ENABLE_VIRTUAL_TERMINAL_PROCESSING, ENABLE_WINDOW_INPUT,
    GetConsoleMode, GetConsoleScreenBufferInfo, GetStdHandle, HPCON, INPUT_RECORD, KEY_EVENT,
    ReadConsoleInputW, ResizePseudoConsole, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
    SetConsoleMode,
};

const FIRST: COORD = COORD { X: 80, Y: 25 };
const SECOND: COORD = COORD { X: 100, Y: 40 };
const STEP: Duration = Duration::from_secs(15);
const RUN: Duration = Duration::from_secs(150);
const ENDED: Duration = Duration::from_secs(10);
const PAUSE: Duration = Duration::from_millis(50);

/// The four starts compared: outside the box, which shows the probe itself works, and in the
/// box, each with the standard handles left alone or named as empty.
const VARIANTS: [&str; 4] = ["open-plain", "open-empty", "box-plain", "box-empty"];

/// Where the console's helper stands when its job ends: only the contained program in a job,
/// as the helper makes it today, or the helper itself in a job before it makes the console.
const SHAPES: [&str; 2] = ["child-in-job", "helper-in-job"];

/// A pseudo console this program made, with what it has drawn so far.
pub struct Screen {
    pub console: HPCON,
    input: Option<PipeWriter>,
    shown: Arc<Mutex<Vec<u8>>>,
    hosts: Vec<(u32, String)>,
}

impl Screen {
    /// Makes a pseudo console, notes the processes Windows started for it and starts reading
    /// all it draws.
    pub fn new() -> Result<Self, String> {
        let before = children(std::process::id());
        let (from_host, input) = std::io::pipe().map_err(|error| error.to_string())?;
        let (output, to_host) = std::io::pipe().map_err(|error| error.to_string())?;
        let mut console: HPCON = 0;
        // SAFETY: both pipe ends are live for the call, which copies them for its own use.
        let made = unsafe {
            CreatePseudoConsole(
                FIRST,
                from_host.as_raw_handle(),
                to_host.as_raw_handle(),
                0,
                &mut console,
            )
        };
        if made < 0 {
            return Err(format!("0x{:08X}", made as u32));
        }
        let shown = Arc::new(Mutex::new(Vec::new()));
        read_all(output, Arc::clone(&shown));
        let mut hosts = children(std::process::id());
        hosts.retain(|found| !before.contains(found));
        Ok(Self {
            console,
            input: Some(input),
            shown,
            hosts,
        })
    }

    /// All the console has drawn, with its control sequences.
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.shown.lock().expect("the screen text")).into_owned()
    }

    /// Waits for `word` on the screen. Output: the milliseconds it took, or that it never came.
    fn shows(&self, word: &str) -> String {
        let started = Instant::now();
        while started.elapsed() < STEP {
            if self.text().contains(word) {
                return format!("yes-{}ms", started.elapsed().as_millis());
            }
            std::thread::sleep(PAUSE);
        }
        "no".into()
    }

    /// Closes the console on a thread of its own, since the call may wait for the console host.
    pub fn close(&self) -> String {
        let console = self.console;
        let (send, receive) = channel();
        let started = Instant::now();
        std::thread::spawn(move || {
            // SAFETY: the console is live and nothing uses it after this call.
            unsafe { ClosePseudoConsole(console) };
            let _ = send.send(());
        });
        match receive.recv_timeout(ENDED) {
            Ok(()) => format!("{}ms", started.elapsed().as_millis()),
            Err(_) => "stuck".into(),
        }
    }
}

fn read_all(mut output: PipeReader, shown: Arc<Mutex<Vec<u8>>>) {
    std::thread::spawn(move || {
        let mut part = [0u8; 4096];
        while let Ok(count) = output.read(&mut part) {
            if count == 0 {
                break;
            }
            shown
                .lock()
                .expect("the screen text")
                .extend_from_slice(&part[..count]);
        }
    });
}

fn own(args: &[&str]) -> Command {
    let mut command = Command::new(std::env::current_exe().expect("this program's path"));
    command.args(args);
    command
}

/// Questions 1 and 4: a contained program on a pseudo console, then the console's host.
pub fn all(helper: &str) {
    let case = Case::new("console", &[]);
    println!("PROBE 1.box {}", case.warm(helper, STEP * 4).line());
    let probe = case.place_probe();
    let (project, home) = (text(&case.project), text(&case.home));
    for variant in VARIANTS {
        let args = [
            "console-run",
            variant,
            &probe,
            &project,
            &home,
            &case.container,
        ];
        report(&format!("1.{variant}"), &bounded(&mut own(&args), RUN));
    }
    for shape in SHAPES {
        hold(&case, shape, &probe);
    }
    println!("PROBE 4.box {}", case.release());
}

fn report(number: &str, ran: &Ran) {
    print!("{}", ran.out);
    if !ran.out.contains(&format!("PROBE {number} ")) || ran.code != Some(0) {
        println!("PROBE {number} incomplete {}", ran.line());
    }
}

fn container_of(variant: &str, name: &str) -> Option<Vec<u8>> {
    variant
        .starts_with("box")
        .then(|| crazyagent_win_sandbox::container_sid(name).expect("a container SID"))
}

/// One variant of question 1, in a process started as the app starts its helper.
pub fn run_one(words: &[&str]) {
    let [variant, probe, project, home, name] = words else {
        panic!("console-run takes a variant, a program, two folders and a container");
    };
    let screen = match Screen::new() {
        Ok(screen) => screen,
        Err(code) => {
            println!("PROBE 1.{variant} console=error-{code}");
            return;
        }
    };
    let note = Path::new(home).join(format!("{variant}.txt"));
    let container = container_of(variant, name);
    let job = job().expect("a job");
    let start = Launch {
        program: probe,
        args: &["child-console", &text(&note)],
        folder: project,
        container: container.as_deref(),
        capability: None,
        before: None,
        console: screen.console,
        empty_handles: variant.ends_with("empty"),
    };
    let process = match launch(&start, &job) {
        Ok((process, _)) => process,
        Err((step, code)) => {
            println!(
                "PROBE 1.{variant} {step}=error-{code} close={}",
                screen.close()
            );
            return;
        }
    };
    let drawn = screen.shows("drawn-ok");
    let below = screen.shows("below-ok");
    let first = screen.shows("size-80x25");
    // SAFETY: the console is live.
    let resized = unsafe { ResizePseudoConsole(screen.console, SECOND) };
    let second = screen.shows("size-100x40");
    let typed = screen
        .input
        .as_ref()
        .map(|mut input| input.write_all(b"k").is_ok());
    let key = screen.shows("key-k");
    let ended = wait(process.0, STEP);
    let code = if ended { exit_code(&process) } else { None };
    drop(job);
    println!(
        "PROBE 1.{variant} drawn={drawn} child-of-child={below} first-size={first} \
         resize=0x{:08X} new-size={second} typed={typed:?} key={key} exit={} close={}",
        resized as u32,
        exit(code),
        screen.close()
    );
    let seen = std::fs::read_to_string(&note).unwrap_or_else(|error| error.to_string());
    println!("PROBE 1.{variant}.program {}", short(&seen, 900));
    println!("PROBE 1.{variant}.screen {:?}", short(&screen.text(), 300));
    println!(
        "PROBE 1.{variant}.host {:?} after-close {}",
        screen.hosts,
        gone(&screen.hosts)
    );
}

fn gone(hosts: &[(u32, String)]) -> String {
    let left: Vec<String> = hosts
        .iter()
        .filter(|(pid, _)| open(*pid).is_ok_and(|process| !wait(process.0, ENDED)))
        .map(|(pid, name)| format!("{name}:{pid}"))
        .collect();
    if left.is_empty() {
        "ended".into()
    } else {
        format!("still-running {left:?}")
    }
}

/// The helper of question 4: waits to be put in its place, makes a console with an idle
/// contained program on it, names both processes, then stays until it is ended.
pub fn hold_one(words: &[&str]) {
    let [probe, project, name] = words else {
        panic!("console-hold takes a program, a folder and a container");
    };
    let mut go = String::new();
    std::io::stdin().read_line(&mut go).expect("the word to go");
    let screen = Screen::new().expect("a pseudo console");
    let container = container_of("box", name);
    let job = job().expect("a job");
    let start = Launch {
        program: probe,
        args: &["child-idle"],
        folder: project,
        container: container.as_deref(),
        capability: None,
        before: None,
        console: screen.console,
        empty_handles: true,
    };
    let (process, pid) = launch(&start, &job).expect("an idle contained program");
    for (host, name) in &screen.hosts {
        let inside =
            open(*host).map_or_else(|code| format!("error-{code}"), |it| in_job(&job, &it));
        println!("NOTE console-host={name} in-the-programs-job={inside}");
        println!("HOST {host}");
    }
    println!("PROGRAM {pid}");
    println!("READY");
    std::io::stdout().flush().expect("the lines are out");
    wait(process.0, Duration::from_secs(80));
}

/// Question 4 in one shape: what the console's host runs as, what Windows lets it open beside
/// what the contained program may, and whether both are gone once the helper or its job ends.
fn hold(case: &Case, shape: &str, probe: &str) {
    let number = format!("4.{shape}");
    let project = text(&case.project);
    let mut child = own(&["console-hold", probe, &project, &case.container])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("the helper of question 4");
    let outer = job().expect("a job");
    if shape == "helper-in-job" {
        let placed = assign(&outer, child.as_raw_handle());
        println!("PROBE {number}.placed {placed:?}");
    }
    child
        .stdin
        .take()
        .expect("a pipe to the helper")
        .write_all(b"go\n")
        .expect("the word to go");
    let lines = BufReader::new(child.stdout.take().expect("the helper's lines"));
    let (send, receive) = channel();
    std::thread::spawn(move || {
        for line in lines.lines().map_while(Result::ok) {
            let _ = send.send(line);
        }
    });
    let (mut hosts, mut programs) = (Vec::new(), Vec::new());
    let ready = loop {
        match receive.recv_timeout(STEP) {
            Ok(line) if line == "READY" => break "yes",
            Ok(line) => match line.split_once(' ') {
                Some(("HOST", pid)) => hosts.extend(pid.parse::<u32>()),
                Some(("PROGRAM", pid)) => programs.extend(pid.parse::<u32>()),
                _ => println!("PROBE {number}.note {line}"),
            },
            Err(RecvTimeoutError::Timeout) => break "no-answer",
            Err(RecvTimeoutError::Disconnected) => break "ended-early",
        }
    };
    println!(
        "PROBE {number}.ready {ready} hosts={} programs={}",
        hosts.len(),
        programs.len()
    );
    let owned = case.owner.join("owner.txt");
    let inside = case.project.join("readme.txt");
    std::fs::write(&owned, "owner\n").expect("the owner's file");
    std::fs::write(&inside, "project\n").expect("the project's file");
    let mut watched = Vec::new();
    for (role, pids) in [("console-host", &hosts), ("program", &programs)] {
        for pid in pids {
            match open(*pid) {
                Err(code) => println!("PROBE {number}.{role} open=error-{code}"),
                Ok(process) => {
                    println!(
                        "PROBE {number}.{role} {} in-the-helpers-job={} {}",
                        token_facts(&process),
                        in_job(&outer, &process),
                        reach(&process, &owned, &inside)
                    );
                    watched.push((role, process));
                }
            }
        }
    }
    let ended = Instant::now();
    if shape == "helper-in-job" {
        drop(outer);
    } else {
        let _ = child.kill();
    }
    for (role, process) in &watched {
        if wait(process.0, ENDED) {
            println!(
                "PROBE {number}.{role}.after ended ms={}",
                ended.elapsed().as_millis()
            );
        } else {
            println!("PROBE {number}.{role}.after still-running");
            end(process);
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// What Windows answers a process's token for the owner's file, a new file beside it, and a
/// file of the project.
fn reach(process: &Handle, owned: &Path, inside: &Path) -> String {
    let beside = owned.with_file_name("made-by-token.txt");
    let answer = acting_as(process, || {
        let say = |opened: std::io::Result<File>| match opened {
            Ok(_) => "yes".to_owned(),
            Err(error) => format!("error-{}", error.raw_os_error().unwrap_or(-1)),
        };
        format!(
            "reads-project={} reads-owner={} writes-owner={}",
            say(File::open(inside)),
            say(File::open(owned)),
            say(File::create(&beside))
        )
    });
    answer.unwrap_or_else(|code| format!("as-token=error-{code}"))
}

fn mode(handle: HANDLE) -> String {
    let mut mode = 0;
    // SAFETY: a handle that is no console only makes the call fail.
    if unsafe { GetConsoleMode(handle, &mut mode) } == 0 {
        return format!("error-{}", last());
    }
    format!("0x{mode:X}")
}

fn size(output: HANDLE) -> Result<(i16, i16), u32> {
    let mut info = CONSOLE_SCREEN_BUFFER_INFO::default();
    // SAFETY: the structure outlives the call; a wrong handle only makes it fail.
    if unsafe { GetConsoleScreenBufferInfo(output, &mut info) } == 0 {
        return Err(last());
    }
    let window = info.srWindow;
    Ok((
        window.Right - window.Left + 1,
        window.Bottom - window.Top + 1,
    ))
}

/// The program on the console: notes in a file what it finds, since its screen may show
/// nothing, then draws, starts a program of its own, says its size, and says the key it reads.
pub fn child(note: &str) {
    let mut note = OpenOptions::new()
        .create(true)
        .append(true)
        .open(note)
        .expect("the program's note");
    for (name, which) in [
        ("in", STD_INPUT_HANDLE),
        ("out", STD_OUTPUT_HANDLE),
        ("err", STD_ERROR_HANDLE),
    ] {
        // SAFETY: the call takes a plain value only.
        let handle = unsafe { GetStdHandle(which) };
        let _ = writeln!(note, "std-{name}={:?}:{}", handle, mode(handle));
    }
    let open = |name| OpenOptions::new().read(true).write(true).open(name);
    let (input, mut output) = match (open("CONIN$"), open("CONOUT$")) {
        (Ok(input), Ok(output)) => (input, output),
        (input, output) => {
            let _ = writeln!(note, "conin={:?} conout={:?}", input.err(), output.err());
            println!("drawn-ok");
            std::process::exit(3);
        }
    };
    let (from, to) = (input.as_raw_handle(), output.as_raw_handle());
    let _ = writeln!(
        note,
        "conin={} conout={} size={:?}",
        mode(from),
        mode(to),
        size(to)
    );
    let drawing = ENABLE_PROCESSED_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING;
    // SAFETY: both handles are live console handles.
    let set = unsafe {
        (
            SetConsoleMode(from, ENABLE_WINDOW_INPUT),
            SetConsoleMode(to, drawing),
        )
    };
    let drawn = output.write_all(b"\x1b[1mdrawn-ok\x1b[0m\r\n");
    let _ = writeln!(note, "modes-set={set:?} draw={drawn:?}");
    let below = Command::new(system("cmd.exe"))
        .args(["/C", "echo", "below-ok"])
        .status();
    let _ = writeln!(note, "child-of-child={below:?}");
    let mut known = size(to);
    if let Ok((wide, high)) = known {
        let _ = write!(output, "\r\nsize-{wide}x{high}\r\n");
    }
    let started = Instant::now();
    while started.elapsed() < STEP * 5 {
        let now = size(to);
        if now != known {
            known = now;
            let _ = writeln!(note, "size={now:?}");
            if let Ok((wide, high)) = now {
                let _ = write!(output, "\r\nsize-{wide}x{high}\r\n");
            }
        }
        if let Some(key) = key(from) {
            let _ = writeln!(note, "key={key:?}");
            let _ = write!(output, "\r\nkey-{key}\r\n");
            std::thread::sleep(PAUSE * 10);
            return;
        }
    }
    let _ = writeln!(note, "key=none");
    std::process::exit(4);
}

/// The next key pressed on the console, none when a short wait brings none.
fn key(input: HANDLE) -> Option<char> {
    if !wait(input, PAUSE) {
        return None;
    }
    let mut record = INPUT_RECORD::default();
    let mut count = 0;
    // SAFETY: one record is asked for and one fits; the wait said input is there.
    let read = unsafe { ReadConsoleInputW(input, &mut record, 1, &mut count) };
    if read == 0 || count == 0 || u32::from(record.EventType) != KEY_EVENT {
        return None;
    }
    // SAFETY: the record says it holds a key event, and every bit pattern is a valid number.
    let (down, unit) = unsafe {
        let key = record.Event.KeyEvent;
        (key.bKeyDown, key.uChar.UnicodeChar)
    };
    char::from_u32(u32::from(unit)).filter(|unit| down != 0 && !unit.is_control())
}
