use super::super::guard_rows::both;
use super::super::own_git_rows::Site;
use crate::linux::launch::*;

/// Makes a file, a folder, a pipe, a program and a file by a name in `/proc` under three file mode
/// masks, a file with no name too, and opens the first again. It prints the mode of each.
const MASKS: &str = r#"
set -e
for mask in 077 027 000; do
    d="$HOME/$mask"; umask 022; mkdir "$d"; umask $mask
    echo x > "$d/file"; mkdir "$d/folder"; mkfifo "$d/pipe"
    perl -MFcntl -e 'sysopen(my $f, $ARGV[0], O_WRONLY | O_CREAT | O_EXCL, 0777) or die "$!"' "$d/program"
    echo x > "/proc/self/root$d/rooted"
    nameless=$(python3 -c '
import os, sys
os.chdir(sys.argv[1])
for path in (sys.argv[1], ".", "/proc/self/cwd", "/proc/self/cwd/"):
    file = os.open(path, os.O_TMPFILE | os.O_RDWR, 0o777)
    print("%o" % (os.fstat(file).st_mode & 0o777), end=" ")' "$d")
    umask 000; echo y >> "$d/file"
    echo "$mask $(cd "$d" && stat -c %a file folder pipe program rooted | tr '\n' ' ')${nameless% }"
done
"#;

#[test]
fn what_an_agent_makes_has_the_mode_its_own_mask_leaves() {
    let site = Site::new();
    for launch in both(&site) {
        let (ended, printed, said) = site.run(&launch, &site.project, MASKS);
        let expected = "077 600 700 600 700 600 700 700 700 700\n\
                        027 640 750 640 750 640 750 750 750 750\n\
                        000 666 777 666 777 666 777 777 777 777\n";
        assert!(ended && printed == expected, "{printed}{said}");
        for mask in ["077", "027", "000"] {
            fs::remove_dir_all(site.root.join("home").join(mask)).unwrap();
        }
    }
}

/// A thread that left the working folder and the descriptors of its process makes, opens, changes,
/// moves and removes what its own ones name, also once the first thread of the process has ended.
#[test]
fn a_thread_with_a_folder_and_descriptors_of_its_own_acts_by_them() {
    let site = Site::new();
    let launch = site.supervised(site.agent());
    let script = format!(
        r#"cd "$HOME" && python3 -c '
import ctypes, os, sys, threading, time
libc = ctypes.CDLL(None, use_errno=True)
for folder in ("first", "own"):
    os.mkdir(folder)
    for name in "abcde":
        with open(folder + "/" + name, "w") as file:
            file.write("x")
        os.chmod(folder + "/" + name, 0o644)
os.chdir("first")
number = os.open(".", os.O_RDONLY)
first = threading.get_native_id()
def told(folder):
    names = sorted(os.listdir(folder))
    return [name + ":%o:%d" % (stat.st_mode & 0o777, stat.st_size) for name in names for stat in [os.lstat(folder + "/" + name)]]
def acts():
    try:
        if libc.unshare(0x600) != 0:
            raise OSError(ctypes.get_errno(), "unshare")
        os.chdir("../own")
        own = os.open(".", os.O_RDONLY)
        os.dup2(own, number)
        until = time.monotonic() + 20
        while open("/proc/self/task/%d/stat" % first).read().rpartition(")")[2].split()[0] != "Z":
            if time.monotonic() > until:
                raise TimeoutError("the first thread goes on")
        os.unlink("a")
        os.chmod("b", 0o600)
        os.close(os.open("c", os.O_WRONLY | os.O_TRUNC))
        os.rename("d", "f", src_dir_fd=number, dst_dir_fd=number)
        os.truncate("e", 0)
        os.mkdir("g", 0o700, dir_fd=number)
        print("first", *told("../first"))
        print("own", *told("."), flush=True)
    except BaseException as error:
        print(repr(error), flush=True)
    os._exit(0)
threading.Thread(target=acts).start()
libc.syscall({exit}, 0)
'"#,
        exit = libc::SYS_exit,
    );
    let (ended, printed, said) = site.run(&launch, &site.project, &script);
    let lines: Vec<&str> = printed.lines().collect();
    assert!(ended && lines.len() == 2, "{printed}{said}");
    assert_eq!(lines[0], "first a:644:1 b:644:1 c:644:1 d:644:1 e:644:1");
    let (own, folder) = lines[1].rsplit_once(" g:700:").unwrap();
    assert_eq!(own, "own b:600:1 c:644:0 e:644:0 f:644:1");
    assert!(!folder.is_empty());
}

/// A path that another thread of the program goes on changing while it is read is judged as it is
/// acted on: some calls make a folder, some are refused, and none makes a `.git`.
#[test]
fn a_path_changed_while_it_is_read_makes_no_refused_name() {
    let site = Site::new();
    let launch = site.supervised(site.agent());
    let script = r#"cd "$HOME" && mkdir turn && python3 -c '
import ctypes, os, sys, threading, time
sys.setswitchinterval(1e-6)
libc = ctypes.CDLL(None, use_errno=True)
names = [b"turn/.git", b"turn/free"]
path = ctypes.create_string_buffer(names[0])
going = True
def turns():
    while going:
        for name in names:
            ctypes.memmove(path, name, len(name))
other = threading.Thread(target=turns)
other.start()
made = refused = tried = 0
until = time.monotonic() + 30
while time.monotonic() < until and (tried < 4000 or made < 20 or refused < 20):
    tried += 1
    if libc.mkdir(path, 0o755) == 0:
        made += 1
        for name in os.listdir("turn"):
            if name != ".git":
                os.rmdir("turn/" + name)
    elif ctypes.get_errno() == 13:
        refused += 1
going = False
other.join()
print("both" if made >= 20 and refused >= 20 else (made, refused, tried))
print("left", *os.listdir("turn"))
'"#;
    let (_, printed, said) = site.run(&launch, &site.project, script);
    assert_eq!(printed, "both\nleft\n", "{said}");
}

/// A program that let nothing read its memory is refused every call the supervisor answers, also one
/// its registers alone would decide, and changes nothing.
#[test]
fn a_program_whose_memory_may_not_be_read_is_refused_every_judged_call() {
    let site = Site::new();
    let [whole, _] = both(&site);
    let guarded = Some(Supervision { signals: true });
    let launch = LinuxSandbox::assembled(site.agent(), whole.backend().clone(), guarded, None);
    let script = format!(
        r#"cd "$HOME" && mkdir "$HOME/there" && perl -e '
        my $path = "there/file"; my $new = "there/new";
        open(my $file, ">", $path) or die "$!";
        my ($own, $fd) = ($$ + 0, fileno($file));
        my @calls = (["kill", {kill}, $own, 0], ["priority", {priority}, 0, $own, 0],
            ["folder", {mkdirat}, -100, $new, 0755], ["write", {openat}, -100, $path, 1, 0],
            ["mode", {fchmodat}, -100, $path, 0700], ["remove", {unlinkat}, -100, $path, 0],
            ["open file", {fchmod}, $fd, 0700]);
        for my $may (1, 0) {{
            if (!$may) {{ syscall({prctl}, 4, 0, 0, 0, 0) == 0 or die "$!"; }}
            for my $call (@calls) {{
                my ($what, $number, @args) = @$call;
                my $done = syscall($number, @args);
                print "$what ", $done != -1 ? "done" : $!{{ESRCH}} || $!{{EPERM}} ? "refused" : "$!", "\n";
            }}
            if ($may) {{ rmdir $new or die "$!"; open($file, ">", $path) or die "$!"; $calls[6][2] = fileno($file); chmod(0600, $path) or die "$!"; }}
        }}'
        stat -c '%n %a' there/*"#,
        kill = libc::SYS_kill,
        priority = libc::SYS_setpriority,
        mkdirat = libc::SYS_mkdirat,
        openat = libc::SYS_openat,
        fchmodat = libc::SYS_fchmodat,
        unlinkat = libc::SYS_unlinkat,
        fchmod = libc::SYS_fchmod,
        prctl = libc::SYS_prctl,
    );
    let (_, printed, said) = site.run(&launch, &site.project, &script);
    let all = |how: &str| {
        [
            "kill",
            "priority",
            "folder",
            "write",
            "mode",
            "remove",
            "open file",
        ]
        .map(|what| format!("{what} {how}\n"))
        .concat()
    };
    let expected = all("done") + &all("refused") + "there/file 600\n";
    assert_eq!(printed, expected, "{said}");
}
