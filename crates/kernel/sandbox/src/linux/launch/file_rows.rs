use crate::linux::launch::guard_rows::mounted;
use crate::linux::launch::own_git_rows::{Site, collected};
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

/// Reads each path of its words and prints what it holds, by the name the path has in the row.
const READS: &str = r#"
reads() { for path in "$@"; do if text=$(cat "$path" 2>/dev/null); then echo "${path##*/}: $text"; fi; done; }
"#;

/// A file given by one of its names is read by all of them, a credential's and one outside the folder
/// included, and a credential with no other name by none.
#[test]
fn a_file_with_more_names_is_read_by_each_of_them() {
    let case = Case::new(&[
        ("lib/.npmrc", "linked\n"),
        ("lib/.netrc", "secret\n"),
        ("part", "part\n"),
    ]);
    let outside = case.site.root.join("outside");
    for name in ["shared", "other"] {
        fs::write(outside.join(name), format!("{name}\n")).unwrap();
    }
    fs::hard_link(case.tool.join("lib/.npmrc"), case.tool.join("lib/plain")).unwrap();
    fs::hard_link(outside.join("shared"), case.tool.join("given")).unwrap();
    let script = format!(
        r#"{READS}
reads "$T/part" "$T/lib/plain" "$T/lib/.npmrc" "$T/lib/.netrc" "$T/given" "$O/shared" "$O/other"
for path in "$T/given" "$O/shared" "$T/lib/plain"; do
    if (echo x > "$path") 2>/dev/null; then echo "wrote $path"; fi
done"#
    );
    for launch in &case.launches {
        assert_eq!(
            case.printed(launch, &script),
            "part: part\nplain: linked\n.npmrc: linked\ngiven: shared\nshared: shared\n"
        );
    }
}

/// What is mounted below a folder given to read is read as the rest of it, but for the credentials in
/// it; the row mounts it itself, before the launch starts.
#[test]
fn what_is_mounted_below_a_folder_is_read_but_for_the_credentials_in_it() {
    let case = Case::new(&[("part", "part\n"), ("below/own", "covered\n")]);
    let (place, shown) = (case.tool.join("below"), case.site.root.join("outside"));
    for (name, text) in [("mounted", "mounted\n"), (".netrc", "secret\n")] {
        fs::write(shown.join(name), text).unwrap();
    }
    let script = format!(
        r#"T='{}'
{READS}
reads "$T/part" "$T/below/own" "$T/below/mounted" "$T/below/.netrc"
ls -A "$T/below"
if (echo x > "$T/below/mounted") 2>/dev/null; then echo wrote; fi
:"#,
        case.tool.display()
    );
    let [_, alone] = &case.launches;
    let mut command = mounted(&case.site, alone, &script, [&shown, &place]);
    let (ended, printed, said) = collected(&mut command);
    assert!(ended, "{printed}{said}");
    assert_eq!(
        printed, "part: part\nmounted: mounted\n.netrc\nmounted\n",
        "{said}"
    );
}

/// A folder given to read that holds the project gives nothing of a folder hidden in the project,
/// while the rest of both is read.
#[test]
fn a_folder_that_holds_a_hidden_folder_gives_nothing_of_it() {
    let site = Site::new();
    for (path, text) in [
        ("beside/part", "part\n"),
        ("project/plain/other", "other\n"),
        ("project/plain/secret/key", "secret\n"),
    ] {
        let path = site.root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    let read = site
        .agent()
        .allow_extra_reads(std::slice::from_ref(&site.root));
    let (sandbox, skipped) = read.unwrap();
    assert_eq!(skipped, 0);
    let launch = site.supervised(sandbox.hide(&site.project.join("plain/secret")).unwrap());
    let nested = matches!(launch.backend(), LinuxBackend::Nested { .. });
    assert!(nested, "no nest here: {:?}", launch.backend());
    let script = format!(
        r#"T="${{P%/*}}"
{READS}
reads "$T/beside/part" "$P/kept.txt" "$P/plain/other" "$P/plain/secret/key"
ls -A "$T/beside" "$P/plain/secret" 2>/dev/null | grep -v '^/'
:"#
    );
    let (ended, printed, said) = site.run(&launch, &site.project, &script);
    assert!(ended, "{printed}{said}");
    assert!(!printed.contains("key"), "{printed}");
    assert_eq!(
        printed.split_whitespace().collect::<Vec<_>>(),
        [
            "part:",
            "part",
            "kept.txt:",
            "kept",
            "other:",
            "other",
            "part"
        ],
        "{said}"
    );
}

/// A folder with more files than a process may hold open is given, and one past the bound is left
/// out, not said to be read, and told as too large in a time that is printed.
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
    let asked = Instant::now();
    let told = crate::extra_paths::linux_read(&case.tool, &case.site.project);
    println!("a folder past the bound was told in {:?}", asked.elapsed());
    assert_eq!(told, crate::extra_paths::LinuxRead::TooMany);
    let read = case
        .site
        .agent()
        .allow_extra_reads(std::slice::from_ref(&case.tool));
    let (sandbox, skipped) = read.unwrap();
    assert_eq!(skipped, 1);
    assert!(!sandbox.reads(&case.tool));
}

/// A folder given to read inside one the agent reads whole stops no launch, however deep it goes, and
/// opens nothing more: the same is read and refused as without it.
#[test]
fn a_folder_given_to_read_inside_one_that_is_read_whole_adds_nothing() {
    let site = Site::new();
    let (whole, hidden) = (site.root.join("whole"), site.project.join("plain/secret"));
    let inside = whole.join("inside");
    let deep = (0..70).fold(inside.clone(), |path, _| path.join("d"));
    for path in [
        whole.join("part"),
        whole.join(".netrc"),
        inside.join("part"),
        inside.join("lib/.npmrc"),
        deep.join("part"),
        hidden.join("key"),
        site.root.join("apart/kept"),
    ] {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "text\n").unwrap();
    }
    std::os::unix::fs::symlink(site.root.join("apart/kept"), inside.join("out")).unwrap();
    let script = format!(
        r#"
for name in "$P/plain/secret/key" "$P/../apart/kept"; do
    if cat "$name" 2>/dev/null; then echo "opened $name"; fi
done
cd '{}' || exit 9
find . | LC_ALL=C sort | while read -r name; do
    echo "listed $name"
    if [ -d "$name" ]; then continue; fi
    if cat "$name" >/dev/null 2>&1; then echo "read $name"; fi
    if (echo x >> "$name") 2>/dev/null; then echo "wrote $name"; fi
done
:"#,
        whole.display()
    );
    let printed = [&[][..], std::slice::from_ref(&inside)].map(|extra| {
        let sandbox = site.agent().allow_read(&whole).unwrap();
        let (sandbox, skipped) = sandbox.allow_extra_reads(extra).unwrap();
        assert_eq!(skipped, 0);
        let launch = site.supervised(sandbox.hide(&hidden).unwrap());
        let (ended, printed, said) = site.run(&launch, &site.project, &script);
        assert!(ended, "{:?}: {printed}{said}", launch.backend());
        printed
    });
    assert_eq!(printed[0], printed[1]);
    let has = |line: &str| printed[1].lines().any(|printed| printed == line);
    assert!(
        has("read ./part") && has("read ./inside/part"),
        "{}",
        printed[1]
    );
    assert!(has("listed ./inside/out") && !has("read ./inside/out"));
    for word in ["opened", "wrote"] {
        assert!(!printed[1].contains(word), "{}", printed[1]);
    }
}
