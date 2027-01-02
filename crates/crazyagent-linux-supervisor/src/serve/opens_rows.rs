use super::caller_rows::{serving, trapped};
use super::deep_rows::Deep;
use super::*;
use std::os::unix::fs::symlink;
use std::sync::mpsc::channel;

/// An open for a file with no name.
const NAMELESS: OFlags = OFlags::TMPFILE.union(OFlags::RDWR);

/// One open: the path and the flags.
type Asked = (PathBuf, OFlags);

/// What came of an open: the file's mode, its flags and whether it can be given a name, or the error.
type Came = Result<(u32, OFlags, bool), Errno>;

fn open((path, flags): &Asked) -> Result<OwnedFd, Errno> {
    let mode = Mode::from_bits_truncate(0o666);
    rustix::fs::openat(CWD, path, *flags | OFlags::CLOEXEC, mode)
}

/// Looks at an opened file. Inputs: the open's result and a free path to name the file by, which is
/// free again afterwards. Output: what came of the open.
fn came(opened: Result<OwnedFd, Errno>, free: &Path) -> Came {
    let file = opened?;
    let own = format!("/proc/self/fd/{}", file.as_raw_fd());
    let named = rustix::fs::linkat(CWD, own.as_str(), CWD, free, AtFlags::SYMLINK_FOLLOW).is_ok();
    if named {
        std::fs::remove_file(free).unwrap();
    }
    let mode = rustix::fs::fstat(&file)?.st_mode & 0o7777;
    Ok((
        mode,
        rustix::fs::fcntl_getfl(&file)? - OFlags::NOFOLLOW,
        named,
    ))
}

/// Opens on a thread under the guard over held places. Inputs: the held places and the opens, which
/// the filter traps each. Output: the files, in order.
fn supervised(held: Held, opens: &[Asked]) -> Vec<Result<OwnedFd, Errno>> {
    let config = Supervised {
        held: Some(held),
        ..Supervised::default()
    };
    let (guards, asked) = (config.guards(), opens.to_vec());
    let (give, take) = channel();
    let calls = std::thread::spawn(move || {
        give.send(trapped(guards)).unwrap();
        asked.iter().map(open).collect::<Vec<_>>()
    });
    let server = serving(take.recv().unwrap(), config);
    for _ in opens {
        server.serve_one(sys::receive(server.listener.as_fd()).unwrap());
    }
    calls.join().unwrap()
}

/// Folders, files and links of a row: `real` and `tree` are folders, `file` is a file, `link` leads to
/// `real`, `lead` to `link`, `dot` to `real` by its own dot, `filed` to `file`, `inside` to `tree` and
/// `round` to itself.
fn laid(name: &str) -> Deep {
    let deep = Deep::new(name, 0);
    for folder in ["real", "tree"] {
        std::fs::create_dir(deep.top.join(folder)).unwrap();
    }
    std::fs::write(deep.top.join("file"), "text").unwrap();
    for (link, to) in [
        ("link", "real"),
        ("lead", "link"),
        ("dot", "real/."),
        ("filed", "file"),
        ("inside", "tree"),
        ("round", "round"),
    ] {
        symlink(to, deep.top.join(link)).unwrap();
    }
    deep
}

fn folder(path: &Path) -> OwnedFd {
    let flags = OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC;
    rustix::fs::openat(CWD, path, flags, Mode::empty()).unwrap()
}

/// An open that writes comes to the same file, mode, flags and error under the guard as without it, by
/// every way a path leads to a folder or a file, a file with no name included.
#[test]
fn an_open_under_the_guard_answers_as_the_kernel_does() {
    rustix::process::umask(Mode::from_bits_truncate(0o027));
    let deep = laid("opens");
    let real = folder(&deep.top.join("real"));
    let own = format!("/proc/self/fd/{}", real.as_raw_fd());
    let names = [
        "real", "link", "lead", "dot", "file", "filed", "round", "missing", "real/.", "real/..",
    ];
    let mut paths: Vec<PathBuf> = names.iter().map(|name| deep.top.join(name)).collect();
    paths.extend([PathBuf::from("/"), PathBuf::from(own)]);
    let slashed = paths.iter().map(|path| {
        let path = [path.as_os_str().as_bytes(), b"/"].concat();
        PathBuf::from(OsString::from_vec(path))
    });
    let paths: Vec<PathBuf> = paths.iter().cloned().chain(slashed).collect();
    let flags = [
        NAMELESS,
        NAMELESS | OFlags::EXCL,
        NAMELESS | OFlags::NOFOLLOW,
        NAMELESS | OFlags::EXCL | OFlags::NOFOLLOW,
        NAMELESS | OFlags::NONBLOCK,
        NAMELESS | OFlags::CREATE,
        OFlags::WRONLY,
        OFlags::WRONLY | OFlags::EXCL,
        OFlags::WRONLY | OFlags::NOFOLLOW,
        OFlags::RDWR | OFlags::DIRECTORY,
        OFlags::RDWR | OFlags::DIRECTORY | OFlags::NOFOLLOW,
    ];
    let opens: Vec<Asked> = paths
        .iter()
        .flat_map(|path| flags.map(|flags| (path.clone(), flags)))
        .collect();
    let free = deep.top.join("free");
    let plain: Vec<Came> = opens.iter().map(|asked| came(open(asked), &free)).collect();
    for named in [true, false] {
        let nameless = |came: &&(u32, OFlags, bool)| came.1.contains(OFlags::TMPFILE);
        let mut made = plain.iter().flatten().filter(nameless);
        assert!(
            made.any(|came| (came.0, came.2) == (0o640, named)),
            "{named}"
        );
    }
    let held = Held {
        entries: vec![deep.top.join("held")],
        ..Held::default()
    };
    let guarded = supervised(held, &opens);
    let guarded = guarded.into_iter().map(|file| came(file, &free));
    let differ: Vec<_> = opens
        .iter()
        .zip(plain.iter().zip(guarded))
        .filter(|(_, (plain, guarded))| *plain != guarded)
        .collect();
    assert!(differ.is_empty(), "{} differ: {differ:#?}", differ.len());
}

/// No way leads a file with no name through a held link or into a held folder, while a folder beside
/// them takes one.
#[test]
fn a_file_with_no_name_is_made_through_no_held_link_and_in_no_held_folder() {
    let deep = laid("nameless");
    let held = Held {
        entries: vec![deep.top.join("link")],
        trees: vec![deep.top.join("tree")],
        ..Held::default()
    };
    let tree = folder(&deep.top.join("tree"));
    let own = format!("/proc/self/fd/{}", tree.as_raw_fd());
    let refused = [
        "link", "link/", "lead", "lead/", "tree", "tree/", "tree/.", "inside", "inside/",
    ];
    let mut paths: Vec<PathBuf> = refused.iter().map(|name| deep.top.join(name)).collect();
    paths.extend([PathBuf::from(&own), PathBuf::from(own + "/")]);
    let ways = paths.len();
    paths.push(deep.top.join("real"));
    for flags in [NAMELESS, NAMELESS | OFlags::EXCL] {
        let opens: Vec<Asked> = paths.iter().map(|path| (path.clone(), flags)).collect();
        let files = supervised(held.clone(), &opens);
        for (file, (path, _)) in files.iter().zip(&opens).take(ways) {
            let errno = file.as_ref().err();
            assert_eq!(errno, Some(&Errno::ACCESS), "{}", path.display());
        }
        assert!(files[ways].is_ok(), "{:?}", files[ways]);
    }
}
