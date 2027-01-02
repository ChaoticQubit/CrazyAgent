use super::super::guard_rows::both;
use super::super::home_rows::furnished;
use super::super::own_git_rows::{Site, collected};
use crate::linux::launch::*;

/// What every script here starts with: a folder of its own in the home, calls made without what
/// Python does after an error, programs started beside it, and a bound on its time.
const TOOLS: &str = r#"
import ctypes, errno, fcntl, os, signal, sys, tempfile, threading, time
libc = ctypes.CDLL(None, use_errno=True)
os.chdir(tempfile.mkdtemp(dir=os.environ["HOME"]))
WRITE, READ, APART = os.O_WRONLY | os.O_CREAT, os.O_RDONLY | os.O_CREAT, os.O_NONBLOCK
def opens(path, flags):
    file = libc.open(path.encode(), flags, 0o600)
    return file if file >= 0 else errno.errorcode.get(ctypes.get_errno(), str(ctypes.get_errno()))
def beside(act):
    sys.stdout.flush()
    child = os.fork()
    if child == 0:
        signal.alarm(100)
        told = 1
        try:
            told = act() or 0
        except BaseException as error:
            print(repr(error), file=sys.stderr, flush=True)
        finally:
            sys.stdout.flush()
            os._exit(told)
    return child
def until(what, seconds=40):
    end = time.monotonic() + seconds
    while not what():
        if time.monotonic() > end:
            return False
        time.sleep(0.01)
    return True
def ended(child):
    return os.waitpid(child, os.WNOHANG)[0] != 0
def waits(child):
    return "waits" if not until(lambda: ended(child), 0.4) else "went on"
def writes(path, flags=WRITE):
    def act():
        file = opens(path, flags)
        os.write(file, path.encode())
    return act
def reads(path, flags=os.O_RDONLY):
    def act():
        print("read", os.read(opens(path, flags), 99).decode(), flush=True)
    return act
def leased(path):
    with open(path, "w") as file:
        file.write("before")
    def act():
        signal.signal(signal.SIGIO, signal.SIG_IGN)
        file = os.open(path, os.O_RDWR)
        fcntl.fcntl(file, 1024, fcntl.F_WRLCK)
        os.mkdir(path + ".held")
        until(lambda: os.path.exists(path + ".free"))
        fcntl.fcntl(file, 1024, fcntl.F_UNLCK)
    holder = beside(act)
    until(lambda: os.path.exists(path + ".held"))
    return holder
def tells(path, flags):
    def act():
        file = opens(path, flags)
        print(path, file if isinstance(file, str) else "opened", flush=True)
        if not isinstance(file, str):
            unseen = 0o500000 | os.O_CREAT | os.O_TRUNC
            print("as asked", fcntl.fcntl(file, fcntl.F_GETFL) & ~unseen == flags & ~unseen, flush=True)
    return act
signal.alarm(100)
"#;

/// The command that runs a script after [`TOOLS`], with the supervisor's process id in `OVER`.
fn python(script: &str) -> String {
    assert!(!script.contains('\''));
    format!("OVER=$PPID python3 -c '{TOOLS}{script}'")
}

/// Runs a script with nothing around it. Output: as [`Site::run`].
fn bare(site: &Site, script: &str) -> (bool, String, String) {
    let mut command = Command::new("/bin/bash");
    let place = |name: &str| site.root.join(name);
    command
        .args(["-c", script])
        .current_dir(&site.project)
        .env("HOME", place("home"))
        .env("TMPDIR", place("tmp"));
    collected(&mut command)
}

/// The supervised launches of a site's agent: the one of this computer and the one under Landlock alone.
fn supervised(site: &Site) -> [LinuxSandbox; 2] {
    let [whole, _] = both(site);
    [site.supervised(site.agent()), whole]
}

/// Checks that a script prints the same with nothing around it and in a launch of each kind, the one
/// without a supervisor among them.
fn same_everywhere(site: &Site, script: &str, expected: &str) {
    let script = python(script);
    let (ended, printed, said) = bare(site, &script);
    assert!(ended && printed == expected, "bare: {printed}{said}");
    let [_, plain] = both(site);
    for launch in supervised(site).into_iter().chain([plain]) {
        let (ended, printed, said) = site.run(&launch, &site.project, &script);
        assert!(ended && printed == expected, "{printed}{said}");
    }
}

/// A named pipe between two programs: whoever comes first waits for the other, as a writer and as a
/// reader whose open is judged, also while the program is stopped and goes on, and one that asks not
/// to wait is answered at once.
#[test]
fn a_named_pipe_joins_two_programs_in_both_orders_as_without_a_supervisor() {
    let script = r#"
for name, first, second in [("writer", writes, reads), ("reader", reads, writes)]:
    for how in ("free", "judged"):
        path = name + "." + how
        os.mkfifo(path)
        read = READ if how == "judged" else os.O_RDONLY
        flags = {writes: WRITE, reads: read}
        one = beside(first(path, flags[first]))
        print(path, waits(one), flush=True)
        two = beside(second(path, flags[second]))
        os.waitpid(one, 0), os.waitpid(two, 0)
os.mkfifo("stopped")
one = beside(writes("stopped"))
waits(one)
os.kill(one, signal.SIGSTOP)
print("stopped", os.WIFSTOPPED(os.waitpid(one, os.WUNTRACED)[1]))
os.kill(one, signal.SIGCONT)
print("stopped", waits(one), flush=True)
reads("stopped")()
os.waitpid(one, 0)
os.mkfifo("at once")
print("writer", opens("at once", WRITE | APART))
reader = opens("at once", READ | APART)
print("reader", type(reader).__name__, type(opens("at once", WRITE | APART)).__name__)
"#;
    let expected = "writer.free waits\nread writer.free\nwriter.judged waits\nread writer.judged\n\
                    reader.free waits\nread reader.free\nreader.judged waits\nread reader.judged\n\
                    stopped True\nstopped waits\nread stopped\nwriter ENXIO\nreader int int\n";
    same_everywhere(&Site::new(), script, expected);
}

/// What an open is given: the flags it asked for and no others, for a new file, one that is there, a
/// pipe and a device.
#[test]
fn a_file_is_handed_over_with_the_flags_it_was_opened_with() {
    let script = r#"
os.mkfifo("pipe")
keep = os.open("pipe", os.O_RDWR)
shown = os.O_ACCMODE | os.O_APPEND | os.O_NONBLOCK
for path in ("file", "file", "pipe", "/dev/null", "/proc/self/fd/%d" % keep):
    for flags in (WRITE, WRITE | APART, WRITE | os.O_APPEND, os.O_RDWR | os.O_CREAT, READ, READ | APART):
        file = opens(path, flags)
        print(fcntl.fcntl(file, fcntl.F_GETFL) & shown == flags & shown, end=" ")
        os.close(file)
print()
"#;
    let expected = format!("{}\n", "True ".repeat(30));
    same_everywhere(&Site::new(), script, &expected);
}

/// A signal ends a waiting open for a handler that wants it ended, in a program of one thread and of
/// two, and lets it go on for one that does not; nothing of an open that ended is left in the pipe.
#[test]
fn a_signal_ends_or_goes_through_a_waiting_open_as_without_a_supervisor() {
    let script = r#"
handled = []
signal.signal(signal.SIGUSR1, lambda *told: handled.append(1))
def signalled(path, again):
    signal.siginterrupt(signal.SIGUSR1, not again)
    os.mkfifo(path)
    own = os.getpid()
    def act():
        time.sleep(0.4)
        os.kill(own, signal.SIGUSR1)
        if again:
            time.sleep(0.6)
            os.read(os.open(path, os.O_RDONLY), 1)
    other = beside(act)
    file = opens(path, WRITE)
    if again:
        os.write(file, b"x")
    os.waitpid(other, 0)
    print(path, file if isinstance(file, str) else "opened", len(handled))
    if not again:
        reader = os.open(path, os.O_RDONLY | APART)
        print("left", len(os.read(reader, 1)))
signalled("ends", False)
signalled("goes on", True)
going = threading.Event()
threading.Thread(target=going.wait).start()
signalled("ends of two", False)
going.set()
"#;
    let expected = "ends EINTR 1\nleft 0\ngoes on opened 2\nends of two EINTR 3\nleft 0\n";
    same_everywhere(&Site::new(), script, expected);
}

/// Opens that wait, more than the supervisor has workers and as many as a hundred, beside three hundred
/// files made, moved and removed; then half of their programs are killed, and the rest are read.
#[test]
fn work_goes_on_beside_opens_that_wait_and_the_opens_of_killed_programs_end() {
    let script = r#"
over = os.environ["OVER"]
def threads():
    with open("/proc/%s/status" % over) as status:
        return int(next(line.split()[1] for line in status if line.startswith("Threads:")))
def ticks():
    with open("/proc/%s/stat" % over) as stat:
        return sum(map(int, stat.read().rpartition(")")[2].split()[11:13]))
for count in (8, 100):
    own = threads()
    for number in range(count):
        os.mkfifo("pipe.%d.%d" % (count, number))
    paths = ["pipe.%d.%d" % (count, number) for number in range(count)]
    callers = [beside(writes(path)) for path in paths]
    print(count, "wait", until(lambda: threads() == own + count))
    asked = time.monotonic()
    for turn in range(300):
        os.close(os.open("one", WRITE)); os.rename("one", "two"); os.unlink("two")
    print("work went on", not any(ended(caller) for caller in callers))
    took, used = time.monotonic() - asked, ticks()
    time.sleep(2)
    used = ticks() - used
    print("%d waiting opens: 900 calls took %.3f s, 2 s of waiting %d ticks" % (count, took, used), file=sys.stderr)
    print("little of a processor", used <= 20)
    half = count // 2
    for caller in callers[:half]:
        os.kill(caller, signal.SIGKILL)
        os.waitpid(caller, 0)
    print("killed", until(lambda: threads() == own + count - half))
    for path, caller in zip(paths[half:], callers[half:]):
        with open(path) as pipe:
            assert pipe.read() == path
        os.waitpid(caller, 0)
    print("read", until(lambda: threads() == own), flush=True)
"#;
    let told = "work went on True\nlittle of a processor True\nkilled True\nread True\n";
    let site = Site::new();
    for launch in supervised(&site) {
        let (ended, printed, said) = site.run(&launch, &site.project, &python(script));
        println!("{said}");
        let expected = format!("8 wait True\n{told}100 wait True\n{told}");
        assert!(ended && printed == expected, "{printed}{said}");
    }
}

/// As many opens wait as the supervisor lets at once, 200; each one more is refused with `ENFILE`, and
/// other calls go on.
#[test]
fn an_open_past_the_most_that_wait_is_refused_and_the_rest_wait_on() {
    let script = r#"
def act():
    told = opens("pipe", WRITE)
    return 23 if told == "ENFILE" else 1
os.mkfifo("pipe")
callers = {beside(act) for _ in range(230)}
told = []
def refused():
    for caller in list(callers):
        pid, status = os.waitpid(caller, os.WNOHANG)
        if pid:
            callers.remove(pid)
            told.append(os.waitstatus_to_exitcode(status))
    return len(told) >= 30
until(refused)
time.sleep(0.5)
refused()
print(len(told), set(told), len(callers))
os.mkdir("made")
for caller in callers:
    os.kill(caller, signal.SIGKILL)
    os.waitpid(caller, 0)
def again():
    told.append(beside(act))
    return waits(told[-1]) == "waits"
print(until(again))
os.kill(told[-1], signal.SIGKILL)
"#;
    let site = Site::new();
    let launch = site.supervised(site.agent());
    let (_, printed, said) = site.run(&launch, &site.project, &python(script));
    assert_eq!(printed, "30 {23} 200\nTrue\n", "{said}");
}

/// A name that leads to the settings of the agent's home once an open of the pipe it named waits, and
/// one that turns between both while it is opened, leads no open to that file.
#[test]
fn a_name_changed_while_its_open_waits_leads_the_open_nowhere_else() {
    let site = Site::new();
    let guarded = furnished(&site).join("settings.json");
    let before = fs::read(&guarded).unwrap();
    let script = r#"
guarded = os.environ["HOME"] + "/settings.json"
os.mkfifo("pipe")
os.link("pipe", "twin")
writer = beside(writes("pipe"))
print(waits(writer), flush=True)
os.unlink("pipe")
os.symlink(guarded, "pipe")
reads("twin")()
os.waitpid(writer, 0)
keep = os.open("twin", os.O_RDWR)
def turns():
    while True:
        for act in (os.link, lambda twin, to: os.symlink(guarded, to)):
            act("twin", "next")
            os.rename("next", "pipe")
turning = beside(turns)
told = {"int": 0, "EACCES": 0}
end = time.monotonic() + 40
while time.monotonic() < end and (sum(told.values()) < 3000 or min(told.values()) < 20):
    file = opens("pipe", os.O_WRONLY | os.O_TRUNC)
    kind = file if isinstance(file, str) else "int"
    told[kind] = told.get(kind, 0) + 1
    if kind == "int":
        os.write(file, b"x")
        os.close(file)
        os.read(keep, 1)
os.kill(turning, signal.SIGKILL)
print(*sorted(told), min(told.values()) >= 20)
print(told, file=sys.stderr)
"#;
    for launch in supervised(&site) {
        let (ended, printed, said) = site.run(&launch, &site.project, &python(script));
        println!("{said}");
        let expected = "waits\nread pipe\nEACCES int True\n";
        assert!(ended && printed == expected, "{printed}{said}");
        assert_eq!(fs::read(&guarded).unwrap(), before);
    }
}

/// An open of a file another program holds a lease on waits until that one lets go, as more of them do
/// than the supervisor has workers, while other calls go on, and then cuts the file as it asked.
#[test]
fn opens_wait_for_the_leases_of_another_program_and_hold_up_no_other_call() {
    let script = r#"
paths = ["leased.%d" % number for number in range(9)]
for path in paths:
    with open(path, "w") as file:
        file.write("what was there before")
def holds():
    signal.signal(signal.SIGIO, signal.SIG_IGN)
    files = [os.open(path, os.O_RDWR) for path in paths]
    for file in files:
        fcntl.fcntl(file, 1024, fcntl.F_WRLCK)
    os.mkdir("held")
    until(lambda: os.path.exists("free"))
    for file in files:
        fcntl.fcntl(file, 1024, fcntl.F_UNLCK)
holder = beside(holds)
until(lambda: os.path.exists("held"))
callers = [beside(writes(path, WRITE | os.O_TRUNC)) for path in paths]
print(*{waits(caller) for caller in callers})
os.mkdir("made")
print({os.path.getsize(path) for path in paths}, flush=True)
os.mkdir("free")
for caller in callers + [holder]:
    assert os.waitpid(caller, 0)[1] == 0
print({open(path).read() == path for path in paths})
"#;
    same_everywhere(&Site::new(), script, "waits\n{21}\n{True}\n");
}

/// An open that is to follow no link waits for a pipe and for a leased file and opens a file of procfs,
/// each with the flags it asked for, and is refused a link of any kind, which then makes nothing.
#[test]
fn an_open_that_follows_no_link_waits_as_any_other_and_is_refused_a_link() {
    let script = r#"
os.mkfifo("pipe")
one = beside(tells("pipe", WRITE | os.O_NOFOLLOW))
print(waits(one), flush=True)
os.close(os.open("pipe", os.O_RDONLY))
os.waitpid(one, 0)
holder = leased("leased")
one = beside(tells("leased", WRITE | os.O_APPEND | os.O_NOFOLLOW))
print(waits(one), flush=True)
os.mkdir("leased.free")
os.waitpid(one, 0), os.waitpid(holder, 0)
tells("/proc/self/comm", READ | os.O_NOFOLLOW)()
for link, to in [("to file", "leased"), ("to pipe", "pipe"), ("to none", "none")]:
    os.symlink(to, link)
    tells(link, WRITE | os.O_NOFOLLOW)()
keep = os.open("leased", os.O_RDONLY)
print("held open", opens("/proc/self/fd/%d" % keep, WRITE | os.O_NOFOLLOW))
print(os.path.exists("none"))
"#;
    let expected = "waits\npipe opened\nas asked True\nwaits\nleased opened\nas asked True\n\
                    /proc/self/comm opened\nas asked True\nto file ELOOP\nto pipe ELOOP\n\
                    to none ELOOP\nheld open ELOOP\nFalse\n";
    same_everywhere(&Site::new(), script, expected);
}

/// An open for reading that cuts its file waits for the lease another program holds on it and cuts
/// the file then.
#[test]
fn a_leased_file_opened_to_be_read_and_cut_is_cut() {
    let script = r#"
holder = leased("leased")
one = beside(tells("leased", READ | os.O_TRUNC))
print(waits(one), os.path.getsize("leased"), flush=True)
os.mkdir("leased.free")
os.waitpid(one, 0), os.waitpid(holder, 0)
print(os.path.getsize("leased"))
"#;
    let expected = "waits 6\nleased opened\nas asked True\n0\n";
    same_everywhere(&Site::new(), script, expected);
}

/// Every thread of the supervisor holds off the signals a terminal stops a process group with, one
/// that waits for an open too, and the agent's own program holds off none of them.
#[test]
fn every_thread_of_the_supervisor_holds_off_a_stop_from_the_terminal() {
    let script = r#"
stops = [signal.SIGTSTP, signal.SIGTTIN, signal.SIGTTOU]
def held(status):
    with open(status) as lines:
        mask = int(next(line.split()[1] for line in lines if line.startswith("SigBlk:")), 16)
    return [bool(mask >> stop - 1 & 1) for stop in stops]
os.mkfifo("pipe")
one = beside(writes("pipe"))
print(waits(one))
tasks = "/proc/%s/task" % os.environ["OVER"]
threads = [held("%s/%s/status" % (tasks, thread)) for thread in os.listdir(tasks)]
print(len(threads) > 10, all(map(all, threads)), any(held("/proc/self/status")), flush=True)
reads("pipe")()
os.waitpid(one, 0)
"#;
    let site = Site::new();
    for launch in supervised(&site) {
        let (ended, printed, said) = site.run(&launch, &site.project, &python(script));
        let expected = "waits\nTrue True False\nread pipe\n";
        assert!(ended && printed == expected, "{printed}{said}");
    }
}
