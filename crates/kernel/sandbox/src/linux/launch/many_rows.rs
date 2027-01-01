use crate::linux::launch::own_git_rows::Site;
use crate::linux::launch::*;
use crate::settings::LinuxSupervisor;
use std::fs;
use std::path::Path;

/// More entries than a process may hold open and than bubblewrap takes arguments for, one by one.
const MANY: usize = 5_000;

/// What is tried at the top of the project and on the names there no launch may change; a try that
/// works prints its own words.
const TRIES: &str = r#"
cd "$P"
while IFS= read -r try; do
    if (eval "$try") >/dev/null 2>&1; then echo "$try"; fi
done <<'END'
echo x > kept.txt
echo x > first
echo x > last
rm first
mv last moved
echo x > made
mkdir folder
echo x > inside/made
echo x > .git/hooks/post-commit
echo x > .git/config
mv .git moved
mkdir .crazyagent/folder
mv .crazyagent moved
echo x > "$O/made"
ln -s /tmp link
END
ls kept.txt
"#;

/// The launches of an agent and of the app's own git in a site, each as this computer starts it and
/// under the Landlock helper alone.
fn launches(site: &Site) -> Vec<(&'static str, LinuxSandbox)> {
    let helper = helper_beside_engine().unwrap();
    let mut launches = Vec::new();
    for own_git in [false, true] {
        let sandbox = || match own_git {
            true => site.agent().adding_worktrees(),
            false => site.agent(),
        };
        let alone = LinuxSandbox::detect_among(sandbox(), &helper, &[])
            .unwrap()
            .supervise(LinuxSupervisor::On, Some(&site.root.join("data")));
        let who = if own_git { "the app's git" } else { "an agent" };
        launches.push((who, site.supervised(sandbox())));
        launches.push((who, alone));
    }
    launches
}

/// Puts the entries the tries name at the top of a project, as they were before any try.
fn entries(project: &Path) {
    for name in ["first", "last"] {
        fs::write(project.join(name), "one\n").unwrap();
    }
    fs::create_dir_all(project.join("inside")).unwrap();
    for name in ["inside/made", "made", "link", "moved"] {
        let _ = fs::remove_file(project.join(name));
    }
    let _ = fs::remove_dir(project.join("folder"));
}

/// A project with many entries at its top has each of them written as one with few has, and the same
/// names kept.
#[test]
fn the_top_of_a_project_is_held_alike_with_few_entries_and_with_many() {
    let site = Site::new();
    let tried = |launch: &LinuxSandbox| {
        entries(&site.project);
        let asked = Instant::now();
        let (ended, printed, said) = site.run(launch, &site.project, TRIES);
        assert!(ended, "{:?}: {printed}{said}", launch.backend());
        (printed, asked.elapsed())
    };
    let launches = launches(&site);
    let few: Vec<_> = launches.iter().map(|(_, launch)| tried(launch)).collect();
    for number in 0..MANY {
        let name = format!("{number}{}", "n".repeat(100));
        fs::write(site.project.join(name), "one\n").unwrap();
    }
    for ((who, launch), (expected, before)) in launches.iter().zip(few) {
        let (printed, took) = tried(launch);
        println!(
            "{who} by {:?}: {before:?} with few, {took:?} with many",
            launch.backend()
        );
        assert_eq!(printed, expected, "{who}");
        for kept in [".git", ".crazyagent", "$O"] {
            assert!(!printed.contains(kept), "{who} changed {kept}: {printed}");
        }
        assert!(
            printed.starts_with("echo x > kept.txt\n"),
            "{who}: {printed}"
        );
        assert!(
            printed.contains("echo x > inside/made\n"),
            "{who}: {printed}"
        );
        let far = format!(
            "echo x > \"$P/{}{}\" && echo wrote",
            MANY - 1,
            "n".repeat(100)
        );
        let (_, wrote, said) = site.run(launch, &site.project, &far);
        assert_eq!(wrote, "wrote\n", "{who}: {said}");
    }
}

#[test]
fn a_project_past_the_bound_is_refused_with_the_reason() {
    let site = Site::new();
    for (name, size, count) in [("many", 8, WRITES_MAX + 1), ("long", 240, 4_500)] {
        let made = |number: usize| {
            let filled = format!("{name}{number}{}", "n".repeat(size));
            site.project.join(filled)
        };
        for number in 0..count {
            fs::File::create(made(number)).unwrap();
        }
        let refused = Grants::of(&site.agent()).map(|_| ()).unwrap_err();
        let said = refused.to_string();
        assert!(said.contains("too many entries to grant"), "{said}");
        for number in 0..count {
            fs::remove_file(made(number)).unwrap();
        }
        Grants::of(&site.agent()).unwrap();
    }
}
