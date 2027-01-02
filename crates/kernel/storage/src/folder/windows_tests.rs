use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead as _, BufReader, Write as _};
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

use crazyagent_win_sandbox::dacl;
use crazyagent_win_sandbox::private;

use super::windows::{BETWEEN, ENTRIES_AT_ONCE, STEP_WAIT, TRIES};
use super::*;

/// Folders of many entries, and writes a look may not see.
mod listing_rows;

/// How long one try waits for a program that does not answer.
const ANSWER_WAIT: Duration = Duration::from_millis(500);
const SHARE_READ: u32 = 0x1;
const SHARE_ALL: u32 = 0x7;
const LOW: u32 = 0x1000;
const FOLDERS_TOO: u32 = 0x0200_0000;

/// A folder of its own for one row, held open.
struct Case {
    top: tempfile::TempDir,
    below: Below,
}

impl Case {
    fn new() -> Self {
        let top = tempfile::tempdir().expect("a folder");
        let below = Below::open(top.path()).expect("open");
        Self { top, below }
    }

    fn at(&self, name: &str) -> PathBuf {
        self.top.path().join(name.replace('/', "\\"))
    }

    fn write(&self, name: &str, text: &str) -> PathBuf {
        let path = self.at(name);
        fs::create_dir_all(path.parent().expect("a folder")).expect("made");
        fs::write(&path, text).expect("written");
        path
    }

    fn text(&self, name: &str) -> String {
        fs::read_to_string(self.at(name)).expect("read")
    }

    fn mark(&self, name: &str) -> Mark {
        match self.below.stood(name.as_bytes()).expect("looked at") {
            Stood::Thing(mark) => mark,
            other => panic!("{name}: {other:?}"),
        }
    }

    fn nothing(&self, name: &str) -> bool {
        self.below.stood(name.as_bytes()).expect("looked at") == Stood::Nothing
    }
}

/// Runs one of Windows' own programs and requires it to succeed.
pub(crate) fn ran(program: &str, args: &[&str]) -> String {
    let done = Command::new(program).args(args).output().expect(program);
    let said = String::from_utf8_lossy(&done.stdout).into_owned();
    let error = String::from_utf8_lossy(&done.stderr);
    assert!(done.status.success(), "{program} {args:?}: {said} {error}");
    said
}

pub(crate) fn text(path: &Path) -> &str {
    path.to_str().expect("text")
}

/// The short name the disk gave a file or folder with a longer one.
fn short(path: &Path) -> String {
    let mut asked = Command::new("cmd");
    asked.raw_arg(format!(
        "/d /c for %I in (\"{}\") do @echo %~snxI",
        text(path)
    ));
    let told = asked.output().expect("cmd runs");
    let name = String::from_utf8(told.stdout).expect("text");
    let name = name.trim().to_owned();
    assert!(name.contains('~'), "{path:?} has no short name: {name:?}");
    name
}

/// Another program that has a file open and lets others only read it, until it is dropped.
struct Holder(Child);

impl Holder {
    fn of(file: &Path) -> Self {
        let held = format!(
            "$f = [IO.File]::Open('{}', 'Open', 'Read', 'Read'); [Console]::Out.WriteLine('held'); \
             [Console]::In.ReadLine(); $f.Close()",
            text(file)
        );
        let mut child = Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", &held])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("powershell runs");
        let mut said = String::new();
        BufReader::new(child.stdout.as_mut().expect("its output"))
            .read_line(&mut said)
            .expect("it answers");
        assert_eq!(said.trim(), "held");
        Self(child)
    }

    fn let_go(mut self) {
        let mut input = self.0.stdin.take().expect("its input");
        input.write_all(b"\r\n").expect("told");
        drop(input);
        assert!(self.0.wait().expect("it ends").success());
    }
}

/// Holds a file or folder open in this process as a program does that lets others do only
/// `share`.
fn held(file: &Path, share: u32) -> File {
    let mut options = OpenOptions::new();
    options.read(true).share_mode(share);
    options.custom_flags(FOLDERS_TOO);
    options.open(file).expect("held")
}

/// Requires a file held with nothing shared to be closed to this account, for an open with the flag
/// that opens folders too and for one without. Input: the file.
fn keeps_this_account_out(file: &Path) {
    let another = |flags| {
        let mut options = OpenOptions::new();
        options.read(true).share_mode(SHARE_ALL).custom_flags(flags);
        options
            .open(file)
            .err()
            .and_then(|error| error.raw_os_error())
    };
    let kept_out = [another(0), another(FOLDERS_TOO)];
    assert_eq!(
        kept_out,
        [Some(32); 2],
        "the hold itself keeps nobody out; when only the second open passes, this process has the \
         right to back files up switched on, as an administrator's from Git's shell has, and the \
         row belongs to an ordinary user"
    );
}

fn stopped_at<T: std::fmt::Debug>(done: io::Result<T>, path: &str, open: bool) {
    let error = done.expect_err(path);
    let stopped = Stopped::of(&error).unwrap_or_else(|| panic!("{path}: {error:?}"));
    assert_eq!(String::from_utf8_lossy(stopped.path()), path);
    assert_eq!(stopped.is_open(), open, "{error}");
    assert!(error.to_string().contains(path), "{error}");
}

fn kind<T: std::fmt::Debug>(done: io::Result<T>) -> ErrorKind {
    done.expect_err("refused").kind()
}

#[test]
fn a_file_held_open_by_another_program_stops_the_step_and_nothing_is_lost() {
    let case = Case::new();
    let theirs = case.write("src/theirs.txt", "the owner's");
    case.write("next.txt", "the agent's");
    case.below.make(b"older", |_| None).expect("made");
    let before = case.mark("src/theirs.txt");
    let holder = Holder::of(&theirs);

    let moved = || {
        case.below
            .rename(b"src/theirs.txt", &case.below, b"older/theirs.txt")
    };
    stopped_at(moved(), "src/theirs.txt", true);
    stopped_at(
        case.below.remove_own(b"src/theirs.txt"),
        "src/theirs.txt",
        true,
    );
    let replaced = case.below.replace(b"next.txt", b"src/theirs.txt");
    let error = replaced.expect_err("held");
    assert_eq!(
        Stopped::of(&error).map(Stopped::path),
        Some(b"src/theirs.txt".as_slice())
    );
    assert_eq!(case.mark("src/theirs.txt"), before);
    assert_eq!(case.text("src/theirs.txt"), "the owner's");
    assert_eq!(case.text("next.txt"), "the agent's");
    assert!(case.nothing("older/theirs.txt"));

    holder.let_go();
    moved().expect("moved once the other program is done");
    assert_eq!(case.mark("older/theirs.txt"), before);
    assert!(case.nothing("src/theirs.txt"));
}

/// Another program that has a lock of a kind on a file or folder and never gives it back when
/// Windows asks for it, until it is dropped.
struct Locked {
    child: Child,
    says: BufReader<ChildStdout>,
}

impl Locked {
    fn of(file: &Path, kind: &str) -> Self {
        let script = tempfile::Builder::new().suffix(".ps1").tempfile();
        let script = script.expect("a script").into_temp_path();
        fs::write(&script, include_str!("windows_lock.ps1")).expect("written");
        let mut child = Command::new("powershell")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
            ])
            .args(["-File", text(&script), text(file), kind])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("powershell runs");
        let says = BufReader::new(child.stdout.take().expect("its output"));
        let mut locked = Self { child, says };
        assert_eq!(locked.said(), "held", "{kind}");
        locked
    }

    fn said(&mut self) -> String {
        let mut said = String::new();
        self.says.read_line(&mut said).expect("it answers");
        said.trim().to_owned()
    }

    /// Ends the program, which must have been asked for its lock by then.
    fn end(mut self) {
        let mut input = self.child.stdin.take().expect("its input");
        input.write_all(b"\r\n").expect("told");
        drop(input);
        assert_eq!(self.said(), "asked");
        assert!(self.child.wait().expect("it ends").success());
    }
}

/// What a step gave. It waited out its time once when another program stopped it and never
/// otherwise, and its tries, each counted as no longer than a try may wait, come to no more than
/// the time of one step and one try. A machine too busy to run them in time changes neither.
#[track_caller]
fn in_time<T>(step: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    TRIES.take();
    let given = step();
    let tries = TRIES.take();
    let one_try = BETWEEN + ANSWER_WAIT;
    let waited: Duration = tries.iter().map(|tried| tried.took.min(one_try)).sum();
    assert!(waited <= STEP_WAIT + one_try, "{waited:?} {tries:?}");
    let stopped = given.as_ref().err().and_then(Stopped::of).is_some();
    let waited_out = tries.iter().filter(|tried| tried.last).count();
    assert_eq!(waited_out, usize::from(stopped), "{tries:?}");
    given
}

fn a_lock_never_given_back_stops_each_step(kind: &str) {
    let case = Case::new();
    let theirs = case.write("in/theirs.txt", "theirs");
    case.write("next.txt", "ours");
    let before = case.mark("in/theirs.txt");
    let locked = Locked::of(&theirs, kind);
    let below = &case.below;
    let path = "in/theirs.txt";
    let name = path.as_bytes();

    assert_eq!(in_time(|| Ok(case.mark(path))).expect("looked at"), before);
    let read = in_time(|| below.file(name));
    if kind == "shared" {
        assert!(read.expect("a shared lock lets others read").is_some());
    } else {
        stopped_at(read, path, true);
    }
    let moved = in_time(|| below.rename(name, below, b"moved.txt"));
    stopped_at(moved, path, true);
    stopped_at(in_time(|| below.remove_own(name)), path, true);
    let listed = in_time(|| below.list_again(name, before));
    if kind != "shared" || listed.is_err() {
        stopped_at(listed, path, true);
    }
    let put_over = in_time(|| below.replace(name, b"next.txt"));
    let error = put_over.expect_err("locked");
    assert!(Stopped::of(&error).is_some(), "{error:?}");
    if kind != "shared" {
        let replaced = in_time(|| below.replace(b"next.txt", name));
        let error = replaced.expect_err("locked");
        assert!(Stopped::of(&error).is_some(), "{error:?}");
    }
    let everything = in_time(|| below.remove_all_own(b"in"));
    let error = everything.expect_err("locked");
    assert!(Stopped::of(&error).is_some(), "{error:?}");
    assert_eq!(case.mark(path), before);
    assert_eq!(
        (case.text("next.txt"), case.nothing("moved.txt")),
        ("ours".into(), true)
    );

    locked.end();
    assert_eq!(case.text(path), "theirs");
    below.rename(name, below, b"moved.txt").expect("moved");
    assert_eq!(case.mark("moved.txt"), before);
}

#[test]
fn a_batch_lock_never_given_back_stops_each_step_in_its_time() {
    a_lock_never_given_back_stops_each_step("batch");
}

#[test]
fn a_read_write_handle_lock_never_given_back_stops_each_step_in_its_time() {
    a_lock_never_given_back_stops_each_step("whole");
}

#[test]
fn a_shared_lock_never_given_back_stops_each_step_in_its_time() {
    a_lock_never_given_back_stops_each_step("shared");
}

#[test]
fn a_lock_on_a_folder_never_given_back_stops_its_move_in_its_time() {
    let case = Case::new();
    case.write("in/a.txt", "a");
    let locked = Locked::of(&case.at("in"), "shared");
    let below = &case.below;
    let moved = in_time(|| below.rename(b"in", below, b"out"));
    let error = moved.expect_err("locked");
    let stopped = Stopped::of(&error).unwrap_or_else(|| panic!("{error:?}"));
    assert_eq!(stopped.path(), b"in");
    assert_eq!(case.text("in/a.txt"), "a");
    locked.end();
    below.rename(b"in", below, b"out").expect("moved");
    assert_eq!(case.text("out/a.txt"), "a");
}

#[test]
fn a_file_the_owner_may_not_remove_is_refused_at_once() {
    let case = Case::new();
    let file = case.write("kept/a.txt", "a");
    let folder = case.at("kept");
    ran("icacls", &[text(&folder), "/deny", "*S-1-1-0:(DC)"]);
    ran("icacls", &[text(&file), "/deny", "*S-1-1-0:(DE)"]);
    assert_eq!(case.text("kept/a.txt"), "a");
    let opened = case.below.file(b"kept/a.txt").expect("opened");
    drop(opened.expect("a file"));
    let began = Instant::now();
    for refused in [
        case.below.remove_own(b"kept/a.txt"),
        case.below.rename(b"kept/a.txt", &case.below, b"b.txt"),
    ] {
        let error = refused.expect_err("not allowed");
        assert_eq!(error.kind(), ErrorKind::PermissionDenied);
        assert!(Stopped::of(&error).is_none(), "{error}");
    }
    let took = began.elapsed();
    assert!(took < Duration::from_secs(1), "{took:?}");
    assert_eq!(case.text("kept/a.txt"), "a");
    assert!(case.nothing("b.txt"));
    ran("icacls", &[text(&folder), "/reset", "/t"]);
    let moved = case.below.rename(b"kept/a.txt", &case.below, b"b.txt");
    moved.expect("moved once allowed");
    case.below
        .remove_own(b"b.txt")
        .expect("removed once allowed");
    assert!(case.nothing("b.txt"));
}

#[test]
fn a_file_let_go_within_the_wait_is_moved() {
    let case = Case::new();
    let file = case.write("a.txt", "a");
    let handle = held(&file, SHARE_READ);
    let below = &case.below;
    let (done, moved) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        scope.spawn(move || done.send(below.rename(b"a.txt", below, b"b.txt")));
        let early = moved.recv_timeout(Duration::from_millis(200));
        assert!(early.is_err(), "it did not wait: {early:?}");
        drop(handle);
        moved.recv().expect("ended").expect("moved");
    });
    assert_eq!(case.text("b.txt"), "a");
}

#[test]
fn a_folder_with_an_open_file_in_it_stops_the_step_and_nothing_is_lost() {
    let case = Case::new();
    let inner = case.write("folder/in/open.txt", "open");
    let handle = held(&inner, SHARE_READ);
    let moved = || case.below.rename(b"folder", &case.below, b"other");
    let error = moved().expect_err("held");
    let stopped = Stopped::of(&error).unwrap_or_else(|| panic!("{error:?}"));
    assert_eq!(stopped.path(), b"folder");
    assert_eq!(case.text("folder/in/open.txt"), "open");
    assert!(case.nothing("other"));
    drop(handle);
    moved().expect("moved");
    assert_eq!(case.text("other/in/open.txt"), "open");
}

#[test]
fn waiting_for_held_files_ends_for_all_steps_together() {
    let case = Case::new();
    let handles: Vec<File> = (0..12)
        .map(|at| held(&case.write(&format!("{at}.txt"), "held"), SHARE_READ))
        .collect();
    let began = Instant::now();
    for at in 0..handles.len() {
        let name = format!("{at}.txt");
        stopped_at(case.below.remove_own(name.as_bytes()), &name, true);
    }
    let took = began.elapsed();
    assert!(took.as_secs() < 20, "{took:?}");
    assert_eq!(case.below.names(b"").expect("listed").len(), handles.len());
}

#[test]
fn a_disk_told_to_lack_the_one_step_rename_moves_nothing() {
    let case = Case::new();
    case.write("a.txt", "a");
    let refused = lacking(&[Step::RenameNew], || {
        case.below.rename(b"a.txt", &case.below, b"b.txt")
    });
    assert_eq!(kind(refused), ErrorKind::Unsupported);
    assert_eq!(case.text("a.txt"), "a");
    assert!(case.nothing("b.txt"));
}

#[test]
fn a_file_kept_from_every_reader_is_named_and_can_still_be_looked_at() {
    let case = Case::new();
    let file = case.write("alone.txt", "alone");
    let handle = held(&file, 0);
    keeps_this_account_out(&file);
    stopped_at(case.below.file(b"alone.txt"), "alone.txt", true);
    assert_eq!(case.mark("alone.txt").size(), 5);
    drop(handle);
    assert!(case.below.file(b"alone.txt").expect("opened").is_some());
}

#[test]
fn a_name_in_another_case_is_the_same_file_under_the_disks_name() {
    let case = Case::new();
    case.write("Docs/ReadMe.md", "one");
    case.write("other.md", "two");
    let below = &case.below;
    assert!(
        case.mark("docs/README.md")
            .one_file(&case.mark("Docs/ReadMe.md"))
    );
    let mut names = Names::default();
    let real = |names: &mut Names, path: &[u8]| names.real(below, path).expect("listed");
    assert_eq!(real(&mut names, b"docs/README.MD"), b"ReadMe.md");
    assert_eq!(real(&mut names, b"DOCS"), b"Docs");
    let taken = below.rename(b"other.md", below, b"docs/README.MD");
    assert_eq!(kind(taken), ErrorKind::AlreadyExists);
    assert_eq!(case.text("Docs/ReadMe.md"), "one");
    assert_eq!(case.text("other.md"), "two");
}

#[test]
fn a_short_name_is_refused_and_its_file_stays() {
    let case = Case::new();
    let long = case.write("a long folder/a long name.txt", "long");
    let (file, folder) = (short(&long), short(&case.at("a long folder")));
    assert_eq!(case.text(&format!("{folder}/{file}")), "long");
    let below = &case.below;
    for path in [
        format!("a long folder/{file}"),
        format!("{folder}/a long name.txt"),
        format!("{folder}/{file}").to_lowercase(),
    ] {
        let path = path.as_bytes();
        assert_eq!(kind(below.stood(path)), ErrorKind::InvalidInput);
        assert_eq!(kind(below.file(path)), ErrorKind::InvalidInput);
        assert_eq!(kind(below.remove_own(path)), ErrorKind::InvalidInput);
        assert_eq!(
            kind(below.rename(path, below, b"moved")),
            ErrorKind::InvalidInput
        );
    }
    let new = format!("{folder}/new");
    assert_eq!(
        kind(below.names(folder.as_bytes())),
        ErrorKind::InvalidInput
    );
    assert_eq!(kind(below.create(new.as_bytes())), ErrorKind::InvalidInput);
    assert_eq!(case.text("a long folder/a long name.txt"), "long");
    assert!(case.nothing("moved"));
}

#[test]
fn a_name_windows_would_respell_is_refused_before_anything_is_done() {
    let case = Case::new();
    case.write("a", "plain");
    let below = &case.below;
    for name in [
        "a.", "a ", "nul", "NUL.txt", "con", "com1.log", "a:stream", "a::$DATA", "a\\b", "a*",
        "a?", "<a", "a|b", "a\u{1}",
    ] {
        let path = format!("new/{name}");
        let (name, path) = (name.as_bytes(), path.as_bytes());
        for refused in [
            below.stood(name).map(|_| ()),
            below.file(name).map(|_| ()),
            below.create(name).map(|_| ()),
            below.make(path, |_| None),
            below.rename(b"a", below, name),
            below.rename(name, below, b"b"),
            below.replace(b"a", name),
            below.remove_own(name),
            below.remove_all_own(name),
        ] {
            assert_eq!(kind(refused), ErrorKind::InvalidInput, "{name:?}");
        }
    }
    assert_eq!(kind(below.stood(b"\xff")), ErrorKind::InvalidInput);
    let names = below.names(b"").expect("listed");
    assert_eq!(names.len(), 1);
    assert_eq!(names[0].0, b"a");
    assert_eq!(case.text("a"), "plain");
}

#[test]
fn a_name_that_is_not_text_is_listed_refused_and_goes_with_its_folder() {
    let case = Case::new();
    case.write("own/plain.txt", "plain");
    let broken = [0x61, 0xd800, 0x62];
    fs::write(case.at("own").join(OsString::from_wide(&broken)), "x").expect("written");
    fs::write(format!(r"\\?\{}\ends.", text(&case.at("own"))), "x").expect("written");
    let names = case.below.names(b"own").expect("listed");
    assert_eq!(names.len(), 3);
    let odd = names.iter().find(|(name, _)| str::from_utf8(name).is_err());
    let odd = [b"own/", odd.expect("listed as it is").0.as_slice()].concat();
    assert_eq!(kind(case.below.stood(&odd)), ErrorKind::InvalidInput);
    case.below.remove_all_own(b"own").expect("removed");
    assert!(case.nothing("own"));
}

#[test]
fn a_junction_is_a_link_that_is_never_entered() {
    let case = Case::new();
    let outside = tempfile::tempdir().expect("a folder");
    fs::write(outside.path().join("far.txt"), "far").expect("written");
    let link = |at: &str| {
        let made = case.at(at);
        ran(
            "cmd",
            &["/c", "mklink", "/J", text(&made), text(outside.path())],
        );
    };
    fs::create_dir(case.at("own")).expect("made");
    link("jump");
    link("own/jump");
    case.write("here.txt", "here");
    let below = &case.below;
    case.mark("jump");
    assert!(below.below(b"jump").expect("looked at").is_none());
    assert!(below.names(b"jump").expect("listed").is_empty());
    assert!(below.file(b"jump/far.txt").expect("looked at").is_none());
    assert!(case.nothing("jump/far.txt"));
    let target = below.link(b"jump").expect("read").expect("a junction");
    let target = String::from_utf8(target).expect("text");
    let name = outside.path().file_name().expect("a name");
    assert!(target.ends_with(text(Path::new(name))), "{target}");
    assert_eq!(kind(below.create(b"jump/new")), ErrorKind::NotFound);
    assert_eq!(
        kind(below.make(b"jump/new", |_| None)),
        ErrorKind::NotADirectory
    );
    assert_eq!(
        kind(below.rename(b"here.txt", below, b"jump/here.txt")),
        ErrorKind::NotADirectory
    );
    assert_eq!(kind(below.remove_empty(b"jump")), ErrorKind::NotADirectory);
    let opened = Below::open(&case.at("jump")).map(|_| ());
    assert_eq!(kind(opened), ErrorKind::NotADirectory);

    below
        .rename(b"jump", below, b"moved")
        .expect("moved as itself");
    below.remove_own(b"moved").expect("removed as itself");
    below.remove_all_own(b"own").expect("removed");
    assert!(case.nothing("moved") && case.nothing("own"));
    let far = fs::read_dir(outside.path()).expect("listed").count();
    assert_eq!(far, 1);
    assert_eq!(
        fs::read_to_string(outside.path().join("far.txt")).expect("read"),
        "far"
    );
}

#[test]
fn a_link_to_a_file_is_read_as_a_link_and_not_as_its_file() {
    let case = Case::new();
    let file = case.write("file.txt", "text");
    ran("cmd", &["/c", "mklink", text(&case.at("link")), "file.txt"]);
    let below = &case.below;
    assert!(below.file(b"link").expect("looked at").is_none());
    assert_eq!(
        below.link(b"link").expect("read").as_deref(),
        Some(b"file.txt".as_slice())
    );
    assert_eq!(below.link(b"file.txt").expect("read"), None);
    assert!(!case.mark("link").one_file(&case.mark("file.txt")));
    below.remove_own(b"link").expect("removed");
    assert!(file.exists());
}

#[test]
fn a_held_folder_is_the_one_worked_in_when_another_takes_its_path() {
    let case = Case::new();
    case.write("work/a.txt", "a");
    let outside = case.write("else/b.txt", "b");
    let work = case.below.below(b"work").expect("opened").expect("there");
    fs::rename(case.at("work"), case.at("gone")).expect("moved away");
    let elsewhere = outside.parent().expect("a folder");
    ran(
        "cmd",
        &[
            "/c",
            "mklink",
            "/J",
            text(&case.at("work")),
            text(elsewhere),
        ],
    );
    work.create(b"new.txt").expect("made");
    work.remove_own(b"a.txt").expect("removed");
    assert!(case.at("gone/new.txt").exists() && !case.at("gone/a.txt").exists());
    assert_eq!(fs::read_dir(elsewhere).expect("listed").count(), 1);
}

#[test]
fn a_file_keeps_its_streams_its_times_and_its_read_only_mark_when_it_moves() {
    let case = Case::new();
    let file = case.write("a.txt", "main");
    fs::write(format!("{}:note", text(&file)), "beside").expect("written");
    let mut rights = fs::metadata(&file).expect("there").permissions();
    rights.set_readonly(true);
    fs::set_permissions(&file, rights).expect("set");
    let before = case.mark("a.txt");
    case.below.make(b"to", |_| None).expect("made");
    case.below
        .rename(b"a.txt", &case.below, b"to/b.txt")
        .expect("moved");
    assert_eq!(case.mark("to/b.txt"), before);
    let moved = case.at("to/b.txt");
    assert!(
        fs::metadata(&moved)
            .expect("there")
            .permissions()
            .readonly()
    );
    let beside = fs::read_to_string(format!("{}:note", text(&moved)));
    assert_eq!(beside.expect("read"), "beside");
    case.below.remove_own(b"to/b.txt").expect("removed");
    assert!(case.nothing("to/b.txt"));
}

#[test]
fn a_file_with_two_names_is_known_by_the_one_asked_for() {
    let case = Case::new();
    let file = case.write("one.txt", "text");
    fs::create_dir(case.at("in")).expect("made");
    fs::hard_link(&file, case.at("in/second.txt")).expect("linked");
    assert!(case.mark("one.txt").one_file(&case.mark("in/second.txt")));
    case.below.remove_own(b"in/second.txt").expect("removed");
    assert_eq!(case.text("one.txt"), "text");
    assert!(case.nothing("in/second.txt"));
}

/// The access list and the integrity level of a file or folder, the list with its inherited marks off.
fn rights(file: &Path) -> (Vec<u8>, Option<u32>) {
    let facts = private::facts(&held(file, SHARE_ALL)).expect("read");
    let list = private::uninherited(&facts.list.expect("a list")).expect("whole");
    let label = facts.label.map(|label| dacl::label(&label).expect("whole"));
    (list, label.flatten().map(|(level, _)| level))
}

#[test]
fn a_file_from_a_box_takes_its_folders_rights_and_loses_the_low_label() {
    let case = Case::new();
    for folder in ["usual", "narrow"] {
        fs::create_dir(case.at(folder)).expect("made");
    }
    let narrow = case.at("narrow");
    ran(
        "icacls",
        &[
            text(&narrow),
            "/inheritance:r",
            "/grant",
            "*S-1-5-11:(OI)(CI)M",
            "*S-1-5-32-544:(OI)(CI)F",
        ],
    );
    for folder in ["usual", "narrow"] {
        let staged = case.write("staged/new.txt", "from the box");
        ran("icacls", &[text(&staged), "/grant", "*S-1-15-2-1:M"]);
        ran("icacls", &[text(&staged), "/setintegritylevel", "L"]);
        let ours = case.mark("staged/new.txt");
        let placed = format!("{folder}/new.txt");
        case.below
            .rename(b"staged/new.txt", &case.below, placed.as_bytes())
            .expect("moved");
        let beside = case.write(&format!("{folder}/beside.txt"), "made here");
        let (list, label) = rights(&case.at(&placed));
        assert_ne!(list, rights(&beside).0, "the box's entry came along");
        assert_eq!(label, Some(LOW), "the label came along");

        for _ in 0..2 {
            case.below
                .list_again(placed.as_bytes(), ours)
                .expect("listed again");
            assert_eq!(rights(&case.at(&placed)), (rights(&beside).0, None));
        }
        assert_eq!(case.mark(&placed), ours);
        assert_eq!(case.text(&placed), "from the box");
        fs::write(case.at(&placed), "by the owner").expect("the owner still writes");
    }
}

#[test]
fn a_file_somebody_could_still_write_to_does_not_count_as_taken_from_the_box() {
    let case = Case::new();
    let file = case.write("new.txt", "new");
    let ours = case.mark("new.txt");
    let writer = OpenOptions::new()
        .append(true)
        .share_mode(SHARE_ALL)
        .open(&file)
        .expect("a writer");
    stopped_at(case.below.list_again(b"new.txt", ours), "new.txt", true);
    drop(writer);
    case.below.list_again(b"new.txt", ours).expect("alone now");

    fs::hard_link(&file, case.at("second.txt")).expect("linked");
    let twice = case.below.list_again(b"new.txt", ours);
    assert_eq!(kind(twice), ErrorKind::PermissionDenied);
    fs::remove_file(&file).expect("removed");
    fs::write(&file, "another").expect("written");
    let other = case.below.list_again(b"new.txt", ours);
    assert_eq!(kind(other), ErrorKind::NotFound);
}

#[test]
fn a_private_folder_and_file_give_nobody_else_a_right() {
    let case = Case::new();
    let private_mode = |_: &[u8]| Some(0o700);
    case.below.make(b"mine/deep", private_mode).expect("made");
    case.below.make(b"usual", |_| Some(0o755)).expect("made");
    drop(case.below.create_private(b"lock").expect("made"));
    let user = private::user_sid().expect("the user");
    assert_eq!(rights(&case.at("lock")).0, private::list(&user, false));
    for folder in ["mine", "mine/deep"] {
        private::open_dir(&case.at(folder)).expect(folder);
        assert_eq!(rights(&case.at(folder)).0, private::list(&user, true));
        assert!(matches!(
            case.below.stood(folder.as_bytes()),
            Ok(Stood::Folder(0o755))
        ));
        assert_eq!(
            kind(case.below.set_mode(folder.as_bytes(), 0o700)),
            ErrorKind::Unsupported
        );
    }
    assert_ne!(rights(&case.at("usual")).0, private::list(&user, true));
    case.below.remove_empty(b"mine/deep").expect("removed");
    case.below.remove_empty(b"usual").expect("removed");
}

#[test]
fn a_folder_with_rights_of_its_own_stays() {
    let case = Case::new();
    let own = case.at("own");
    case.below.make(b"own", |_| None).expect("made");
    case.below.remove_empty(b"own").expect("made here");
    fs::create_dir(&own).expect("made");
    case.below.remove_empty(b"own").expect("made by another");
    let changes = [
        ["/grant", "*S-1-5-32-545:(RD)"],
        ["/deny", "*S-1-5-32-546:(OI)(CI)R"],
        ["/inheritance:d", "/q"],
    ];
    for change in changes {
        fs::create_dir(&own).expect("made");
        ran("icacls", &[text(&own), change[0], change[1]]);
        let kept = case.below.remove_empty(b"own").expect_err(change[0]);
        assert_eq!(kept.kind(), ErrorKind::PermissionDenied, "{change:?}");
        assert!(kept.to_string().contains("rights of its own"), "{kept}");
        assert!(own.is_dir());
        ran("icacls", &[text(&own), "/reset"]);
        case.below.remove_empty(b"own").expect("removed");
    }
}

#[test]
fn a_folder_closed_to_its_owner_is_opened_up_to_be_removed() {
    let case = Case::new();
    case.write("copy/a closed folder/in/a.txt", "a");
    let closed = case.at("copy/a closed folder");
    let other_name = format!("copy/{}", short(&closed));
    ran("icacls", &[text(&closed), "/deny", "*S-1-1-0:(OI)(CI)F"]);
    fs::read_dir(&closed).expect_err("closed");
    case.below.open_up(other_name.as_bytes());
    fs::read_dir(&closed).expect_err("a short name opens nothing up");
    fs::remove_dir_all(case.at("copy")).expect_err("closed");
    case.below.open_up(b"copy");
    fs::remove_dir_all(case.at("copy")).expect("removed");
}

#[test]
fn a_removal_goes_down_only_so_far() {
    let case = Case::new();
    let deep = |folders: usize| vec!["d"; folders].join("/").into_bytes();
    case.below.make(&deep(256), |_| None).expect("made");
    assert_eq!(kind(case.below.stood(&deep(257))), ErrorKind::InvalidInput);
    let last = case.below.below(&deep(256)).expect("opened");
    last.expect("there").make(b"d", |_| None).expect("made");
    let refused = case.below.remove_all_own(b"d");
    assert_eq!(kind(refused), ErrorKind::InvalidData);
    let last = case.below.below(&deep(256)).expect("opened");
    last.expect("there").remove_empty(b"d").expect("removed");
    case.below.remove_all_own(b"d").expect("removed");
    assert!(case.nothing("d"));
}

/// Makes `folders` more folders of the name `d`, each in the one before. Output: the innermost.
fn deeper(from: Below, folders: usize) -> Below {
    let mut at = from;
    for _ in 0..folders {
        at = at.make_new(b"d").expect("made");
    }
    at
}

/// A tree far deeper than one path goes, with files at every end of it, goes whole, also when the
/// names the removal gives what it moves up are taken, and a junction deep in it goes as itself.
#[test]
fn a_whole_removal_goes_down_any_depth() {
    let case = Case::new();
    let outside = tempfile::tempdir().expect("a folder");
    fs::write(outside.path().join("far.txt"), "far").expect("written");
    for number in 1..ENTRIES_AT_ONCE {
        case.write(&format!("own/a{number}"), "listed before the deep folder");
    }
    case.write("own/deep-0/a.txt", "a");
    case.write("own/deep-1", "b");
    let made = case.at("made");
    ran(
        "cmd",
        &["/c", "mklink", "/J", text(&made), text(outside.path())],
    );
    let own = || case.below.below(b"own").expect("opened").expect("there");
    let middle = deeper(own(), 700);
    let beside = middle.make_new(b"beside").expect("made");
    drop(deeper(beside, 300).create(b"last.txt").expect("made"));
    let last = deeper(middle, 700);
    drop(last.create(b"last.txt").expect("made"));
    case.below.rename(b"made", &last, b"jump").expect("moved");
    drop(last);

    case.below.remove_whole_own(b"own").expect("removed");
    assert!(case.nothing("own"));
    case.below.remove_whole_own(b"own").expect("nothing there");
    let far = fs::read_to_string(outside.path().join("far.txt"));
    assert_eq!(far.expect("kept"), "far");
}

/// A folder with more entries than the removal holds at once goes whole, read-only ones too, and
/// a file another program has open stops it, after which it goes on.
#[test]
fn a_whole_removal_takes_more_entries_than_it_holds_at_once() {
    let case = Case::new();
    for number in 0..ENTRIES_AT_ONCE * 3 {
        case.write(&format!("own/{number}.txt"), "a");
        fs::create_dir(case.at(&format!("own/{number}"))).expect("made");
    }
    let file = case.at("own/7.txt");
    let mut rights = fs::metadata(&file).expect("there").permissions();
    rights.set_readonly(true);
    fs::set_permissions(&file, rights).expect("set");
    let holder = Holder::of(&case.at("own/300.txt"));
    let stopped = case.below.remove_whole_own(b"own");
    stopped_at(stopped, "own/300.txt", true);
    holder.let_go();
    case.below.remove_whole_own(b"own").expect("removed");
    assert!(case.nothing("own"));
}

fn changes_nothing(below: &Below, folder: &Path) {
    assert!(!below.tells_apart());
    assert!(below.below(b"in").expect("looked at").is_some());
    for refused in [
        below.create(b"new").map(|_| ()),
        below.create_private(b"new").map(|_| ()),
        below.make(b"new", |_| None),
        below.rename(b"a.txt", below, b"new"),
        below.replace(b"a.txt", b"b.txt"),
        below.remove_own(b"a.txt"),
        below.remove_all_own(b"in"),
        below.remove_whole_own(b"in"),
        below.remove_empty(b"in"),
    ] {
        assert_eq!(kind(refused), ErrorKind::Unsupported);
    }
    let text = |name: &str| fs::read_to_string(folder.join(name)).expect("read");
    assert_eq!((text("a.txt"), text("b.txt")), ("a".into(), "b".into()));
    assert!(folder.join("in").is_dir() && !folder.join("new").exists());
}

fn filled(folder: &Path) {
    fs::create_dir(folder.join("in")).expect("made");
    fs::write(folder.join("a.txt"), "a").expect("written");
    fs::write(folder.join("b.txt"), "b").expect("written");
}

/// A disk in a file, attached under a letter until it is dropped.
pub(crate) struct Disk {
    image: PathBuf,
    letter: char,
}

fn diskpart(folder: &Path, lines: &str) -> std::process::Output {
    let script = folder.join("diskpart.txt");
    fs::write(&script, lines).expect("written");
    let mut diskpart = Command::new("diskpart");
    diskpart
        .arg("/s")
        .arg(&script)
        .output()
        .expect("diskpart runs")
}

impl Disk {
    pub(crate) fn new(folder: &Path, kind: &str, megabytes: u32) -> Self {
        let letters = ('G'..='Y').rev();
        let mut free = letters.filter(|letter| !Path::new(&format!("{letter}:\\")).exists());
        let letter = free.next().expect("a free letter");
        let image = folder.join(format!("{kind}.vhdx"));
        let made = diskpart(
            folder,
            &format!(
                "create vdisk file=\"{}\" maximum={megabytes} type=expandable\r\nattach vdisk\r\n\
                 create partition primary\r\nformat fs={kind} quick\r\nassign letter={letter}\r\n",
                text(&image)
            ),
        );
        let disk = Self { image, letter };
        let said = String::from_utf8_lossy(&made.stdout).into_owned();
        assert!(
            made.status.success() && disk.root().exists(),
            "{kind}: {said}"
        );
        let asked = format!("[IO.DriveInfo]::new('{letter}').DriveFormat");
        let told = ran("powershell", &["-NoProfile", "-Command", &asked]);
        assert_eq!(told.trim().to_lowercase(), kind, "{said}");
        disk
    }

    pub(crate) fn root(&self) -> PathBuf {
        PathBuf::from(format!("{}:\\", self.letter))
    }
}

impl Drop for Disk {
    fn drop(&mut self) {
        let folder = self.image.parent().expect("a folder");
        let lines = format!(
            "select vdisk file=\"{}\"\r\ndetach vdisk\r\n",
            text(&self.image)
        );
        diskpart(folder, &lines);
    }
}

#[test]
fn a_disk_that_is_not_ntfs_is_refused_with_nothing_changed() {
    let images = tempfile::tempdir().expect("a folder");
    let images = fs::canonicalize(images.path()).expect("there");
    let images = PathBuf::from(text(&images).trim_start_matches(r"\\?\"));
    for (format, megabytes) in [("fat32", 256), ("exfat", 256), ("refs", 4096)] {
        let disk = Disk::new(&images, format, megabytes);
        let folder = disk.root().join("project");
        fs::create_dir(&folder).expect("made");
        filled(&folder);
        changes_nothing(&Below::open(&folder).expect(format), &folder);
    }
    assert!(Case::new().below.tells_apart());
}

#[test]
fn a_network_drive_is_refused_with_nothing_changed() {
    let case = Case::new();
    let local = fs::canonicalize(case.top.path()).expect("there");
    let local = text(&local).trim_start_matches(r"\\?\").to_owned();
    let (drive, rest) = local.split_once(':').expect("a drive");
    let far = PathBuf::from(format!(
        r"\\localhost\{drive}$\{}",
        rest.trim_start_matches('\\')
    ));
    filled(&far);
    changes_nothing(&Below::open(&far).expect("opened"), &far);
}

#[test]
fn a_junction_or_a_link_is_never_taken_for_what_is_absent() {
    let case = Case::new();
    let outside = tempfile::tempdir().expect("a folder");
    fs::write(outside.path().join("far.txt"), "far").expect("written");
    let file = case.write("file.txt", "text");
    let junction = case.at("jump");
    ran(
        "cmd",
        &["/c", "mklink", "/J", text(&junction), text(outside.path())],
    );
    let far = outside.path().join("far.txt");
    ran(
        "cmd",
        &["/c", "mklink", text(&case.at("to file")), text(&far)],
    );
    let below = &case.below;
    let entries = below.entries().expect("listed");
    for name in ["jump", "to file"] {
        let name = name.as_bytes();
        assert_eq!(kind(below.inside(name).map(drop)), ErrorKind::NotADirectory);
        assert_eq!(kind(below.plain(name)), ErrorKind::InvalidData);
        assert_eq!(
            kind(below.make_new(name).map(drop)),
            ErrorKind::AlreadyExists
        );
        assert!(
            entries.contains(&(name.to_vec(), Kind::Other)),
            "{entries:?}"
        );
        let found = below.look(name).expect("looked at").expect("there");
        assert_eq!((found.kind, found.is_own_file()), (Kind::Other, false));
    }
    let itself = look(&junction).expect("looked at").expect("there");
    assert_eq!(itself.kind, Kind::Other);
    for at in [&junction, &case.at("to file")] {
        assert_eq!(kind(plain(at)), ErrorKind::InvalidData);
    }
    assert_eq!(kind(linked(&junction)), ErrorKind::InvalidData);
    linked(&case.at("to file")).expect("led to the file");
    linked(&junction.join("far.txt")).expect("through a folder that is a junction");
    let mut left = 100;
    let mut seen = Vec::new();
    let _ = below.walk(&mut left, &|| false, |path, entries| {
        seen.push(path.to_vec());
        let entries = entries.expect("listed");
        std::ops::ControlFlow::<(), _>::Continue(entries.iter().map(|it| it.0.clone()).collect())
    });
    assert_eq!(
        seen,
        [b"".to_vec()],
        "nothing but the folder itself is entered"
    );
    assert!(file.exists());
    let far = fs::read_dir(outside.path()).expect("listed").count();
    assert_eq!(far, 1);
}

#[test]
fn a_file_another_program_keeps_to_itself_is_looked_at_and_not_taken_for_absent() {
    let case = Case::new();
    let file = case.write("alone.txt", "alone");
    let handle = held(&file, 0);
    keeps_this_account_out(&file);
    stopped_at(case.below.plain(b"alone.txt"), "alone.txt", true);
    for by_path in [plain(&file), linked(&file)] {
        let told = by_path.as_ref().err().and_then(io::Error::raw_os_error);
        assert_eq!(told, Some(32), "{by_path:?}");
    }
    let found = case
        .below
        .look(b"alone.txt")
        .expect("looked at")
        .expect("there");
    assert_eq!((found.size, found.names), (5, 1));
    let by_path = look(&file).expect("looked at");
    assert_eq!(by_path, Some(found));
    drop(handle);
    assert!(case.below.plain(b"alone.txt").expect("opened").is_some());
}

#[test]
fn a_name_in_other_letters_is_the_same_entry_and_a_read_only_mark_shows() {
    let case = Case::new();
    let file = case.write("Docs/ReadMe.md", "one");
    let docs = case.below.inside(b"docs").expect("opened").expect("there");
    assert!(docs.plain(b"README.md").expect("opened").is_some());
    let taken = case.below.make_new(b"DOCS").map(drop);
    assert_eq!(kind(taken), ErrorKind::AlreadyExists);
    let of = || docs.look(b"readme.md").expect("looked at").expect("there");
    let before = of();
    let later = (0..100_000).find_map(|turn| {
        let mut rights = fs::metadata(&file).expect("there").permissions();
        rights.set_readonly(turn % 2 == 0);
        fs::set_permissions(&file, rights).expect("set");
        let after = of();
        (after.rights != before.rights && after.changed > before.changed).then_some(after)
    });
    let after = later.expect("a later time");
    assert_eq!(after.written, before.written);
    assert!(docs.plain(b"ReadMe.md").expect("opened").is_some());
}

#[test]
fn a_name_windows_would_respell_is_refused_by_every_step_in_a_held_folder() {
    let case = Case::new();
    let long = case.write("a long folder/a long name.txt", "long");
    let (file, folder) = (short(&long), short(&case.at("a long folder")));
    let below = &case.below;
    let inner = below
        .inside(b"a long folder")
        .expect("opened")
        .expect("there");
    for refused in [
        below.inside(folder.as_bytes()).map(drop),
        inner.plain(file.as_bytes()).map(drop),
        inner.look(file.as_bytes()).map(drop),
    ] {
        assert_eq!(kind(refused), ErrorKind::InvalidInput);
    }
    for name in ["a.", "a ", "nul", "COM1.log", "a:stream", "a\\b", "a?"] {
        let name = name.as_bytes();
        let name_shown = name.escape_ascii();
        refused_for_its_name(
            below.inside(name).map(drop),
            &format!("inside {name_shown}"),
        );
        refused_for_its_name(below.plain(name), &format!("plain {name_shown}"));
        refused_for_its_name(below.look(name), &format!("look {name_shown}"));
        refused_for_its_name(
            below.make_new(name).map(drop),
            &format!("make {name_shown}"),
        );
        refused_for_its_name(path_of(name), &format!("path of {name_shown}"));
    }
    assert_eq!(below.entries().expect("listed").len(), 1);
}

/// Requires a step to be refused before Windows was asked. Inputs: what it gave and its name.
fn refused_for_its_name<T: std::fmt::Debug>(done: io::Result<T>, step: &str) {
    let own =
        |error: &io::Error| (error.kind(), error.raw_os_error()) == (ErrorKind::InvalidInput, None);
    assert!(done.as_ref().is_err_and(own), "{step}: {done:?}");
}

fn no_open_by_path(path: &Path) {
    refused_for_its_name(plain(path), &format!("plain {path:?}"));
    refused_for_its_name(linked(path), &format!("linked {path:?}"));
    refused_for_its_name(look(path), &format!("look {path:?}"));
    refused_for_its_name(Below::open(path).map(drop), &format!("open {path:?}"));
}

#[test]
fn a_path_that_ends_in_a_name_windows_would_respell_opens_nothing() {
    let case = Case::new();
    let file = case.write("a", "whole");
    case.write("d/in.txt", "in");
    let at = |name: &str| PathBuf::from(format!("{}\\{name}", text(case.top.path())));
    fs::write(at("a:stream"), "hidden").expect("a stream");
    for (name, read) in [
        ("a.", "whole"),
        ("a ", "whole"),
        ("a::$DATA", "whole"),
        ("a:stream", "hidden"),
    ] {
        let found = fs::read_to_string(at(name));
        let found = found.unwrap_or_else(|error| panic!("Windows opens no {name:?}: {error:?}"));
        assert_eq!(found, read, "{name:?}");
        no_open_by_path(&at(name));
    }
    let folder = fs::metadata(at("d.")).expect("Windows reads it as the folder");
    assert!(folder.is_dir());
    for name in ["d.", "d::$INDEX_ALLOCATION", "nul", "COM1.log", "a?"] {
        no_open_by_path(&at(name));
    }
    plain(&file).expect("its own name");
    linked(&file).expect("its own name");
    assert_eq!(look(&file).expect("looked at").expect("there").size, 5);
    Below::open(&at("d")).expect("its own name");
}

#[test]
fn a_name_with_a_drive_letter_joined_to_a_folder_opens_nothing_on_that_drive() {
    let case = Case::new();
    let joined = case.top.path().join("a:stream");
    assert_eq!(joined, Path::new("a:stream"), "the folder is gone from it");
    no_open_by_path(&joined);
    let root = case.top.path().ancestors().last().expect("a root");
    let drive = text(root).trim_end_matches('\\');
    no_open_by_path(Path::new(drive));
    let top = look(root).expect("looked at").expect("there");
    assert_eq!(top.kind, Kind::Folder, "{root:?}");
    Below::open(root).expect("the root of a drive");
}

#[test]
fn two_folders_are_not_exchanged_and_both_stay() {
    let case = Case::new();
    case.write("one/git/first", "first");
    case.write("two/git/second", "second");
    let inside = |name: &[u8]| case.below.inside(name).expect("opened").expect("there");
    let done = inside(b"one").exchange(b"git", &inside(b"two"), b"git");
    assert_eq!(kind(done), ErrorKind::Unsupported);
    assert_eq!(case.text("one/git/first"), "first");
    assert_eq!(case.text("two/git/second"), "second");
}

#[test]
fn a_folder_that_is_written_out_can_be_moved_at_once() {
    let case = Case::new();
    let made = case.below.make_new(b"new").expect("made");
    made.create(b"file").expect("made");
    made.flush().expect("its names");
    made.flush_through().expect("past the cache");
    case.below.flush().expect("its own name");
    case.below
        .rename(b"new", &case.below, b"moved")
        .expect("moved");
    assert_eq!(case.text("moved/file"), "");
}
