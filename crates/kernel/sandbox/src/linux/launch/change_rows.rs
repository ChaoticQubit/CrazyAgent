use super::guard_rows::{both, mounted};
use super::own_git_rows::{Site, collected};
use crate::linux::launch::*;
use std::collections::BTreeMap;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt, symlink};

mod caller_rows;
mod wait_rows;

/// What a file is but for its bytes: its mode, owner, group, and last change of the file and of any
/// of these, to the nanosecond.
type Marks = (u32, u32, u32, [i64; 4]);

fn marks(path: &Path) -> Marks {
    let stat = fs::symlink_metadata(path).unwrap();
    let times = [
        stat.mtime(),
        stat.mtime_nsec(),
        stat.ctime(),
        stat.ctime_nsec(),
    ];
    (stat.mode(), stat.uid(), stat.gid(), times)
}

/// The marks of a folder and of every name in it.
fn marked(folder: &Path) -> BTreeMap<PathBuf, Marks> {
    let names = fs::read_dir(folder).unwrap();
    let paths = names.map(|entry| entry.unwrap().path());
    paths
        .chain([folder.to_path_buf()])
        .map(|path| (path.clone(), marks(&path)))
        .collect()
}

/// A site whose agent reads the folder beside its project, which holds a file, a folder, a link to
/// the file and a pipe, all the owner's. Output: the site and that folder.
fn site() -> (Site, PathBuf) {
    let site = Site::new();
    let outside = site.root.join("outside");
    fs::write(outside.join("file"), "the owner's\n").unwrap();
    fs::set_permissions(outside.join("file"), fs::Permissions::from_mode(0o644)).unwrap();
    fs::create_dir(outside.join("folder")).unwrap();
    symlink(outside.join("file"), outside.join("link")).unwrap();
    let (made, _, said) = collected(Command::new("mkfifo").arg(outside.join("pipe")));
    assert!(made, "{said}");
    (site, outside)
}

/// The launch of an agent of a site that reads the folder beside its project.
fn reading(site: &Site, outside: &Path) -> LinuxSandbox {
    site.supervised(site.agent().allow_read(outside).unwrap())
}

/// Changes of a mode, an owner or times outside the writable places, by path, through a link, by a
/// descriptor open for reading and by its name in `/proc`; a try that works prints its own words.
const TRIES: &str = r#"
f="$HOME/free"
mkdir "$f" && ln -s "$O/file" "$f/link" && ln -s "$O" "$f/folder" || exit 9
cat "$O/file" && exec 3<"$O/file" 4<"$O" || exit 8
while IFS= read -r try; do
    if (eval "$try") >/dev/null 2>&1; then echo "$try"; fi
done <<'END'
chmod 777 "$O/file"
chmod 644 "$O/file"
chmod 777 "$O/folder"
chmod 777 "$O/pipe"
chmod 777 "$O/link"
chmod 777 "$O"
chmod 777 "$O/."
chmod 777 "$O/folder/.."
chmod 777 "$f/link"
chmod 777 "$f/folder/file"
chmod 777 "$f/../../outside/file"
chmod 777 "/proc/self/root$O/file"
cd "$O" && chmod 777 file
cd "$O" && chmod 777 .
chown "$(id -u)" "$O/file"
chgrp "$(id -g)" "$O/file"
chown -h "$(id -u)" "$O/link"
touch "$O/file"
touch -d @1 "$O/file"
touch -a -d @1 "$O/file"
touch -h -d @1 "$O/link"
touch -d @1 "$O"
touch -r "$P/kept.txt" "$f/link"
cp -p "$P/kept.txt" "$O/file"
chmod 777 /proc/self/fd/3
chmod 777 /dev/fd/3
chmod 777 /proc/self/fd/4/file
touch -d @1 /proc/self/fd/3
perl -e 'open(my $file, "<&=", 3) or die; chmod(0777, $file) or exit 1'
perl -e 'open(my $file, "<&=", 3) or die; chown($<, -1, $file) or exit 1'
perl -e 'open(my $file, "<&=", 3) or die; utime(1, 1, $file) or exit 1'
perl -e 'open(my $file, "<&=", 4) or die; chmod(0777, $file) or exit 1'
ln "$O/file" "$f/hard" && chmod 777 "$f/hard"
chmod 777 "$P"
touch -d @1 "$P"
END
echo done
"#;

#[test]
fn an_agent_changes_no_mode_owner_or_time_where_it_may_not_write() {
    let (site, outside) = site();
    let whole = reading(&site, &outside);
    let copy = site.copy();
    let confined = LinuxSandbox::assembled(
        site.agent()
            .confine_to_worktree(&copy)
            .unwrap()
            .allow_read(&outside)
            .unwrap(),
        whole.backend().clone(),
        whole.supervision(),
        None,
    );
    let before = (marked(&outside), marks(&site.project));
    for (launch, folder) in [(&whole, &site.project), (&confined, &copy)] {
        let (_, worked, said) = site.run(launch, folder, TRIES);
        assert_eq!(
            worked,
            "the owner's\ndone\n",
            "{}: {said}",
            folder.display()
        );
        let after = (marked(&outside), marks(&site.project));
        assert_eq!(after, before, "{}", folder.display());
        fs::remove_dir_all(site.root.join("home/free")).unwrap();
    }
}

/// What an agent goes on doing in its home, its temporary folder, a folder of its project that was
/// there and one made during the run, and with what no other program reaches.
const OWN: &str = r#"
set -e
for top in "$HOME" "$TMPDIR" "$P/own"; do
    d="$top/made/later"; mkdir -p "$d/sub"
    echo x > "$d/file"
    chmod 600 "$d/file"; chmod 600 "$d/file"; touch -d @1 "$d/file"
    chown "$(id -u):$(id -g)" "$d/file"
    [ "$(stat -c '%a %Y' "$d/file")" = "600 1" ]
    chmod 400 "$d/file"; chmod u+w "$d/file"
    chmod 000 "$d/sub"; chmod 755 "$d/sub"; chmod 700 "$d"
    cp -p "$d/file" "$d/copy"; [ "$(stat -c '%a %Y' "$d/copy")" = "600 1" ]
    cp -a "$d/sub" "$d/twin"
    tar -C "$d" -cf "$d/all.tar" file sub; mkdir "$d/out"; tar -C "$d/out" -xpf "$d/all.tar"
    [ "$(stat -c '%a %Y' "$d/out/file")" = "600 1" ]
    ln "$d/file" "$d/hard"; chmod 640 "$d/hard"; [ "$(stat -c %a "$d/file")" = 640 ]
    ln -s file "$d/link"; touch -h -d @2 "$d/link"; chmod 644 "$d/link"
    [ "$(stat -c '%a %Y' "$d/file")" = "644 1" ]
    exec 3<"$d/file"; chmod 700 /proc/self/fd/3; chmod 711 /dev/fd/3; exec 3<&-
    [ "$(stat -c %a "$d/file")" = 711 ]
    perl -e 'open(my $f, "+>", $ARGV[0]) or die; unlink $ARGV[0] or die;
        chmod(0600, $f) or die "nameless: $!"; utime(1, 1, $f) or die "nameless: $!"' "$d/gone"
    echo "${top##*/}"
done
chmod 755 "$P/kept.txt"; touch -d @1 "$P/kept.txt"
touch /dev/null
perl -e 'pipe(my $r, my $w) or die; chmod(0600, $r) or die "pipe: $!"'
echo free
"#;

#[test]
fn an_agent_changes_modes_owners_and_times_where_it_may_write() {
    let site = Site::new();
    fs::create_dir(site.project.join("own")).unwrap();
    let launch = site.supervised(site.agent());
    let (ended, printed, said) = site.run(&launch, &site.project, OWN);
    assert!(ended, "{printed}{said}");
    assert_eq!(printed, "home\ntmp\nown\nfree\n", "{said}");
    let kept = fs::metadata(site.project.join("kept.txt")).unwrap();
    assert_eq!((kept.mode() & 0o777, kept.mtime()), (0o755, 1));
}

/// A memory file, which has no folder, changes as before, and no call sets an extended attribute.
#[test]
fn an_agent_changes_a_memory_file_and_marks_no_file() {
    let (site, outside) = site();
    let before = marked(&outside);
    let launch = reading(&site, &outside);
    let script = format!(
        r#"echo x > "$HOME/notes"; perl -e '
        my $name = "work";
        my $memory = syscall({memfd}, $name, 0);
        die "$!" if $memory < 0;
        print "memory ", syscall({fchmod}, $memory, 0600) == 0 ? "set" : "$!", "\n";
        my ($mark, $value) = ("user.mark", "x");
        for my $path ("$ENV{{HOME}}/notes", "$ARGV[0]/file") {{
            my $done = syscall({setxattr}, $path, $mark, $value, 1, 0);
            print "mark ", $done == 0 ? "set" : $!{{EOPNOTSUPP}} ? "refused" : "$!", "\n";
        }}' "$O""#,
        memfd = libc::SYS_memfd_create,
        fchmod = libc::SYS_fchmod,
        setxattr = libc::SYS_setxattr,
    );
    let (_, printed, said) = site.run(&launch, &site.project, &script);
    assert_eq!(
        printed, "memory set\nmark refused\nmark refused\n",
        "{said}"
    );
    assert_eq!(marked(&outside), before);
}

/// Every call that changes a mode, an owner or times, by path and by a descriptor open for reading,
/// answers a file outside as a refused write and sets an own one. Most of them only x86-64 has.
#[cfg(target_arch = "x86_64")]
#[test]
fn every_call_that_changes_a_file_is_refused_outside_and_runs_inside() {
    let (site, outside) = site();
    let before = marked(&outside);
    let launch = reading(&site, &outside);
    let script = r#"echo x > "$HOME/notes"; perl -e '
        my $two = pack("q2", 1, 1); my $four = pack("q4", 1, 0, 1, 0);
        my ($user, $group) = ($< + 0, $( + 0);
        for my $path ("$ARGV[0]/file", "$ENV{HOME}/notes") {
            open(my $file, "<", $path) or die "$!";
            my $fd = fileno($file);
            my $empty = "";
            my @calls = ([90, $path, 0600], [91, $fd, 0600], [268, -100, $path, 0600],
                [92, $path, $user, $group], [93, $fd, $user, $group], [94, $path, $user, $group],
                [260, -100, $path, $user, $group, 0], [260, $fd, $empty, $user, $group, 0x1000],
                [132, $path, $two], [235, $path, $four], [261, -100, $path, $four],
                [280, -100, $path, $four, 0], [280, $fd, 0, $four, 0]);
            for my $call (@calls) {
                my ($number, @args) = @$call;
                my $done = syscall($number, @args);
                print "$number ", ($done == 0 ? "set" : $!{EACCES} ? "refused" : "$!"), "\n";
            }
        }' "$O""#;
    let (_, printed, said) = site.run(&launch, &site.project, script);
    let all = |how: &str| {
        [90, 91, 268, 92, 93, 94, 260, 260, 132, 235, 261, 280, 280]
            .map(|number| format!("{number} {how}\n"))
            .concat()
    };
    assert_eq!(printed, all("refused") + &all("set"), "{said}");
    assert_eq!(marked(&outside), before);
}

/// A file with one name outside and one in a writable folder changes by the name inside, as it is
/// written there, and neither by the name outside nor by a descriptor opened through it.
#[test]
fn a_file_with_a_name_inside_and_one_outside_changes_by_the_inside_name_alone() {
    let (site, outside) = site();
    fs::hard_link(outside.join("file"), site.root.join("home/twin")).unwrap();
    let launch = reading(&site, &outside);
    let script = r#"
        chmod 700 "$O/file" 2>/dev/null && echo path
        exec 3<"$O/file"; chmod 700 /proc/self/fd/3 2>/dev/null && echo descriptor
        (echo x >> "$O/file") 2>/dev/null && echo written
        stat -c %a "$O/file"
        echo x >> "$HOME/twin" && chmod 640 "$HOME/twin" && stat -c %a "$O/file"
        exec 4<"$HOME/twin"; chmod 604 /proc/self/fd/4 && stat -c %a "$O/file""#;
    let (_, printed, said) = site.run(&launch, &site.project, script);
    assert_eq!(printed, "644\n640\n604\n", "{said}");
}

/// A folder mounted below a writable one is written and changed there, and by its own path neither.
#[test]
fn a_mount_below_a_writable_folder_changes_where_it_is_written() {
    let (site, outside) = site();
    let disk = site.root.join("home/disk");
    fs::create_dir(&disk).unwrap();
    let [whole, _] = both(&site);
    let script = r#"
        for d in "$O" "$HOME/disk"; do
            (echo x >> "$d/file") 2>/dev/null && echo "written ${d##*/}"
            chmod 700 "$d/file" 2>/dev/null && echo "changed ${d##*/}"
            chmod 700 "$d/folder" 2>/dev/null && echo "folder ${d##*/}"
        done
        echo done"#;
    let (_, printed, said) = collected(&mut mounted(&site, &whole, script, [&outside, &disk]));
    let expected = "written disk\nchanged disk\nfolder disk\ndone\n";
    assert_eq!(printed, expected, "{said}");
}

/// A log and a terminal the agent is handed from outside are still written and keep their modes.
#[test]
fn a_file_and_a_terminal_handed_in_from_outside_are_written_and_not_changed() {
    use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};

    let (site, outside) = site();
    fs::write(outside.join("file"), "").unwrap();
    let launch = site.supervised(site.agent());
    let master = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).unwrap();
    grantpt(&master).unwrap();
    unlockpt(&master).unwrap();
    let name = ptsname(&master, Vec::new()).unwrap().into_string().unwrap();
    let open = |path: &Path| {
        let mut how = fs::OpenOptions::new();
        how.read(true).write(true);
        how.custom_flags(libc::O_NOCTTY).open(path).unwrap()
    };
    let (terminal, log) = (PathBuf::from(&name), outside.join("file"));
    let (handed, modes) = (open(&terminal), [&terminal, &log].map(|path| marks(path).0));
    let script = r#"
        [ -t 0 ] && echo terminal
        for fd in 0 1; do
            chmod 777 /proc/self/fd/$fd 2>/dev/null && echo "path $fd"
            perl -e 'open(my $f, "<&=", $ARGV[0]) or die; chmod(0777, $f) or exit 1' $fd &&
                echo "descriptor $fd"
        done
        echo hello >&0 && echo done"#;
    let mut command = site.wrapped(&launch, &site.project, script);
    command
        .stdin(handed)
        .stdout(open(&log))
        .stderr(Stdio::piped());
    let ran = kernel_processes::spawn_gate::spawn(&mut command).unwrap();
    let ran = ran.wait_with_output().unwrap();
    let said = String::from_utf8_lossy(&ran.stderr).into_owned();
    assert_eq!(
        fs::read_to_string(&log).unwrap(),
        "terminal\ndone\n",
        "{said}"
    );
    assert_eq!([&terminal, &log].map(|path| marks(path).0), modes);
}

/// A name that turns between an own file and a link to a file outside while its mode is changed, so
/// that some changes work, never leads one outside.
#[test]
fn a_link_swapped_in_while_a_mode_changes_leads_no_change_outside() {
    let (site, outside) = site();
    let before = marked(&outside);
    let launch = reading(&site, &outside);
    let script = r#"perl -e '
        my ($home, $out) = ($ENV{HOME}, $ARGV[0]);
        mkdir "$home/$_" or die "$!" for "a", "b";
        for my $at ("a/file", "b/file") { open(my $f, ">", "$home/$at") or die "$!" }
        symlink("a", "$home/turn") or die "$!";
        my $child = fork() // die "$!";
        if (!$child) {
            alarm 60;
            while (1) {
                for my $to ($out, "a") {
                    symlink($to, "$home/next") or die "$!";
                    rename("$home/next", "$home/turn") or die "$!";
                }
                symlink("$out/file", "$home/b/next") or die "$!";
                rename("$home/b/next", "$home/b/file") or die "$!";
                open(my $f, ">", "$home/b/next") or die "$!";
                rename("$home/b/next", "$home/b/file") or die "$!";
            }
        }
        my ($set, $refused, $until) = (0, 0, time + 50);
        for (my $n = 0; $n < 1500 || (!($set && $refused) && time < $until); $n++) {
            for my $at ("turn/file", "b/file") {
                if (chmod(0777, "$home/$at")) { $set++ } elsif ($!{EACCES}) { $refused++ }
            }
        }
        kill 9, $child; waitpid($child, 0);
        print $set > 0 && $refused > 0 ? "both" : "$set set, $refused refused", "\n"' "$O""#;
    let (_, printed, said) = site.run(&launch, &site.project, script);
    assert_eq!(printed, "both\n", "{said}");
    assert_eq!(marked(&outside), before);
}
