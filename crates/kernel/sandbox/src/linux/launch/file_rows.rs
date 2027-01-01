use crate::linux::launch::own_git_rows::Site;
use crate::linux::launch::*;
use crate::settings::LinuxSupervisor;
use std::fs;
use std::path::{Path, PathBuf};

/// A site with a folder of a tool beside the project, and the launches that were given it: as this
/// computer starts an agent, and under the Landlock helper alone.
struct Case {
    site: Site,
    tool: PathBuf,
    launches: [LinuxSandbox; 2],
}

impl Case {
    /// Input: the files of the folder, each with what it holds.
    fn new(files: &[(&str, &str)]) -> Self {
        let site = Site::new();
        let tool = site.root.join("server");
        for (name, text) in files {
            let path = tool.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        let given = || {
            let read = site.agent().allow_extra_reads(std::slice::from_ref(&tool));
            let (sandbox, skipped) = read.unwrap();
            assert_eq!(skipped, 0);
            assert!(sandbox.reads(&tool.join("any")));
            sandbox
        };
        let alone = LinuxSandbox::detect_among(given(), &helper_beside_engine().unwrap(), &[])
            .unwrap()
            .supervise(LinuxSupervisor::On, Some(&site.root.join("data")));
        let launches = [site.supervised(given()), alone];
        for launch in &launches {
            println!("a launch by {:?}", launch.backend());
        }
        Self {
            site,
            tool,
            launches,
        }
    }

    /// Runs a script in a launch. Input: it, which finds the folder in `T`. Output: what it printed.
    fn printed(&self, launch: &LinuxSandbox, script: &str) -> String {
        let script = format!("T='{}'\n{script}\n:", self.tool.display());
        let (ended, printed, said) = self.site.run(launch, &self.site.project, &script);
        assert!(ended, "{:?}: {printed}{said}", launch.backend());
        printed
    }
}

fn runnable(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn a_folder_given_to_read_is_read_and_run_but_for_the_credentials_in_it() {
    let case = Case::new(&[
        ("tool", "#!/bin/sh\ncat \"${0%/*}/lib/part\"\n"),
        ("lib/part", "part\n"),
        ("lib/.npmrc", "secret\n"),
        ("etc/npmrc", "secret\n"),
        (".netrc", "secret\n"),
        ("credentials.toml", "secret\n"),
    ]);
    runnable(&case.tool.join("tool"));
    std::os::unix::fs::symlink(".netrc", case.tool.join("linked")).unwrap();
    std::os::unix::fs::symlink(case.site.root.join("data"), case.tool.join("out")).unwrap();
    fs::write(case.site.root.join("data/kept"), "secret\n").unwrap();
    let script = r#"
"$T/tool"
ls "$T/lib"
for name in lib/.npmrc etc/npmrc .netrc credentials.toml linked out/kept; do
    if cat "$T/$name" 2>/dev/null; then echo "read $name"; fi
done
for change in "echo x > $T/tool" "echo x > $T/new" "rm $T/lib/part" "mv $T/lib $T/moved" "mkdir $T/made"; do
    if sh -c "$change" 2>/dev/null; then echo "did $change"; fi
done
"#;
    for launch in &case.launches {
        assert_eq!(case.printed(launch, script), "part\npart\n");
    }
}

/// What is put into the folder while the agent runs is in no grant, so a credential made then is not
/// read either.
#[test]
fn a_credential_that_appears_during_the_run_is_not_read() {
    let case = Case::new(&[("lib/part", "part\n")]);
    for launch in &case.launches {
        let script = r#"
echo ready > "$P/ready"
until [ -e "$P/go" ]; do sleep 0.05; done
cat "$T/lib/part"
for name in lib/.netrc .ssh/id; do
    if cat "$T/$name" 2>/dev/null; then echo "read $name"; fi
done
"#;
        let [ready, go] = ["ready", "go"].map(|name| case.site.project.join(name));
        fs::write(&ready, "").unwrap();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let until = Instant::now() + Duration::from_secs(20);
                let started = crate::poll_support::poll_until(until, || {
                    fs::read(&ready).is_ok_and(|text| text == b"ready\n")
                });
                fs::create_dir_all(case.tool.join(".ssh")).unwrap();
                for name in ["lib/.netrc", ".ssh/id"] {
                    fs::write(case.tool.join(name), "secret\n").unwrap();
                }
                fs::write(&go, "").unwrap();
                assert!(started, "the run never said it started");
            });
            assert_eq!(case.printed(launch, script), "part\n");
        });
        for path in [&ready, &go, &case.tool.join("lib/.netrc")] {
            fs::remove_file(path).unwrap();
        }
        fs::remove_dir_all(case.tool.join(".ssh")).unwrap();
    }
}

#[test]
fn a_folder_that_holds_a_folder_of_credentials_is_read_but_not_listed() {
    let case = Case::new(&[
        ("part", "part\n"),
        ("lib/other", "other\n"),
        (".ssh/id", "secret\n"),
    ]);
    let script = r#"
cat "$T/part" "$T/lib/other"
ls "$T/lib"
if ls -A "$T" 2>/dev/null; then echo "listed it"; fi
if ls -A "$T/.ssh" 2>/dev/null; then echo "listed the credentials"; fi
if cat "$T/.ssh/id" 2>/dev/null; then echo "read them"; fi
"#;
    for launch in &case.launches {
        assert_eq!(case.printed(launch, script), "part\nother\nother\n");
    }
}

/// A folder with more files than a process may hold open is given, and one past the bound is left
/// out and not said to be read.
#[test]
fn a_folder_of_many_files_is_given_and_one_past_the_bound_is_left_out() {
    let case = Case::new(&[("part", "part\n")]);
    let many = case.tool.join("many");
    fs::create_dir(&many).unwrap();
    for number in 0..5_000 {
        fs::write(many.join(number.to_string()), "one\n").unwrap();
    }
    for launch in &case.launches {
        let asked = Instant::now();
        let read = case.printed(launch, r#"cat "$T/many/0" "$T/many/4999""#);
        println!("a run with 5,000 files more took {:?}", asked.elapsed());
        assert_eq!(read, "one\none\n");
    }
    for number in 5_000..=crate::tool_tree::ENTRIES_MAX {
        fs::File::create(many.join(number.to_string())).unwrap();
    }
    let read = case
        .site
        .agent()
        .allow_extra_reads(std::slice::from_ref(&case.tool));
    let (sandbox, skipped) = read.unwrap();
    assert_eq!(skipped, 1);
    assert!(!sandbox.reads(&case.tool));
}
