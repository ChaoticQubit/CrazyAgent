use super::boxes::{
    ANY_PACKAGE, Giving, How, READS, Started, WRITES, container, grant, id_at, links,
    new_capability, plain, shut, start, walk,
};
use super::rows::{LAG_ENDS, SETTLES, fresh, largest, load, millis, probe, yes};
use super::{
    ACTION_AT, ADDED, Change, FOLDER_AT, ID_AT, MARKER, MODIFIED, Model, NAME_AT, NAME_BYTES_AT,
    REMOVED, Report, Seen, came, each_report, name, went,
};
use crazyagent_win_sandbox::wait::Wait;
use std::collections::HashSet;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::mem::offset_of;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::process::Child;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{
    ERROR_INVALID_PARAMETER, ERROR_IO_PENDING, ERROR_NOTIFY_ENUM_DIR, FILETIME,
    INVALID_HANDLE_VALUE, NTSTATUS, STATUS_DELETE_PENDING, WAIT_OBJECT_0,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, DELETE, FILE_DISPOSITION_INFO, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_FLAG_OVERLAPPED, FILE_ID_DESCRIPTOR, FILE_ID_DESCRIPTOR_0,
    FILE_LIST_DIRECTORY, FILE_NOTIFY_CHANGE, FILE_NOTIFY_CHANGE_DIR_NAME,
    FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_SECURITY, FILE_NOTIFY_EXTENDED_INFORMATION,
    FILE_READ_ATTRIBUTES, FILE_READ_DATA, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    FileDispositionInfo, FileIdType, GetFinalPathNameByHandleW, OPEN_EXISTING, OpenFileById,
    READ_CONTROL, ReadDirectoryChangesExW, ReadDirectoryNotifyExtendedInformation,
    SetFileInformationByHandle, WRITE_DAC,
};
use windows_sys::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows_sys::Win32::System::Threading::{
    CreateEventW, GetProcessIoCounters, GetProcessTimes, INFINITE, IO_COUNTERS, SetEvent,
    WaitForMultipleObjects, WaitForSingleObject,
};
use windows_sys::Win32::UI::Shell::{
    FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, SHFILEOPSTRUCTW,
};

const _: () = assert!(offset_of!(FILE_NOTIFY_EXTENDED_INFORMATION, Action) == ACTION_AT);
const _: () = assert!(offset_of!(FILE_NOTIFY_EXTENDED_INFORMATION, FileId) == ID_AT);
const _: () = assert!(offset_of!(FILE_NOTIFY_EXTENDED_INFORMATION, ParentFileId) == FOLDER_AT);
const _: () =
    assert!(offset_of!(FILE_NOTIFY_EXTENDED_INFORMATION, FileNameLength) == NAME_BYTES_AT);
const _: () = assert!(offset_of!(FILE_NOTIFY_EXTENDED_INFORMATION, FileName) == NAME_AT);

/// The folder below a watched one that holds its markers.
pub const MARKS: &str = ".crazyagent-marks";
/// How long a marker's report may take before the watch counts as broken.
pub const MARK_LIMIT: Duration = Duration::from_secs(2);
/// How many filled buffers wait to be worked off before the reader stops taking new ones.
const QUEUED: usize = 8;
const ALL: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
/// What the host needs to change the list of a file.
pub const TO_CHANGE: u32 = READ_CONTROL | WRITE_DAC | FILE_READ_ATTRIBUTES;

#[link(name = "ntdll")]
unsafe extern "system" {
    fn RtlGetLastNtStatus() -> NTSTATUS;
}

pub fn wide(path: &Path) -> Vec<u16> {
    let units: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    assert_eq!(units.iter().filter(|unit| **unit == 0).count(), 1);
    units
}

/// The exact system status of the last call that failed on this thread.
pub fn last_status() -> NTSTATUS {
    // SAFETY: this only reads what the thread keeps.
    unsafe { RtlGetLastNtStatus() }
}

pub fn last_error() -> u32 {
    io::Error::last_os_error()
        .raw_os_error()
        .map_or(0, i32::cast_unsigned)
}

/// Opens a file or folder without following a link and without keeping others from it. Inputs: the
/// path, the rights and more flags. Output: the handle or the Windows error.
pub fn opened(path: &Path, rights: u32, flags: u32) -> Result<OwnedHandle, u32> {
    let path = wide(path);
    // SAFETY: the path ends in a zero and outlives the call.
    let handle = unsafe {
        CreateFileW(
            path.as_ptr(),
            rights,
            ALL,
            null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT | flags,
            null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(last_error());
    }
    // SAFETY: the handle is new and nothing else owns it.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

/// Opens a file or folder by its number. Inputs: a handle on its volume, the number and the rights.
/// Output: the handle, or the Windows error and the exact system status.
pub fn opened_by_id(
    volume: &OwnedHandle,
    id: i64,
    rights: u32,
) -> Result<OwnedHandle, (u32, NTSTATUS)> {
    let which = FILE_ID_DESCRIPTOR {
        dwSize: size_of::<FILE_ID_DESCRIPTOR>() as u32,
        Type: FileIdType,
        Anonymous: FILE_ID_DESCRIPTOR_0 { FileId: id },
    };
    // SAFETY: the volume handle is live and the descriptor has the size it names.
    let handle = unsafe {
        OpenFileById(
            volume.as_raw_handle(),
            &which,
            rights,
            ALL,
            null(),
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
        )
    };
    let status = last_status();
    if handle == INVALID_HANDLE_VALUE {
        return Err((last_error(), status));
    }
    // SAFETY: the handle is new and nothing else owns it.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

/// Where an open file is now. Output: its path, or the Windows error.
pub fn place_of(file: &OwnedHandle) -> Result<PathBuf, u32> {
    let mut path = vec![0u16; 33_000];
    // SAFETY: the handle is live and the buffer has the size the call is told.
    let long = unsafe {
        GetFinalPathNameByHandleW(
            file.as_raw_handle(),
            path.as_mut_ptr(),
            path.len() as u32,
            0,
        )
    } as usize;
    if long == 0 || long >= path.len() {
        return Err(last_error());
    }
    Ok(OsString::from_wide(&path[..long]).into())
}

/// An event that stays set once it is.
pub fn event() -> OwnedHandle {
    // SAFETY: no name and no security are given.
    let event = unsafe { CreateEventW(null(), 1, 0, null()) };
    assert!(!event.is_null(), "{}", io::Error::last_os_error());
    // SAFETY: the event is new and nothing else owns it.
    unsafe { OwnedHandle::from_raw_handle(event) }
}

pub fn set(event: &OwnedHandle) {
    // SAFETY: the event is live.
    assert_ne!(unsafe { SetEvent(event.as_raw_handle()) }, 0);
}

/// Has the shell delete a file or folder so that it can be brought back. Input: the path. Output: the
/// shell's answer, 0 when it did.
pub fn recycled(path: &Path) -> i32 {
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

/// What a watch is for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum For {
    /// The names, and every file that left is looked up by its number, as the host would.
    Names,
    /// As before, and the names found in the folders are kept to compare them with the disk.
    Build,
    /// As before, and every report is kept.
    Moves,
    /// The files whose access list changed.
    Lists,
}

/// What looking up the files that left said: how many were asked for, are gone, are still below the
/// watched folder, are outside of it, are being deleted, and could not be opened for another reason,
/// which retires a capability.
#[derive(Clone, Copy, Debug, Default)]
pub struct Left {
    pub asked: usize,
    pub gone: usize,
    pub inside: usize,
    pub outside: usize,
    pub ending: usize,
    pub refused: usize,
    pub refusal: (u32, NTSTATUS),
}

/// One report that is kept: what happened, the file's number and its path below the folder.
#[derive(Clone, Debug)]
pub struct Kept {
    pub action: u32,
    pub id: i64,
    pub path: PathBuf,
}

/// Everything a watch learned. `fullest` is the most bytes one reading gave, `failed` the error that
/// ended the reading before it was told to end.
#[derive(Default)]
pub struct Told {
    pub seen: Seen,
    pub model: Model,
    pub kept: Vec<Kept>,
    pub lists: HashSet<i64>,
    pub left: Left,
    pub readings: usize,
    pub fullest: usize,
    pub failed: Option<u32>,
}

struct Shared {
    told: Mutex<Told>,
    more: Condvar,
    breaks: AtomicUsize,
}

enum Message {
    Reports(Vec<u8>),
    Broke,
    Failed(u32),
}

/// How a marker came back: its report and all before it were worked off within that time, Windows
/// told a break first, or nothing came in time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Marked {
    Reported(Duration),
    Broke,
    Late,
}

/// The number of the next marker of any watch. A name that is there already would give no report.
static NEXT_MARKER: AtomicU32 = AtomicU32::new(0);

/// How far behind a watch was: the marker's number, how long it took to make its file, and how it came
/// back, counted from before the file was made.
#[derive(Clone, Copy, Debug)]
pub struct Lag {
    pub number: u32,
    pub wrote: Duration,
    pub back: Marked,
}

/// A watch on a folder with all below it, read on one thread and worked off on another.
pub struct Watch {
    root: PathBuf,
    shared: Arc<Shared>,
    stop: Arc<OwnedHandle>,
    threads: Vec<JoinHandle<()>>,
}

impl Watch {
    /// Opens a watch and returns when changes are caught. Inputs: the folder, whose path Windows gave,
    /// the size of the buffer and the purpose, and an event before which nothing is read after the
    /// first reports. Output: the watch, or the Windows error of the first reading.
    pub fn open(
        root: &Path,
        buffer: usize,
        purpose: For,
        held: Option<Arc<OwnedHandle>>,
    ) -> Result<Self, u32> {
        fs::create_dir_all(root.join(MARKS)).expect("the folder of the markers");
        let directory = opened(root, FILE_LIST_DIRECTORY, FILE_FLAG_OVERLAPPED)?;
        let volume = opened(root, FILE_READ_ATTRIBUTES, 0)?;
        let shared = Arc::new(Shared {
            told: Mutex::default(),
            more: Condvar::new(),
            breaks: AtomicUsize::new(0),
        });
        let stop = Arc::new(event());
        let (filled, queue) = sync_channel(QUEUED);
        let (ready, begun) = sync_channel(1);
        let reading = Reading {
            directory,
            stop: Arc::clone(&stop),
            held,
            filter: if purpose == For::Lists {
                FILE_NOTIFY_CHANGE_SECURITY | FILE_NOTIFY_CHANGE_FILE_NAME
            } else {
                FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME
            },
            buffer,
        };
        let reader = std::thread::spawn(move || reading.go(&filled, &ready));
        let (told, top) = (Arc::clone(&shared), root.to_path_buf());
        let worker = std::thread::spawn(move || work_off(&queue, &told, &volume, &top, purpose));
        let watch = Self {
            root: root.to_path_buf(),
            shared,
            stop,
            threads: vec![reader, worker],
        };
        match begun.recv().expect("the reader says how it began") {
            Ok(()) => Ok(watch),
            Err(code) => {
                watch.close();
                Err(code)
            }
        }
    }

    /// How many breaks there were so far; a reading that failed counts as one.
    pub fn breaks(&self) -> usize {
        self.shared.breaks.load(Ordering::Acquire)
    }

    /// Makes a marker file under a new name and waits until its report is worked off. Input: the longest
    /// wait. Output: the marker's number and how it came back.
    pub fn mark(&self, limit: Duration) -> (u32, Marked) {
        let lag = self.lag(limit);
        (lag.number, lag.back)
    }

    /// As [`Watch::mark`], with the time the file took.
    pub fn lag(&self, limit: Duration) -> Lag {
        let number = NEXT_MARKER.fetch_add(1, Ordering::Relaxed);
        let before = self.breaks();
        let began = Instant::now();
        fs::File::create_new(self.root.join(MARKS).join(name(MARKER, number))).expect("a marker");
        let wrote = began.elapsed();
        let back = |back| Lag {
            number,
            wrote,
            back,
        };
        let mut told = self.shared.told.lock().unwrap();
        loop {
            if told.seen.place(MARKER, came(number)).is_some() {
                return back(Marked::Reported(began.elapsed()));
            }
            if self.breaks() > before {
                return back(Marked::Broke);
            }
            let left = limit.saturating_sub(began.elapsed());
            if left.is_zero() {
                return back(Marked::Late);
            }
            told = self.shared.more.wait_timeout(told, left).unwrap().0;
        }
    }

    /// Waits until everything that was reported so far is worked off. Input: the longest wait for it.
    /// Output: whether it was.
    pub fn settled(&self, limit: Duration) -> bool {
        let until = Instant::now() + limit;
        while Instant::now() < until {
            let left = until.saturating_duration_since(Instant::now());
            match self.mark(left).1 {
                Marked::Reported(_) => return true,
                Marked::Late => return false,
                Marked::Broke => {}
            }
        }
        false
    }

    /// Ends the watch. Output: everything it learned.
    pub fn close(mut self) -> Told {
        set(&self.stop);
        for thread in self.threads.drain(..) {
            thread.join().expect("a thread of the watch");
        }
        std::mem::take(&mut self.shared.told.lock().unwrap())
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        set(&self.stop);
    }
}

struct Reading {
    directory: OwnedHandle,
    stop: Arc<OwnedHandle>,
    held: Option<Arc<OwnedHandle>>,
    filter: FILE_NOTIFY_CHANGE,
    buffer: usize,
}

impl Reading {
    /// Reads until it is told to stop, and asks again before the last reports are worked off.
    fn go(mut self, filled: &SyncSender<Message>, ready: &SyncSender<Result<(), u32>>) {
        let done = event();
        let mut buffer = vec![0u64; self.buffer / 8];
        let mut first = true;
        loop {
            let mut request = OVERLAPPED {
                hEvent: done.as_raw_handle(),
                ..OVERLAPPED::default()
            };
            // SAFETY: the buffer and the request stay where they are until the reading is complete,
            // which is waited for below on every way out.
            let asked = unsafe {
                ReadDirectoryChangesExW(
                    self.directory.as_raw_handle(),
                    buffer.as_mut_ptr().cast(),
                    u32::try_from(self.buffer).expect("a buffer below 4 GiB"),
                    1,
                    self.filter,
                    null_mut(),
                    &mut request,
                    None,
                    ReadDirectoryNotifyExtendedInformation,
                )
            };
            let error = last_error();
            let pending = asked != 0 || error == ERROR_IO_PENDING;
            if first {
                let said = if pending { Ok(()) } else { Err(error) };
                ready.send(said).expect("the opener waits");
                first = false;
            }
            if !pending {
                if error != ERROR_NOTIFY_ENUM_DIR {
                    let _ = filled.send(Message::Failed(error));
                    return;
                }
                if filled.send(Message::Broke).is_err() || self.stopped() {
                    return;
                }
                continue;
            }
            let Some(answer) = self.complete(&done, &request) else {
                return;
            };
            let message = match answer {
                Ok(0) | Err(ERROR_NOTIFY_ENUM_DIR) => Message::Broke,
                // SAFETY: Windows filled that many bytes of the buffer and is done with it.
                Ok(long) => Message::Reports(
                    unsafe { std::slice::from_raw_parts(buffer.as_ptr().cast::<u8>(), long) }
                        .to_vec(),
                ),
                Err(code) => Message::Failed(code),
            };
            let ends = matches!(message, Message::Failed(_));
            if filled.send(message).is_err() || ends || self.stopped() {
                return;
            }
            if let Some(held) = self.held.take() {
                // SAFETY: the event is live.
                unsafe { WaitForSingleObject(held.as_raw_handle(), INFINITE) };
            }
        }
    }

    /// Whether the watch was told to stop, which reports that come without a pause would hide.
    fn stopped(&self) -> bool {
        // SAFETY: the event is live.
        unsafe { WaitForSingleObject(self.stop.as_raw_handle(), 0) == WAIT_OBJECT_0 }
    }

    /// Waits for a reading. Inputs: its event and the request. Output: the bytes it gave or its error,
    /// or none when the watch was told to stop; the reading is over in each case.
    fn complete(&self, done: &OwnedHandle, request: &OVERLAPPED) -> Option<Result<usize, u32>> {
        let directory = self.directory.as_raw_handle();
        let events = [done.as_raw_handle(), self.stop.as_raw_handle()];
        // SAFETY: both events are live.
        let woken = unsafe { WaitForMultipleObjects(2, events.as_ptr(), 0, INFINITE) };
        let stopped = woken != WAIT_OBJECT_0;
        let mut long = 0;
        // SAFETY: the folder is open and the request is the one that was made on it.
        let given = unsafe {
            if stopped {
                CancelIoEx(directory, request);
            }
            GetOverlappedResult(directory, request, &mut long, 1)
        };
        let error = last_error();
        if stopped {
            return None;
        }
        Some(if given == 0 {
            Err(error)
        } else {
            Ok(long as usize)
        })
    }
}

/// Works off filled buffers until the reader is gone. Inputs: the queue, where the results go, a handle
/// on the volume, the watched folder and the purpose.
fn work_off(
    queue: &Receiver<Message>,
    shared: &Shared,
    volume: &OwnedHandle,
    root: &Path,
    purpose: For,
) {
    let mut ending = Vec::new();
    for message in queue {
        let mut guard = shared.told.lock().unwrap();
        let told = &mut *guard;
        match message {
            Message::Broke => {
                told.seen.broke();
                shared.breaks.fetch_add(1, Ordering::Release);
            }
            Message::Failed(code) => {
                told.failed = Some(code);
                shared.breaks.fetch_add(1, Ordering::Release);
            }
            Message::Reports(bytes) => {
                told.readings += 1;
                told.fullest = told.fullest.max(bytes.len());
                let (mut left, mut here) = (Vec::new(), HashSet::new());
                let mut marked = false;
                each_report(&bytes, |report| {
                    marked |= is_marker(&report);
                    match report.action {
                        ADDED => {
                            here.insert(report.id);
                        }
                        REMOVED => left.push(report.id),
                        _ => {}
                    }
                    take(told, &report, purpose);
                });
                left.retain(|id| !here.contains(id));
                if marked {
                    left.append(&mut ending);
                }
                for id in left {
                    look_up(&mut told.left, volume, root, id, &mut ending);
                }
            }
        }
        drop(guard);
        shared.more.notify_all();
    }
}

/// Whether a report is of a marker of this watch, not of one in a folder that is watched below it.
fn is_marker(report: &Report<'_>) -> bool {
    let mut units = report.name.as_chunks::<2>().0.iter();
    MARKS.bytes().all(|unit| units.next() == Some(&[unit, 0]))
        && report.mark().is_some_and(|(worker, _)| worker == MARKER)
}

fn take(told: &mut Told, report: &Report<'_>, purpose: For) {
    let own = is_marker(report);
    let change = report.turn().and_then(|turn| {
        let (worker, number) = report.mark()?;
        (own || worker != MARKER).then_some((worker, Change { number, turn }))
    });
    told.seen.note(change);
    if purpose == For::Lists && report.action == MODIFIED {
        told.lists.insert(report.id);
    }
    if purpose == For::Build && !of_marks(report) {
        told.model.take(report);
    }
    if purpose == For::Moves && !own {
        let units: Vec<u16> = report
            .name
            .as_chunks::<2>()
            .0
            .iter()
            .map(|unit| u16::from_le_bytes(*unit))
            .collect();
        told.kept.push(Kept {
            action: report.action,
            id: report.id,
            path: OsString::from_wide(&units).into(),
        });
    }
}

/// Whether a report is of a marker or of the folder that holds them, of this watch or another.
fn of_marks(report: &Report<'_>) -> bool {
    let folder: Vec<u8> = MARKS.encode_utf16().flat_map(u16::to_le_bytes).collect();
    report.last_part() == folder || report.mark().is_some_and(|(worker, _)| worker == MARKER)
}

/// Opens a file that left a folder by its number and says where it is, as the host would do before it
/// gives the file another list.
fn look_up(left: &mut Left, volume: &OwnedHandle, root: &Path, id: i64, ending: &mut Vec<i64>) {
    left.asked += 1;
    match opened_by_id(volume, id, TO_CHANGE) {
        Ok(file) => match place_of(&file) {
            Ok(place) if place.starts_with(root) => left.inside += 1,
            Ok(_) => left.outside += 1,
            Err(code) => {
                left.refused += 1;
                left.refusal = (code, 0);
            }
        },
        Err((ERROR_INVALID_PARAMETER, _)) => left.gone += 1,
        Err((_, STATUS_DELETE_PENDING)) => {
            left.ending += 1;
            ending.push(id);
        }
        Err(refusal) => {
            left.refused += 1;
            left.refusal = refusal;
        }
    }
}

/// Makes files in folders of a hundred, as a project that was there before.
pub fn many(top: &Path, files: usize) {
    const IN_ONE: usize = 100;
    let folders: Vec<PathBuf> = (0..files / IN_ONE)
        .map(|folder| top.join(format!("folder-{folder}")))
        .collect();
    std::thread::scope(|scope| {
        for some in folders.chunks(folders.len().div_ceil(8)) {
            scope.spawn(move || {
                for folder in some {
                    fs::create_dir(folder).unwrap();
                    for file in 0..IN_ONE {
                        fs::write(folder.join(format!("{file}.txt")), "x").unwrap();
                    }
                }
            });
        }
    });
}

/// Something beside the work goes on while this lives.
pub struct Busy<'a>(pub &'a AtomicBool);

impl Drop for Busy<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Relaxed);
    }
}

/// Does a step with the machine as it is or with every processor busy.
pub fn under<T>(loaded: bool, step: impl FnOnce() -> T) -> T {
    let busy = AtomicBool::new(loaded);
    std::thread::scope(|scope| {
        let _ends = Busy(&busy);
        for _ in 0..processors() {
            scope.spawn(|| {
                while busy.load(Ordering::Relaxed) {
                    std::hint::spin_loop();
                }
            });
        }
        step()
    })
}

pub fn processors() -> usize {
    std::thread::available_parallelism().unwrap().get()
}

const HANDS: usize = 4;

/// What a program used so far: the time of processors and its calls to files.
#[derive(Clone, Copy, Debug, Default)]
pub struct Spent {
    pub cpu: Duration,
    pub calls: u64,
}

/// Inputs: a program that was started. Output: what it used, nothing when Windows does not say.
pub fn spent(program: &Child) -> Spent {
    let (mut made, mut ended) = (FILETIME::default(), FILETIME::default());
    let (mut kernel, mut user) = (FILETIME::default(), FILETIME::default());
    let mut calls = IO_COUNTERS::default();
    let process = program.as_raw_handle();
    // SAFETY: the process handle is live and every place for an answer outlives the calls.
    let told = unsafe {
        GetProcessTimes(process, &mut made, &mut ended, &mut kernel, &mut user) != 0
            && GetProcessIoCounters(process, &mut calls) != 0
    };
    if !told {
        return Spent::default();
    }
    let hundreds = [kernel, user]
        .map(|time| u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime));
    Spent {
        cpu: Duration::from_nanos(hundreds.iter().sum::<u64>() * 100),
        calls: calls.ReadOperationCount + calls.WriteOperationCount + calls.OtherOperationCount,
    }
}

/// A program from its start to its end: how long it took, whether it came to its end, what it had used
/// at each half second, and when the record of the agent was another one.
pub struct Followed {
    pub took: Duration,
    pub code: Option<i32>,
    pub used: Vec<(Duration, Spent)>,
    pub records: Vec<(Duration, Option<usize>)>,
}

/// Follows a program and ends it when it takes too long. Inputs: the program, the longest time and the
/// record that it changes.
pub fn followed(mut program: Child, limit: Duration, record: &Path) -> Followed {
    let began = Instant::now();
    let (mut used, mut records) = (Vec::new(), Vec::new());
    let size = || fs::read(record).ok().map(|text| text.len());
    records.push((Duration::ZERO, size()));
    let status = loop {
        let status = Wait::lasting(Duration::from_millis(500)).answer(|| program.try_wait());
        let status = status.unwrap();
        used.push((began.elapsed(), spent(&program)));
        let now = size();
        if records.last().is_some_and(|(_, last)| *last != now) {
            records.push((began.elapsed(), now));
        }
        if status.is_some() {
            break status;
        }
        if began.elapsed() > limit {
            program.kill().unwrap();
            program.wait().unwrap();
            break None;
        }
    };
    Followed {
        took: began.elapsed(),
        code: status.and_then(|status| status.code()),
        used,
        records,
    }
}

/// Waits that long.
pub fn pause(time: Duration) {
    let over = Wait::lasting(time).answer(|| Ok::<Option<()>, ()>(None));
    assert_eq!(over, Ok(None));
}

/// Something that makes, renames and deletes files and keeps a list of what it did. Each step that
/// Windows refuses because another program is at the file is tried again and counted.
pub struct Hand<'a> {
    pub worker: usize,
    pub next: u32,
    pub made: Vec<Change>,
    pub done: &'a AtomicUsize,
    pub refused: &'a AtomicU32,
}

impl Hand<'_> {
    fn number(&mut self) -> u32 {
        self.next += 1;
        self.next - 1
    }

    fn step(&mut self, changes: &[Change], mut step: impl FnMut() -> std::io::Result<()>) {
        let done = Wait::lasting(Duration::from_secs(30)).answer(|| match step() {
            Ok(()) => Ok(Some(())),
            Err(error) if matches!(error.raw_os_error(), Some(5 | 32)) => {
                self.refused.fetch_add(1, Ordering::Relaxed);
                Ok(None)
            }
            Err(error) => Err(error),
        });
        assert_eq!(done.expect("a step of a worker"), Some(()), "{changes:?}");
        self.made.extend(changes);
        self.done.store(self.made.len(), Ordering::Release);
    }

    pub fn file(&mut self, folder: &Path) -> (u32, PathBuf) {
        let number = self.number();
        let path = folder.join(name(self.worker, number));
        self.step(&[came(number)], || fs::write(&path, [b'x'; 1_500]));
        (number, path)
    }

    fn folder(&mut self, above: &Path) -> (u32, PathBuf) {
        let number = self.number();
        let path = above.join(name(self.worker, number));
        self.step(&[came(number)], || fs::create_dir(&path));
        (number, path)
    }

    fn moved(&mut self, (old, from): &(u32, PathBuf), folder: &Path) -> (u32, PathBuf) {
        let number = self.number();
        let to = folder.join(name(self.worker, number));
        self.step(&[went(*old), came(number)], || fs::rename(from, &to));
        (number, to)
    }

    /// Moves a file to where no watch is.
    pub fn away(&mut self, (old, from): &(u32, PathBuf), folder: &Path) {
        let to = folder.join(name(self.worker, *old));
        self.step(&[went(*old)], || fs::rename(from, &to));
    }

    fn deleted(&mut self, (old, path): &(u32, PathBuf)) {
        self.step(&[went(*old)], || fs::remove_file(path));
    }
}

/// What the workers do together.
#[derive(Clone, Copy)]
pub enum Work {
    /// Packages of a hundred files, each written beside its place and renamed there as a whole, every
    /// fourth file first written to a cache and moved into another folder, and one file in three
    /// deleted again: 30,000 files and some 64,000 reports in all.
    Install,
    /// Units of twelve files that are each written under another name and renamed, half of them deleted.
    Build,
}

impl Work {
    fn folders(self, copy: &Path) -> [PathBuf; 3] {
        ["place", "cache", "content"].map(|name| {
            let folder = copy.join(name);
            fs::create_dir_all(&folder).unwrap();
            folder
        })
    }

    pub fn go(self, hand: &mut Hand<'_>, [place, cache, content]: &[PathBuf; 3]) {
        match self {
            Self::Install => {
                for _ in 0..300 / HANDS {
                    let stage = hand.folder(place);
                    let inner = hand.folder(&stage.1);
                    let mut files = Vec::new();
                    for at in 0..100 {
                        if at % 4 == 0 {
                            let cached = hand.file(cache);
                            hand.moved(&cached, content);
                        }
                        let file = hand.file(if at % 2 == 0 { &stage.1 } else { &inner.1 });
                        files.push((file.0, at % 2 == 0));
                    }
                    let placed = hand.moved(&stage, place);
                    let inner = placed.1.join(inner.1.file_name().unwrap());
                    for (number, outer) in files.into_iter().step_by(3) {
                        let folder = if outer { &placed.1 } else { &inner };
                        let path = folder.join(name(hand.worker, number));
                        hand.deleted(&(number, path));
                    }
                }
            }
            Self::Build => {
                for _ in 0..400 / HANDS {
                    let unit = hand.folder(place);
                    for at in 0..12 {
                        let file = hand.file(&unit.1);
                        let named = hand.moved(&file, &unit.1);
                        if at % 2 == 0 {
                            hand.deleted(&named);
                        }
                    }
                }
            }
        }
    }
}

/// What workers did: each one's changes, the time and how often Windows refused a step.
pub struct Did {
    pub made: Vec<Vec<Change>>,
    pub took: Duration,
    pub refused: u32,
}

/// A marker that was made while workers were busy: its number, how many changes of each worker were
/// done before it, and how it came back.
pub struct Sign {
    pub number: u32,
    pub done: Vec<usize>,
    pub back: Marked,
}

/// Has the workers do their work and marks each watch again and again meanwhile. Inputs: the work, the
/// copy it is done in and the watches. Output: what was done and the markers of each watch.
pub fn busy_with(work: Work, copy: &Path, watches: &[&Watch]) -> (Did, Vec<Vec<Sign>>) {
    let folders = work.folders(copy);
    let done: Vec<AtomicUsize> = (0..HANDS).map(|_| AtomicUsize::new(0)).collect();
    let refused = AtomicU32::new(0);
    let working = AtomicBool::new(true);
    std::thread::scope(|scope| {
        let signs: Vec<_> = watches
            .iter()
            .map(|watch| {
                let (working, done) = (&working, &done);
                scope.spawn(move || {
                    let mut signs = Vec::new();
                    while working.load(Ordering::Acquire) {
                        let done = done.iter().map(|one| one.load(Ordering::Acquire)).collect();
                        let (number, back) = watch.mark(MARK_LIMIT);
                        signs.push(Sign { number, done, back });
                        pause(Duration::from_millis(200));
                    }
                    signs
                })
            })
            .collect();
        let began = Instant::now();
        let hands: Vec<_> = done
            .iter()
            .enumerate()
            .map(|(worker, done)| {
                let (folders, refused) = (&folders, &refused);
                scope.spawn(move || {
                    let mut hand = Hand {
                        worker,
                        next: 0,
                        made: Vec::new(),
                        done,
                        refused,
                    };
                    work.go(&mut hand, folders);
                    hand.made
                })
            })
            .collect();
        let made = hands.into_iter().map(|hand| hand.join().unwrap()).collect();
        let took = began.elapsed();
        working.store(false, Ordering::Release);
        let signs = signs.into_iter().map(|one| one.join().unwrap()).collect();
        let did = Did {
            made,
            took,
            refused: refused.load(Ordering::Relaxed),
        };
        (did, signs)
    })
}

/// How a start went that had to retire its capability, walk and watch again.
pub struct Ready {
    pub after: Option<Duration>,
    tries: u32,
    broke_in_walk: u32,
    late: u32,
    not_opened: usize,
    first_break: Option<Duration>,
    walks: Vec<Duration>,
    boxed: Duration,
    lost: String,
    each: Vec<String>,
}

impl Ready {
    pub fn numbers(&self) -> String {
        let shown = |time: Option<Duration>| time.map_or(-1, |time| millis(time).cast_signed());
        format!(
            "ready_ms={} tries={} broke_during_walk={} late_marks={} not_opened={} \
             first_break_ms={} last_walk_ms={} longest_walk_ms={} box_ms={} last_reason={} \
             each={}",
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
            self.each.join(","),
        )
    }
}

/// Starts an agent whose capability was just retired: a new capability, a new watch before the walk,
/// the walk with the old entry taken off in the same pass, a marker, and then a box that reads a
/// project file by the capability alone. A break at any point begins it anew. A marker that is late is
/// waited for, and that time is not counted. Inputs: the folder for the program, the project, the old entry, which becomes the new
/// one, the buffer, how long tries begin, half of when a walk is given up, and whether what runs beside
/// it still does. Output: how it went.
pub fn getting_ready(
    top: &Path,
    project: &Path,
    retired: &mut Vec<u8>,
    buffer: usize,
    longest: Duration,
    beside: &(dyn Fn() -> bool + Sync),
) -> Ready {
    let began = Instant::now();
    let program = tools(top);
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
        each: Vec::new(),
    };
    let mut measured = Duration::ZERO;
    while began.elapsed() < longest {
        ready.tries += 1;
        let next = new_capability();
        let watch = Watch::open(project, buffer, For::Names, None).unwrap();
        let root = id_at(project);
        let giving = Giving {
            gone: Some(retired),
            given: Some((&next, READS)),
        };
        let walked = walk(project, giving, &|| {
            watch.breaks() == 0 && began.elapsed() < longest * 2
        });
        ready.walks.push(walked.took);
        *retired = next;
        ready.each.push(format!("walk-{}", millis(walked.took)));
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
        let lag = watch.lag(LAG_ENDS);
        let (marked, back) = match lag.back {
            Marked::Reported(took) => (took, "reported"),
            Marked::Broke => (began.elapsed(), "broke"),
            Marked::Late => (LAG_ENDS, "never"),
        };
        ready.each.push(format!("marker-{back}-{}", millis(marked)));
        if lag.back == Marked::Broke {
            ready.first_break.get_or_insert(began.elapsed());
            ready.lost = "a-break-at-the-marker".into();
            continue;
        }
        if marked > MARK_LIMIT {
            measured += marked - MARK_LIMIT;
            ready.late += 1;
            ready.lost = "a-late-marker".into();
            continue;
        }
        let boxing = Instant::now();
        let (_, package) = container();
        let file = plain(&project.join("folder-7").join("7.txt"));
        let opens = start(
            &program,
            &format!("open|{file}"),
            How::Boxed(&package, &[retired.as_slice()]),
        )
        .map(|child| child.answer());
        ready.boxed = boxing.elapsed();
        let works = beside();
        let same = id_at(project) == root;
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
        ready.after = Some(began.elapsed() - measured);
        break;
    }
    ready
}

/// This program in a folder that every packaged program can read. Input: the folder it comes in.
pub fn tools(top: &Path) -> PathBuf {
    let folder = top.join("tools");
    let program = folder.join("probe.exe");
    if !program.is_file() {
        fs::create_dir_all(&folder).unwrap();
        grant(&folder, &ANY_PACKAGE, READS);
        fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
    }
    program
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
