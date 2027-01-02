use super::super::home_rows::to_junction;
use super::super::{Case, case, case_in, entries, icacls, install, output, plain, ran, read_sddl};
use super::super::{system, write_raw};
use super::sid_of;
use super::started::{ENDS, STOPPED_EXIT, as_windows, beside, many, say, starting, succeeds};
use super::told::names;
use crazyagent_win_sandbox::profile::{BoundaryProfile, Guard, Guarded};
use crazyagent_win_sandbox::request::REFUSED_EXIT;
use crazyagent_win_sandbox::wait::{ANSWER_WAIT, Wait};
use crazyagent_win_sandbox::{BoundaryError, private, release};
use std::fs::{self, File, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{ERROR_IO_PENDING, WAIT_OBJECT_0};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_DISPOSITION_INFO, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OVERLAPPED,
    FileDispositionInfo, SetFileInformationByHandle,
};
use windows_sys::Win32::System::IO::{
    CancelIoEx, DeviceIoControl, GetOverlappedResult, OVERLAPPED,
};
use windows_sys::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

/// How long a start or a release may take that nothing stops.
const SOON: Duration = Duration::from_secs(60);
const READS: u32 = 1;
const HANDLES: u32 = 2;
const WRITES: u32 = 4;

/// What Windows is asked with for a lock and what it answers: each of them whole, in place until the
/// request ended.
struct Request {
    overlapped: OVERLAPPED,
    input: [u32; 3],
    output: [u32; 6],
}

/// A lock a program has on a file, which Windows asks it to give back when another one comes, and which it
/// never gives back before it is dropped.
struct Locked {
    file: File,
    asked: OwnedHandle,
    request: Box<Request>,
}

impl Locked {
    /// Inputs: the file and what the lock is for, of [`READS`], [`HANDLES`] and [`WRITES`].
    fn on(path: &Path, level: u32) -> Self {
        const FSCTL_REQUEST_OPLOCK: u32 = 0x0009_0240;
        const VERSION_AND_LENGTH: u32 = 1 | (12 << 16);
        const ASKS: u32 = 1;
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_OVERLAPPED | FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)
            .unwrap();
        // SAFETY: the call takes no pointer that is not null.
        let event = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
        assert!(!event.is_null());
        // SAFETY: the call above gave this handle, and nothing else owns it.
        let asked = unsafe { OwnedHandle::from_raw_handle(event) };
        let mut request = Box::new(Request {
            overlapped: OVERLAPPED {
                hEvent: event,
                ..OVERLAPPED::default()
            },
            input: [VERSION_AND_LENGTH, level, ASKS],
            output: [0; 6],
        });
        // SAFETY: the file and the event are open, and the boxed request stays where it is until `drop`
        // has seen the call end.
        let granted = unsafe {
            DeviceIoControl(
                file.as_raw_handle(),
                FSCTL_REQUEST_OPLOCK,
                request.input.as_ptr().cast(),
                12,
                request.output.as_mut_ptr().cast(),
                24,
                std::ptr::null_mut(),
                &raw mut request.overlapped,
            )
        };
        let error = std::io::Error::last_os_error();
        assert!(
            granted == 0 && error.raw_os_error() == Some(ERROR_IO_PENDING.cast_signed()),
            "the lock is held: {granted} {error}"
        );
        Self {
            file,
            asked,
            request,
        }
    }

    /// Whether Windows asks for the lock within a time.
    fn is_asked_for(&self, within: Duration) -> bool {
        let time = u32::try_from(within.as_millis()).unwrap();
        // SAFETY: the event stays open for the call.
        unsafe { WaitForSingleObject(self.asked.as_raw_handle(), time) == WAIT_OBJECT_0 }
    }
}

impl Drop for Locked {
    fn drop(&mut self) {
        let mut got = 0;
        // SAFETY: the file is open, and the request is the one it was asked with; the second call returns
        // once Windows uses it no more.
        unsafe {
            CancelIoEx(
                self.file.as_raw_handle(),
                &raw const self.request.overlapped,
            );
            GetOverlappedResult(
                self.file.as_raw_handle(),
                &raw const self.request.overlapped,
                &mut got,
                1,
            );
        }
    }
}

/// Runs a helper that has to end in time. Output: how long it took, or what it said, none when it did not
/// end and was killed.
fn in_time(mut helper: Command) -> Result<Duration, Option<String>> {
    let began = Instant::now();
    let said = tempfile::NamedTempFile::new().unwrap();
    let mut child = helper
        .args(ENDS)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(said.reopen().unwrap())
        .spawn()
        .unwrap();
    if let Some(status) = Wait::lasting(SOON).answer(|| child.try_wait()).unwrap() {
        let told = String::from_utf8_lossy(&fs::read(said.path()).unwrap()).into_owned();
        return match status.success() {
            true => Ok(began.elapsed()),
            false => Err(Some(told)),
        };
    }
    child.kill().unwrap();
    std::thread::spawn(move || child.wait());
    Err(None)
}

pub(super) fn guards(case: &Case, guarded: &[(&Path, Guard)]) {
    let mut profile = case.base.clone();
    profile.guarded = named(guarded);
    install(case, &profile);
}

fn named(guarded: &[(&Path, Guard)]) -> Vec<Guarded> {
    let guarded = guarded.iter().map(|(path, guard)| Guarded {
        path: plain(path),
        guard: *guard,
    });
    guarded.collect()
}

/// Another agent that writes in the project of a case as [`beside`] gives it, and guards some paths there.
pub(super) fn mate(case: &Case, container: &str, guarded: &[(&Path, Guard)]) -> PathBuf {
    let path = beside(case, container, &[], &case.project);
    let mut profile = BoundaryProfile::load(&path).unwrap();
    profile.guarded = named(guarded);
    fs::write(&path, profile.encode().unwrap()).unwrap();
    path
}

pub(super) fn lists(paths: &[PathBuf]) -> Vec<String> {
    paths.iter().map(|path| read_sddl(path)).collect()
}

/// What a start or a release says that it could not change beside a program that keeps a lock.
fn names_one(told: &str, paths: &[PathBuf]) -> bool {
    paths.iter().any(|path| names(told, &plain(path)))
}

/// Starts an agent beside locks, which it may do or refuse in time with one of the paths named. Output: whether
/// it started.
fn starts_or_says(case: &Case, paths: &[PathBuf], what: &str) -> bool {
    let started = in_time(starting(&case.profile, &case.project, None));
    say(&format!("beside locks, {what}: {started:?}"));
    match started {
        Ok(_) => true,
        Err(Some(told)) => {
            assert!(names_one(&told, paths), "{told}");
            assert!(!told.contains("Windows error"), "{told}");
            false
        }
        Err(None) => panic!("{what}: a start waits for the program that keeps the locks"),
    }
}

/// Releases an agent beside locks, which it is or tells in time with one of the paths named.
fn releases_or_says(profile: &Path, container: &'static str, paths: &[PathBuf]) {
    let (done, ended) = mpsc::channel();
    let profile = profile.to_path_buf();
    std::thread::spawn(move || {
        let _ = done.send(release(&profile, container));
    });
    let released = ended.recv_timeout(SOON);
    say(&format!("beside locks, a release: {released:?}"));
    match released.expect("a release waits for the program that keeps the locks") {
        Ok(()) => {}
        Err(BoundaryError::Stays { first, .. }) => assert!(names_one(&first, paths), "{first}"),
        Err(other) => panic!("{other:?}"),
    }
}

/// A program keeps locks on a file in a guarded folder, on a guarded file and on one the agent may write,
/// and never gives them back. Where the guards of a teammate stand, another agent of the project starts
/// beside them, with no more on those files than it may have; where none does, it starts or is refused in time
/// by name. An agent of another project starts as ever. Once the locks are gone each list is what it would be,
/// and a release beside them is done or tells what is left for the next one.
#[test]
fn a_lock_on_a_file_stops_no_start_and_no_release() {
    const CONTAINER: &str = "crazyagent.test.guarded.locked";
    const MATE: &str = "crazyagent.test.guarded.mate";
    const APART: &str = "crazyagent.test.guarded.apart";
    let case = case(CONTAINER);
    let context = case.project.join("context");
    let readme = case.project.join("readme.txt");
    let own = case.project.join("own.txt");
    fs::write(&own, "own\r\n").unwrap();
    let both = [
        (context.as_path(), Guard::ReadOnly),
        (readme.as_path(), Guard::ReadOnly),
    ];
    guards(&case, &both);
    let apart = case.outside.join("project");
    fs::create_dir(&apart).unwrap();
    let other = beside(&case, APART, &[], &apart);
    let paths = [context.join("brief.md"), readme.clone(), own];
    let locks = || {
        paths
            .each_ref()
            .map(|path| Locked::on(path, READS | HANDLES | WRITES))
    };
    let before = lists(&paths);

    let held = locks();
    starts_or_says(&case, &paths, "no guard stands");
    let apart_started = in_time(starting(&other, &apart, None));
    let turn = private::between_changes(Duration::from_secs(10), || Ok(()));
    drop(held);
    say(&format!("another project beside locks: {apart_started:?}"));
    assert!(apart_started.is_ok() && turn.is_ok(), "{turn:?}");
    succeeds(starting(&case.profile, &case.project, None));
    let alone = lists(&paths);
    release(&case.profile, CONTAINER).unwrap();
    assert_eq!(lists(&paths), before);
    assert!(
        alone
            .iter()
            .zip(&before)
            .all(|(alone, before)| alone != before)
    );

    let mate = mate(&case, MATE, &both);
    succeeds(starting(&mate, &case.project, None));
    let held = locks();
    assert!(starts_or_says(&case, &paths, "the guards stand"));
    drop(held);
    let sid = sid_of(CONTAINER);
    for list in &lists(&paths)[..2] {
        assert!(!list.contains(&format!("0x1301bf;;;{sid}")), "{list}");
    }
    succeeds(starting(&case.profile, &case.project, None));
    assert!(lists(&paths).iter().all(|list| list.contains(&sid)));

    let held = locks();
    releases_or_says(&mate, MATE, &paths);
    releases_or_says(&case.profile, CONTAINER, &paths);
    drop(held);
    release(&mate, MATE).unwrap();
    release(&case.profile, CONTAINER).unwrap();
    assert_eq!(lists(&paths), before);
    release(&other, APART).unwrap();
}

/// A program keeps a lock on a guarded folder and on one in it, as far as Windows grants one on a folder. The
/// agent starts, or is refused in time by name, and another project is not held up; once the locks are gone the
/// lists are what they would be and come back.
#[test]
fn a_lock_on_a_folder_stops_no_start_and_no_release() {
    const CONTAINER: &str = "crazyagent.test.guarded.folder-lock";
    const MATE: &str = "crazyagent.test.guarded.folder-mate";
    let case = case(CONTAINER);
    let context = case.project.join("context");
    let notes = context.join("notes");
    fs::create_dir(&notes).unwrap();
    let paths = [context.clone(), notes, context.join("brief.md")];
    let both = [(context.as_path(), Guard::ReadOnly)];
    guards(&case, &both);
    let before = lists(&paths);
    for level in [READS, READS | HANDLES] {
        let locks = || [&paths[0], &paths[1]].map(|path| Locked::on(path, level));
        let held = locks();
        starts_or_says(&case, &paths, "no guard stands on the folder");
        let turn = private::between_changes(Duration::from_secs(10), || Ok(()));
        drop(held);
        turn.unwrap();
        succeeds(starting(&case.profile, &case.project, None));
        assert_ne!(lists(&paths), before);
        let held = locks();
        releases_or_says(&case.profile, CONTAINER, &paths);
        drop(held);
        release(&case.profile, CONTAINER).unwrap();
        assert_eq!(lists(&paths), before, "level {level}");
    }
    let mate = mate(&case, MATE, &both);
    succeeds(starting(&mate, &case.project, None));
    let held = [&paths[0], &paths[1]].map(|path| Locked::on(path, READS | HANDLES));
    assert!(starts_or_says(
        &case,
        &paths,
        "the guard of the folder stands"
    ));
    drop(held);
    release(&mate, MATE).unwrap();
    release(&case.profile, CONTAINER).unwrap();
    assert_eq!(lists(&paths), before);
}

/// An agent that guards a folder ends while a program holds a folder in there for itself. The release tells that
/// one and is done once it is let go; an agent that writes in the project can then write in there, too.
#[test]
fn what_is_in_a_held_folder_follows_once_it_is_let_go() {
    const CONTAINER: &str = "crazyagent.test.guarded.held";
    const MATE: &str = "crazyagent.test.guarded.held-mate";
    const TO_LIST: u32 = 1;
    let case = case(CONTAINER);
    guards(&case, &[]);
    let context = case.project.join("context");
    let notes = context.join("notes");
    fs::create_dir(&notes).unwrap();
    let file = notes.join("file.txt");
    fs::write(&file, "x").unwrap();
    let paths = [context.clone(), notes.clone(), file];
    let before = lists(&paths);
    let writes = format!("0x1301bf;;;{}", sid_of(CONTAINER));
    let writable = || lists(&paths).iter().all(|list| list.contains(&writes));
    succeeds(starting(&case.profile, &case.project, None));
    assert!(writable());
    release(&case.profile, CONTAINER).unwrap();
    assert_eq!(lists(&paths), before);

    let mate = mate(&case, MATE, &[(&context, Guard::ReadOnly)]);
    succeeds(starting(&mate, &case.project, None));
    succeeds(starting(&case.profile, &case.project, None));
    assert!(
        !writable(),
        "the situation is made: the guard bounds the agent"
    );
    let mut asks = OpenOptions::new();
    let asks = asks.access_mode(TO_LIST).share_mode(0);
    let holds = asks.custom_flags(FILE_FLAG_BACKUP_SEMANTICS);
    let holds = holds.open(&notes).unwrap();
    for _ in 0..2 {
        let Err(BoundaryError::Stays { first, .. }) = release(&mate, MATE) else {
            panic!("the release tells the folder");
        };
        assert!(names_one(&first, &paths[1..2]), "{first}");
    }
    drop(holds);
    release(&mate, MATE).unwrap();
    assert!(writable(), "the agent is locked out: {:?}", lists(&paths));
    release(&case.profile, CONTAINER).unwrap();
    assert_eq!(lists(&paths), before);
}

/// What Windows does with a change of a list that any program asks for while another one keeps a lock on the
/// file or folder, for each kind of lock. A file whose writes are kept back under the lock has its change held
/// until the lock is given back, however long that takes, and it is made right after.
#[test]
fn a_list_changes_beside_a_lock_as_windows_lets_it() {
    const HELD: Duration = Duration::from_secs(2);
    let top = tempfile::tempdir().unwrap();
    for (name, level) in [
        ("read", READS),
        ("read-handle", READS | HANDLES),
        ("read-write", READS | WRITES),
        ("read-write-handle", READS | HANDLES | WRITES),
        ("folder-read", READS),
        ("folder-read-handle", READS | HANDLES),
    ] {
        let path = top.path().join(name);
        if name.starts_with("folder") {
            fs::create_dir(&path).unwrap();
        } else {
            fs::write(&path, "x").unwrap();
        }
        let before = read_sddl(&path);
        let held = Locked::on(&path, level);
        let mut asking = Command::new("icacls.exe")
            .arg(&path)
            .args(["/grant", "*S-1-5-32-546:(RA)", "/Q"])
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let ended = |asking: &mut Child, time| {
            let wait = Wait::lasting(time);
            wait.answer(|| asking.try_wait()).unwrap().is_some()
        };
        let in_time = ended(&mut asking, HELD);
        drop(held);
        let after = in_time || ended(&mut asking, SOON);
        say(&format!(
            "a list beside a lock on {name}: changed while it was kept: {in_time}"
        ));
        assert!(after, "{name}: the change waits after the lock is gone");
        assert_ne!(read_sddl(&path), before, "{name}");
        if level & WRITES != 0 {
            assert!(!in_time, "{name}");
        }
    }
}

/// Right after a start looked at a guarded path, and before it writes, a folder on the way to it is moved
/// off and a junction to another place comes there. A lock on the file the record of the guarded paths is
/// written to, which is between the two, holds the start meanwhile. What the junction leads to keeps its
/// list, and the agent starts with its guard or not at all.
#[test]
fn a_junction_that_comes_between_two_looks_leads_no_guard_elsewhere() {
    const CONTAINER: &str = "crazyagent.test.guarded.swapped";
    let case = case(CONTAINER);
    let way = case.project.join("way");
    let (guarded, aside) = (way.join("kept"), case.project.join("aside"));
    let elsewhere = case.outside.join("elsewhere");
    for folder in [&guarded, &elsewhere.join("kept")] {
        fs::create_dir_all(folder).unwrap();
        fs::write(folder.join("file.txt"), "x").unwrap();
    }
    guards(&case, &[(&guarded, Guard::ReadOnly)]);
    let theirs = [
        elsewhere.clone(),
        elsewhere.join("kept"),
        elsewhere.join("kept").join("file.txt"),
    ];
    let before = lists(&theirs);
    let staged = case.grants.join("protected.dacls-new");
    fs::write(&staged, "").unwrap();
    let lock = Locked::on(&staged, READS | HANDLES | WRITES);
    let (started, moved) = std::thread::scope(|scope| {
        let start = scope.spawn(|| in_time(starting(&case.profile, &case.project, None)));
        let asked = lock.is_asked_for(SOON);
        let moved = fs::rename(&way, &aside);
        if moved.is_ok() {
            fs::create_dir(&way).unwrap();
            to_junction(&way, &plain(&elsewhere)).unwrap();
        }
        drop(lock);
        let started = start.join().unwrap();
        assert!(asked, "the start writes the record: {started:?}");
        (started, moved)
    });
    say(&format!(
        "a junction between two looks: {started:?}, moved {moved:?}"
    ));
    assert_eq!(lists(&theirs), before, "nothing changes where it leads");
    match (started, moved) {
        (Ok(_), Err(_)) => assert!(entries(&guarded).contains(&sid_of(CONTAINER))),
        (Err(Some(told)), Ok(())) => assert!(told.contains("start it again"), "{told}"),
        other => panic!("{other:?}"),
    }
    if aside.exists() {
        fs::remove_dir(&way).unwrap();
        fs::rename(&aside, &way).unwrap();
    }
    succeeds(starting(&case.profile, &case.project, None));
    let cut = |path: &Path| entries(path).starts_with("D:P");
    assert!(cut(&guarded), "{}", entries(&guarded));
    release(&case.profile, CONTAINER).unwrap();
    assert!(!cut(&guarded), "{}", entries(&guarded));
}

/// A guarded path in a folder the agent may write in lies behind a junction, or is one. Wherever that leads,
/// into such a folder or out of it, the agent could put a folder of its own in the junction's place: it is
/// refused with the path named, nothing changes where the junction leads, and with a real folder there it
/// starts and may not write in it.
#[test]
fn a_guard_behind_a_junction_changes_nothing_where_that_leads() {
    const CONTAINER: &str = "crazyagent.test.guarded.behind";
    let case = case(CONTAINER);
    let way = case.project.join("way");
    let kept = way.join("kept");
    let elsewhere = case.outside.join("elsewhere");
    let inside = case.project.join("inside");
    for folder in [&elsewhere, &inside] {
        fs::create_dir_all(folder.join("kept")).unwrap();
        fs::write(folder.join("kept").join("file.txt"), "x").unwrap();
    }
    guards(&case, &[(&kept, Guard::ReadOnly)]);
    let places = [&elsewhere, &inside].map(|folder| {
        let file = folder.join("kept").join("file.txt");
        [folder.clone(), folder.join("kept"), file]
    });
    let before = places.each_ref().map(|place| lists(place));
    for target in [&elsewhere, &inside] {
        for (link, leads) in [(&way, target.clone()), (&kept, target.join("kept"))] {
            fs::create_dir_all(link).unwrap();
            to_junction(link, &plain(&leads)).unwrap();
            let refused = output(starting(&case.profile, &case.project, None), &ENDS);
            let told = ran(&refused);
            say(&format!("a protected path behind a junction: {told}"));
            assert_eq!(
                refused.status.code(),
                Some(i32::from(REFUSED_EXIT)),
                "{told}"
            );
            assert!(
                told.contains("behind a link") && names(&told, &plain(&kept)),
                "{told}"
            );
            assert_eq!(places.each_ref().map(|place| lists(place)), before);
            fs::remove_dir(link).unwrap();
        }
        fs::remove_dir(&way).unwrap();
    }
    fs::create_dir_all(&kept).unwrap();
    let [file, free] = [kept.join("new.txt"), case.project.join("new.txt")];
    let wrote = output(
        starting(&case.profile, &case.project, None),
        &[
            "/C",
            "echo",
            "x",
            ">",
            &plain(&file),
            "&",
            "echo",
            "x",
            ">",
            &plain(&free),
        ],
    );
    assert!(!file.exists() && free.exists(), "{}", ran(&wrote));
    release(&case.profile, CONTAINER).unwrap();
}

/// What lies below a guarded folder follows it as Windows would have it, also what its owner has as whoever
/// made it and after a start that was stopped in between, and has its own list back when the guard ends, with
/// the entry of an agent that goes on.
#[test]
fn what_lies_below_a_guard_follows_it_and_has_its_list_back() {
    const GUARDS: &str = "crazyagent.test.guarded.follows";
    const OTHER: &str = "crazyagent.test.guarded.goes-on";
    let case = case(GUARDS);
    icacls(&case.project, &["/grant", "*S-1-3-0:(OI)(CI)(IO)(F)"]);
    let context = case.project.join("context");
    let deep = context.join("notes").join("deep");
    fs::create_dir_all(&deep).unwrap();
    fs::write(deep.join("file.txt"), "x").unwrap();
    let paths = [
        context.join("brief.md"),
        context.join("notes"),
        deep.clone(),
        deep.join("file.txt"),
    ];
    let first = lists(&paths);
    let other = beside(&case, OTHER, &[], &case.project);
    succeeds(starting(&other, &case.project, None));
    let with_other = lists(&paths);
    assert!(with_other.iter().all(|list| list.contains(&sid_of(OTHER))));

    let stopped = output(
        starting(&case.profile, &case.project, Some("stopped")),
        &ENDS,
    );
    assert!(!stopped.status.success(), "{}", ran(&stopped));
    succeeds(starting(&case.profile, &case.project, None));
    let guarded = lists(&paths);
    for list in &guarded {
        say(&format!("below a guard: {list}"));
        assert!(list.contains(&sid_of(GUARDS)), "{list}");
    }
    assert!(
        guarded
            .iter()
            .zip(&with_other)
            .all(|(now, then)| now != then)
    );
    as_windows(&context, &paths);

    release(&case.profile, GUARDS).unwrap();
    assert_eq!(lists(&paths), with_other);
    as_windows(&context, &paths);
    release(&other, OTHER).unwrap();
    assert_eq!(lists(&paths), first);
}

/// A folder loses its guard while another one stays, so that the project's own list does not change, and the
/// start that takes the guard away is stopped before the folder follows the project. The next start leaves
/// the agent what the project gives it in that folder, as Windows would.
#[test]
fn a_folder_whose_guard_ended_in_a_stopped_start_is_the_agents_again() {
    const CONTAINER: &str = "crazyagent.test.guarded.ended";
    let case = case(CONTAINER);
    let (context, readme) = (
        case.project.join("context"),
        case.project.join("readme.txt"),
    );
    let paths = [context.join("brief.md"), context.clone()];
    let first = lists(&paths);
    let both = [
        (context.as_path(), Guard::ReadOnly),
        (readme.as_path(), Guard::ReadOnly),
    ];
    guards(&case, &both[1..]);
    succeeds(starting(&case.profile, &case.project, None));
    let free = lists(&paths);
    guards(&case, &both);
    succeeds(starting(&case.profile, &case.project, None));
    assert_ne!(lists(&paths), free);

    guards(&case, &both[1..]);
    let stopped = output(
        starting(&case.profile, &case.project, Some("stopped")),
        &ENDS,
    );
    assert!(!stopped.status.success(), "{}", ran(&stopped));
    for _ in 0..2 {
        succeeds(starting(&case.profile, &case.project, None));
        assert_eq!(lists(&paths), free);
    }
    assert!(free.iter().all(|list| list.contains(&sid_of(CONTAINER))));
    as_windows(&case.project, &paths);
    release(&case.profile, CONTAINER).unwrap();
    assert_eq!(lists(&paths), first);
}

/// A start that is stopped in the way `how` names, after it changed something.
pub(super) fn stops(profile: &Path, case: &Case, how: &str) {
    let stopped = output(starting(profile, &case.project, Some(how)), &ENDS);
    assert_eq!(
        stopped.status.code(),
        Some(STOPPED_EXIT),
        "{}",
        ran(&stopped)
    );
}

/// Waits until something is so, for as long as a start may take.
fn until(what: &str, so: impl Fn() -> bool) {
    let seen = Wait::lasting(SOON).answer(|| Ok::<_, std::io::Error>(so().then_some(())));
    assert!(seen.unwrap().is_some(), "the situation is made: {what}");
}

/// An agent that wrote in a project may only read there from now on. Its start goes through the files that come
/// before a folder while another agent begins to guard that folder, then takes the first one off the folder and
/// is stopped before it says so. A third agent that guards the folder then, and all that end, know that for no
/// change of the owner's, whose list is there again at the end.
#[test]
fn what_a_stopped_start_took_off_a_guarded_folder_is_no_owners_change() {
    const WRITES: &str = "crazyagent.test.guarded.written";
    const GUARDS: &str = "crazyagent.test.guarded.first";
    const COMES: &str = "crazyagent.test.guarded.third";
    let case = case(WRITES);
    guards(&case, &[]);
    let context = case.project.join("context");
    let ahead = case.project.join("ahead");
    fs::create_dir(&ahead).unwrap();
    let passed = many(&ahead, 3000).swap_remove(0);
    let paths = [context.join("brief.md"), context.clone(), passed.clone()];
    let before = lists(&paths);
    let sid = sid_of(WRITES);
    let [first, third] =
        [GUARDS, COMES].map(|one| mate(&case, one, &[(&context, Guard::ReadOnly)]));
    succeeds(starting(&case.profile, &case.project, None));
    assert!(lists(&paths).iter().all(|list| list.contains(&sid)));

    let mut reads = case.base.clone();
    reads.guarded.clear();
    let project = plain(&case.project);
    reads.write_roots.retain(|root| *root != project);
    reads.read_roots.push(project);
    install(&case, &reads);
    std::thread::scope(|scope| {
        scope.spawn(|| stops(&case.profile, &case, "walked"));
        until("the walk is before the folder", || {
            !read_sddl(&passed).contains(&sid)
        });
        scope.spawn(|| succeeds(starting(&first, &case.project, None)));
        until("the guard came before the walk", || {
            let list = read_sddl(&context);
            list.starts_with("D:P") && list.contains(&sid)
        });
    });
    let list = read_sddl(&context);
    assert!(
        list.starts_with("D:P") && !list.contains(&sid),
        "the situation is made: the walk was there: {list}"
    );
    succeeds(starting(&third, &case.project, None));
    release(&first, GUARDS).unwrap();
    release(&third, COMES).unwrap();
    for _ in 0..2 {
        succeeds(starting(&case.profile, &case.project, None));
        assert!(
            read_sddl(&context).contains(&sid),
            "the agent is locked out"
        );
    }
    release(&case.profile, WRITES).unwrap();
    assert_eq!(lists(&paths), before, "the folder is its owner's again");
}

/// A start with a new guard is stopped before it set it. The agent ends all the same, and the folder has its
/// list.
#[test]
fn a_guard_that_never_came_keeps_no_agent_from_ending() {
    const CONTAINER: &str = "crazyagent.test.guarded.never";
    let case = case(CONTAINER);
    let context = case.project.join("context");
    let paths = [context.join("brief.md"), context.clone()];
    let before = lists(&paths);
    guards(&case, &[]);
    succeeds(starting(&case.profile, &case.project, None));
    let inherits = !read_sddl(&context).starts_with("D:P");
    assert!(inherits, "the situation is made: no guard stands");
    guards(&case, &[(&context, Guard::ReadOnly)]);
    stops(&case.profile, &case, "saved");
    let ended = release(&case.profile, CONTAINER);
    assert!(ended.is_ok(), "the agent cannot end: {ended:?}");
    assert_eq!(lists(&paths), before);
}

/// A start that stops at the points it is held up at until it is let go on.
struct HeldUp<'a> {
    points: PathBuf,
    ended: std::thread::ScopedJoinHandle<'a, ()>,
}

impl<'a> HeldUp<'a> {
    /// Begins the start. Inputs: where its thread belongs, the profile and the case, which hold one such start at
    /// a time.
    fn starting<'e>(scope: &'a std::thread::Scope<'a, 'e>, profile: &Path, case: &Case) -> Self {
        let points = case.grants.with_file_name("points");
        fs::create_dir(&points).unwrap();
        let mut helper = starting(profile, &case.project, None);
        helper.env("CRAZYAGENT_TEST_HELD_UP", &points);
        let ended = scope.spawn(move || succeeds(helper));
        Self { points, ended }
    }

    /// Waits until the start is at a point.
    fn is_at(&self, point: &str) {
        let here = self.points.join(format!("{point}.here"));
        until(point, || here.exists() || self.ended.is_finished());
        assert!(here.exists(), "the situation is made: the start is {point}");
    }

    fn goes_on(&self, point: &str) {
        fs::write(self.points.join(format!("{point}.go")), "").unwrap();
    }
}

impl Drop for HeldUp<'_> {
    /// Lets the start go on everywhere, so that a row that fails ends.
    fn drop(&mut self) {
        for point in ["walks", "walked"] {
            let _ = fs::write(self.points.join(format!("{point}.go")), "");
        }
    }
}

/// An agent that wrote in a project may only read there from now on and starts again. Another one guards a folder
/// there after that start gave the turn back and before it comes to the folder. The start takes its agent off the
/// folder, and before it has the turn again a third agent starts that guards the folder, too, or the guard
/// starts again or ends, or it ends and the third one starts. None of them takes the missing entry for the
/// owner's change: once the guards are gone the first agent reads the folder, and once it is released, too, the
/// folder has its owner's list.
#[test]
fn agents_that_start_again_together_leave_a_guarded_folder_to_its_owner() {
    const READS: &str = "crazyagent.test.guarded.again.reads";
    const GUARDS: &str = "crazyagent.test.guarded.again.guards";
    const COMES: &str = "crazyagent.test.guarded.again.comes";
    let sid = sid_of(READS);
    let mut wrong = Vec::new();
    for (what, guard_ends, starts) in [
        ("a third one starts", false, Some(COMES)),
        ("the guard starts again", false, Some(GUARDS)),
        ("the guard ends", true, None),
        ("the guard ends and a third one starts", true, Some(COMES)),
    ] {
        let case = case(READS);
        guards(&case, &[]);
        let context = case.project.join("context");
        let paths = [context.join("brief.md"), context.clone()];
        let before = lists(&paths);
        let [guard, comes] =
            [GUARDS, COMES].map(|one| mate(&case, one, &[(&context, Guard::ReadOnly)]));
        let profile = |one: &str| if one == GUARDS { &guard } else { &comes };
        succeeds(starting(&case.profile, &case.project, None));

        let mut reads = case.base.clone();
        reads.guarded.clear();
        let project = plain(&case.project);
        reads.write_roots.retain(|root| *root != project);
        reads.read_roots.push(project);
        install(&case, &reads);
        let guarded_and_named = || {
            let list = read_sddl(&context);
            (list.starts_with("D:P"), list.contains(&sid))
        };
        let made = |named: bool, how: &str| {
            let now = guarded_and_named();
            assert_eq!(now, (true, named), "the situation is made: {what}: {how}");
        };
        let mut guarding = vec![GUARDS];
        std::thread::scope(|scope| {
            let again = HeldUp::starting(scope, &case.profile, &case);
            again.is_at("walks");
            succeeds(starting(&guard, &case.project, None));
            made(true, "the guard came before the walk");
            again.goes_on("walks");
            again.is_at("walked");
            made(false, "the walk was there");
            if guard_ends {
                release(&guard, GUARDS).unwrap();
                guarding.clear();
            }
            if let Some(one) = starts {
                succeeds(starting(profile(one), &case.project, None));
                guarding.push(one);
            }
        });
        guarding.dedup();
        for one in guarding {
            release(profile(one), one).unwrap();
        }
        let now = guarded_and_named();
        release(&case.profile, READS).unwrap();
        if now != (false, true) || lists(&paths) != before {
            wrong.push(what);
        }
    }
    assert!(wrong.is_empty(), "the agent is locked out when {wrong:?}");
}

/// An agent may only read a folder, another one guards a folder in there, and then the first one has the whole
/// of it hidden. It reads nothing there any more, the other one goes on, a file with a guard of its own in
/// there stays readable, and all has its list back at the end.
#[test]
fn a_folder_an_agent_read_is_hidden_from_it_below_another_ones_guard() {
    const READS_IT: &str = "crazyagent.test.guarded.reads";
    const GUARDS: &str = "crazyagent.test.guarded.notes";
    let case = case(READS_IT);
    let context = case.project.join("context");
    let (notes, brief) = (context.join("notes"), context.join("brief.md"));
    fs::create_dir(&notes).unwrap();
    fs::write(notes.join("file.txt"), "x").unwrap();
    let paths = [
        notes.clone(),
        notes.join("file.txt"),
        brief.clone(),
        context.clone(),
    ];
    let before = lists(&paths);
    let [reader, other] = [READS_IT, GUARDS].map(sid_of);
    let names = |path: &Path, sid: &str| read_sddl(path).contains(sid);
    let both = |sid: &str| [names(&paths[0], sid), names(&paths[1], sid)];

    guards(&case, &[(&context, Guard::ReadOnly)]);
    let guard = mate(&case, GUARDS, &[(&notes, Guard::ReadOnly)]);
    succeeds(starting(&case.profile, &case.project, None));
    succeeds(starting(&guard, &case.project, None));
    assert_eq!(both(&reader), [true; 2], "the situation is made");

    let hidden = [
        (context.as_path(), Guard::Hidden),
        (brief.as_path(), Guard::ReadOnly),
    ];
    guards(&case, &hidden);
    for _ in 0..2 {
        succeeds(starting(&case.profile, &case.project, None));
        assert_eq!(both(&reader), [false; 2], "{:?}", lists(&paths));
        assert_eq!(both(&other), [true; 2], "{:?}", lists(&paths));
        assert!(names(&brief, &reader), "{}", read_sddl(&brief));
    }
    release(&guard, GUARDS).unwrap();
    assert_eq!(both(&reader), [false; 2], "{:?}", lists(&paths));
    release(&case.profile, READS_IT).unwrap();
    assert_eq!(lists(&paths), before);
}

/// An agent starts while another one has a folder hidden from everybody: whichever comes first, no file in
/// there lets the first one in afterwards, and each has its list back at the end.
#[test]
fn a_start_beside_one_that_hides_a_folder_leaves_no_file_open() {
    const HIDES: &str = "crazyagent.test.guarded.hides";
    const BESIDE: &str = "crazyagent.test.guarded.beside";
    const ROUNDS: usize = 4;
    let case = case(HIDES);
    let context = case.project.join("context");
    let files = many(&context, 1_000);
    let before = lists(&files);
    guards(&case, &[(&context, Guard::Hidden)]);
    let other = mate(&case, BESIDE, &[]);
    let sid = sid_of(BESIDE);
    for round in 0..ROUNDS {
        std::thread::scope(|scope| {
            for profile in [&case.profile, &other] {
                scope.spawn(|| succeeds(starting(profile, &case.project, None)));
            }
        });
        let open: Vec<String> = lists(&files)
            .into_iter()
            .filter(|list| list.contains(&sid))
            .collect();
        assert!(open.is_empty(), "round {round}: {} {open:?}", open.len());
        release(&case.profile, HIDES).unwrap();
        release(&other, BESIDE).unwrap();
        assert!(lists(&files) == before, "round {round}");
    }
}

/// A file a program is deleting and may take back while the program holds it.
struct Deleting(File);

impl Deleting {
    fn of(path: &Path) -> Self {
        let file = OpenOptions::new().access_mode(DELETE).open(path).unwrap();
        let this = Self(file);
        this.mark(true);
        this
    }

    fn mark(&self, delete: bool) {
        let asked = FILE_DISPOSITION_INFO { DeleteFile: delete };
        // SAFETY: the handle is open, and the call reads one whole record that outlives it.
        let marked = unsafe {
            SetFileInformationByHandle(
                self.0.as_raw_handle(),
                FileDispositionInfo,
                std::ptr::from_ref(&asked).cast(),
                size_of::<FILE_DISPOSITION_INFO>() as u32,
            )
        };
        assert_ne!(marked, 0, "{}", std::io::Error::last_os_error());
    }

    fn taken_back(self) {
        self.mark(false);
    }
}

/// A program is deleting a file while the agent loses the folder it is in, and takes that back later. The
/// agent does not start and is not released with the file as it was: each time the file is named, and once
/// the program is done the start and the release have it follow. A file that is gone in time, and one that an
/// agent does not lose, stop nothing.
#[test]
fn a_file_that_is_being_deleted_does_not_escape_a_guard_or_a_release() {
    const CONTAINER: &str = "crazyagent.test.guarded.deleting";
    const MODIFY: &str = "0x1301bf";
    let case = case(CONTAINER);
    let [context, readme] = ["context", "readme.txt"].map(|name| case.project.join(name));
    let [draft, late] = ["draft.txt", "late.txt"].map(|name| context.join(name));
    for file in [&draft, &late] {
        fs::write(file, "x").unwrap();
    }
    let paths = [draft.clone()];
    let before = lists(&paths);
    guards(&case, &[(&readme, Guard::ReadOnly)]);
    let deleting = Deleting::of(&late);
    succeeds(starting(&case.profile, &case.project, None));
    drop(deleting);
    let writes = format!("{MODIFY};;;{}", sid_of(CONTAINER));
    assert!(read_sddl(&draft).contains(&writes), "{}", read_sddl(&draft));

    let refused = |named: &Path| {
        let began = Instant::now();
        let done = output(starting(&case.profile, &case.project, None), &ENDS);
        let told = ran(&done);
        say(&format!(
            "beside a program that deletes, after {:?}: {told}",
            began.elapsed()
        ));
        assert_eq!(done.status.code(), Some(i32::from(REFUSED_EXIT)), "{told}");
        assert!(names(&told, &plain(named)), "{told}");
    };
    let both = [
        (context.as_path(), Guard::ReadOnly),
        (readme.as_path(), Guard::ReadOnly),
    ];
    guards(&case, &both);
    for named in [&draft, &readme] {
        let deleting = Deleting::of(named);
        refused(named);
        deleting.taken_back();
    }
    fs::write(&late, "x").unwrap();
    let deleting = Deleting::of(&late);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let never =
                Wait::lasting(Duration::from_millis(100)).answer(|| Ok::<Option<()>, ()>(None));
            assert_eq!(never, Ok(None));
            drop(deleting);
        });
        succeeds(starting(&case.profile, &case.project, None));
    });
    let now = read_sddl(&draft);
    assert!(
        !now.contains(&writes) && now.contains(&sid_of(CONTAINER)),
        "{now}"
    );

    let deleting = Deleting::of(&draft);
    let left = release(&case.profile, CONTAINER);
    assert!(
        matches!(&left, Err(BoundaryError::Stays { count: 1, first, .. }) if *first == plain(&draft)),
        "{left:?}"
    );
    deleting.taken_back();
    release(&case.profile, CONTAINER).unwrap();
    assert_eq!(lists(&paths), before);
}

/// The guard of a folder ends while a program is deleting a file in there, as its agent is released or starts
/// without the guard, and the program takes the deletion back. The release tells the file once. The next release
/// or start has the file follow the folder again: another agent that writes in the project can write it, too.
#[test]
fn a_file_whose_deletion_is_taken_back_follows_once_its_guard_ended() {
    const CONTAINER: &str = "crazyagent.test.guarded.back";
    const MATE: &str = "crazyagent.test.guarded.back-mate";
    let writes = format!("0x1301bf;;;{}", sid_of(CONTAINER));
    let mut wrong = Vec::new();
    for released in [true, false] {
        let case = case(CONTAINER);
        guards(&case, &[]);
        let context = case.project.join("context");
        let paths = [context.join("brief.md"), context.clone()];
        let before = lists(&paths);
        let writable = || lists(&paths).iter().all(|list| list.contains(&writes));
        let mate = mate(&case, MATE, &[(&context, Guard::ReadOnly)]);
        succeeds(starting(&mate, &case.project, None));
        succeeds(starting(&case.profile, &case.project, None));
        assert!(
            !writable(),
            "the situation is made: the guard bounds the agent"
        );

        let deleting = Deleting::of(&paths[0]);
        if released {
            let left = release(&mate, MATE);
            assert!(
                matches!(&left, Err(BoundaryError::Stays { count: 1, first, .. }) if *first == plain(&paths[0])),
                "{left:?}"
            );
            deleting.taken_back();
            release(&mate, MATE).unwrap();
        } else {
            let mut free = BoundaryProfile::load(&mate).unwrap();
            free.guarded.clear();
            fs::write(&mate, free.encode().unwrap()).unwrap();
            succeeds(starting(&mate, &case.project, None));
            deleting.taken_back();
            succeeds(starting(&mate, &case.project, None));
        }
        let now = (writable(), lists(&paths));
        if !released {
            release(&mate, MATE).unwrap();
        }
        release(&case.profile, CONTAINER).unwrap();
        if !now.0 || lists(&paths) != before {
            wrong.push((released, now.1));
        }
    }
    assert!(wrong.is_empty(), "the agent is locked out: {wrong:?}");
}

/// The same below a folder whose lists never said what they inherited: each comes back byte for byte.
#[test]
fn lists_that_never_said_what_they_inherited_come_back_from_a_guard() {
    const CONTAINER: &str = "crazyagent.test.guarded.plain";
    let case = case_in(CONTAINER, false);
    let context = case.project.join("context");
    let paths = [
        context.clone(),
        context.join("brief.md"),
        case.project.clone(),
    ];
    let before = lists(&paths);
    for _ in 0..2 {
        succeeds(starting(&case.profile, &case.project, None));
        assert!(
            lists(&paths)
                .iter()
                .zip(&before)
                .all(|(now, then)| now != then)
        );
        release(&case.profile, CONTAINER).unwrap();
        assert_eq!(lists(&paths), before);
    }
}

/// A file in a guarded folder lets every packaged program write, and its list cannot be changed: the agent
/// is not started, the file is named, and once its list can be changed the agent starts. An account that
/// may restore every file changes that list, too, and starts the agent at once.
#[test]
fn a_file_that_lets_an_agent_do_more_than_its_guard_refuses_the_start() {
    const CONTAINER: &str = "crazyagent.test.guarded.open";
    let case = case(CONTAINER);
    let brief = case.project.join("context").join("brief.md");
    let before = entries(&brief);
    let fixed = "(A;;0x1200a9;;;OW)(A;;0x1200a9;;;SY)(A;ID;0x1301bf;;;AC)";
    write_raw(&brief, &format!("D:ARAI{fixed}"));
    let refused = output(starting(&case.profile, &case.project, None), &ENDS);
    let told = ran(&refused);
    say(&format!("a file that lets an agent do more: {told}"));
    if refused.status.success() {
        let rights = Command::new(system("whoami.exe"))
            .arg("/priv")
            .output()
            .unwrap();
        let rights = String::from_utf8_lossy(&rights.stdout).into_owned();
        let mut restores = rights
            .lines()
            .filter(|line| line.contains("SeRestorePrivilege"));
        assert!(restores.any(|line| line.contains("Enabled")), "{rights}");
        let now = entries(&brief);
        assert!(!now.contains("0x1301bf;;;AC"), "{now}");
        assert!(now.contains(&sid_of(CONTAINER)), "{now}");
    } else {
        assert_eq!(
            refused.status.code(),
            Some(i32::from(REFUSED_EXIT)),
            "{told}"
        );
        assert!(
            told.contains("do more than it may") && told.contains("brief.md"),
            "{told}"
        );
    }
    fs::remove_file(&brief).unwrap();
    fs::write(&brief, "brief\r\n").unwrap();
    succeeds(starting(&case.profile, &case.project, None));
    release(&case.profile, CONTAINER).unwrap();
    assert_eq!(entries(&brief), before);
}

/// A program is deleting a thousand files while the agent is released from the folder they are in. While it
/// finishes none of them, the release waits for all of them once and tells how many are there still. Then they
/// go one after the other for far longer than that wait, and a release beside that names none of them. Where they
/// paused for as long as it waits, that says nothing, and another round is asked, of which there are few.
#[test]
fn a_thousand_files_in_deletion_hold_a_release_up_once() {
    const CONTAINER: &str = "crazyagent.test.guarded.thousand";
    const FILES: usize = 1_000;
    const PAUSE: Duration = Duration::from_millis(50);
    const ROUNDS: usize = 5;
    let case = case(CONTAINER);
    guards(&case, &[]);
    let many = case.project.join("many");
    fs::create_dir(&many).unwrap();
    let files: Vec<PathBuf> = (0..FILES)
        .map(|file| many.join(format!("{file}.txt")))
        .collect();
    for _ in 0..ROUNDS {
        for file in &files {
            fs::write(file, "x").unwrap();
        }
        succeeds(starting(&case.profile, &case.project, None));
        let mut deleting: Vec<Deleting> = files.iter().map(|file| Deleting::of(file)).collect();
        let began = Instant::now();
        let left = release(&case.profile, CONTAINER);
        let stays = began.elapsed();
        let all = matches!(&left, Err(BoundaryError::Stays { count: FILES, .. }));
        assert!(all, "{left:?}");
        let began = Instant::now();
        let (left, paused) = std::thread::scope(|scope| {
            let paused = scope.spawn(|| {
                let (mut last, mut longest) = (began, Duration::ZERO);
                while !deleting.is_empty() {
                    for one in deleting.drain(deleting.len() - FILES / 40..) {
                        drop(one);
                        longest = longest.max(last.elapsed());
                        last = Instant::now();
                    }
                    let never = Wait::lasting(PAUSE).answer(|| Ok::<Option<()>, ()>(None));
                    assert_eq!(never, Ok(None));
                }
                longest
            });
            (release(&case.profile, CONTAINER), paused.join().unwrap())
        });
        let goes = began.elapsed();
        say(&format!(
            "a release beside {FILES} files in deletion: {stays:?}, {goes:?} as they go, paused {paused:?}"
        ));
        assert!(stays < SOON / 6, "{stays:?}");
        if paused >= ANSWER_WAIT {
            continue;
        }
        assert!(left.is_ok(), "files that go are told as left: {left:?}");
        assert!(goes < SOON / 6, "{goes:?}");
        return;
    }
    panic!("the files paused for {ANSWER_WAIT:?} or longer in each of {ROUNDS} rounds");
}

/// What the owner lets one container do, or keeps one from, on a guarded folder is there still once an agent that
/// guards the folder started again and the last guard ended: for a container nobody knows and for one of an agent
/// that works in the project.
#[test]
fn an_owners_entry_for_one_container_outlives_the_guards() {
    const GUARDS: &str = "crazyagent.test.guarded.owner";
    const WRITES: &str = "crazyagent.test.guarded.owner.mate";
    const NOBODY: &str = "crazyagent.test.guarded.owner.nobody";
    for guard in [Guard::ReadOnly, Guard::Hidden] {
        let case = case(GUARDS);
        let context = case.project.join("context");
        guards(&case, &[(&context, guard)]);
        let writes = mate(&case, WRITES, &[]);
        succeeds(starting(&writes, &case.project, None));
        succeeds(starting(&case.profile, &case.project, None));

        let known = entries(&context);
        for container in [WRITES, NOBODY] {
            let sid = sid_of(container);
            icacls(&context, &["/deny", &format!("*{sid}:(OI)(CI)(W)")]);
        }
        if guard == Guard::ReadOnly {
            let sid = sid_of(NOBODY);
            icacls(&context, &["/grant", &format!("*{sid}:(OI)(CI)(RX)")]);
        }
        let changed = entries(&context);
        let owners: Vec<&str> = changed
            .split_inclusive(')')
            .filter(|entry| entry.contains("S-1-15-2-") && !known.contains(entry))
            .map(|entry| &entry[entry.find('(').unwrap()..])
            .collect();
        let wanted = if guard == Guard::ReadOnly { 3 } else { 2 };
        assert_eq!(owners.len(), wanted, "{known}\n{changed}");

        succeeds(starting(&case.profile, &case.project, None));
        let again = entries(&context);
        release(&case.profile, GUARDS).unwrap();
        let last = entries(&context);
        for entry in owners {
            assert!(again.contains(entry), "{entry} after a start: {again}");
            assert!(last.contains(entry), "{entry} after the guard: {last}");
        }
        assert!(!last.contains(&sid_of(GUARDS)), "{last}");
        release(&writes, WRITES).unwrap();
        assert!(!entries(&context).contains(&sid_of(WRITES)));
    }
}

/// Every packaged program may read the project. One agent guards a folder in another one, and then a second agent
/// has the outer one hidden: it is not started while the inner one would let it in, the refusal names that folder,
/// and it starts once the guard there ended. All have their lists back at the end.
#[test]
fn a_hidden_folder_lets_nobody_in_by_an_entry_for_every_program() {
    const HIDDEN: &str = "crazyagent.test.guarded.every";
    const GUARDS: &str = "crazyagent.test.guarded.every.inner";
    const EVERY: &str = ";;;AC)";
    let case = case(HIDDEN);
    let context = case.project.join("context");
    let notes = context.join("notes");
    fs::create_dir(&notes).unwrap();
    fs::write(notes.join("file.txt"), "x").unwrap();
    icacls(&case.project, &["/grant", "*S-1-15-2-1:(OI)(CI)(RX)"]);
    let paths = [notes.clone(), notes.join("file.txt"), context.clone()];
    let before = lists(&paths);
    let own = |list: &str| {
        let mut entries = list.split_inclusive(')');
        entries.any(|entry| entry.contains(EVERY) && !entry.contains("ID"))
    };
    assert!(
        before.iter().all(|list| list.contains(EVERY) && !own(list)),
        "the situation is made: everybody is let in from above: {before:?}"
    );

    let guard = mate(&case, GUARDS, &[(&notes, Guard::ReadOnly)]);
    succeeds(starting(&guard, &case.project, None));
    let (inner, outer) = (read_sddl(&notes), read_sddl(&context));
    assert!(
        inner.starts_with("D:P") && own(&inner),
        "the situation is made: the inner folder lets everybody in by itself: {inner}"
    );
    let writes = format!("0x1301bf;;;{}", sid_of(GUARDS));
    assert!(
        outer.contains(EVERY) && outer.contains(&writes) && !inner.contains(&writes),
        "the situation is made: the outer folder lets everybody in and the other agent write: {outer}"
    );
    guards(&case, &[(&context, Guard::Hidden)]);
    let refused = output(starting(&case.profile, &case.project, None), &ENDS);
    let told = ran(&refused);
    assert_eq!(
        refused.status.code(),
        Some(i32::from(REFUSED_EXIT)),
        "the agent reads what is hidden from it: {told}"
    );
    assert!(
        told.contains("another agent protects it") && told.contains("notes"),
        "{told}"
    );
    let said = String::from_utf8_lossy(&refused.stderr);
    let last = said.trim_end().lines().last().unwrap();
    assert!(
        last.contains("another agent of this project protects something inside a folder")
            && last.ends_with(&format!("The folder is {}", plain(&context))),
        "{told}"
    );

    release(&guard, GUARDS).unwrap();
    succeeds(starting(&case.profile, &case.project, None));
    let now = lists(&paths);
    assert!(!now.iter().any(|list| list.contains(EVERY)), "{now:?}");
    release(&case.profile, HIDDEN).unwrap();
    assert_eq!(lists(&paths), before);
}

/// Another packaged program has all rights on the project. An agent that guards a folder in it takes some of them
/// for good: its first start says that in one line that names the project, and its second one has nothing to say.
#[test]
fn a_start_says_once_that_it_narrows_the_project_for_others() {
    const GUARDS: &str = "crazyagent.test.guarded.narrows";
    const OTHER: &str = "crazyagent.test.guarded.narrows.other";
    let case = case(GUARDS);
    let context = case.project.join("context");
    let other = format!("*{}:(OI)(CI)F", sid_of(OTHER));
    icacls(&case.project, &["/grant", &other]);
    guards(&case, &[(&context, Guard::ReadOnly)]);
    let line = format!("change files in {} from now on", plain(&case.project));
    for times in [1, 0] {
        let started = output(starting(&case.profile, &case.project, None), &ENDS);
        let told = ran(&started);
        assert!(started.status.success(), "{told}");
        let said = String::from_utf8_lossy(&started.stderr);
        assert_eq!(said.matches(&line).count(), times, "{told}");
    }
    release(&case.profile, GUARDS).unwrap();
}

/// The list of a protected folder is too long to keep: the agent is refused, every list stays as it is, and nothing
/// is said to be narrowed. The next start goes through that folder before it changes the project: with a file in
/// there that it cannot finish with it is refused, and still says nothing. Once released, the agent starts as a new
/// one: it narrows the project, which is said, and the same file refuses it after that. The next start has nothing
/// more to say.
#[test]
fn a_start_that_is_refused_tells_only_what_it_narrowed() {
    const GUARDS: &str = "crazyagent.test.guarded.refused";
    const OTHER: &str = "crazyagent.test.guarded.refused.other";
    let case = case(GUARDS);
    let context = case.project.join("context");
    let other = format!("*{}:(OI)(CI)F", sid_of(OTHER));
    icacls(&case.project, &["/grant", &other]);
    guards(&case, &[(&context, Guard::ReadOnly)]);
    let line = format!("change files in {} from now on", plain(&case.project));
    let start = || {
        let done = output(starting(&case.profile, &case.project, None), &ENDS);
        let said = String::from_utf8_lossy(&done.stderr);
        (done.status.code(), said.matches(&line).count(), ran(&done))
    };
    let refused = |why: &str| {
        let (code, narrows, told) = start();
        assert_eq!(code, Some(i32::from(REFUSED_EXIT)), "{told}");
        assert!(names(&told, why), "{told}");
        (narrows, told)
    };

    let short = read_sddl(&context).replacen("D:AI", "D:ARAI", 1);
    let many = (0..300).map(|one| format!("(A;OICI;0x1200a9;;;S-1-15-2-99-{one})"));
    let at = short.find('(').unwrap();
    let many = many.collect::<String>();
    write_raw(&context, &format!("{}{many}{}", &short[..at], &short[at..]));
    let paths = [context.clone(), case.project.clone()];
    let before = lists(&paths);
    let (said, told) = refused("too long to keep");
    assert_eq!(lists(&paths), before, "a refused start changes a list");
    assert_eq!(said, 0, "it tells what it did not do: {told}");

    write_raw(&context, &short);
    let brief = context.join("brief.md");
    let deleting = Deleting::of(&brief);
    let (said, told) = refused(&plain(&brief));
    assert_eq!(read_sddl(&case.project), before[1], "{told}");
    assert_eq!(said, 0, "it did not come to the project: {told}");
    deleting.taken_back();

    release(&case.profile, GUARDS).unwrap();
    assert_eq!(read_sddl(&case.project), before[1]);
    let deleting = Deleting::of(&brief);
    let (said, told) = refused(&plain(&brief));
    assert_ne!(read_sddl(&case.project), before[1], "{told}");
    assert_eq!(said, 1, "it narrowed the project: {told}");
    deleting.taken_back();
    let (code, narrows, told) = start();
    assert_eq!((code, narrows), (Some(0), 0), "{told}");
    release(&case.profile, GUARDS).unwrap();
}

/// What the owner let other packaged programs do on a folder, there or above it, before an agent guarded it is all
/// there after the owner changed the folder meanwhile and the last guard ended, and so is that change.
#[test]
fn what_the_owner_lets_others_do_is_whole_after_the_guards() {
    const GUARDS: &str = "crazyagent.test.guarded.whole";
    const NOBODY: &str = "crazyagent.test.guarded.whole.nobody";
    const ABOVE: &str = "crazyagent.test.guarded.whole.above";
    const ABLE: &str = "S-1-15-3-1";
    for guard in [Guard::ReadOnly, Guard::Hidden] {
        let case = case(GUARDS);
        let context = case.project.join("context");
        let (nobody, above) = (sid_of(NOBODY), sid_of(ABOVE));
        icacls(
            &case.project,
            &["/grant", &format!("*{above}:(OI)(CI)(RX)")],
        );
        for sid in [&nobody, ABLE] {
            icacls(&context, &["/grant", &format!("*{sid}:(OI)(CI)(M)")]);
        }
        let of_others = |list: &str| -> Vec<String> {
            let entries = list.split_inclusive(')');
            let others = entries.filter(|entry| entry.contains(";;;S-1-15-"));
            let own = others.map(|entry| entry[entry.find('(').unwrap()..].replace("ID;", ";"));
            own.collect()
        };
        let before = of_others(&entries(&context));
        assert_eq!(before.len(), 3, "{before:?}");

        guards(&case, &[(&context, guard)]);
        succeeds(starting(&case.profile, &case.project, None));
        let guarded = read_sddl(&context);
        assert!(
            guarded.starts_with("D:P") && of_others(&guarded) != before,
            "the situation is made: the guard lets others do less: {guarded}"
        );
        icacls(&context, &["/grant", "*S-1-5-4:(OI)(CI)(RX)"]);
        let changed = read_sddl(&context);
        assert!(
            changed.contains(";;;IU)"),
            "the situation is made: {changed}"
        );
        succeeds(starting(&case.profile, &case.project, None));
        release(&case.profile, GUARDS).unwrap();
        let last = entries(&context);
        let mut after = of_others(&last);
        for entry in before {
            let at = after.iter().position(|held| *held == entry);
            let at = at.unwrap_or_else(|| panic!("{entry} is not whole after the guard: {last}"));
            after.swap_remove(at);
        }
        assert_eq!(after, Vec::<String>::new(), "{last}");
        assert!(last.contains(";;;IU)"), "the owner's change: {last}");
    }
}

/// An agent reads a project and writes in one folder there, and then may only read that one with the rest. It reads
/// all in there from its next start on, and a start after that changes nothing.
#[test]
fn a_folder_an_agent_wrote_in_is_read_by_it_with_the_rest_afterwards() {
    const CONTAINER: &str = "crazyagent.test.guarded.narrower";
    let case = case(CONTAINER);
    let context = case.project.join("context");
    let notes = context.join("notes");
    fs::create_dir(&notes).unwrap();
    fs::write(notes.join("file.txt"), "x").unwrap();
    let paths = [context.clone(), notes.clone(), notes.join("file.txt")];
    let before = lists(&paths);
    let sid = sid_of(CONTAINER);
    let count = |right: &str| {
        let entry = format!("{right};;;{sid})");
        let lists = lists(&paths);
        lists.iter().filter(|list| list.contains(&entry)).count()
    };
    let mut profile = case.base.clone();
    profile.guarded.clear();
    profile.read_roots = vec![plain(&case.project)];
    profile.write_roots[0] = plain(&context);
    install(&case, &profile);
    succeeds(starting(&case.profile, &case.project, None));
    assert!(
        count("0x1301bf") == 3 && read_sddl(&case.project).contains(&format!("0x1200a9;;;{sid})")),
        "the situation is made: it writes there and reads the rest: {:?}",
        lists(&paths)
    );

    profile.write_roots.remove(0);
    install(&case, &profile);
    succeeds(starting(&case.profile, &case.project, None));
    let now = lists(&paths);
    assert!(
        count("0x1200a9") == 3,
        "the agent is locked out of what its profile names: {now:?}"
    );
    assert_eq!(count("0x1301bf"), 0, "the agent still writes: {now:?}");
    succeeds(starting(&case.profile, &case.project, None));
    assert_eq!(lists(&paths), now);
    release(&case.profile, CONTAINER).unwrap();
    assert_eq!(lists(&paths), before);
}
