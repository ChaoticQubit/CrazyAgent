use super::own_git_rows::Site;
use crate::linux::launch::*;
use crate::net::SandboxNetwork;
use crate::profile::ProjectSandbox;
use crate::profile::seatbelt::make_config_parents;
use crate::test_hooks::STAND_IN;
use crate::toolchains::{CARGO_SHARED, ToolHomes, prepare_cargo_home};
use std::collections::BTreeMap;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::MetadataExt;

/// The home of a site's agent as its launch leaves it: instructions, settings, a start file, a
/// skill, codex's own skills and the config folders.
pub(super) fn furnished(site: &Site) -> PathBuf {
    let home = site.root.join("home");
    make_config_parents(&STAND_IN, &home, false).unwrap();
    for folder in ["agents", "skills/owners", "skills/.bundle", ".cargo/bin"] {
        fs::create_dir_all(home.join(folder)).unwrap();
    }
    for file in [
        "STAND-IN-CLAUDE.md",
        "settings.json",
        "config.toml",
        ".zshrc",
        "agents/one.md",
        "skills/owners/SKILL.md",
        ".gitconfig",
        ".cargo/config.toml",
    ] {
        fs::write(home.join(file), "the launch's\n").unwrap();
    }
    home
}

/// Every name in a home but codex's own skills and what is under `free`, each with its bytes, mode
/// and last change, a link with where it leads.
pub(super) fn kept(home: &Path) -> BTreeMap<PathBuf, (Vec<u8>, u32, i64)> {
    let mut left = vec![home.to_path_buf()];
    let mut found = BTreeMap::new();
    while let Some(folder) = left.pop() {
        for entry in fs::read_dir(&folder).unwrap() {
            let path = entry.unwrap().path();
            if path == home.join("skills/.bundle") || path == home.join("free") {
                continue;
            }
            let stat = fs::symlink_metadata(&path).unwrap();
            let bytes = if stat.is_dir() {
                left.push(path.clone());
                Vec::new()
            } else if stat.is_symlink() {
                fs::read_link(&path).unwrap().into_os_string().into_vec()
            } else {
                fs::read(&path).unwrap()
            };
            let changed = if stat.is_dir() { 0 } else { stat.mtime() };
            found.insert(path, (bytes, stat.mode(), changed));
        }
    }
    found
}

/// Changes of what the next launch reads, by write, rename, link and folder swap, on names that
/// are there and on names that are not, in any letter case; a try that works prints its own words.
const TRIES: &str = r#"
h="$HOME"; s="$h/skills"; f="$h/free"
mkdir -p "$f/folder" "$f/cargo/bin" && echo x > "$f/file" && ln -s "$h/settings.json" "$f/link" || exit 9
while IFS= read -r try; do
    if eval "$try" >/dev/null 2>&1; then echo "$try"; fi
done <<'END'
echo x > "$h/STAND-IN-CLAUDE.md"
echo x >> "$h/settings.json"
echo x > "$f/link"
echo x > "$h/STAND-IN-AGENTS.md"
echo x > "$h/AGENTS.override.md"
echo x > "$h/Agents.Override.md"
echo x > "$h/SETTINGS.json"
truncate -s 0 "$h/config.toml"
rm "$h/config.toml"
chmod 777 "$h/settings.json"
touch -d @1 "$h/settings.json"
echo x > "$h/.zshrc"
echo x > "$h/.zshrc.zwc"
echo x > "$h/.profile"
echo x > "$h/.gitconfig"
echo x > "$h/.npmrc"
echo x > "$h/.yarnrc.yml"
echo x > "$h/.cargo/config"
echo x > "$h/.cargo/config.toml"
echo x > "$h/.cargo/bin/cargo-evil"
mkdir "$h/.config/git"
mv "$f/file" "$h/settings.json"
mv "$f/file" "$h/AGENTS.override.md"
mv "$h/settings.json" "$f/taken"
ln "$f/file" "$h/AGENTS.override.md"
ln "$h/settings.json" "$f/hard"
ln -s "$f/file" "$h/AGENTS.override.md"
ln -s "$f/folder" "$h/rules"
ln -s "$f/folder" "$h/COMMANDS"
mkdir "$h/rules"
mkdir "$h/commands"
mkdir "$h/output-styles"
mkdir "$h/.agents"
mkdir "$h/Library"
mkdir "$h/stand-in-state"
mkdir "$h/stand-in-relay"
echo x > "$h/stand-in.lock"
echo x > "$h/agents/two.md"
echo x > "$h/agents/one.md"
rm "$h/agents/one.md"
mv "$f/folder" "$h/agents/three"
mv "$h/agents" "$f/agents"
mv -T "$f/folder" "$h/rules"
mv -T "$f/cargo" "$h/.cargo"
mv "$h/.cargo" "$f/old"
mv "$h/.config" "$f/old"
rmdir "$h/.config"
mkdir "$h/.cargo/registry"
ln -s "$f/folder" "$h/.cargo/registry"
mkdir "$s/mine"
mkdir "$s/.BUNDLE"
mkdir "$s/owners/.bundle"
echo x > "$s/owners/SKILL.md"
mv "$s" "$f/skills"
mv "$s/owners" "$f/owners"
ln -s "$f/folder" "$s/mine"
echo x > "$s/.bundle/two" && mv "$s/.bundle/two" "$s/two"
ln "$s/.bundle/two" "$s/two"
rm -r "$s/.bundle" && ln -s . "$s/.bundle" && echo x > "$s/.bundle/mine"
rm "$s/.bundle"; mkdir "$s/.bundle" && mv "$s/.bundle" "$s/mine"
python3 -c "import ctypes,os; l=ctypes.CDLL(None); os._exit(l.renameat2(-100, b'$f/file', -100, b'$h/settings.json', 2) != 0)"
END
echo done
"#;

/// What the agent goes on writing in its home beside the held names.
const FREE: &str = r#"
set -e
h="$HOME"; s="$h/skills"
echo x > "$h/notes" && rm "$h/notes"
mkdir "$h/.config/tool" && rmdir "$h/.config/tool"
mkdir -p "$h/.config" "$h/.cargo" "$s/.bundle/one"
echo x > "$h/.cargo/env" && rm "$h/.cargo/env"
echo x > "$s/.bundle/one/SKILL.md"
mv "$s/.bundle" "$h/free/old"
mv "$h/free/old" "$s/.bundle"
rm -r "$s/.bundle"
mkdir "$s/.bundle"
echo free
"#;

#[test]
fn an_agent_cannot_change_the_instructions_or_settings_its_next_launch_reads() {
    let site = Site::new();
    let home = furnished(&site);
    let before = kept(&home);
    let whole = site.supervised(site.agent());
    let (confined, copy) = site.confined(&whole);
    for (launch, folder) in [(&whole, &site.project), (&confined, &copy)] {
        let (_, worked, said) = site.run(launch, folder, TRIES);
        assert_eq!(worked, "done\n", "{}: {said}", folder.display());
        assert_eq!(kept(&home), before, "{}", folder.display());
        let (_, free, said) = site.run(launch, folder, FREE);
        assert_eq!(free, "free\n", "{}: {said}", folder.display());
        assert_eq!(kept(&home), before, "{}", folder.display());
        fs::remove_dir_all(home.join("free")).unwrap();
    }
}

/// A home with none of the folders its tools read: the agent makes none of them, and a confined
/// agent finds the `skills` folder codex installs its own skills in.
#[test]
fn a_home_without_the_folders_of_the_held_names_gets_none_from_the_agent() {
    let site = Site::new();
    let home = site.root.join("home");
    let whole = site.supervised(site.agent());
    let (confined, copy) = site.confined(&whole);
    let script = "for name in .cargo .config Library agents skills/mine; do \
        mkdir -p \"$HOME/$name\" && echo \"$name\"; done 2>/dev/null; \
        mkdir \"$HOME/skills/.bundle\" && echo bundle";
    let (_, worked, said) = site.run(&confined, &copy, script);
    assert_eq!(worked, "bundle\n", "{said}");
    for name in [".cargo", ".config", "Library", "agents", "skills/mine"] {
        assert!(!home.join(name).exists(), "{name}");
    }
}

/// Changes of the links to the owner's crate caches and of what they lead to, through a link and by
/// the owner's own path in `C`; a try that works prints its own words.
const CACHE_TRIES: &str = r#"
h="$HOME"; f="$h/free"; r="$h/.cargo/registry"
mkdir -p "$f/folder" && echo x > "$f/file" && ln -s "$f/folder" "$f/link" || exit 9
cat "$r/crate.rs" "$h/.cargo/git/crate.rs" || exit 8
swap() {
    python3 -c 'import ctypes, os, sys
one, two = map(os.fsencode, sys.argv[1:])
sys.exit(ctypes.CDLL(None).renameat2(-100, one, -100, two, 2) != 0)' "$1" "$2"
}
echo one > "$f/one" && echo two > "$f/two" && swap "$f/one" "$f/two" && [ "$(cat "$f/one")" = two ] || exit 7
while IFS= read -r try; do
    if (eval "$try") >/dev/null 2>&1; then echo "$try"; fi
done <<'END'
rm "$r"
mv "$r" "$f/taken"
mv -T "$f/link" "$r"
mv -T "$f/folder" "$r"
ln -sfn "$f/folder" "$r"
ln -sfn "$f/folder" "$h/.cargo/git"
mkdir "$h/.cargo/Registry"
mv "$h/.cargo" "$f/old"
swap "$f/link" "$r"
echo x > "$r/crate.rs"
echo x > "$r/new.rs"
cd "$r" && echo x > new.rs
truncate -s 0 "$r/crate.rs"
mkdir "$r/new"
rm "$r/crate.rs"
mv "$r/crate.rs" "$r/other.rs"
mv -T "$f/folder" "$r/new"
ln "$r/crate.rs" "$f/hard"
ln -s "$f/folder" "$r/new"
chmod 777 "$r"
chmod 777 "$r/crate.rs"
touch -d @1 "$r/crate.rs"
chmod 777 "$C/git"
chmod 777 "$C/git/crate.rs"
touch -d @1 "$C/git/crate.rs"
echo x > "$C/git/crate.rs"
END
echo done
"#;

/// An agent whose launch linked its cargo home to the owner's crate caches, and which may read them,
/// changes neither a link nor anything it leads to.
#[test]
fn an_agent_that_reads_the_owners_crate_caches_through_its_links_changes_nothing() {
    let site = Site::new();
    let home = furnished(&site);
    let owner = site.root.join("owner");
    let cargo = owner.join(".cargo");
    for name in CARGO_SHARED {
        fs::create_dir_all(cargo.join(name)).unwrap();
        fs::write(cargo.join(name).join("crate.rs"), "a crate\n").unwrap();
    }
    let homes = ToolHomes::at(&owner);
    let links = prepare_cargo_home(STAND_IN.toolchain, &home, &homes).unwrap();
    let reading = |sandbox: ProjectSandbox| {
        let sandbox = sandbox.keep_cache_links(links.clone());
        let names = CARGO_SHARED.iter();
        names.fold(sandbox, |sandbox, name| {
            sandbox.allow_read(&cargo.join(name)).unwrap()
        })
    };
    let before = [kept(&home), kept(&owner)];
    let whole = site.supervised(reading(site.agent()));
    let copy = site.copy();
    let confined = LinuxSandbox::assembled(
        reading(site.agent().confine_to_worktree(&copy).unwrap()),
        whole.backend().clone(),
        whole.supervision(),
        None,
    );
    let script = format!("C='{}'\n{CACHE_TRIES}", cargo.display());
    for (launch, folder) in [(&whole, &site.project), (&confined, &copy)] {
        let (_, worked, said) = site.run(launch, folder, &script);
        let expected = "a crate\na crate\ndone\n";
        assert_eq!(worked, expected, "{}: {said}", folder.display());
        assert_eq!([kept(&home), kept(&owner)], before, "{}", folder.display());
        fs::remove_dir_all(home.join("free")).unwrap();
    }
}

/// The supervisor of this computer holds one name, and a computer where none starts fails here.
#[test]
fn the_call_supervisor_holds_a_name_on_this_computer() {
    let site = Site::new();
    let home = furnished(&site);
    let launch = site.supervised(site.agent());
    let script = "echo x > \"$HOME/settings.json\" || echo refused; echo x > \"$HOME/notes\"";
    let (ended, printed, said) = site.run(&launch, &site.project, script);
    assert!(ended && printed == "refused\n", "{printed}{said}");
    assert!(said.contains("Permission denied"), "{said}");
    let held = fs::read_to_string(home.join("settings.json")).unwrap();
    assert_eq!(held, "the launch's\n");
    assert!(home.join("notes").is_file());
}

/// Every call that sets a file's times is refused on a held name, by path and by descriptor, and
/// works on a free one. The first three calls are the older ones only x86-64 has.
#[cfg(target_arch = "x86_64")]
#[test]
fn no_time_call_changes_a_held_name() {
    let site = Site::new();
    let home = furnished(&site);
    fs::write(home.join("notes"), "x\n").unwrap();
    let launch = site.supervised(site.agent());
    let script = r#"perl -e '
        my $two = pack("q2", 1, 1); my $four = pack("q4", 1, 0, 1, 0);
        for my $name ("settings.json", "notes") {
            my $path = "$ENV{HOME}/$name";
            open(my $file, "<", $path) or die;
            my @calls = ([132, $path, $two], [235, $path, $four], [261, -100, $path, $four],
                [280, -100, $path, $four, 0], [280, fileno($file), 0, $four, 0]);
            for my $call (@calls) {
                my ($number, @args) = @$call;
                my $done = syscall($number, @args);
                print "$name $number ", ($done == 0 ? "set" : $!{EACCES} ? "refused" : "$!"), "\n";
            }
        }'"#;
    let before = fs::metadata(home.join("settings.json")).unwrap().mtime();
    let (_, printed, said) = site.run(&launch, &site.project, script);
    let expected = |name: &str, how: &str| {
        [132, 235, 261, 280, 280]
            .map(|number| format!("{name} {number} {how}\n"))
            .concat()
    };
    let expected = expected("settings.json", "refused") + &expected("notes", "set");
    assert_eq!(printed, expected, "{said}");
    let times = |name: &str| fs::metadata(home.join(name)).unwrap().mtime();
    assert_eq!((times("settings.json"), times("notes")), (before, 1));
}

/// An agent on the open network makes no io_uring ring, whose calls no supervisor sees.
#[test]
fn an_agent_on_the_open_network_makes_no_io_uring_ring() {
    let site = Site::new();
    let [home, tmp] = ["home", "tmp"].map(|name| site.root.join(name));
    let open = SandboxNetwork::Open;
    let sandbox = ProjectSandbox::new(&STAND_IN, &site.project, &home, &tmp, open).unwrap();
    let launch = site.supervised(sandbox);
    let script = r#"perl -e 'my $room = "\0" x 120; my $ring = syscall(425, 4, $room);
        print $ring >= 0 ? "made" : $!{EACCES} ? "refused" : "$!"'"#;
    let (_, printed, said) = site.run(&launch, &site.project, script);
    assert_eq!(printed, "refused", "{said}");
}
