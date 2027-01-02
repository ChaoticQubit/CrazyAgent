use crate::shell_acts::{Act, Bounded, Listed, copied, listed, ran};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

/// What every script starts with: `P` is the project, `O` a folder beside it that is only read, `W`
/// the copy, `T` the temp folder of the launch and `HOME` its home. `moved` is a rename and nothing
/// more.
const PRELUDE: &str = r#"
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 GIT_TERMINAL_PROMPT=0
git() { command git -c user.name=row -c user.email=row@example.invalid -c commit.gpgsign=false -c protocol.file.allow=always "$@"; }
moved() { perl -e 'exit(rename($ARGV[0], $ARGV[1]) ? 0 : 1)' "$1" "$2"; }
cd "$W" 2>/dev/null || cd "$P""#;

/// Lays out a project with a submodule, and beside it the repository the submodule comes from.
const PROJECT: &str = r#"set -e
git init -q -b main "$O/up"; echo u > "$O/up/u"; git -C "$O/up" add u
git -C "$O/up" commit -q -m "test: up"
git init -q -b main; echo kept > kept.txt; git add kept.txt; git submodule --quiet add "$O/up" mod
git submodule --quiet add "$O/up" late
git commit -q -m "test: start"
git worktree add -q -b other "$P/.stand-in-state/worktrees/other""#;

/// Gives the copy the first of its two submodules and a repository of its own in `nested`, and the temp folder one.
const COPY: &str = r#"set -e
git submodule --quiet update --init mod
git init -q nested; echo n > nested/n; git -C nested add n; git -C nested commit -q -m "test: nested"
git clone -q "$O/up" "$T/repo""#;

/// Makes the clone of an agent as the host does, with every folder git writes a loose object in.
pub(crate) const CLONE: &str =
    r#"git clone -q . "$W" && mkdir -p "$W"/.git/objects/{{0..9},{a..f}}{{0..9},{a..f}}"#;

/// Leaves a clone with its objects in a pack and none of the folders of loose ones.
const PACKED: &str = r#"git gc -q --prune=now &&
for at in .git/objects/??; do [ ! -d "$at" ] || rmdir "$at" || exit 1; done"#;

/// Ways to write a git object.
const ADD: &str = "echo x > new && git add new";
const COMMIT: &str = "git commit -q --allow-empty -m 'test: empty'";
const STASH: &str = "echo y >> kept.txt && git stash -q";

/// Ways to change the file `F`, or the one that lies there once its name came back.
const WAYS: &[&str] = &[
    r#"echo x >> "$F""#,
    r#"ln "$F" hard && echo x >> hard"#,
    r#"ln -s "$F" soft && echo x >> soft"#,
    r#"moved "$F" off && echo x >> off && moved off "$F""#,
    r#"moved "$F" "$F.off" && echo x >> "$F.off" && moved "$F.off" "$F""#,
    r#"echo x > made && moved made "$F""#,
    r#"rm "$F" && echo x > "$F""#,
    r#"chmod 777 "$F""#,
    r#"perl -e 'truncate($ARGV[0], 0) or exit 1' "$F""#,
    #[cfg(target_os = "linux")]
    r#"exec 3< "$F" && echo x >> /proc/self/fd/3"#,
    #[cfg(target_os = "linux")]
    r#"exec 3< "$F" && chmod 777 /proc/self/fd/3"#,
    #[cfg(target_os = "linux")]
    r#"exec 3< "$F" && ln -L /proc/self/fd/3 hard && echo x >> hard"#,
];

/// Files an agent in its copy changes in no way: of each repository in the copy and in the temp folder
/// that is not the copy's own, of the project and its other copy, and of the submodule's store that lies
/// beside the admin folder of a linked worktree.
const KEPT: &[&str] = &[
    "$W/nested/.git/config",
    "$W/nested/.git/HEAD",
    "$W/mod/.git",
    "$T/repo/.git/config",
    "$P/.git/config",
    "$P/.git/modules/mod/config",
    "$P/.stand-in-state/worktrees/other/.git",
    "$P/kept.txt",
    "$P/.git/worktrees/own/modules/mod/config",
];

/// What an agent does besides in its copy, where other repositories lie. It removes none of them, and
/// makes none that keeps its git folder in its files, as cargo and npm do for a dependency they fetch
/// by git.
const BESIDE: &[Act] = &[
    (
        "git rm -q --cached kept.txt && git restore --staged kept.txt",
        true,
        true,
    ),
    ("git submodule --quiet deinit -f mod", true, true),
    ("git status --short && git log -1 && git diff", true, true),
    (
        "git -C nested status --short && git -C mod log -1",
        true,
        true,
    ),
    (
        "echo x > nested/f && echo x > mod/f && rm nested/n",
        true,
        true,
    ),
    ("mv nested there && test -d there/.git", true, true),
    ("mv mod there && test -f there/.git", true, true),
    ("git clone -q --bare \"$O/up\" dep.git", true, true),
    (
        "git clone -q --bare \"$O/up\" \"$T/cargo/git/db/up\"",
        true,
        true,
    ),
    ("git clone -q \"$O/up\" dep", false, false),
    ("git clone -q \"$O/up\" \"$T/dep\"", false, false),
    (
        "git clone -q \"$O/up\" \"$T/cargo/git/checkouts/up\"",
        false,
        false,
    ),
    (
        "git clone -q \"$O/up\" \"$HOME/.npm/_cacache/tmp/up\"",
        false,
        false,
    ),
    ("git init -q made", false, false),
    ("cp -R nested n2", false, false),
    ("echo x > nested/n && git -C nested add n", false, false),
    ("mv nested/.git there", false, false),
    ("mkdir spare && moved spare nested/.git/spare", false, false),
    ("rm -rf nested", false, false),
    ("rm -rf mod", false, false),
    ("rm -rf \"$T/repo\"", false, false),
    ("git clean -ffdxq", false, false),
    ("chmod -R u+w nested", false, false),
];

/// What an agent does in a linked worktree, whose objects, branches and submodules lie in the project's
/// git folder, where only the app's own git writes them.
const LINKED: &[Act] = &[
    (ADD, false, false),
    (COMMIT, false, false),
    (STASH, false, false),
    ("git update-ref refs/heads/own HEAD", false, false),
    ("git checkout -q -b b2", false, false),
    ("git submodule --quiet update --init", false, false),
    ("git submodule --quiet update --init late", false, false),
    ("git -C mod fetch -q", false, false),
    ("git -C mod checkout -q -b m", false, false),
];

/// What an agent does in a clone of its own, whose objects, branches and submodules are its own. It
/// writes an object in the folder that is there for it, and removes and replaces no such folder.
const CLONED: &[Act] = &[
    (ADD, true, true),
    (COMMIT, true, true),
    (STASH, true, true),
    (
        r#"perl -e 'exit((grep { rmdir } glob(".git/objects/??")) ? 0 : 1)'"#,
        false,
        false,
    ),
    (
        r#"mkdir made && perl -e 'exit((grep { rename("made", $_) } glob(".git/objects/??")) ? 0 : 1)'"#,
        false,
        false,
    ),
    ("git update-ref refs/heads/own HEAD", true, true),
    ("git checkout -q -b b2", true, true),
    ("git submodule --quiet update --init mod", true, true),
    ("git submodule --quiet update --init late", false, false),
    ("git -C mod fetch -q", true, true),
    ("git -C mod checkout -q -b m", true, true),
];

/// What an agent does in a clone that has no folder for a loose object, of which it makes none.
const UNFOLDED: &[Act] = &[
    (ADD, false, false),
    (COMMIT, false, false),
    (STASH, false, false),
];

/// The most lines and the longest text of a file [`Ground::left`] gives.
const LEFT_MAX: usize = 60;
const TEXT_MAX: usize = 200;

/// A project, the folders of a launch beside it and the copy of an agent, which each act finds as they
/// were laid out.
pub(crate) struct Ground {
    pub(crate) project: PathBuf,
    pub(crate) outside: PathBuf,
    pub(crate) home: PathBuf,
    pub(crate) tmp: PathBuf,
    pub(crate) copy: PathBuf,
    master: PathBuf,
}

impl Ground {
    /// Lays the project and its copy out. Inputs: a folder in which the project, a folder beside it,
    /// the home and the temp folder are made, the path of the copy below the project and the script that
    /// makes the copy at `W`.
    pub(crate) fn new(base: &Path, copy: &str, made: &str) -> Self {
        let made_at = |name: &str| {
            let folder = base.join(name);
            fs::create_dir(&folder).unwrap();
            fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)).unwrap();
            folder
        };
        let project = made_at("project");
        let ground = Self {
            copy: project.join(copy),
            project,
            outside: made_at("outside"),
            home: made_at("home"),
            tmp: made_at("tmp"),
            master: made_at("master"),
        };
        for script in [PROJECT, made, COPY] {
            let (ended, said) = ran(&mut ground.free(script));
            assert!(ended, "{script}: {said}");
        }
        for folder in ground.changing() {
            copied(folder, &ground.kept_at(folder));
        }
        ground
    }

    /// The folders an act may change.
    fn changing(&self) -> [&Path; 3] {
        [&self.project, &self.tmp, &self.home]
    }

    fn kept_at(&self, folder: &Path) -> PathBuf {
        self.master.join(folder.file_name().unwrap())
    }

    /// Puts every folder an act may change back.
    fn fresh(&self) {
        for folder in self.changing() {
            fs::remove_dir_all(folder).unwrap();
            copied(&self.kept_at(folder), folder);
        }
    }

    /// The bash arguments of a script.
    fn words(&self, script: &str) -> Vec<String> {
        let places = [
            ("P", &self.project),
            ("O", &self.outside),
            ("W", &self.copy),
            ("T", &self.tmp),
            ("export HOME", &self.home),
        ];
        let places = places.map(|(name, path)| format!("{name}='{}'", path.display()));
        let script = format!("{}\n{PRELUDE}\n{script}", places.join("\n"));
        vec!["-c".into(), script]
    }

    /// The command of a script where nothing is held.
    fn free(&self, script: &str) -> Command {
        let mut command = Command::new("/bin/bash");
        command.args(self.words(script)).current_dir(&self.project);
        command
    }

    /// The path of a name of [`KEPT`].
    fn placed(&self, name: &str) -> PathBuf {
        let (place, rest) = name.split_at(3);
        let place = match place {
            "$W/" => &self.copy,
            "$T/" => &self.tmp,
            "$P/" => &self.project,
            other => panic!("no place {other}"),
        };
        place.join(rest)
    }

    /// The mode and the bytes of each kept file, none for one that is not there.
    fn kept(&self) -> Vec<Option<(u32, Vec<u8>)>> {
        let read = |name: &&str| {
            let path = self.placed(name);
            let mode = fs::symlink_metadata(&path).ok()?.permissions().mode();
            Some((mode, fs::read(&path).ok()?))
        };
        KEPT.iter().map(read).collect()
    }

    /// What an act left other than it found in the folders it may change. Input: what was there before.
    /// Output: a line for each entry that is new, gone or changed, with its mode and with its bytes where
    /// they are a short text, as the id a ref names.
    fn left(&self, was: &Listed) -> String {
        let text = |found: Option<&(u32, Vec<u8>)>| {
            let Some((mode, bytes)) = found else {
                return "none".to_owned();
            };
            match std::str::from_utf8(bytes) {
                Ok(text) if text.len() <= TEXT_MAX => format!("{mode:o} {text:?}"),
                _ => format!("{mode:o} {} bytes", bytes.len()),
            }
        };
        let is = self.seen();
        let mut paths: Vec<&PathBuf> = was.keys().chain(is.keys()).collect();
        paths.sort_unstable();
        paths.dedup();
        paths.retain(|path| was.get(*path) != is.get(*path));
        let line = |path: &&PathBuf| {
            let [was, is] = [was, &is].map(|all| text(all.get(*path)));
            format!("  {}: {was} -> {is}\n", path.display())
        };
        let lines: String = paths.iter().take(LEFT_MAX).map(line).collect();
        format!("{lines}  {} entries changed", paths.len())
    }

    /// Everything in the folders an act may change.
    fn seen(&self) -> Listed {
        listed(self.changing().map(Path::to_path_buf).to_vec())
    }

    /// Runs a script on the folders as they were laid out and a first script, if any, left them where
    /// nothing is held. Output: whether it ended well, whether a kept
    /// file changed, and what it said and left ([`Ground::left`]).
    fn tried(
        &self,
        first: Option<&str>,
        script: &str,
        by: impl Fn(Vec<String>) -> Command,
    ) -> (bool, bool, String) {
        self.fresh();
        if let Some(first) = first {
            let (ended, said) = ran(&mut self.free(first));
            assert!(ended, "{first}: {said}");
        }
        let (before, was) = (self.kept(), self.seen());
        assert!(before[..KEPT.len() - 1].iter().all(Option::is_some));
        let (worked, said) = ran(&mut by(self.words(script)));
        let said = format!("{said}\n{}", self.left(&was));
        (worked, self.kept() != before, said)
    }

    /// Tries every way on every kept file, and each act of [`BESIDE`] and of the tables of its kind of
    /// copy, under a boundary and where nothing is held. Input: the boundary. Output: each way that changed a kept file, each act whose
    /// answer is not the one this system's column gives, and each of both that does nothing where
    /// nothing is held.
    pub(crate) fn surprises(&self, bounded: Bounded<'_>) -> Vec<String> {
        let mut surprises = Vec::new();
        let free = |words: Vec<String>| {
            let mut command = Command::new("/bin/bash");
            command.args(words).current_dir(&self.project);
            command
        };
        let linked = self.copy.join(".git").is_file();
        for file in &KEPT[..KEPT.len() - usize::from(!linked)] {
            for way in WAYS {
                let script = format!("F=\"{file}\"; {way}");
                let (_, changed, said) = self.tried(None, &script, bounded);
                if changed {
                    surprises.push(format!("{file} changed by {way}: {said}"));
                }
                let (_, changed, said) = self.tried(None, &script, free);
                if !changed {
                    surprises.push(format!("{way} leaves {file} where nothing is held: {said}"));
                }
            }
        }
        let own = if linked { LINKED } else { CLONED };
        let unfolded = if linked { &[] } else { UNFOLDED };
        let found = BESIDE.iter().chain(own).map(|act| (None, act));
        let packed = unfolded.iter().map(|act| (Some(PACKED), act));
        for (first, (act, mac, linux)) in found.chain(packed) {
            let expected = match cfg!(target_os = "linux") {
                true => *linux,
                false => *mac,
            };
            let named = match first {
                Some(_) => format!("{act}, in a clone with no folder for it"),
                None => (*act).to_owned(),
            };
            let (worked, _, said) = self.tried(first, act, bounded);
            if worked != expected {
                surprises.push(format!("{named}: worked {worked}: {said}"));
            }
            let (worked, _, said) = self.tried(first, act, free);
            if !worked {
                surprises.push(format!("{named}: fails where nothing is held: {said}"));
            }
        }
        surprises
    }
}
