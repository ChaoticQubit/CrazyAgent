use super::deep_rows::Deep;
use super::*;
use crate::sys::pages::Pages;
use std::fs::File;
use std::os::unix::fs::FileExt;
use std::sync::mpsc::channel;
use std::thread::JoinHandle;

/// This thread as a caller, with its memory as a file.
fn own() -> (Caller, File) {
    let tid = rustix::thread::gettid().as_raw_nonzero().get();
    let caller = Caller::of(tid).unwrap();
    let memory = caller.memory().unwrap();
    (caller, memory)
}

/// The reference for [`Caller::bytes`]: bytes read from the caller's memory as a file.
fn bytes_before(memory: &File, at: u64, len: usize) -> Result<Vec<u8>, Errno> {
    let mut bytes = vec![0u8; len];
    let read = memory.read_exact_at(&mut bytes, at);
    read.map(|()| bytes).map_err(|_| Errno::FAULT)
}

/// The reference for [`Caller::text`]: a text read from the caller's memory as a file.
fn text_before(memory: &File, at: u64) -> Result<Vec<u8>, Errno> {
    let mut text = vec![0u8; PATH_BYTES_MAX];
    let mut filled = 0;
    while filled < text.len() {
        let from = at.checked_add(filled as u64).ok_or(Errno::FAULT)?;
        let read = memory.read_at(&mut text[filled..], from);
        let read = read.ok().filter(|read| *read > 0).ok_or(Errno::FAULT)?;
        let end = text[filled..filled + read].iter().position(|b| *b == 0);
        if let Some(end) = end {
            text.truncate(filled + end);
            return Ok(text);
        }
        filled += read;
    }
    Err(Errno::NAMETOOLONG)
}

/// Three pages of letters with a zero at some bytes.
fn letters(zeros: &[usize]) -> Pages {
    Pages::holding(|size| {
        let mut what: Vec<u8> = (b'a'..=b'z').cycle().take(3 * size).collect();
        zeros.iter().for_each(|at| what[*at] = 0);
        what
    })
}

/// A text and a count of bytes come as from the memory file: within a page, over a border of pages,
/// up to the last byte that can be read, from a page closed to reading, and from where nothing is.
#[test]
fn memory_is_read_in_one_call_as_from_the_memory_file() {
    let (caller, memory) = own();
    let size = letters(&[]).size;
    let mut told = [0usize; 3];
    for zeros in [
        vec![],
        vec![size - 1],
        vec![size],
        vec![size + 7],
        vec![2 * size - 1],
        vec![2 * size],
        vec![3 * size - 1],
    ] {
        let pages = letters(&zeros);
        let borders = [0, size, 2 * size, 3 * size];
        let near = borders.iter().flat_map(|at| at.saturating_sub(9)..at + 9);
        let deep = [size - PATH_BYTES_MAX / 2, 2 * size - PATH_BYTES_MAX];
        for at in near.chain(deep).map(|at| pages.address(at)) {
            let text = caller.text(at);
            assert_eq!(text, text_before(&memory, at), "{at:x} {zeros:?}");
            told[match text {
                Ok(_) => 0,
                Err(Errno::FAULT) => 1,
                Err(_) => 2,
            }] += 1;
            for len in [0, 1, 4, 16, 128, PATH_BYTES_MAX] {
                let bytes = caller.bytes(at, len);
                assert_eq!(bytes, bytes_before(&memory, at, len), "{at:x} {len}");
            }
        }
    }
    assert!(told.iter().all(|times| *times > 5), "{told:?}");
    for at in [0, 1, 1 << 47, u64::MAX - 4096, u64::MAX - 1, u64::MAX] {
        assert_eq!(caller.text(at), Err(Errno::FAULT), "{at:x}");
        assert_eq!(caller.bytes(at, 16), Err(Errno::FAULT), "{at:x}");
        assert_eq!(text_before(&memory, at), Err(Errno::FAULT), "{at:x}");
    }
}

/// One call brings a path over a border of pages, and the part before a page that is not there.
#[test]
fn one_call_reads_over_a_border_and_up_to_one() {
    let pages = letters(&[]);
    let (tid, size) = (own().0.tid, pages.size);
    let mut into = [0u8; 64];
    let over = sys::peek(tid, pages.address(size - 10), &mut into);
    assert_eq!(over.unwrap(), 64);
    let all: Vec<u8> = (b'a'..=b'z').cycle().skip(size - 10).take(64).collect();
    assert_eq!(into.as_slice(), all);
    let part = sys::peek(tid, pages.address(2 * size - 10), &mut into);
    assert_eq!(part.unwrap(), 10, "the next page is closed to this call");
    let gone = sys::peek(tid, pages.address(3 * size), &mut into).unwrap_err();
    assert_eq!(gone.raw_os_error(), Some(Errno::FAULT.raw_os_error()));
}

/// A caller is known by its thread alone, also one that is not the first of its process, and nothing
/// is read of one that is not there.
#[test]
fn a_caller_is_read_by_its_thread_and_a_gone_one_is_no_caller() {
    rustix::process::umask(Mode::from_bits_truncate(0o077));
    let process = rustix::process::getpid().as_raw_nonzero().get();
    let other = std::thread::spawn(move || {
        let (caller, _) = own();
        assert_ne!(caller.tid, process);
        assert_eq!(caller.status(), Ok((process, 0o077)));
    });
    other.join().unwrap();
    assert!(Caller::of(0).is_none() && Caller::of(-1).is_none());
    let gone = Caller::of(i32::MAX).unwrap();
    assert_eq!(gone.status(), Err(Errno::SRCH));
    assert_eq!(gone.text(4096), Err(Errno::SRCH));
    assert_eq!(gone.bytes(4096, 4), Err(Errno::SRCH));
}

/// A supervisor for a listener of this process, with no worker of its own.
pub(super) fn serving(listener: OwnedFd, config: Supervised) -> Arc<Server> {
    let taken = config.held.as_ref().map(|held| pins::taken(held, 64));
    let (nodes, pins) = taken.transpose().unwrap().unzip();
    Arc::new(Server {
        config,
        nodes,
        _pins: pins.unwrap_or_default(),
        calls: Calls::host().unwrap(),
        own: rustix::process::getpid().as_raw_nonzero().get(),
        leads: false,
        listener,
        names: RwLock::new(()),
        waits: Waits::default(),
    })
}

/// Traps the calls of some guards on this thread and every thread it starts later. Output: the
/// listener.
pub(super) fn trapped(guards: Guards) -> OwnedFd {
    rustix::thread::set_no_new_privs(true).unwrap();
    let program = filter::program(&Calls::host().unwrap(), guards);
    sys::install(&sys::Program::new(&program)).unwrap()
}

/// A thread is taken a descriptor from, leads to a folder and stands for its program while its call
/// waits, and none of it once the call has ended, though the thread lives on under its number.
#[test]
fn a_thread_whose_call_has_ended_gives_no_descriptor_no_folder_and_no_standing() {
    let config = Supervised {
        signals: true,
        ..Supervised::default()
    };
    let guards = Guards {
        signal: true,
        ..Guards::default()
    };
    let ((give, take), (tell, told), (end, ended)) = (channel(), channel(), channel::<()>());
    let thread = std::thread::spawn(move || {
        give.send(trapped(guards)).unwrap();
        let own = rustix::process::getpid();
        tell.send(rustix::process::test_kill_process(own)).unwrap();
        ended.recv().unwrap_err();
    });
    let server = serving(take.recv().unwrap(), config);
    let notice = sys::receive(server.listener.as_fd()).unwrap();
    let caller = Caller::of(notice.tid).unwrap();
    let job = Job {
        server: &server,
        notice: &notice,
        caller: &caller,
    };
    let file = File::open("/dev/null").unwrap();
    let given = || {
        let taken = job.taken(file.as_raw_fd() as u64).map(drop);
        let place = job.place(&Base::Here, b"name").map(drop);
        (taken, place, job.inside(Target::One(notice.tid)))
    };
    assert_eq!(given(), (Ok(()), Ok(()), true));
    sys::respond(server.listener.as_fd(), notice.id, Ok(0)).unwrap();
    assert_eq!(told.recv().unwrap(), Ok(()));
    let gone = Err(Errno::NOENT);
    assert_eq!(given(), (gone, gone, false));
    drop(end);
    thread.join().unwrap();
}

/// What a thread of its own got for a call.
type Got = JoinHandle<Result<(), Errno>>;

/// A call that waits under the guard over new entries: a thread asks for a folder `.git` in a folder.
/// Output: the supervisor, the call, and the thread, which ends once the call is answered.
pub(super) fn asking(folder: &OwnedFd) -> (Arc<Server>, Notice, Got) {
    let config = Supervised {
        git: Some(GitOwn::default()),
        ..Supervised::default()
    };
    let (guards, folder) = (config.guards(), folder.try_clone().unwrap());
    let (give, take) = channel();
    let thread = std::thread::spawn(move || {
        give.send(trapped(guards)).unwrap();
        rustix::fs::mkdirat(&folder, ".git", Mode::RWXU)
    });
    let server = serving(take.recv().unwrap(), config);
    let notice = sys::receive(server.listener.as_fd()).unwrap();
    (server, notice, thread)
}

/// Ends a call of [`asking`] with `EPERM`.
pub(super) fn refused(server: &Server, notice: &Notice, thread: Got) {
    server.tell(notice.id, Err(Errno::PERM));
    assert_eq!(thread.join().unwrap(), Err(Errno::PERM));
}

/// A folder is made under the name that was read and judged, not under what the caller's memory holds
/// once it is made.
#[test]
fn a_folder_is_made_under_the_name_that_was_judged() {
    let deep = Deep::new("judged", 0);
    let (server, notice, thread) = asking(&deep.last);
    let caller = Caller::of(notice.tid).unwrap();
    let job = Job {
        server: &server,
        notice: &notice,
        caller: &caller,
    };
    let made = job.make(notice.args[0], b"free".to_vec(), Make::Folder(0o755));
    let names = std::fs::read_dir(&deep.top).unwrap();
    let names: Vec<_> = names.map(|name| name.unwrap().file_name()).collect();
    refused(&server, &notice, thread);
    assert!(matches!(made, Ok(Answer::Value(0))));
    assert_eq!(names, ["free"]);
}

/// An open that waits is made of the file that was judged, though another has its name by then.
#[test]
fn a_waiting_open_is_made_of_the_file_that_was_judged() {
    let deep = Deep::new("pinned", 0);
    let node = |name: &str| node_at_path(&deep.top.join(name)).unwrap().unwrap();
    rustix::fs::mknodat(&deep.last, "name", FileType::Fifo, Mode::RWXU, 0).unwrap();
    let pipe = node("name");
    let (server, notice, thread) = asking(&deep.last);
    let caller = Caller::of(notice.tid).unwrap();
    let job = Job {
        server: &server,
        notice: &notice,
        caller: &caller,
    };
    let opened = job.opened(notice.args[0], b"name".to_vec(), OFlags::WRONLY, 0);
    refused(&server, &notice, thread);
    let Ok(Opened::Waits(pin)) = opened else {
        panic!("an open of a pipe waits");
    };
    std::fs::remove_file(deep.top.join("name")).unwrap();
    std::fs::write(deep.top.join("name"), "another").unwrap();
    assert_ne!(node("name"), pipe);
    let file = opens::reopened(&pin, OFlags::RDWR, Mode::empty()).unwrap();
    assert_eq!(node_of(&rustix::fs::fstat(&file).unwrap()), pipe);
}
