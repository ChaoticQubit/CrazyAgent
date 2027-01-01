use crate::linux::launch::home_rows::furnished;
use crate::linux::launch::many_rows::Over;
use crate::linux::launch::own_git_rows::{Site, git};
use crate::linux::launch::*;
use crate::poll_support::poll_until;
use std::fs;
use std::sync::atomic::{AtomicBool, Ordering};

/// More folders one in the other than a host may hold files open.
const LEVELS: usize = 600;

/// The app's own git puts a file far down back in a copy, and from there no held name of the
/// project's git folder can be changed.
#[test]
fn the_apps_git_checks_out_a_file_far_down_and_holds_every_name_from_there() {
    let site = Site::new();
    let below = vec!["d"; LEVELS].join("/");
    fs::create_dir_all(site.project.join(&below)).unwrap();
    fs::write(site.project.join(&below).join("file.txt"), "deep\n").unwrap();
    git(&site.project, &["add", "d"]);
    git(&site.project, &["commit", "-q", "-m", "deep"]);
    let launch = site.supervised(site.agent().adding_worktrees());
    let script = format!(
        r#"
copy="$P/.crazyagent/worktrees/two"
git -c core.hooksPath=/dev/null --git-dir "$P/.git" --work-tree "$P" \
    worktree add -q -b two -- "$copy" main || exit 1
cd "$copy/{below}" || exit 1
cat file.txt
up="{up}.git"
ls "$up" >/dev/null && echo there
for try in "echo x > $up/config" "echo x > $up/hooks/post-commit" "mv $up/hooks ." "mkdir .git"; do
    if (eval "$try") 2>/dev/null; then echo "$try"; fi
done
echo x > made && cat made
"#,
        up = "../".repeat(LEVELS + 3),
    );
    let asked = Instant::now();
    let (ended, printed, said) = site.run(&launch, &site.project, &script);
    println!(
        "the checkout of {LEVELS} folders took {:?}",
        asked.elapsed()
    );
    assert!(ended, "{printed}{said}");
    assert_eq!(printed, "deep\nthere\nx\n", "{said}");
    assert!(!site.project.join(".git/hooks/post-commit").exists());
}

/// How many bytes the longest path Linux takes has with its end, less room for a name in the folder.
const FAR_BYTES: usize = 4_096 - 32;

/// How many processes of one agent rename at once, two for each worker of its supervisor.
const FLOODING: usize = 16;

/// How long the calls of an agent beside a flood may take, and how long a flood is given to start.
const BESIDE_TIME: Duration = Duration::from_secs(60);

/// Three hundred files made, renamed and removed one after the other.
const CALLS: &str = r#"perl -e '
    alarm 150;
    chdir $ENV{TMPDIR} or die "$!";
    for (1 .. 300) {
        open(my $file, ">", "one") or die "$!"; close $file;
        rename("one", "two") or die "$!";
        unlink("two") or die "$!";
    }
    print "done\n"'"#;

/// An agent that renames as fast as it can in a folder as deep as a path may name does not keep the file
/// calls of a second agent waiting; both times are printed.
#[test]
fn a_flood_of_deep_renames_by_one_agent_does_not_starve_another() {
    let [site, beside] = [Site::new(), Site::new()];
    let [flooding, calling] = [&site, &beside].map(|site| site.supervised(site.agent()));
    let timed = || {
        let asked = Instant::now();
        let (ended, printed, said) = beside.run(&calling, &beside.project, CALLS);
        assert!(ended && printed == "done\n", "{printed}{said}");
        asked.elapsed()
    };
    let quiet = timed();
    let tmp = site.root.join("tmp");
    let levels = (FAR_BYTES - tmp.as_os_str().len()) / 2;
    let depth = tmp.components().count() - 1 + levels;
    assert!(depth > 1_900, "{}", tmp.display());
    let script = format!(
        r#"perl -e '
    alarm 300;
    my $top = $ENV{{TMPDIR}};
    chdir $top or die "$!";
    for (1 .. {levels}) {{ mkdir "d" or die "folder $_: $!"; chdir "d" or die "folder $_: $!" }}
    for my $name (1 .. {FLOODING}) {{
        next if fork() // die "$!";
        alarm 300;
        open(my $file, ">", "a$name") or die "$!"; close $file;
        my $renames = 0;
        until (-e "$top/stop") {{
            rename("a$name", "b$name") or die "$!";
            rename("b$name", "a$name") or die "$!";
            $renames += 2;
            if ($renames == 2) {{ mkdir "$top/going.$name" or die "$!" }}
        }}
        unlink "a$name" or die "$!";
        print "$renames\n";
        exit 0;
    }}
    my $failed = 0;
    while (wait() != -1) {{ $failed++ if $? }}
    for (1 .. {levels}) {{ chdir ".." or die "$!"; rmdir "d" or die "$!" }}
    exit $failed;'"#
    );
    let (flooded, (ended, printed, said)) = std::thread::scope(|scope| {
        let flood = scope.spawn(|| site.run(&flooding, &site.project, &script));
        let going = (1..=FLOODING).map(|name| tmp.join(format!("going.{name}")));
        let going: Vec<_> = going.collect();
        let started = poll_until(Instant::now() + BESIDE_TIME, || {
            flood.is_finished() || going.iter().all(|path| path.exists())
        });
        let flooded = (started && !flood.is_finished()).then(timed);
        fs::write(tmp.join("stop"), "").unwrap();
        (flooded, flood.join().unwrap())
    });
    assert!(ended, "{printed}{said}");
    let flooded = flooded.unwrap_or_else(|| panic!("no flood: {printed}{said}"));
    let renames: Vec<u64> = printed.lines().map(|line| line.parse().unwrap()).collect();
    println!(
        "900 calls took {quiet:?} alone and {flooded:?} beside {} renames {depth} folders down",
        renames.iter().sum::<u64>()
    );
    assert_eq!(renames.len(), FLOODING);
    assert!(flooded < BESIDE_TIME, "the second agent waited {flooded:?}");
}

/// Moves a file up out of a far folder by names that lead to a free folder from where the folder
/// lies at one time, and to a held name of the home and to a folder outside from where it lies at
/// another: first from each place while nothing moves, then while it goes to and fro between both.
const ESCAPES: &str = r#"perl -e '
    my ($levels, $rounds, $inside) = @ARGV;
    my $free = "$ENV{HOME}/free";
    my ($near, $far) = ("$free/from", "$free/more/from");
    chdir $near or die "$!";
    for (1 .. $levels) { mkdir "d" or die "folder $_: $!"; chdir "d" or die "folder $_: $!" }
    my $up = "../" x ($levels + 2);
    my @wanted = ("${up}AGENTS.override.md", "${up}../outside/made");
    my %count;
    my $try = sub {
        my @done;
        for my $to (@wanted) {
            open(my $file, ">", "file") or die "$!"; close $file;
            my $done = rename("file", $to);
            $count{$done ? "moved" : "$!"}++;
            push @done, $done ? "moved" : "refused";
        }
        return "@done";
    };
    print "near: ", $try->(), "\n";
    rename($near, $far) or die "$!";
    print "far: ", $try->(), "\n";
    rename($far, $near) or die "$!";
    my $mover = 0;
    if ($inside) {
        $mover = fork() // die "$!";
        if (!$mover) {
            alarm 200;
            while (1) { rename($near, $far) or die "$!"; rename($far, $near) or die "$!" }
        }
    } else {
        mkdir "$free/go" or die "$!";
    }
    %count = ();
    alarm 200;
    $try->() for 1 .. $rounds;
    if ($mover) { kill 9, $mover; waitpid($mover, 0) }
    unlink "file";
    for (1 .. $levels) { chdir ".." or die "$!"; rmdir "d" or die "$!" }
    print STDERR join(", ", map { "$count{$_} $_" } sort keys %count), "\n"'"#;

/// A folder that is moved while the supervisor goes up from it, by the agent itself or by a process
/// outside its sandbox, leads no rename to a held name or outside the places the agent may write.
#[test]
fn a_folder_moved_while_its_place_is_looked_up_gives_no_access_outside() {
    const LEVELS: usize = 1_200;
    const ROUNDS: usize = 200;
    for inside in [true, false] {
        let site = Site::new();
        let home = furnished(&site);
        for folder in ["free/from", "free/more", "outside"] {
            fs::create_dir_all(home.join(folder)).unwrap();
        }
        let launch = site.supervised(site.agent());
        let script = format!("{ESCAPES} {LEVELS} {ROUNDS} {}", u8::from(inside));
        let [near, far] = ["free/from", "free/more/from"].map(|name| home.join(name));
        let over = AtomicBool::new(false);
        let (ended, printed, said) = std::thread::scope(|scope| {
            let _ends = Over(&over);
            if !inside {
                scope.spawn(|| {
                    while !over.load(Ordering::Relaxed) {
                        if home.join("free/go").exists() {
                            fs::rename(&near, &far).unwrap();
                            fs::rename(&far, &near).unwrap();
                        }
                    }
                });
            }
            site.run(&launch, &site.project, &script)
        });
        println!("moved by the agent: {inside}: {said}");
        assert!(ended, "{printed}{said}");
        assert_eq!(
            printed, "near: refused refused\nfar: moved moved\n",
            "{said}"
        );
        assert!(!home.join("AGENTS.override.md").exists(), "{said}");
        let outside = fs::read_dir(site.root.join("outside")).unwrap();
        assert_eq!(outside.count(), 0, "{said}");
    }
}
