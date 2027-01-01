use crate::linux::launch::many_rows::Over;
use crate::linux::launch::own_git_rows::Site;
use crate::linux::launch::*;
use std::fs;
use std::sync::atomic::{AtomicBool, Ordering};

/// How often each piece of work is timed.
const TIMES: usize = 9;

/// How many small files one piece of work makes, as the install of a package does.
const FILES: usize = 5_000;

/// The median and the longest of the times a script takes in a launch. Inputs: the site, the launch
/// with the folder it starts in, how often and the script, which prints nothing.
fn timed(
    site: &Site,
    (launch, folder): (&LinuxSandbox, &Path),
    times: usize,
    script: &str,
) -> [Duration; 2] {
    let mut took: Vec<Duration> = (0..times)
        .map(|_| {
            let asked = Instant::now();
            let (ended, printed, said) = site.run(launch, folder, script);
            let took = asked.elapsed();
            assert!(ended && printed.is_empty(), "{script}: {printed}{said}");
            took
        })
        .collect();
    took.sort();
    [took[times / 2], took[times - 1]]
}

/// What a start, `git status` and the making of many small files cost in a project shell, beside an
/// agent's launch in the same project with the call supervisor and without and beside an agent's in a
/// copy of its own, each with the computer quiet and with every processor busy, printed.
#[test]
fn what_a_project_shell_costs_beside_an_agents_launch_is_printed() {
    let site = Site::new();
    let agent = site.supervised(site.agent());
    let (confined, copy) = site.confined(&agent);
    let project = site.project.as_path();
    for (top, number) in [project, &copy]
        .iter()
        .flat_map(|top| (0..2_000).map(move |n| (top, n)))
    {
        let folder = top.join(format!("src/{}", number % 40));
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join(format!("{number}.txt")), "x\n").unwrap();
    }
    let backend = agent.backend().clone();
    let unsupervised = LinuxSandbox::assembled(site.agent(), backend, None, None);
    let launches = [
        (
            "a project shell",
            site.supervised(site.agent().for_project_shell()),
            project,
        ),
        ("an agent", agent, project),
        ("an agent in its copy", confined, &copy),
        ("an agent with no supervisor", unsupervised, project),
    ];
    let files = format!(
        r#"perl -e 'mkdir "src/new" or die "$!";
            for my $n (1 .. {FILES}) {{
                mkdir "src/new/" . int($n / 50) if $n == 1 || $n % 50 == 0;
                open(my $f, ">", "src/new/" . int($n / 50) . "/$n.js") or die "$!"; print $f "x\n"; close $f;
            }}' && rm -r src/new"#
    );
    let over = AtomicBool::new(false);
    let processors = std::thread::available_parallelism().unwrap().get();
    let all = |how: &str| {
        for (who, launch, folder) in &launches {
            for (what, times, script) in [
                ("a start", TIMES, "true"),
                ("git status", TIMES, "git status --porcelain >/dev/null"),
                ("5,000 small files made and removed", 3, files.as_str()),
            ] {
                let [median, longest] = timed(&site, (launch, folder), times, script);
                println!("SPEED {how}: {what} in {who}: median {median:?}, longest {longest:?}");
            }
        }
    };
    all("quiet");
    std::thread::scope(|scope| {
        let _ends = Over(&over);
        for _ in 0..processors {
            scope.spawn(|| {
                while !over.load(Ordering::Relaxed) {
                    std::hint::spin_loop();
                }
            });
        }
        all(&format!("all {processors} processors busy"));
    });
}
