use super::{Inside, check, ended, inside, judged, look, named};
use crate::birth;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const WAIT: Duration = Duration::from_secs(2);

/// [`super::end_boxed`] for one sandbox.
fn end_boxed(own: &Path, wait: Duration) -> Result<(), Vec<String>> {
    let mut answers = super::end_boxed(&[own.to_path_buf()], wait);
    assert_eq!(answers.len(), 1);
    answers.remove(0)
}

/// A process of the row's own, told by its number and its unique id and killed on drop.
struct Own {
    pid: i32,
    unique: u64,
}

impl Own {
    fn runs(&self) -> bool {
        birth(self.pid).is_some_and(|now| now.ids.unique == self.unique && !now.ended)
    }
}

impl Drop for Own {
    fn drop(&mut self) {
        if let Some(born) = birth(self.pid).filter(|now| now.ids.unique == self.unique) {
            let _ = crate::signal_born(self.pid, &born, libc::SIGKILL);
        }
    }
}

fn until(mut holds: impl FnMut() -> bool) {
    let limit = Instant::now() + Duration::from_secs(20);
    while !holds() {
        assert!(Instant::now() < limit, "it took too long");
        std::thread::yield_now();
    }
}

/// Two sandboxes' folders side by side, each in a folder of its own.
fn place() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let held = tempfile::tempdir().expect("a folder");
    let top = held.path().canonicalize().expect("a real folder");
    let (one, two) = (top.join("one/home"), top.join("two/home"));
    fs::create_dir_all(&one).expect("a folder");
    fs::create_dir_all(&two).expect("a folder");
    (held, one, two)
}

/// The profile that lets a process write into one folder.
fn only(own: &Path) -> String {
    format!(
        "(version 1)(deny default)(allow process*)(allow file-read*)(allow sysctl-read)(allow file-write* (subpath \"{}\") (literal \"/dev/null\"))",
        own.display()
    )
}

/// Starts a program that lost its parent and made a session of its own, under a profile, none for no
/// sandbox, and waits until it runs. Input: the profile. Output: it.
fn detached(profile: Option<&str>) -> Own {
    const LEAVE: &str = r#"use POSIX (); $| = 1;
        if (fork()) { exit 0 }
        POSIX::setsid(); print "$$\n"; close STDOUT; close STDERR; sleep 60"#;
    let mut command = match profile {
        Some(profile) => {
            let mut command = Command::new("/usr/bin/sandbox-exec");
            command.args(["-p", profile, "/usr/bin/perl"]);
            command
        }
        None => Command::new("/usr/bin/perl"),
    };
    let out = command.args(["-e", LEAVE]).output().expect("it started");
    let line = String::from_utf8_lossy(&out.stdout);
    let pid = line
        .trim()
        .parse()
        .unwrap_or_else(|_| panic!("{line} {}", String::from_utf8_lossy(&out.stderr)));
    let unique = birth(pid).expect("it runs").ids.unique;
    Own { pid, unique }
}

#[test]
fn what_runs_in_a_sandbox_ends_and_every_other_process_goes_on() {
    let (_held, one, two) = place();
    let inside = [detached(Some(&only(&one))), detached(Some(&only(&one)))];
    let outside = [
        detached(None),
        detached(Some(&only(&two))),
        detached(Some("(version 1)(allow default)(deny network*)")),
        detached(Some(
            "(version 1)(deny default)(allow process*)(allow file-read*)(allow sysctl-read)",
        )),
    ];
    assert!(inside.iter().chain(&outside).all(Own::runs));
    assert_eq!(end_boxed(&one, WAIT), Ok(()));
    assert!(!inside.iter().any(Own::runs), "one lives on");
    assert!(outside.iter().all(Own::runs), "another program was ended");
    assert_eq!(end_boxed(&one, WAIT), Ok(()));
}

#[test]
fn each_of_some_sandboxes_is_answered_for_in_one_call() {
    let (held, one, two) = place();
    let inside = [detached(Some(&only(&one))), detached(Some(&only(&two)))];
    let gone = held.path().join("gone/home");
    let asked = [one, gone, two];
    let told = super::end_boxed(&asked, WAIT);
    assert_eq!(told, [Ok(()), Err(Vec::new()), Ok(())]);
    assert!(!inside.iter().any(Own::runs), "one lives on");
    assert_eq!(super::end_boxed(&[], WAIT), []);
}

#[test]
fn a_folder_that_leaves_its_place_during_a_look_is_looked_at_again() {
    for around in [false, true] {
        for back in [true, false] {
            let (held, one, _) = place();
            let runs = detached(Some(&only(&one)));
            let moves = match around {
                true => one.parent().expect("its folder").to_path_buf(),
                false => one.clone(),
            };
            let aside = held.path().join("aside");
            let mut looks = 0;
            let check = check().expect("the system's check");
            let looking = |asked: &[_], settled: &mut _| {
                let look = |settled: &mut _| look(|pid| inside(check, pid, asked), settled);
                looks += 1;
                if looks > 1 {
                    return look(settled);
                }
                fs::rename(&moves, &aside).expect("aside");
                let found = look(settled).expect("the processes");
                assert!(found.found.is_empty(), "nothing is there to tell it by");
                match back {
                    true => fs::rename(&aside, &moves).expect("back"),
                    false => fs::create_dir_all(&one).expect("another"),
                }
                Some(found)
            };
            let told = ended(check, std::slice::from_ref(&one), WAIT, looking);
            assert_eq!(told, [Ok(())], "around {around}, back {back}");
            assert!(!runs.runs(), "around {around}, back {back}: it lives on");
            assert!(looks > 1);
        }
    }
}

#[test]
fn a_process_the_system_gives_no_plain_answer_for_is_not_told_to_have_ended() {
    let check = check().expect("the system's check");
    for looks_untold in [1, usize::MAX] {
        let (_held, one, _) = place();
        let runs = detached(Some(&only(&one)));
        let mut looks = 0;
        let looking = |asked: &[_], settled: &mut _| {
            looks += 1;
            let untold = looks <= looks_untold;
            let told = |pid| match pid == runs.pid && untold {
                true => Inside::Untold,
                false => inside(check, pid, asked),
            };
            look(told, settled)
        };
        let wait = if looks_untold == 1 { WAIT } else { WAIT / 10 };
        let told = ended(check, std::slice::from_ref(&one), wait, looking);
        match looks_untold {
            1 => assert_eq!(told, [Ok(())]),
            _ => assert_eq!(told, [Err(Vec::new())]),
        }
        assert_eq!(runs.runs(), looks_untold > 1, "{looks_untold}");
    }
}

#[test]
fn only_plain_answers_tell_where_a_process_is() {
    let judged = |boxed, answers: &[[i32; 2]]| judged(boxed, answers.iter().copied().enumerate());
    let (out, own, other, odd) = ([0, 0], [0, 1], [1, 1], [-1, 1]);
    assert_eq!(judged(0, &[odd]), Inside::Outside);
    assert_eq!(judged(-1, &[own]), Inside::Untold);
    assert_eq!(judged(2, &[own]), Inside::Untold);
    assert_eq!(judged(1, &[out, other]), Inside::Outside);
    assert_eq!(judged(1, &[other, own]), Inside::In(1));
    assert_eq!(judged(1, &[odd, own]), Inside::In(1));
    for odd in [odd, [0, -1], [1, 2]] {
        assert_eq!(judged(1, &[other, odd]), Inside::Untold, "{odd:?}");
    }
}

#[test]
fn every_running_process_gets_a_plain_answer() {
    let (_held, one, _) = place();
    let check = check().expect("the system's check");
    let asked = [(0, super::Folders::of(&one).expect("its folders"))];
    let pids = crate::all_pids().expect("the processes");
    let untold = |pid: &i32| *pid > 0 && inside(check, *pid, &asked) == Inside::Untold;
    let untold: Vec<_> = pids.into_iter().filter(untold).collect();
    assert_eq!(untold, [0; 0]);
    assert_eq!(inside(check, 1, &asked), Inside::Outside);
}

#[test]
fn a_process_that_enters_the_sandbox_after_a_look_found_it_outside_ends() {
    const ENTER: &str =
        r#"my ($go, @next) = @ARGV; select(undef, undef, undef, 0.005) until -e $go; exec @next"#;
    let check = check().expect("the system's check");
    let (held, one, _) = place();
    let go = held.path().join("go");
    let mut command = Command::new("/usr/bin/perl");
    command.args(["-e", ENTER]).arg(&go);
    command.args([
        "/usr/bin/sandbox-exec",
        "-p",
        &only(&one),
        "/bin/sleep",
        "60",
    ]);
    let mut child = command.spawn().expect("a child");
    let pid = child.id().cast_signed();
    let unique = birth(pid).expect("it runs").ids.unique;
    let enters = Own { pid, unique };
    let mut looks = 0;
    let looking = |asked: &[_], settled: &mut _| {
        looks += 1;
        let mut found = look(|pid| inside(check, pid, asked), settled)?;
        if looks == 1 {
            assert!(found.found.is_empty(), "it is outside still");
            fs::write(&go, "").expect("the word to enter");
            until(|| inside(check, pid, asked) == Inside::In(0));
            found.unsure = true;
        }
        Some(found)
    };
    let told = ended(check, std::slice::from_ref(&one), WAIT, looking);
    assert_eq!(told, [Ok(())]);
    assert!(!enters.runs(), "it lives on");
    child.wait().expect("reaped");
}

/// A process in a sandbox that ended and waits to be reaped by this one.
fn unreaped(own: &Path) -> Child {
    let mut command = Command::new("/usr/bin/sandbox-exec");
    command.args(["-p", &only(own), "/usr/bin/true"]);
    let child = command.stdin(Stdio::null()).spawn().expect("a child");
    let pid = child.id().cast_signed();
    until(|| birth(pid).is_some_and(|born| born.ended));
    child
}

#[test]
fn a_process_that_ended_and_is_not_reaped_holds_nothing_up() {
    let (_held, one, _) = place();
    let mut child = unreaped(&one);
    assert_eq!(end_boxed(&one, WAIT), Ok(()));
    child.wait().expect("reaped");
}

#[test]
fn a_folder_that_is_not_there_or_is_a_link_tells_nothing_and_ends_nothing() {
    let (held, one, two) = place();
    let inside = detached(Some(&only(&one)));
    assert_eq!(end_boxed(&one.join("gone"), WAIT), Err(Vec::new()));
    let link = held.path().join("link");
    std::os::unix::fs::symlink(&one, &link).expect("a link");
    assert_eq!(end_boxed(&link, WAIT), Err(Vec::new()));
    fs::remove_dir_all(two.parent().expect("its folder")).expect("removed");
    fs::write(two.parent().expect("its folder"), "").expect("a file");
    assert_eq!(end_boxed(&two, WAIT), Err(Vec::new()));
    assert!(inside.runs());
}

#[test]
fn a_look_that_has_no_time_names_what_it_found() {
    let (_held, one, _) = place();
    let inside = detached(Some(&only(&one)));
    let left = end_boxed(&one, Duration::ZERO).expect_err("one look is never enough");
    let name = format!("(process {})", inside.pid);
    assert!(left.iter().all(|left| left.ends_with(&name)), "{left:?}");
    until(|| !inside.runs());
}

#[test]
fn a_running_process_is_named_by_its_program_and_number() {
    let pid = std::process::id().cast_signed();
    let name = named(pid).expect("this process runs");
    assert!(name.ends_with(&format!(" (process {pid})")), "{name}");
    assert!(!name.starts_with(' '), "{name}");
    assert_eq!(named(i32::MAX), None);
}
