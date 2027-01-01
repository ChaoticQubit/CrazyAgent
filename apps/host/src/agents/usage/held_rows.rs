use std::fs::{self, File, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::transcripts::Transcripts;

/// How many transcripts of each home are held open.
pub(super) const HELD: usize = 20;

/// The longest a look may take that waits once: its own wait, one try of half a second over it and as
/// much again for a loaded computer.
const ONE_WAIT: Duration = Duration::from_secs(5);

/// A home with [`HELD`] transcripts in folders of their own and an older one beside them.
pub(super) fn home() -> (tempfile::TempDir, Vec<PathBuf>) {
    let home = tempfile::tempdir().expect("a folder");
    let written = |name: String| {
        let file = home.path().join("projects").join(name).join("s.jsonl");
        fs::create_dir_all(file.parent().expect("a folder")).expect("made");
        fs::write(&file, "line\n").expect("written");
        file
    };
    written("free".to_owned());
    let files = (0..HELD).map(|n| written(format!("p{n}"))).collect();
    (home, files)
}

/// The flag of an open that opens folders too, as the host's own opens have it.
const FOLDERS_TOO: u32 = 0x0200_0000;

/// Opens a file as a program does that shares it with no other, and requires it to be closed to this
/// process, for an open with the host's flag and for one without. Input: the file.
pub(super) fn held(file: &Path) -> File {
    let held = OpenOptions::new().read(true).share_mode(0).open(file);
    let held = held.expect("held");
    let another = |flags| {
        let opened = OpenOptions::new().read(true).custom_flags(flags).open(file);
        opened.err().and_then(|error| error.raw_os_error())
    };
    assert_eq!(
        [another(0), another(FOLDERS_TOO)],
        [Some(32); 2],
        "the hold keeps nobody out; only the second open passes where this process has the right to back \
         files up switched on, as one started from Git's shell by an administrator has"
    );
    held
}

fn all(_: &[u8]) -> bool {
    true
}

pub(super) fn text(follower: &mut Transcripts) -> String {
    String::from_utf8(follower.look(usize::MAX, all).lines).expect("text")
}

#[test]
fn a_look_waits_once_however_many_transcripts_are_held_and_reads_the_others() {
    let (home, files) = home();
    let handles: Vec<File> = files.iter().map(|file| held(file)).collect();
    let mut follower = Transcripts::new(home.path().to_path_buf());
    let began = Instant::now();
    let read = text(&mut follower);
    let took = began.elapsed();
    println!("TOOK {took:?} with {HELD} transcripts held");
    assert_eq!(read, "line\n", "the one nobody holds is read");
    assert!(took < ONE_WAIT, "{took:?}");
    drop(handles);
    assert_eq!(text(&mut follower), "line\n".repeat(HELD));
}
