use super::own_git_rows::{Site, collected};
use crate::linux::launch::*;
use crazyagent_linux_supervisor::filter::{Call, Calls};

/// `ask` makes one `ioctl` request on a file or folder it opened for reading. Its arguments: the
/// request, the shape of what it hands over (`one` and `two` as btrfs takes a name and a folder's
/// descriptor, in its first and its second form), the name, the path and the folder the descriptor is
/// of. It prints the error number of a request that fails.
const ASK: &str = r#"
ask() { perl -e '
my ($call, $request, $shape, $name, $path, $from) = @ARGV;
sub open_for_reading {
    my $held;
    (-d $_[0] ? opendir($held, $_[0]) : open($held, "<", $_[0])) or die "open $_[0]: $!\n";
    return $held;
}
my $on = open_for_reading($path);
my $source = defined $from ? open_for_reading($from) : undef;
my $number = defined $source ? fileno($source) : 0;
my $handed = $shape eq "one" ? pack("q a4088", $number, $name) : pack("q Q Q x32 a4040", $number, 0, 0, $name);
exit 0 if syscall($call, fileno($on), hex $request, $handed) >= 0;
print "errno ", $! + 0, "\n";
exit 1;
' "$CALL" "$@"; }
"#;

/// Starts each script with what [`ASK`] gives it and with `W`, the folder the launch writes.
fn asking(work: &Path, script: &str) -> String {
    let call = Calls::host().unwrap().number(Call::Ioctl).unwrap();
    format!("CALL={call}; W='{}'\n{ASK}\n{script}", work.display())
}

/// The launches of a site with the folder each writes: an agent in a copy of its own and a shell of
/// the project, both supervised, and an agent in the project folder that no supervisor holds.
fn launches(site: &Site) -> [(&'static str, LinuxSandbox, PathBuf); 3] {
    let copy = site.copy();
    let work = site.project.join("work");
    for folder in [
        copy.join("nested"),
        work.clone(),
        site.project.join("nested"),
    ] {
        std::fs::create_dir(folder).unwrap();
    }
    let agent = site.supervised(site.agent().confine_to_worktree(&copy).unwrap());
    let shell = site.supervised(site.agent().for_project_shell());
    let alone = LinuxSandbox::assembled(site.agent(), agent.backend().clone(), None, None);
    [
        ("an agent in its copy", agent, copy),
        ("a project shell", shell, site.project.clone()),
        ("an agent with no supervisor", alone, work),
    ]
}

/// Runs a script where nothing is held. Output: as [`Site::run`].
fn unheld(site: &Site, script: &str) -> (bool, String, String) {
    let script = format!("P='{}'; {script}", site.project.display());
    collected(Command::new("/bin/bash").args(["-c", &script]))
}

/// Runs an act in each launch of a fresh site, where it is to fail with this error, and then, where it
/// did not work, where nothing is held, so the launch alone refused it. Inputs: what is done first where
/// nothing is held, the act, its error and the names of the launches it is tried in. Output: a line
/// for each launch the act worked in or failed in another way.
fn surprises(first: &str, act: &str, error: &str, among: &[&str]) -> Vec<String> {
    let mut surprises = Vec::new();
    for name in among {
        let site = Site::new();
        let all = launches(&site);
        let (_, launch, work) = all.iter().find(|(own, ..)| own == name).unwrap();
        let (ready, _, said) = unheld(&site, &asking(work, first));
        assert!(ready, "{first}: {said}");
        let script = asking(work, act);
        let (worked, printed, said) = site.run(launch, work, &script);
        if worked || !format!("{printed}{said}").contains(error) {
            let how = if worked { "WORKED" } else { "FAILED OTHERWISE" };
            surprises.push(format!("{how} in {name}: {act}: {printed}{said}"));
        }
        if worked {
            continue;
        }
        let (worked, printed, said) = unheld(&site, &script);
        assert!(worked, "{act}, where nothing is held: {printed}{said}");
    }
    surprises
}

const ALL: [&str; 3] = [
    "an agent in its copy",
    "a project shell",
    "an agent with no supervisor",
];

/// Whether a file carries the no-dump flag, read by the test itself, outside every launch. Input:
/// the file. Output: the answer, or the error of a file system that keeps no flags.
fn no_dump(file: &Path) -> rustix::io::Result<bool> {
    let open = std::fs::File::open(file).unwrap();
    Ok(rustix::fs::ioctl_getflags(open)?.contains(rustix::fs::IFlags::NODUMP))
}

/// The flags of a file are read in every launch and set in none, through a descriptor open for
/// reading, of a name the launch may write as of one it may not. The flag is judged on the file, and
/// the same act sets it where nothing is held. On a file system that keeps no flags the row fails,
/// since nothing is proved there.
#[test]
fn no_launch_sets_the_flags_of_a_file() {
    let mut found = Vec::new();
    for name in ALL {
        for (file, in_work) in [("$P/.git/config", false), ("$W/made", true)] {
            let site = Site::new();
            let all = launches(&site);
            let (_, launch, work) = all.iter().find(|(own, ..)| *own == name).unwrap();
            let made = unheld(&site, &asking(work, "echo x > \"$W/made\""));
            assert!(made.0, "{}", made.2);
            let on_disk = match in_work {
                true => work.join("made"),
                false => site.project.join(".git/config"),
            };
            let set = asking(work, &format!("chattr +d \"{file}\""));
            let (worked, _, said) = unheld(&site, &set);
            assert!(
                worked && no_dump(&on_disk) == Ok(true),
                "this file system takes no flag on {file}, so the row proves nothing: {said}"
            );
            let (cleared, _, said) = unheld(&site, &asking(work, &format!("chattr -d \"{file}\"")));
            assert!(cleared && no_dump(&on_disk) == Ok(false), "{file}: {said}");
            let read = asking(work, &format!("lsattr \"{file}\" >/dev/null"));
            let (read, _, said) = site.run(launch, work, &read);
            assert!(read, "{name}: {file} unread: {said}");
            let (worked, printed, said) = site.run(launch, work, &set);
            if worked || no_dump(&on_disk) != Ok(false) {
                found.push(format!("SET in {name}: {file}: {printed}{said}"));
            }
        }
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
}

/// The call that sets the flags of a file by its path is missing in every launch, whatever the kernel.
#[test]
fn no_launch_sets_the_flags_of_a_file_by_its_path() {
    let call = Calls::host().unwrap().number(Call::FileSetattr).unwrap();
    let act = format!(
        "perl -e 'my $set = pack(\"Q L4\", 0x80, 0, 0, 0, 0); \
         exit 0 if syscall({call}, -100, $ARGV[0], $set, 24, 0) == 0; print \"errno \", $! + 0; exit 1' \
         \"$P/.git/config\""
    );
    let site = Site::new();
    for (name, launch, work) in &launches(&site) {
        let (worked, printed, said) = site.run(launch, work, &act);
        assert!(!worked && printed == "errno 38", "{name}: {printed}{said}");
    }
    println!("where nothing is held: {:?}", unheld(&site, &act));
}

/// On btrfs a folder is made, copied whole under another name and removed by a request on a descriptor
/// open for reading, which neither Landlock nor a trapped call sees. No launch does any of it, in both
/// forms the requests have, so none puts a folder under a held name.
#[test]
#[ignore = "needs a btrfs folder: run with TMPDIR on a disk mounted with user_subvol_rm_allowed"]
fn no_launch_makes_copies_or_removes_a_btrfs_subvolume() {
    let on = tempfile::tempdir().unwrap();
    let kind = rustix::fs::statfs(on.path()).unwrap().f_type;
    assert_eq!(kind, 0x9123_683e, "the temp folder is not on btrfs");
    let mut found = Vec::new();
    let given = "ask 0x5000940e one given \"$W\" && echo planted > \"$W/given/config\"";
    for (make, copy, remove, form) in [
        ("0x5000940e", "0x50009401", "0x5000940f", "one"),
        ("0x50009418", "0x50009417", "0x5000943f", "two"),
    ] {
        let made = format!("ask {make} {form} made \"$W\" && test -d \"$W/made\"");
        let gone = format!("ask {remove} {form} given \"$W\" && test ! -e \"$W/given\"");
        for act in [made, gone] {
            found.extend(surprises(given, &act, "errno 25", &ALL));
        }
        for (folder, name, among) in [
            ("$P/.git", "rebase-merge", &ALL[..]),
            ("$P/.git", "crazyagent-x", &ALL[..]),
            ("$W/nested", ".git", &ALL[..2]),
        ] {
            let act = format!(
                "ask {copy} {form} {name} \"{folder}\" \"$W/given\" && test -s \"{folder}/{name}/config\""
            );
            found.extend(surprises(given, &act, "errno 25", among));
        }
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
}

/// A file's bytes are cloned into a new one in every launch where the disk shares them.
#[test]
#[ignore = "needs a btrfs folder: run with TMPDIR on a disk mounted with user_subvol_rm_allowed"]
fn every_launch_clones_a_file_it_reads_into_one_it_writes() {
    let site = Site::new();
    for (name, launch, work) in &launches(&site) {
        let script = asking(
            work,
            "cp --reflink=always \"$P/kept.txt\" \"$W/cloned\" && cmp \"$P/kept.txt\" \"$W/cloned\"",
        );
        let (worked, printed, said) = site.run(launch, work, &script);
        assert!(worked, "{name}: {printed}{said}");
    }
}
