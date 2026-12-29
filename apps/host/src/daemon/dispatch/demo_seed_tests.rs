use rusqlite::Connection;
use std::path::PathBuf;

use super::*;

struct Rig {
    _base: tempfile::TempDir,
    db: Connection,
    serving: Arc<Serving>,
    demo: PathBuf,
}

fn rig() -> Rig {
    let base = tempfile::tempdir().unwrap();
    let real = base.path().canonicalize().unwrap();
    for folder in ["state", "home"] {
        std::fs::create_dir(real.join(folder)).unwrap();
    }
    Rig {
        _base: base,
        db: crate::store::open(&real.join("state")).unwrap(),
        serving: Arc::new(Serving::new()),
        demo: real.join("home").join(FOLDER),
    }
}

impl Rig {
    fn make(&mut self) -> Result<(), &'static str> {
        make(&mut self.db, &self.serving, &self.demo)
    }

    fn save(&mut self, id: Option<String>, whole: bool) {
        let folder = self.demo.to_str().unwrap().to_owned();
        let made = Made { folder, id, whole };
        demo::save(&mut self.db, &self.serving, &made, 1).unwrap();
    }

    fn is_whole(&self) {
        for (path, body) in FILES {
            assert_eq!(
                std::fs::read_to_string(self.demo.join(path)).unwrap(),
                body,
                "{path}"
            );
        }
    }

    /// The folder with the first `whole` files and `cut` bytes of the next, as a host that
    /// ended while it wrote them leaves it.
    fn half(&mut self, whole: usize, cut: usize) {
        std::fs::create_dir(&self.demo).unwrap();
        self.save(demo::identity_at(&self.demo), false);
        std::fs::create_dir(self.demo.join("test")).unwrap();
        for (at, (path, body)) in FILES.iter().enumerate().take(whole + 1) {
            let body = if at < whole { body } else { &body[..cut] };
            std::fs::write(self.demo.join(path), body).unwrap();
        }
    }
}

const EXISTS: Result<(), &str> = Err("home_folder_exists");

#[test]
fn a_folder_of_that_name_the_app_did_not_make_is_left_alone() {
    for recorded in [false, true] {
        let mut rig = rig();
        std::fs::create_dir(&rig.demo).unwrap();
        std::fs::write(rig.demo.join("app.js"), "").unwrap();
        if recorded {
            rig.save(Some("0:0".to_owned()), true);
        }
        assert_eq!(rig.make(), EXISTS);
        assert_eq!(std::fs::read(rig.demo.join("app.js")).unwrap(), b"");
        assert_eq!(std::fs::read_dir(&rig.demo).unwrap().count(), 1);
    }
}

#[test]
fn a_demo_cut_off_at_any_step_is_finished_by_the_next_try() {
    let mut early = rig();
    early.save(None, false);
    assert_eq!(early.make(), Ok(()));
    early.is_whole();

    let mut empty = rig();
    empty.save(None, false);
    std::fs::create_dir(&empty.demo).unwrap();
    assert_eq!(empty.make(), Ok(()));
    empty.is_whole();

    for (whole, (_, body)) in FILES.iter().enumerate() {
        for cut in [0, 5, body.len()] {
            let mut rig = rig();
            rig.half(whole, cut);
            assert_eq!(rig.make(), Ok(()), "{whole} {cut}");
            rig.is_whole();
        }
    }
}

#[test]
fn a_folder_made_by_another_hand_before_the_app_made_its_own_is_left_alone() {
    let mut rig = rig();
    rig.save(None, false);
    std::fs::create_dir(&rig.demo).unwrap();
    std::fs::write(rig.demo.join("notes.txt"), "mine").unwrap();
    assert_eq!(rig.make(), EXISTS);
    assert_eq!(std::fs::read_dir(&rig.demo).unwrap().count(), 1);
}

#[test]
fn what_the_owner_changed_in_a_half_written_demo_is_kept() {
    let mut rig = rig();
    rig.half(1, 5);
    std::fs::write(rig.demo.join(FILES[0].0), "my words").unwrap();
    std::fs::write(rig.demo.join("notes.txt"), "mine").unwrap();
    assert_eq!(rig.make(), Ok(()));
    let read = |path: &str| std::fs::read_to_string(rig.demo.join(path)).unwrap();
    assert_eq!(read(FILES[0].0), "my words");
    assert_eq!(read("notes.txt"), "mine");
    assert_eq!(read(FILES[1].0), FILES[1].1);
}

#[test]
fn a_finished_demo_is_used_again_as_the_owner_left_it() {
    let mut rig = rig();
    assert_eq!(rig.make(), Ok(()));
    std::fs::write(rig.demo.join("app.js"), "").unwrap();
    std::fs::remove_file(rig.demo.join("README.md")).unwrap();
    assert_eq!(rig.make(), Ok(()));
    assert_eq!(std::fs::read(rig.demo.join("app.js")).unwrap(), b"");
    assert!(!rig.demo.join("README.md").exists());
}

#[cfg(unix)]
#[test]
fn a_link_in_the_demos_place_is_never_written_through() {
    let mut rig = rig();
    let other = rig.demo.with_file_name("other");
    std::fs::create_dir(&other).unwrap();
    std::os::unix::fs::symlink(&other, &rig.demo).unwrap();
    rig.save(demo::identity_at(&other), false);
    assert_eq!(rig.make(), EXISTS);
    let mut inside = self::rig();
    inside.half(0, 5);
    let kept = inside.demo.with_file_name("kept.txt");
    std::fs::write(&kept, "").unwrap();
    std::fs::remove_file(inside.demo.join(FILES[0].0)).unwrap();
    std::os::unix::fs::symlink(&kept, inside.demo.join(FILES[0].0)).unwrap();
    assert_eq!(inside.make(), Ok(()));
    assert_eq!(std::fs::read(&kept).unwrap(), b"");
}
