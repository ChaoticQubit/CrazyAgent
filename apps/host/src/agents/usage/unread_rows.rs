use std::fs::File;

use super::held_rows::{HELD, held, home};
use super::transcripts::Transcripts;

fn unread(follower: &mut Transcripts) -> (usize, usize) {
    let look = follower.look(usize::MAX, |_| true);
    (look.unread, look.lines.len() / "line\n".len())
}

#[test]
fn a_look_says_how_many_transcripts_it_left_unread() {
    let (home, files) = home();
    let handles: Vec<File> = files.iter().map(|file| held(file)).collect();
    let mut follower = Transcripts::new(home.path().to_path_buf());
    assert_eq!(unread(&mut follower), (HELD, 1));
    assert_eq!(unread(&mut follower), (HELD, 0));
    drop(handles);
    assert_eq!(unread(&mut follower), (0, HELD));
}

#[test]
fn a_transcript_with_a_lock_on_its_bytes_is_said_to_be_unread() {
    let (home, files) = home();
    let locking = File::options().read(true).write(true).open(&files[0]);
    let locking = locking.expect("opened");
    locking.lock().expect("locked");
    let mut follower = Transcripts::new(home.path().to_path_buf());
    assert_eq!(unread(&mut follower), (1, HELD));
    locking.unlock().expect("unlocked");
    assert_eq!(unread(&mut follower), (0, 1));
}
