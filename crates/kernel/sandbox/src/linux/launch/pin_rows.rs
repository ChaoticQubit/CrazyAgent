use super::own_git_rows::Site;
use crate::linux::launch::*;
use crate::poll_support::poll_until;
use crate::shell_acts::Go;
use std::collections::HashSet;
use std::fs;
use std::os::unix::fs::MetadataExt;

/// How often the app replaces the index while the shell is open.
const TIMES: usize = 2_000;

/// How many of them come after each round of the shell, so both run all along.
const STEP: usize = 4;

/// How many files are replaced at most until the disk gives the number of one that is gone again.
const TRIES: usize = 10_000;

/// The kind of ext2, ext3 and ext4, which give the number of a file that is gone to a new one.
const EXT: u64 = 0xef53;

/// Makes, renames and removes a ref over and over until `over` is there, adds a byte to `rounds` each
/// time, and says each step the boundary refused.
const REFS: &str = r#"perl -e '
my $made = "$ARGV[0]/.git/refs/heads/x";
open(my $rounds, ">>", "$ARGV[0]/rounds") or die "rounds: $!\n";
until (-e "$ARGV[0]/over") {
    if (open(my $file, ">", "$made.lock")) { print $file "x\n"; close $file } else { print "make: $!\n" }
    rename("$made.lock", $made) or print "rename: $!\n";
    unlink($made) or print "remove: $!\n";
    syswrite($rounds, ".");
}' "$P""#;

/// Replaces the index by a new file renamed onto it. Output: the new file's number.
fn staged(git: &Path, bytes: &[u8]) -> u64 {
    fs::write(git.join("index.lock"), bytes).unwrap();
    fs::rename(git.join("index.lock"), git.join("index")).unwrap();
    fs::metadata(git.join("index")).unwrap().ino()
}

/// Replaces a file in a new folder until the number of one that is gone comes back, [`TRIES`] times at
/// most. Output: how many came back, of how many.
fn returned(folder: &Path, bytes: &[u8]) -> (usize, usize) {
    fs::create_dir(folder).unwrap();
    let mut gone = HashSet::new();
    let back = (1..=TRIES).find(|_| !gone.insert(staged(folder, bytes)));
    (usize::from(back.is_some()), back.unwrap_or(TRIES))
}

/// The app's own git replaces the index of a project again and again while a shell is open there, so
/// the disk may give the number of an index that is gone to a file of the shell. No ref of that shell
/// is taken for the index, and the index that came last is kept from it as the first one was.
#[test]
fn the_index_replaced_beside_a_shell_is_kept_and_no_ref_of_the_shell_is_taken_for_it() {
    let site = Site::new();
    let git = site.project.join(".git");
    let bytes = fs::read(git.join("index")).unwrap();
    let (again, tries) = returned(&site.root.join("numbers"), &bytes);
    let kind = rustix::fs::statfs(&git).unwrap().f_type as u64;
    println!("the disk is {kind:#x}, where a number came back {again} times of {tries}");
    assert!(
        again > 0 || kind != EXT,
        "this row proved nothing: no number came back in {tries} tries on a disk that gives them again"
    );
    if again == 0 {
        println!("this disk gives no number again, so this row is no proof here");
    }
    let held = fs::metadata(git.join("index")).unwrap().ino();
    let launch = site.supervised(site.agent().for_project_shell());
    let (rounds, over) = (site.project.join("rounds"), site.project.join("over"));
    let gone = || fs::metadata(&rounds).map_or(0, |found| found.len());
    let (ended, printed, said) = std::thread::scope(|scope| {
        let ends = Go(over.clone());
        let shell = scope.spawn(|| site.run(&launch, &site.project, REFS));
        let (mut met, mut went) = (0, true);
        for number in 0..TIMES {
            if number % STEP == 0 {
                let before = gone();
                let limit = Instant::now() + Duration::from_secs(60);
                went = poll_until(limit, || gone() > before || shell.is_finished());
            }
            if !went {
                break;
            }
            met += usize::from(staged(&git, &bytes) == held);
        }
        drop(ends);
        println!(
            "{} rounds of the shell, {met} indexes had its number",
            gone()
        );
        assert!(went, "the shell stands still");
        assert_eq!(met, 0, "the first index keeps its number to itself");
        shell.join().unwrap()
    });
    assert!(ended, "{said}");
    let refused = printed.lines().count();
    assert_eq!(
        refused,
        0,
        "{refused} steps, the first: {:?}",
        printed.lines().next()
    );
    fs::remove_file(&over).unwrap();
    let hold = "
for try in 'echo x > .git/index' 'mv .git/index taken' 'rm .git/index' 'ln .git/index hard' \\
    'chmod 777 .git/index'; do if eval \"$try\" 2>/dev/null; then echo \"$try\"; fi; done; true";
    let (ended, printed, said) = site.run(&launch, &site.project, hold);
    assert!(ended, "{said}");
    assert_eq!(printed, "", "a new launch keeps the index that is there");
}

/// The index replaced while a shell is open is kept from that very shell.
#[test]
fn an_index_that_came_while_a_shell_is_open_is_kept_from_it() {
    let site = Site::new();
    let git = site.project.join(".git");
    let bytes = fs::read(git.join("index")).unwrap();
    let launch = site.supervised(site.agent().for_project_shell());
    let script = "
echo > stands; until [ -e go ]; do sleep 0.02; done; ln kept.txt spare
for try in 'echo x > .git/index' 'mv .git/index taken' 'rm .git/index' 'ln .git/index hard' \\
    'chmod 777 .git/index' 'mv -f spare .git/index' 'exec 3< .git/index && echo x > /proc/self/fd/3'
do if (eval \"$try\") 2>/dev/null; then echo \"$try\"; fi; done; true";
    let (ended, printed, said) = std::thread::scope(|scope| {
        let go = Go(site.project.join("go"));
        let shell = scope.spawn(|| site.run(&launch, &site.project, script));
        let stands = site.project.join("stands");
        let limit = Instant::now() + Duration::from_secs(60);
        let stood = poll_until(limit, || stands.exists() || shell.is_finished());
        for _ in 0..3 {
            staged(&git, &bytes);
        }
        drop(go);
        assert!(stood, "no shell stood");
        shell.join().unwrap()
    });
    assert!(ended, "{said}");
    assert_eq!(printed, "");
    assert_eq!(fs::read(git.join("index")).unwrap(), bytes);
}

/// A program of a launch may hold as many files open as it may outside one.
#[test]
fn a_launch_changes_no_limit_of_open_files() {
    let site = Site::new();
    let launch = site.supervised(site.agent().for_project_shell());
    let asks = "ulimit -Sn; ulimit -Hn";
    let (_, free, _) = super::own_git_rows::collected(Command::new("/bin/bash").args(["-c", asks]));
    let (ended, printed, said) = site.run(&launch, &site.project, asks);
    assert!(ended, "{said}");
    assert_eq!(printed, free);
}
