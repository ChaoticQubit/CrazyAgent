#![cfg(windows)]

use crazyagent_win_sandbox::frames::{
    self, CUT_SHORT, Size, UNKNOWN_KIND, WRONG_LENGTH, WRONG_SIZE,
};
use crazyagent_win_sandbox::opening::QUESTION;
use crazyagent_win_sandbox::profile::{BoundaryProfile, check_path};
use crazyagent_win_sandbox::request::BROKEN_EXIT;
use crazyagent_win_sandbox::{ProcessTree, wait_for_exit};
use std::ffi::c_void;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::ptr::{null, null_mut};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{
    ERROR_PIPE_CONNECTED, GetLastError, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX;
use windows_sys::Win32::System::Console::{
    ATTACH_PARENT_PROCESS, AttachConsole, CHAR_INFO, CONSOLE_FONT_INFOEX,
    CONSOLE_SCREEN_BUFFER_INFO, COORD, ClosePseudoConsole, CreatePseudoConsole,
    ENABLE_WINDOW_INPUT, FreeConsole, GetConsoleMode, GetConsoleProcessList,
    GetConsoleScreenBufferInfo, GetConsoleWindow, GetStdHandle, HPCON, INPUT_RECORD,
    INPUT_RECORD_0, KEY_EVENT, KEY_EVENT_RECORD, ReadConsoleInputW, ReadConsoleOutputW, SMALL_RECT,
    STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, SetConsoleMode, SetConsoleTitleW,
    SetCurrentConsoleFontEx, WriteConsoleInputW,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientProcessId,
    PIPE_READMODE_BYTE, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows_sys::Win32::System::Threading::{
    CREATE_NEW_CONSOLE, CreateProcessW, EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess,
    InitializeProcThreadAttributeList, OpenProcess, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE,
    PROCESS_INFORMATION, PROCESS_SYNCHRONIZE, STARTF_TITLEISLINKNAME, STARTF_USESHOWWINDOW,
    STARTUPINFOEXW, UpdateProcThreadAttribute, WaitForSingleObject,
};

#[path = "terminal_windows/hosts.rs"]
mod hosts;

const HELPER: &str = env!("CARGO_BIN_EXE_crazyagent-win-boundary");
const CREATE_SUSPENDED: u32 = 0x0000_0004;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// The longest a row waits for one thing to show or to end.
const STEP: Duration = Duration::from_secs(40);
const PAUSE: Duration = Duration::from_millis(20);
/// How long a contained program waits to be told or to be ended.
const STAY: Duration = Duration::from_secs(100);
const ROLE: &str = "CRAZYAGENT_TERMINAL_ROLE";
const LINK: &str = "CRAZYAGENT_TERMINAL_LINK";
const PROGRAM: &str = "on-terminal.exe";
const KEY_EXIT: i32 = 7;
/// What a program started from a shortcut exits with when it ran.
const LINK_EXIT: &str = "exit-0x5";
/// A pipe every user and every container may open, whatever its integrity level.
const OPEN_TO_ALL: &str = "D:(A;;GA;;;WD)(A;;GA;;;AC)(A;;GA;;;S-1-15-2-2)S:(ML;;NW;;;LW)";

fn system(program: &str) -> String {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    format!(r"{root}\System32\{program}")
}

fn plain(path: &Path) -> String {
    let text = path.to_str().unwrap().to_owned();
    assert_eq!(check_path(&text), Ok(()), "{text}");
    text
}

struct Case {
    _temp: tempfile::TempDir,
    project: PathBuf,
    home: PathBuf,
    secret: PathBuf,
    profile: PathBuf,
}

impl Case {
    /// A project and a home one container may write, and an owner's file it may not read.
    fn new(container: &str) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().to_path_buf();
        let reset = Command::new(system("icacls.exe"))
            .arg(&root)
            .args(["/reset", "/q"])
            .output()
            .unwrap();
        assert!(reset.status.success(), "{reset:?}");
        let [project, home, owner, grants] =
            ["project", "home", "owner", "grants"].map(|name| root.join(name));
        for folder in [&project, &home, &owner, &grants] {
            fs::create_dir(folder).unwrap();
        }
        fs::write(project.join("readme.txt"), "project readme\r\n").unwrap();
        let secret = owner.join("secret.txt");
        fs::write(&secret, "OWNER SECRET\r\n").unwrap();
        fs::copy(std::env::current_exe().unwrap(), home.join(PROGRAM)).unwrap();
        let profile = BoundaryProfile {
            container: container.into(),
            capabilities: Vec::new(),
            read_roots: Vec::new(),
            write_roots: vec![plain(&project), plain(&home)],
            guarded: Vec::new(),
            active_processes: 16,
            grants: plain(&grants),
        };
        let path = root.join("agent.profile");
        fs::write(&path, profile.encode().unwrap()).unwrap();
        Self {
            _temp: temp,
            project,
            home,
            secret,
            profile: path,
        }
    }

    fn helper(&self) -> Command {
        let mut command = Command::new(HELPER);
        command
            .arg("--profile")
            .arg(&self.profile)
            .current_dir(&self.project);
        command
    }

    /// What `cmd` says and ends with on the helper's own pipes.
    fn piped(&self, line: &str) -> (Option<i32>, String) {
        let ran = self
            .helper()
            .args(["--", &system("cmd.exe"), "/D", "/C", line])
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let said = [ran.stdout, ran.stderr].concat();
        (
            ran.status.code(),
            String::from_utf8_lossy(&said).into_owned(),
        )
    }

    /// Runs `cmd` on a terminal.
    fn shell(&self, line: &str) -> Run {
        let mut command = self.helper();
        command.args(["--terminal", "80x25", "--", &system("cmd.exe")]);
        command.args(["/D", "/C", line]);
        Run::of(command)
    }

    /// Runs this test program on a terminal, where it plays one of the roles of
    /// [`on_the_terminal`].
    fn plays(&self, role: &str) -> Run {
        self.plays_with(role, "")
    }

    fn plays_with(&self, role: &str, link: &str) -> Run {
        Run::of(self.role(true, role, link))
    }

    /// This test program in a role, on a terminal or on the helper's own pipes.
    fn role(&self, terminal: bool, role: &str, link: &str) -> Command {
        let mut command = self.helper();
        if terminal {
            command.args(["--terminal", "80x25"]);
        }
        command
            .arg("--")
            .arg(self.home.join(PROGRAM))
            .args(["on_the_terminal", "--exact", "--nocapture"])
            .args(["--test-threads", "1"])
            .env(ROLE, role)
            .env(LINK, link);
        command
    }

    fn note(&self) -> String {
        fs::read_to_string(self.home.join("note.txt")).unwrap_or_default()
    }
}

/// One helper started as the kernel starts it: suspended, put in a job of its own, its output
/// and error in one pipe.
struct Run {
    child: Child,
    input: Option<ChildStdin>,
    tree: Option<ProcessTree>,
    drawn: Arc<(Mutex<Drawn>, Condvar)>,
}

/// What a run has written so far, and whether no more can come.
#[derive(Default)]
struct Drawn {
    bytes: Vec<u8>,
    whole: bool,
}

impl Run {
    fn of(command: Command) -> Self {
        Self::within(command, |_| ())
    }

    /// As [`Run::of`], with something done to the suspended helper before its job takes it.
    fn within(mut command: Command, first: impl FnOnce(&Child)) -> Self {
        let (mut output, both) = std::io::pipe().unwrap();
        command
            .stdin(Stdio::piped())
            .stdout(both.try_clone().unwrap())
            .stderr(both)
            .creation_flags(CREATE_SUSPENDED | CREATE_NO_WINDOW);
        let mut child = command.spawn().unwrap();
        drop(command);
        first(&child);
        let tree = Some(ProcessTree::hold(&child).unwrap());
        let input = child.stdin.take();
        let drawn = Arc::new((Mutex::new(Drawn::default()), Condvar::new()));
        let kept = drawn.clone();
        std::thread::spawn(move || {
            let mut piece = [0u8; 4096];
            while let Ok(count @ 1..) = output.read(&mut piece) {
                let mut drawn = kept.0.lock().unwrap();
                drawn.bytes.extend_from_slice(&piece[..count]);
                kept.1.notify_all();
            }
            kept.0.lock().unwrap().whole = true;
            kept.1.notify_all();
        });
        Self {
            child,
            input,
            tree,
            drawn,
        }
    }

    fn drawn(&self) -> Vec<u8> {
        self.drawn.0.lock().unwrap().bytes.clone()
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.drawn()).into_owned()
    }

    fn shows(&self, word: &str) {
        let until = Instant::now() + STEP;
        let (drawn, more) = &*self.drawn;
        let mut held = drawn.lock().unwrap();
        while !String::from_utf8_lossy(&held.bytes).contains(word) {
            let left = until.saturating_duration_since(Instant::now());
            assert!(
                !left.is_zero(),
                "{word} never came: {:?}",
                String::from_utf8_lossy(&held.bytes)
            );
            held = more.wait_timeout(held, left).unwrap().0;
        }
    }

    fn say(&mut self, bytes: &[u8]) {
        let input = self.input.as_mut().expect("the input is open");
        input.write_all(bytes).unwrap();
        input.flush().unwrap();
    }

    /// Waits for the helper to exit by itself, then for its job to count no process and for all
    /// it wrote to be read. Output: its exit code.
    fn ended(&mut self) -> Option<i32> {
        let until = Instant::now() + STEP;
        assert!(
            wait_for_exit(&self.child, until).unwrap(),
            "it never ended: {:?}",
            self.text()
        );
        let code = self.child.wait().unwrap().code();
        let tree = self.tree.as_ref().expect("the job is held");
        while tree.active_processes().unwrap() > 0 {
            assert!(Instant::now() < until, "something outlived the helper");
            std::thread::yield_now();
        }
        let (drawn, more) = &*self.drawn;
        let mut held = drawn.lock().unwrap();
        while !held.whole {
            let left = until.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "something still holds the output");
            held = more.wait_timeout(held, left).unwrap().0;
        }
        code
    }
}

fn access(path: &Path) -> String {
    let read = Command::new(system("icacls.exe"))
        .arg(path)
        .output()
        .unwrap();
    assert!(read.status.success(), "{read:?}");
    String::from_utf8_lossy(&read.stdout).into_owned()
}

#[test]
fn a_contained_program_sees_a_console_and_its_new_size() {
    let case = Case::new("crazyagent.test.terminal.size");
    let mut run = case.plays("draws");
    run.shows("drawn-ok");
    run.shows("handles-ok");
    run.shows("size-80x25");
    run.say(&frames::resize(Size::new(100, 40).unwrap()));
    run.shows("size-100x40");
    run.say(&frames::input(b"k").unwrap());
    run.shows("key-k");
    assert_eq!(run.ended(), Some(KEY_EXIT), "{:?}", run.text());
    assert!(!run.drawn().starts_with(QUESTION));
}

#[test]
fn a_program_the_contained_program_starts_draws_too() {
    let case = Case::new("crazyagent.test.terminal.below");
    let mut run = case.plays("draws");
    run.shows("below-ok");
    run.say(&frames::input(b"k").unwrap());
    assert_eq!(run.ended(), Some(KEY_EXIT), "{:?}", run.text());
}

#[test]
fn a_programs_last_words_are_drawn_and_its_exit_code_is_the_helpers() {
    let case = Case::new("crazyagent.test.terminal.last");
    let mut run = case.shell("echo last-words& exit 9");
    assert_eq!(run.ended(), Some(9), "{:?}", run.text());
    run.shows("last-words");
}

#[test]
fn a_broken_frame_ends_the_run_never_the_box() {
    let case = Case::new("crazyagent.test.terminal.broken");
    let broken: [(&[u8], &str); 4] = [
        (b"x\x01\x00k", UNKNOWN_KIND),
        (b"i\x00\x00", WRONG_LENGTH),
        (b"i\x01\x40k", WRONG_LENGTH),
        (b"s\x04\x00\x00\x00\x19\x00", WRONG_SIZE),
    ];
    for (bytes, reason) in broken {
        let mut run = case.plays("idle");
        run.shows("idle-ok");
        let before = access(&case.project);
        run.say(bytes);
        assert_eq!(run.ended(), Some(i32::from(BROKEN_EXIT)), "{bytes:?}");
        run.shows(&format!("agent ended: {reason}"));
        assert_eq!(access(&case.project), before);
    }
    let (read, said) = case.piped(&format!("type {}", plain(&case.secret)));
    assert_ne!(read, Some(0), "{said}");
    assert!(!said.contains("OWNER SECRET"), "{said}");
    let (read, said) = case.piped("type readme.txt");
    assert_eq!(read, Some(0), "{said}");
    assert!(said.contains("project readme"), "{said}");
}

#[test]
fn input_that_ends_between_frames_leaves_the_program_running_and_inside_one_ends_it() {
    let case = Case::new("crazyagent.test.terminal.cut");
    let mut whole = case.plays("beats");
    whole.shows("beat-1.");
    whole.say(&frames::resize(Size::new(90, 30).unwrap()));
    whole.input = None;
    whole.shows("size-90x30");
    let text = whole.text();
    let last = (1..=5000)
        .rev()
        .find(|beat| text.contains(&format!("beat-{beat}.")));
    whole.shows(&format!("beat-{}.", last.unwrap() + 20));
    whole.tree = None;
    whole.child.wait().unwrap();

    let mut cut = case.plays("idle");
    cut.shows("idle-ok");
    cut.say(b"i\x05\x00he");
    cut.input = None;
    assert_eq!(cut.ended(), Some(i32::from(BROKEN_EXIT)));
    cut.shows(CUT_SHORT);
}

#[test]
fn nothing_a_contained_program_prints_is_read_as_a_frame() {
    let case = Case::new("crazyagent.test.terminal.prints");
    let mut run = case.plays("prints-frames");
    run.shows("printed-all");
    run.say(&frames::input(b"k").unwrap());
    assert_eq!(run.ended(), Some(KEY_EXIT), "{:?}", run.text());
    run.shows("still-80x25");
}

#[test]
fn a_terminal_run_starts_no_program_planted_in_its_folder() {
    let case = Case::new("crazyagent.test.terminal.planted");
    fs::write(
        case.project.join("planted.cmd"),
        "@echo it-ran\r\n@exit /b 0\r\n",
    )
    .unwrap();
    let (code, said) = case.piped("planted");
    assert!(
        code == Some(0) && said.contains("it-ran"),
        "{code:?} {said}"
    );
    let mut run = case.shell("planted");
    assert_ne!(run.ended(), Some(0), "{:?}", run.text());
    assert!(!run.text().contains("it-ran"), "{:?}", run.text());
}

/// Both ways a run is stopped: its job is ended, or the helper alone is killed.
#[test]
fn the_consoles_host_ends_with_the_helpers_job() {
    let case = Case::new("crazyagent.test.terminal.host");
    for whole in [true, false] {
        let mut run = case.plays("idle");
        run.shows("idle-ok");
        let below = all_below(run.child.id());
        let hosts = below.iter().filter(|(_, name)| name == "conhost.exe");
        assert!(hosts.count() >= 1, "{below:?}");
        assert!(below.iter().any(|(_, name)| name == PROGRAM), "{below:?}");
        let held: Vec<(String, OwnedHandle)> = below
            .into_iter()
            .map(|(pid, name)| (name, opened(pid)))
            .collect();
        let tree = run.tree.take();
        if whole {
            drop(tree);
        } else {
            run.child.kill().unwrap();
        }
        for (name, process) in &held {
            assert!(gone(process, STEP), "{name} still runs");
        }
        run.child.wait().unwrap();
    }
}

/// Prints what Windows answers a contained program that asks its console's host for more than
/// drawing. The answers are Windows' own; only what the app relies on is asserted.
#[test]
fn what_the_consoles_host_does_for_a_contained_program() {
    let case = Case::new("crazyagent.test.terminal.asks");
    let mut run = case.plays("asks");
    let code = run.ended();
    let drawn = run.drawn();
    let holds = |bytes: &[u8]| drawn.windows(bytes.len()).any(|part| part == bytes);
    for line in case.note().lines() {
        println!("MEASURE asks {line}");
    }
    println!(
        "MEASURE asks printed-clipboard-reaches-the-host={} title-clipboard-reaches-the-host={} title-reaches-the-host={}",
        holds(b"\x1b]52;c;UFJJTlQ="),
        holds(b"\x1b]52;c;VElUTEU="),
        holds(b"title-probe")
    );
    println!(
        "MEASURE asks start-of-screen={:?}",
        String::from_utf8_lossy(&drawn[..drawn.len().min(60)])
    );
    assert_eq!(code, Some(0), "{:?}", run.text());
    assert!(case.note().contains("asked-all"), "{}", case.note());
    assert!(!holds(b"\x1b]52;c;VElUTEU="), "a title is never a sequence");
}

/// A console's host reads the shortcut a program's start names as its title, as the user. A
/// named pipe stands for the shortcut, so any look at it is seen, one from inside a container
/// too. Two controls show that: the start with a window's console, and the program in the box
/// that opens the pipe itself at its end. The box is given the pipe's whole name, as a plain one
/// leads a program there to the box's own pipes.
#[test]
fn a_terminals_host_opens_no_shortcut_a_program_names() {
    let case = Case::new("crazyagent.test.terminal.link");
    let looked = |way: &str, last: Option<&str>, start: &dyn Fn(&str)| {
        let name = format!(r"\\.\pipe\crazyagent-link-{}-{way}", std::process::id());
        let seen = watched(&name);
        start(&name);
        let mut looks: Vec<Look> = seen.try_iter().collect();
        while let Some(last) = last
            && looks.last().is_none_or(|look| look.who != last)
        {
            looks.push(seen.recv_timeout(STEP).expect("the last look is seen"));
        }
        println!("MEASURE link {way} looks={} by={looks:?}", looks.len());
        looks
    };
    let window = looked("window", Some("conhost.exe"), &|name| {
        assert_eq!(shortcut_run(name, None), LINK_EXIT);
    });
    let terminal = looked("terminal", None, &|name| {
        let (_input, output, console) = pseudo_console();
        std::thread::spawn(move || {
            let mut output = output;
            let _ = std::io::copy(&mut output, &mut std::io::sink());
        });
        assert_eq!(shortcut_run(name, Some(console)), LINK_EXIT);
        // SAFETY: the console is live and nothing uses it after this call.
        unsafe { ClosePseudoConsole(console) };
    });
    let boxed = looked("box", Some(PROGRAM), &|name| {
        let whole = name.replace(r"\\.\pipe", r"\\.\GLOBALROOT\Device\NamedPipe");
        let mut run = case.plays_with("new-console", &whole);
        let code = run.ended();
        println!("MEASURE link box exit={code:?} {}", case.note().trim());
        assert_eq!(code, Some(0), "{:?}", run.text());
        let ran = format!("start={LINK_EXIT}");
        assert!(case.note().contains(&ran), "it never ran: {}", case.note());
    });
    let all_run_contained = |looks: &[Look], contained: bool| {
        looks.iter().all(|look| look.contained == Some(contained))
    };
    assert!(all_run_contained(&window, false), "{window:?}");
    assert!(terminal.is_empty(), "{terminal:?}");
    assert!(all_run_contained(&boxed, true), "{boxed:?}");
}

/// The program the rows above start on a terminal, playing the role its environment names; in
/// a normal test run it does nothing.
#[test]
fn on_the_terminal() {
    match std::env::var(ROLE).as_deref() {
        Ok("draws") => draws(false),
        Ok("beats") => draws(true),
        Ok("idle") => {
            println!("\r\nidle-ok");
            let read = std::io::stdin().read_line(&mut String::new());
            panic!("nothing was typed, yet {read:?}");
        }
        Ok("prints-frames") => {
            let mut output = console("CONOUT$");
            output
                .write_all(b"s\x04\x00\x0a\x00\x0a\x00x\x01\x00k")
                .unwrap();
            println!("\r\nprinted-all");
            let input = console("CONIN$");
            let until = Instant::now() + STAY;
            while key(&input).is_none() {
                assert!(Instant::now() < until, "no key came");
            }
            let (cols, rows) = size_of_console(&output);
            println!("\r\nstill-{cols}x{rows}");
            std::process::exit(KEY_EXIT);
        }
        Ok("asks") => asks(),
        Ok("new-console") => {
            let link = std::env::var(LINK).unwrap();
            note(&format!("start={}", shortcut_run(&link, None)));
            looks_itself(&link);
            std::process::exit(0);
        }
        Ok(role) => assert!(hosts::plays(role), "unknown role {role}"),
        Err(_) => {}
    }
}

/// Draws, starts a program that draws, then says each new size until the key `k` ends it, and
/// on request that it still runs.
fn draws(beats: bool) {
    println!("\r\ndrawn-ok");
    let console_handle = |which| {
        let mut mode = 0;
        // SAFETY: a handle that is no console only makes the second call fail.
        unsafe { GetConsoleMode(GetStdHandle(which), &mut mode) != 0 }
    };
    if [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE]
        .into_iter()
        .all(console_handle)
    {
        println!("handles-ok");
    }
    let below = Command::new(system("cmd.exe"))
        .args(["/D", "/C", "echo below-ok"])
        .status();
    println!("below={below:?}");
    let (input, output) = (console("CONIN$"), console("CONOUT$"));
    // SAFETY: the handle is a live console input.
    unsafe { SetConsoleMode(input.as_raw_handle(), ENABLE_WINDOW_INPUT) };
    let mut known = (0, 0);
    let until = Instant::now() + STAY;
    let mut beat = 0;
    while Instant::now() < until {
        if beats {
            beat += 1;
            println!("beat-{beat}.");
        }
        let now = size_of_console(&output);
        if now != known {
            known = now;
            println!("\r\nsize-{}x{}", now.0, now.1);
        }
        if key(&input) == Some(b'k' as u16) {
            println!("\r\nkey-k");
            std::process::exit(KEY_EXIT);
        }
    }
    std::process::exit(4);
}

fn console(name: &str) -> File {
    OpenOptions::new()
        .read(true)
        .write(true)
        .open(name)
        .unwrap()
}

fn size_of_console(output: &File) -> (i16, i16) {
    let mut info = CONSOLE_SCREEN_BUFFER_INFO::default();
    // SAFETY: the handle is a live console output and the structure outlives the call.
    let read = unsafe { GetConsoleScreenBufferInfo(output.as_raw_handle(), &mut info) };
    assert_ne!(read, 0, "{}", std::io::Error::last_os_error());
    let window = info.srWindow;
    (
        window.Right - window.Left + 1,
        window.Bottom - window.Top + 1,
    )
}

/// The character of the next key pressed, none when a short wait brings none.
fn key(input: &File) -> Option<u16> {
    let handle = input.as_raw_handle();
    // SAFETY: the handle is a live console input.
    if unsafe { WaitForSingleObject(handle, PAUSE.as_millis() as u32) } != WAIT_OBJECT_0 {
        return None;
    }
    let mut record = INPUT_RECORD::default();
    let mut count = 0;
    // SAFETY: one record is asked for and one fits; the wait said one is there.
    let read = unsafe { ReadConsoleInputW(handle, &mut record, 1, &mut count) };
    if read == 0 || count == 0 || u32::from(record.EventType) != KEY_EVENT {
        return None;
    }
    // SAFETY: the record says it holds a key event, and every bit pattern is a valid number.
    let (down, unit) = unsafe {
        let key = record.Event.KeyEvent;
        (key.bKeyDown, key.uChar.UnicodeChar)
    };
    (down != 0).then_some(unit)
}

fn note(line: &str) {
    let folder = std::env::current_exe().unwrap();
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(folder.with_file_name("note.txt"))
        .unwrap();
    writeln!(file, "{line}").unwrap();
}

/// Asks the console's host for one thing after another and notes each answer.
fn asks() {
    let (input, mut output) = (console("CONIN$"), console("CONOUT$"));
    let answer = |name: &str, done: i32| {
        // SAFETY: the call only reads this thread's own error value.
        let code = unsafe { GetLastError() };
        let told = if done != 0 {
            "yes".into()
        } else {
            format!("error-{code}")
        };
        note(&format!("{name}={told}"));
    };
    output
        .write_all(b"\x1b]52;c;UFJJTlQ=\x07printed\r\n")
        .unwrap();
    let typed = INPUT_RECORD {
        EventType: KEY_EVENT as u16,
        Event: INPUT_RECORD_0 {
            KeyEvent: KEY_EVENT_RECORD {
                bKeyDown: 1,
                wRepeatCount: 1,
                ..Default::default()
            },
        },
    };
    let mut count = 0;
    // SAFETY: the handle is a live console input and one record is given.
    let done = unsafe { WriteConsoleInputW(input.as_raw_handle(), &typed, 1, &mut count) };
    answer("types-into-its-own-input", done);
    let mut cell = CHAR_INFO::default();
    let mut region = SMALL_RECT::default();
    let one = COORD { X: 1, Y: 1 };
    // SAFETY: the handle is a live console output and one cell is asked for and fits.
    let done = unsafe {
        ReadConsoleOutputW(
            output.as_raw_handle(),
            &mut cell,
            one,
            COORD { X: 0, Y: 0 },
            &mut region,
        )
    };
    answer("reads-its-own-screen", done);
    let title = wide("title-probe\u{1b}]52;c;VElUTEU=\u{7}");
    // SAFETY: the title ends with a zero.
    let done = unsafe { SetConsoleTitleW(title.as_ptr()) };
    answer("sets-a-title", done);
    let mut font = CONSOLE_FONT_INFOEX {
        cbSize: size_of::<CONSOLE_FONT_INFOEX>() as u32,
        dwFontSize: COORD { X: 8, Y: 16 },
        FontWeight: 400,
        ..Default::default()
    };
    for (place, unit) in font
        .FaceName
        .iter_mut()
        .zip(r"\\.\C:\no-font".encode_utf16())
    {
        *place = unit;
    }
    // SAFETY: the handle is a live console output and the structure carries its own size.
    let done = unsafe { SetCurrentConsoleFontEx(output.as_raw_handle(), 0, &font) };
    answer("names-a-font", done);
    // SAFETY: the call takes nothing.
    let window = unsafe { GetConsoleWindow() };
    note(&format!("window={}", !window.is_null()));
    let mut pids = [0u32; 16];
    // SAFETY: the list has room for the count passed.
    let count = unsafe { GetConsoleProcessList(pids.as_mut_ptr(), pids.len() as u32) };
    note(&format!("programs-on-the-console={count}"));
    hosts::asks_more();
    // SAFETY: the call takes nothing; this program draws no more after it.
    let done = unsafe { FreeConsole() };
    answer("leaves-the-console", done);
    // SAFETY: the call takes a plain value.
    let done = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
    answer("joins-the-helpers-console", done);
    note("asked-all");
    std::process::exit(0);
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// The processes `parent` started, or every process for none: number and program name each.
fn processes(parent: Option<u32>) -> Vec<(u32, String)> {
    // SAFETY: the call takes plain values.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    assert_ne!(snapshot, INVALID_HANDLE_VALUE);
    // SAFETY: the snapshot is new and owned here alone.
    let snapshot = unsafe { OwnedHandle::from_raw_handle(snapshot) };
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut found = Vec::new();
    // SAFETY: the snapshot is live and the entry carries its own size.
    let mut more = unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut entry) };
    while more != 0 {
        if parent.is_none_or(|parent| entry.th32ParentProcessID == parent) {
            let end = entry.szExeFile.iter().position(|unit| *unit == 0);
            let name = &entry.szExeFile[..end.unwrap_or(entry.szExeFile.len())];
            found.push((entry.th32ProcessID, String::from_utf16_lossy(name)));
        }
        // SAFETY: as for the first entry.
        more = unsafe { Process32NextW(snapshot.as_raw_handle(), &mut entry) };
    }
    found
}

fn children(parent: u32) -> Vec<(u32, String)> {
    processes(Some(parent))
}

/// The processes `parent` started, the ones those started, and so on.
fn all_below(parent: u32) -> Vec<(u32, String)> {
    let mut found = children(parent);
    let mut at = 0;
    while at < found.len() {
        let next = children(found[at].0);
        found.extend(next);
        at += 1;
    }
    found
}

fn opened(pid: u32) -> OwnedHandle {
    // SAFETY: the call takes plain values.
    let process = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    assert!(!process.is_null(), "{}", std::io::Error::last_os_error());
    // SAFETY: the handle is new and owned here alone.
    unsafe { OwnedHandle::from_raw_handle(process) }
}

fn gone(process: &OwnedHandle, limit: Duration) -> bool {
    // SAFETY: the handle is live and was opened for waiting.
    unsafe {
        WaitForSingleObject(process.as_raw_handle(), limit.as_millis() as u32) == WAIT_OBJECT_0
    }
}

/// Opens the pipe that stands for a shortcut and holds it until the watch has seen this
/// program, waiting while another program's look is still being noted.
fn looks_itself(link: &str) {
    let until = Instant::now() + STEP;
    let mut pipe = loop {
        match OpenOptions::new().read(true).write(true).open(link) {
            Ok(pipe) => break pipe,
            Err(error) => assert!(Instant::now() < until, "{error}"),
        }
        std::thread::yield_now();
    };
    let _ = pipe.read(&mut [0u8; 1]);
}

/// One program's look at a watched pipe: its name, and whether it runs as a container, none
/// when it was gone before it could be asked.
#[derive(Debug)]
struct Look {
    who: String,
    contained: Option<bool>,
}

/// Makes a named pipe any program may open and tells, for each that does, which one that was.
fn watched(name: &str) -> Receiver<Look> {
    let name = wide(name);
    let rules = wide(OPEN_TO_ALL);
    let mut descriptor = null_mut();
    // SAFETY: the text ends with a zero; the descriptor made lives as long as this program.
    let made = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            rules.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            null_mut(),
        )
    };
    assert_ne!(made, 0, "{}", std::io::Error::last_os_error());
    let security = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor,
        bInheritHandle: 0,
    };
    // SAFETY: the name ends with a zero, and the security attributes are alive here.
    let pipe = unsafe {
        CreateNamedPipeW(
            name.as_ptr(),
            PIPE_ACCESS_DUPLEX,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
            1,
            512,
            512,
            0,
            &security,
        )
    };
    assert_ne!(pipe, INVALID_HANDLE_VALUE);
    // SAFETY: the pipe is new and owned here alone.
    let pipe = unsafe { OwnedHandle::from_raw_handle(pipe) };
    let (tell, seen) = channel();
    std::thread::spawn(move || {
        loop {
            let handle: HANDLE = pipe.as_raw_handle();
            // SAFETY: the pipe is live and made for waiting calls.
            let came = unsafe { ConnectNamedPipe(handle, null_mut()) };
            // SAFETY: the call only reads this thread's own error value.
            if came == 0 && unsafe { GetLastError() } != ERROR_PIPE_CONNECTED {
                let _ = tell.send(Look {
                    who: format!("error-{}", std::io::Error::last_os_error()),
                    contained: Some(false),
                });
                return;
            }
            let mut pid = 0;
            // SAFETY: the pipe is live and the number outlives the call.
            unsafe { GetNamedPipeClientProcessId(handle, &mut pid) };
            let contained = hosts::runs_contained(pid);
            let who = processes(None).into_iter().find(|(it, _)| *it == pid);
            let look = Look {
                who: who.map_or_else(|| format!("{pid}"), |(_, name)| name),
                contained,
            };
            if tell.send(look).is_err() {
                return;
            }
            // SAFETY: the pipe is live.
            unsafe { DisconnectNamedPipe(handle) };
        }
    });
    seen
}

fn pseudo_console() -> (std::io::PipeWriter, std::io::PipeReader, HPCON) {
    let (typed, input) = std::io::pipe().unwrap();
    let (output, drawn) = std::io::pipe().unwrap();
    let mut console: HPCON = 0;
    // SAFETY: both pipe ends are live for the call, which duplicates them.
    let made = unsafe {
        CreatePseudoConsole(
            COORD { X: 80, Y: 25 },
            typed.as_raw_handle(),
            drawn.as_raw_handle(),
            0,
            &mut console,
        )
    };
    assert!(made >= 0, "0x{made:08X}");
    (input, output, console)
}

/// Runs `cmd` for a few seconds, saying it was started from the shortcut `link`: on the pseudo console given, or
/// with a hidden window of its own. Its console's host looks at a shortcut before the program
/// runs, so any look came before this returns. Output: its exit code, or why it has none.
fn shortcut_run(link: &str, console: Option<HPCON>) -> String {
    let program = wide(&system("cmd.exe"));
    let mut line = wide("cmd.exe /D /C ping -n 3 127.0.0.1 >nul & exit 5");
    let mut title = wide(link);
    let mut startup = STARTUPINFOEXW::default();
    startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    startup.StartupInfo.lpTitle = title.as_mut_ptr();
    startup.StartupInfo.dwFlags = STARTF_TITLEISLINKNAME | STARTF_USESHOWWINDOW;
    let mut size = 0usize;
    // SAFETY: a null list asks only for the size.
    unsafe { InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut size) };
    let mut list = vec![0usize; size.div_ceil(size_of::<usize>()).max(1)];
    startup.lpAttributeList = list.as_mut_ptr().cast();
    // SAFETY: the buffer holds the size Windows asked for and does not move while in use.
    let ready =
        unsafe { InitializeProcThreadAttributeList(startup.lpAttributeList, 1, 0, &mut size) };
    assert_ne!(ready, 0);
    let mut flags = EXTENDED_STARTUPINFO_PRESENT;
    if let Some(console) = console {
        // SAFETY: the list is ready; for this attribute the value is the console itself.
        let set = unsafe {
            UpdateProcThreadAttribute(
                startup.lpAttributeList,
                0,
                PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
                console as *const c_void,
                size_of::<HPCON>(),
                null_mut(),
                null(),
            )
        };
        assert_ne!(set, 0);
    } else {
        flags |= CREATE_NEW_CONSOLE;
    }
    let mut made = PROCESS_INFORMATION::default();
    // SAFETY: every text ends with a zero and the line is writable; the startup structure
    // carries its extended size, and everything it names is alive here.
    let created = unsafe {
        CreateProcessW(
            program.as_ptr(),
            line.as_mut_ptr(),
            null(),
            null(),
            0,
            flags,
            null(),
            null(),
            (&raw const startup).cast(),
            &mut made,
        )
    };
    if created == 0 {
        return format!("error-{}", std::io::Error::last_os_error());
    }
    // SAFETY: both handles are new and owned here alone.
    let (process, _thread) = unsafe {
        (
            OwnedHandle::from_raw_handle(made.hProcess),
            OwnedHandle::from_raw_handle(made.hThread),
        )
    };
    let mut code = 0;
    // SAFETY: the handle is live and the code outlives the call.
    if !gone(&process, STEP) || unsafe { GetExitCodeProcess(made.hProcess, &mut code) } == 0 {
        return "stuck".into();
    }
    format!("exit-{code:#x}")
}
