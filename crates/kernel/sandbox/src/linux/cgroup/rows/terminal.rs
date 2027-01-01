use super::*;
use crate::linux::helper::BWRAP_PATHS;
use crate::linux::launch::{LinuxBackend, helper_beside_engine};
use kernel_processes::exec::{Size, TERMINAL_SHIM};
use std::os::unix::fs::OpenOptionsExt;

/// Prints where a program stands, as its `/proc` gives it: its own number, group and session, its
/// terminal and that terminal's foreground group, its parent's group and session, each 0 when its
/// leader is outside the program's process namespace, and the device of its input.
const STANDS: &str = r#"
read -r own </proc/$$/stat; read -r above </proc/$PPID/stat
set -- ${own##*) }; echo "own $$ $3 $4 $5 $6"
set -- ${above##*) }; echo "parent $PPID $3 $4"
echo "input $(stat -Lc '%t %T' /proc/self/fd/0)"
"#;

/// Tries to open the terminal `OTHER`, says what its own terminal tells it, and waits.
const HOLDS: &str = r#"
perl -e 'for (qw(< >)) { print open(my $other, $_, $ARGV[0]) ? "opened\n" : "kept out\n" }' "$OTHER"
trap 'echo "resized $(stty size)"' WINCH
trap 'echo interrupted' INT
echo "size $(stty size </dev/tty)"
echo waiting
while :; do sleep 0.05; done
"#;

const SIZE: Size = Size { rows: 24, cols: 80 };

/// The launches of a site's agent: in bubblewrap and under the Landlock helper alone, each with the
/// call supervisor and without.
fn launches(site: &Site) -> [(&'static str, LinuxSandbox); 4] {
    let helper = helper_beside_engine().unwrap();
    let on = |bwraps: &[&Path]| {
        let launch = LinuxSandbox::detect_among(site.agent(), &helper, bwraps)
            .unwrap()
            .supervise(LinuxSupervisor::On, Some(&site.root.join("data")));
        assert!(launch.supervision().is_some(), "no call supervisor here");
        launch
    };
    let bwraps: Vec<&Path> = BWRAP_PATHS.iter().map(Path::new).collect();
    let [nested, alone] = [on(&bwraps), on(&[])];
    assert!(
        matches!(nested.backend(), LinuxBackend::Nested { .. }),
        "no nest here: {:?}",
        nested.backend()
    );
    let without = |launch: &LinuxSandbox| {
        LinuxSandbox::assembled(site.agent(), launch.backend().clone(), None, None)
    };
    let (nested_alone, plain) = (without(&nested), without(&alone));
    [
        ("nested, supervised", nested),
        ("nested", nested_alone),
        ("supervised", alone),
        ("plain", plain),
    ]
}

/// Starts a command on a terminal of its own. Inputs: the table and the command.
pub(in crate::linux) fn on_terminal(runs: &Runs, command: &mut Command) -> RunId {
    let launcher = PathBuf::from(command.get_program());
    runs.start_terminal(OWNER, command, &launcher, true, SIZE)
        .unwrap()
}

/// Bash with a script, started through the terminal shim or bare.
pub(in crate::linux) fn bash(shimmed: bool, script: &str) -> Command {
    let shim: &[&str] = if shimmed { &TERMINAL_SHIM } else { &[] };
    let words = [shim, &["/bin/bash", "-c", script]].concat();
    let mut command = Command::new(words[0]);
    command.args(&words[1..]);
    command
}

/// What a terminal showed once it shows a text. Inputs: the table, the run, the text and what to
/// name when it never does.
pub(in crate::linux) fn shown(runs: &Runs, run: RunId, text: &str, of: &str) -> String {
    let mut all = String::new();
    let seen = poll_until(Instant::now() + WAIT, || {
        let read = runs.read(OWNER, run, 0).unwrap();
        all = String::from_utf8_lossy(&read.data).into_owned();
        all.contains(text)
    });
    assert!(seen, "{of}: no {text:?} in {all:?}");
    all
}

/// The words after the line of a screen that starts with a name. Inputs: the screen and the name.
fn line<'a>(screen: &'a str, name: &str) -> Vec<&'a str> {
    let found = screen.lines().find_map(|line| line.strip_prefix(name));
    let found = found.unwrap_or_else(|| panic!("no {name:?} in {screen:?}"));
    found.split_whitespace().collect()
}

/// A device as `/proc/<pid>/stat` writes a terminal. Input: its major and minor number in hex.
fn device(words: &[&str]) -> String {
    let [major, minor] = words else {
        panic!("a device has two numbers: {words:?}");
    };
    let [major, minor] = [major, minor].map(|word| u32::from_str_radix(word, 16).unwrap());
    assert!(major > 0);
    ((minor & 0xff) | (major << 8) | ((minor & !0xff) << 12)).to_string()
}

/// A sandboxed program started through the shim leads a session whose terminal is its input, so
/// Ctrl-C and a new size reach it; it opens no other terminal, and a stop ends it with what it
/// detached. Where a bare program stands in the same launch is printed first.
#[test]
fn a_sandboxed_program_holds_its_own_terminal_and_no_other() {
    delegated();
    let site = Site::new();
    let folder = site.root.join("tmp");
    let runs = Runs::contained(contained);
    let owners = on_terminal(
        &runs,
        bash(true, "echo \"at $(tty)\"; exec sleep 300").env("PATH", "/usr/bin:/bin"),
    );
    let screen = shown(&runs, owners, "/dev/pts/", "the owner's");
    let other = line(&screen, "at ")[0].to_owned();
    fs::OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOCTTY)
        .open(&other)
        .expect("this user opens the owner's terminal outside a sandbox");
    for (name, launch) in launches(&site) {
        let start = |mut harness: Command| {
            harness.current_dir(&site.project);
            on_terminal(&runs, &mut launch.wrap(&harness).unwrap())
        };
        let bare = start(bash(false, STANDS));
        println!("{name}, bare:\n{}", printed(&runs, bare));
        let script = format!(
            "{STANDS}\ncd '{}' || exit 9\n{BEATING}\nOTHER='{other}'\n{HOLDS}",
            folder.display()
        );
        let run = start(bash(true, &script));
        let screen = shown(&runs, run, "waiting", name);
        println!("{name}, on its terminal:\n{screen}");
        let own = line(&screen, "own ");
        let terminal = device(&line(&screen, "input "));
        assert_eq!(own, [own[0], own[0], own[0], &terminal, own[0]], "{name}");
        assert_eq!(line(&screen, "size "), ["24", "80"], "{name}");
        assert_eq!(screen.matches("kept out").count(), 2, "{name}: {screen}");
        runs.resize(OWNER, run, 30, 100).unwrap();
        shown(&runs, run, "resized 30 100", name);
        runs.write(OWNER, run, b"\x03").unwrap();
        shown(&runs, run, "interrupted", name);
        let beat = folder.join("beat");
        assert!(poll_until(Instant::now() + WAIT, || beat.exists()));
        runs.kill(OWNER, run).unwrap();
        let counted = || fs::read_to_string(&beat).unwrap();
        let still = poll_until(Instant::now() + WAIT, || {
            let before = counted();
            let pause = Instant::now() + Duration::from_millis(500);
            let _ = poll_until(pause, || false);
            counted() == before
        });
        assert!(still, "{name}: a detached process outlived the stop");
        fs::remove_file(&beat).unwrap();
    }
    assert_eq!(shown(&runs, owners, "at ", "the owner's"), screen);
}
