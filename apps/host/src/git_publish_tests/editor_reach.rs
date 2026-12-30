use std::cell::RefCell;
use std::fs::{self, File};
use std::os::fd::OwnedFd;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use super::super::editor::address::address;
use super::super::editor::allowed::Allowed;
use super::super::editor::mirror::{COPIES, shown};
use super::super::editor::reach::reach;
use super::super::editor::sign_in::{Found, Trust, added_for, kept};
use super::{Case, PROJECT};
use crate::editor::git_shim::{Question, Reach, Reached};

pub(super) const ADDRESS: &str = "ssh://git@far.invalid/repo.git";

/// The owner's ssh: it notes how it was started and serves a folder of this case.
const SSH: &str = r#"#!/bin/sh
env > "$(dirname "$0")/ssh.env"
ls -l "$GIT_CONFIG_GLOBAL" > "$(dirname "$0")/ssh.config"
echo "$@" >> "$(dirname "$0")/ssh.log"
for last do :; done
eval "set -- $last"
if [ -p "$(dirname "$0")/waits" ]; then
  : > "$(dirname "$0")/began"
  cat "$(dirname "$0")/waits"
fi
if [ -p "$(dirname "$0")/stalls" ]; then
  /usr/bin/git "${1#git-}" "$(dirname "$0")/far$2" | {
    /usr/bin/perl -e 'while ($sent < 9e6 and $read = sysread(STDIN, $part, 65536)) { syswrite(STDOUT, $part); $sent += $read }'
    cat "$(dirname "$0")/stalls"
  }
  exit
fi
[ -d "$(dirname "$0")/far$2" ] || exec /usr/bin/git "${1#git-}" "$(dirname "$0")/far$2"
tee -a "$(dirname "$0")/ssh.sent" | /usr/bin/git "${1#git-}" "$(dirname "$0")/far$2"
"#;

/// What one command left: how it went and the folder of what was fetched.
pub(super) type Left = (Result<Reached, String>, PathBuf);

impl Case {
    /// A project with one commit that follows a made-up remote, which has it too and which the
    /// owner lets the project reach.
    pub(super) fn following() -> Self {
        let case = Self::new_to_its_remote();
        case.allows(ADDRESS);
        case
    }

    /// As the owner's yes to an address for this project leaves it.
    pub(super) fn allows(&self, text: &str) {
        let (state, address) = (self.layout.state_root(), address(text).unwrap());
        Allowed::of(state, &self.project, &address).keep().unwrap();
    }

    /// A project with one commit that follows a made-up remote, which has it too and which the
    /// project never reached.
    pub(super) fn new_to_its_remote() -> Self {
        let case = Self::repository();
        case.write("a.txt", "one\n");
        case.git(&["add", "."]);
        case.git(&["commit", "-q", "-m", "first"]);
        let home = case.home();
        fs::create_dir(home.join("far")).unwrap();
        let far = case.far().to_str().unwrap().to_owned();
        case.git(&["clone", "-q", "--bare", ".", &far]);
        fs::write(home.join("ssh"), SSH).unwrap();
        fs::set_permissions(home.join("ssh"), fs::Permissions::from_mode(0o755)).unwrap();
        case.settings("");
        case.git(&["remote", "add", "origin", ADDRESS]);
        case.git(&["config", "branch.main.remote", "origin"]);
        case.git(&["config", "branch.main.merge", "refs/heads/main"]);
        case.git(&["update-ref", "refs/remotes/origin/main", "main"]);
        case
    }

    /// The folder the made-up remote is in.
    pub(super) fn far(&self) -> PathBuf {
        self.home().join("far/repo.git")
    }

    /// Writes the owner's own git settings, with more of them.
    pub(super) fn settings(&self, more: &str) {
        let ssh = self.home().join("ssh");
        let text = format!(
            "[core]\n\tsshCommand = {}\n[ssh]\n\tvariant = ssh\n{more}",
            ssh.display()
        );
        fs::write(self.home().join(".gitconfig"), text).unwrap();
    }

    /// Commits on a branch of the made-up remote, as someone else would. Output: the commit.
    pub(super) fn elsewhere(&self, branch: &str, file: &str) -> String {
        let other = self.home().join("other");
        if !other.exists() {
            let far = self.far();
            self.git(&[
                "clone",
                "-q",
                far.to_str().unwrap(),
                other.to_str().unwrap(),
            ]);
        }
        let at = other.to_str().unwrap();
        fs::write(other.join(file), branch).unwrap();
        self.git(&["-C", at, "checkout", "-q", "-B", branch]);
        self.git(&["-C", at, "add", "."]);
        self.git(&["-C", at, "commit", "-q", "-m", file]);
        self.git(&["-C", at, "push", "-q", "origin", branch]);
        self.git(&["-C", at, "rev-parse", "HEAD"])
    }

    /// Every id the project's refs are at.
    pub(super) fn have(&self) -> Vec<String> {
        let refs = self.git(&["for-each-ref", "--format=%(objectname)"]);
        refs.lines().map(str::to_owned).collect()
    }

    pub(super) fn reaches(&self, line: &str) -> Left {
        self.reaches_until(line, &|| false)
    }

    pub(super) fn reaches_until(&self, line: &str, stop: &dyn Fn() -> bool) -> Left {
        self.asks(line, stop, &|_| panic!("asked"))
    }

    /// Runs one command. Inputs: its words, what says to stop and the owner's answer.
    pub(super) fn asks(
        &self,
        line: &str,
        stop: &dyn Fn() -> bool,
        confirm: &dyn Fn(Question) -> bool,
    ) -> Left {
        self.asks_while(line, stop, confirm, &|_| ())
    }

    /// Runs one command while `at` changes things at its named points.
    pub(super) fn asks_while(
        &self,
        line: &str,
        stop: &dyn Fn() -> bool,
        confirm: &dyn Fn(Question) -> bool,
        at: &dyn Fn(&str),
    ) -> Left {
        let words: Vec<String> = line.split(' ').map(str::to_owned).collect();
        let place = tempfile::tempdir_in(self.folder.path()).unwrap().keep();
        let folder = OwnedFd::from(File::open(&place).unwrap());
        let have = self.have();
        let asked = Reach {
            words: &words,
            have: &have,
            folder: &folder,
            stop,
            confirm,
        };
        let left = self.with_steps(stop, at, |publish| reach(publish, PROJECT, &asked));
        (left, place)
    }

    /// Takes over what a fetch brought, as the editor's git does.
    pub(super) fn takes(&self, place: &Path) {
        for entry in fs::read_dir(place).unwrap().flatten() {
            if entry.file_name().to_str().unwrap().starts_with("pack-") {
                let out = Command::new("/usr/bin/git")
                    .args(["index-pack", "--stdin"])
                    .current_dir(&self.project)
                    .stdin(Stdio::from(File::open(entry.path()).unwrap()))
                    .output()
                    .unwrap();
                assert!(out.status.success(), "{out:?}");
            }
        }
        let refs = fs::read_to_string(place.join("refs")).unwrap();
        for line in refs.lines().filter(|line| !line.starts_with("all ")) {
            let (id, name) = line.split_once(' ').unwrap();
            self.git(&["update-ref", name, id]);
        }
        self.git(&["fsck", "--connectivity-only"]);
    }

    /// Whether the owner's ssh was ever started.
    pub(super) fn went_out(&self) -> bool {
        self.home().join("ssh.log").exists()
    }
}

#[test]
fn a_fetch_brings_what_the_remote_has_and_later_only_what_is_new() {
    let case = Case::following();
    let side = case.elsewhere("feat/x", "x.txt");
    let (left, place) = case.reaches("fetch");
    assert_eq!(left.unwrap().code, 0);
    let first = case.git(&["rev-parse", "main"]);
    assert_eq!(
        fs::read_to_string(place.join("refs")).unwrap(),
        format!(
            "all refs/remotes/origin/\n{side} refs/remotes/origin/feat/x\n{first} refs/remotes/origin/main\n"
        )
    );
    case.takes(&place);
    assert_eq!(case.git(&["rev-parse", "origin/feat/x"]), side);

    let (left, place) = case.reaches("fetch origin");
    assert_eq!(left.unwrap().code, 0);
    assert!(!place.join("pack-0").exists(), "nothing is new");

    let main = case.elsewhere("main", "m.txt");
    let (left, place) = case.reaches("pull --tags origin main");
    assert_eq!(left.unwrap().code, 0);
    let pack = fs::read(place.join("pack-0")).unwrap();
    assert_eq!(
        &pack[8..12],
        3_u32.to_be_bytes(),
        "a commit, a tree and a file"
    );
    case.takes(&place);
    assert_eq!(case.git(&["rev-parse", "origin/main"]), main);
    assert_eq!(
        case.git(&["rev-parse", "main"]),
        first,
        "the host merges nothing"
    );
}

#[test]
fn nothing_of_the_project_runs_or_steers_the_git_that_signs_in() {
    let case = Case::following();
    let ran = case.home().join("ran");
    let touch = format!("touch {}", ran.display());
    let hooks = case.project.join("hooks");
    fs::create_dir_all(&hooks).unwrap();
    for folder in [hooks.clone(), case.project.join(".git/hooks")] {
        for name in [
            "reference-transaction",
            "post-checkout",
            "pre-push",
            "pre-auto-gc",
        ] {
            fs::write(folder.join(name), format!("#!/bin/sh\n{touch}\n")).unwrap();
            fs::set_permissions(folder.join(name), fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    for (key, value) in [
        ("core.hooksPath", hooks.to_str().unwrap()),
        ("core.fsmonitor", &touch),
        ("core.pager", &touch),
        ("alias.fetch", &format!("!{touch}")),
        ("filter.x.clean", &touch),
        ("filter.x.smudge", &touch),
        ("submodule.recurse", "true"),
        ("fetch.recurseSubmodules", "true"),
        ("gc.auto", "1"),
    ] {
        case.git(&["config", key, value]);
    }
    case.write(".gitattributes", "* filter=x\n");
    case.write(
        ".gitmodules",
        "[submodule \"s\"]\n\tpath = s\n\turl = ext::sh -c x\n",
    );
    fs::create_dir_all(case.project.join(".git/remotes")).unwrap();
    fs::write(case.project.join(".git/remotes/origin"), "URL: ext::x\n").unwrap();
    case.elsewhere("side", "x.txt");

    let (left, _) = case.reaches("fetch --all");

    assert_eq!(left.unwrap().code, 0);
    assert!(!ran.exists());
    let env = fs::read_to_string(case.home().join("ssh.env")).unwrap();
    let project = case.project.to_str().unwrap();
    assert!(!env.contains(project), "{env}");
    assert!(!env.contains("CARGO") && !env.contains("NEXTEST"), "{env}");
    assert!(
        env.contains(&format!("/{COPIES}/")) && !env.contains(ADDRESS),
        "{env}"
    );
}

#[test]
fn a_remote_hears_no_name_the_editor_asked_for() {
    let case = Case::following();
    case.elsewhere("side", "x.txt");
    case.git(&[
        "-C",
        case.home().join("other").to_str().unwrap(),
        "tag",
        "far-tag",
    ]);
    let other = case.home().join("other");
    case.git(&[
        "-C",
        other.to_str().unwrap(),
        "push",
        "-q",
        "origin",
        "far-tag",
    ]);
    let (left, place) = case.reaches("fetch origin main");
    assert_eq!(left.unwrap().code, 0);
    let main = case.git(&["rev-parse", "main"]);
    assert_eq!(
        fs::read_to_string(place.join("refs")).unwrap(),
        format!("{main} refs/remotes/origin/main\n"),
        "no other branch, and no tag that leads to one"
    );
    let left = case.reaches("fetch origin told-secret").0.unwrap();
    assert_eq!(left.code, 128);
    assert_eq!(left.said, "fatal: couldn't find remote ref told-secret");
    let one = "+refs/heads/kept-secret:refs/remotes/origin/kept-secret";
    case.git(&["config", "remote.origin.fetch", one]);
    assert_eq!(case.reaches("fetch").0.unwrap().code, 128);
    let sent = fs::read(case.home().join("ssh.sent")).unwrap();
    let sent = String::from_utf8_lossy(&sent);
    assert!(sent.contains("ls-refs"), "{sent}");
    assert!(!sent.contains("secret") && !sent.contains("main"), "{sent}");
}

/// What is changed in a project, and the change.
type Changed<'c> = (&'c str, &'c dyn Fn(&Case));

#[test]
fn a_remote_that_is_not_what_the_projects_settings_say_is_never_reached() {
    let elsewhere = "ssh://git@elsewhere.invalid/x.git";
    let cases: [Changed; 7] = [
        ("an include", &|case| {
            let text = format!("[remote \"origin\"]\n\turl = {elsewhere}\n");
            case.write("more.config", text);
            case.git(&["config", "include.path", "../more.config"]);
        }),
        ("a rewriting", &|case| {
            case.git(&["config", &format!("url.{elsewhere}.insteadOf"), ADDRESS]);
        }),
        ("a program", &|case| {
            case.git(&["config", "remote.origin.uploadpack", "touch ran"]);
        }),
        ("an ssh of its own", &|case| {
            case.git(&["config", "core.sshCommand", "touch ran"]);
        }),
        ("a helper", &|case| {
            case.git(&["config", "remote.origin.url", "ext::sh -c touch% ran"]);
        }),
        ("a folder", &|case| {
            let far = case.far();
            case.git(&["config", "remote.origin.url", far.to_str().unwrap()]);
        }),
        ("none", &|case| {
            case.git(&["remote", "remove", "origin"]);
            fs::create_dir_all(case.project.join(".git/remotes")).unwrap();
            let text = format!("URL: {ADDRESS}\n");
            fs::write(case.project.join(".git/remotes/origin"), text).unwrap();
        }),
    ];
    for (what, change) in cases {
        let case = Case::following();
        change(&case);
        for line in ["fetch", "fetch origin", "pull"] {
            let (left, place) = case.reaches(line);
            left.expect_err(what);
            assert_eq!(fs::read_dir(place).unwrap().count(), 0);
        }
        assert!(!case.went_out(), "{what}");
        assert!(!case.project.join("ran").exists());
    }
}

#[test]
fn a_pull_only_takes_the_branch_the_current_one_follows() {
    let case = Case::following();
    case.git(&["remote", "add", "other", "ssh://git@other.invalid/x.git"]);
    for line in ["pull other main", "pull origin side", "pull other"] {
        let refused = case.reaches(line).0.expect_err(line);
        assert!(refused.contains("the current one follows"), "{refused}");
    }
    case.git(&["checkout", "-q", "-b", "new"]);
    let refused = case.reaches("pull").0.unwrap_err();
    assert!(refused.contains("no tracking information"), "{refused}");
    case.git(&["checkout", "-q", "--detach"]);
    let refused = case.reaches("pull").0.unwrap_err();
    assert_eq!(refused, "You are not currently on a branch.");
    assert!(!case.went_out());
}

#[test]
fn a_remote_that_says_no_is_heard_in_its_own_words() {
    let case = Case::following();
    fs::remove_dir_all(case.far()).unwrap();
    let (left, _) = case.reaches("fetch");
    let left = left.unwrap();
    assert_eq!(left.code, 128);
    assert!(
        left.said.contains("Could not read from remote repository"),
        "{}",
        left.said
    );
}

#[test]
fn a_fetch_that_is_stopped_ends_its_programs_and_the_next_one_is_whole() {
    let case = Case::following();
    let side = case.elsewhere("side", "x.txt");
    let pipe = pipe(&case, "waits");
    let began = case.home().join("began");
    let (left, _) = case.reaches_until("fetch", &|| began.exists());
    assert_eq!(left.unwrap_err(), "This was stopped before it was done.");
    assert!(!read_by_one(&pipe), "a program of the fetch still reads");

    fs::remove_file(&pipe).unwrap();
    let (left, place) = case.reaches("fetch");
    assert_eq!(left.unwrap().code, 0);
    case.takes(&place);
    assert_eq!(case.git(&["rev-parse", "origin/side"]), side);
}

/// Makes a pipe nobody writes to in the owner's home.
fn pipe(case: &Case, name: &str) -> PathBuf {
    let pipe = case.home().join(name);
    let made = Command::new("/usr/bin/mkfifo").arg(&pipe).status();
    assert!(made.unwrap().success());
    pipe
}

/// Whether some program still reads a pipe.
fn read_by_one(pipe: &Path) -> bool {
    let writing = rustix::fs::OFlags::WRONLY | rustix::fs::OFlags::NONBLOCK;
    rustix::fs::open(pipe, writing, rustix::fs::Mode::empty()).is_ok()
}

#[test]
fn a_remote_that_sends_too_much_is_ended_while_it_sends() {
    let case = Case::following();
    let mut much = vec![0_u8; 12 << 20];
    getrandom::fill(&mut much).unwrap();
    case.elsewhere("small", "x.txt");
    fs::write(case.home().join("other/much.bin"), much).unwrap();
    case.elsewhere("much", "y.txt");
    let stalls = pipe(&case, "stalls");
    let since = std::time::Instant::now();
    let late = || since.elapsed() > std::time::Duration::from_secs(60);
    let (left, place) = case.reaches_until("fetch", &late);
    let refused = left.unwrap_err();
    assert!(refused.contains("sent more than"), "{refused}");
    assert!(!read_by_one(&stalls), "a program of the fetch still reads");
    assert_eq!(fs::read_dir(place).unwrap().count(), 0);
    let copies = fs::read_dir(case.layout.state_root().join(COPIES)).unwrap();
    assert_eq!(copies.count(), 0, "nothing of it is kept");

    fs::remove_file(&stalls).unwrap();
    let refused = case.reaches("fetch").0.unwrap_err();
    assert!(refused.contains("sent more than"), "{refused}");
    case.git(&["-C", case.far().to_str().unwrap(), "branch", "-D", "much"]);
    case.git(&[
        "-C",
        case.far().to_str().unwrap(),
        "gc",
        "-q",
        "--prune=now",
    ]);
    assert_eq!(case.reaches("fetch").0.unwrap().code, 0);
}

#[test]
fn the_sign_in_settings_are_written_for_the_owner_alone() {
    let case = Case::following();
    assert_eq!(case.reaches("fetch").0.unwrap().code, 0);
    let listed = fs::read_to_string(case.home().join("ssh.config")).unwrap();
    assert!(listed.starts_with("-rw-------"), "{listed}");
}

#[test]
fn the_server_an_address_names_is_the_one_that_is_reached() {
    for (address, server) in [
        (ADDRESS, " git@far.invalid git-upload-pack "),
        (
            "ssh://far.invalid:2222/repo.git",
            " -p 2222 far.invalid git-upload-pack ",
        ),
        (
            "git@far.invalid:/repo.git",
            " git@far.invalid git-upload-pack ",
        ),
        ("far:/repo.git", " far git-upload-pack "),
    ] {
        let case = Case::following();
        case.git(&["config", "remote.origin.url", address]);
        case.allows(address);
        assert_eq!(case.reaches("fetch").0.unwrap().code, 0, "{address}");
        let log = fs::read_to_string(case.home().join("ssh.log")).unwrap();
        assert!(log.lines().all(|line| line.contains(server)), "{log}");
    }
}

#[test]
fn an_address_that_could_name_two_servers_reaches_none() {
    let case = Case::following();
    for address in [
        "ssh://git@elsewhere.invalid%2f.far.invalid/repo.git",
        "ssh://git%40elsewhere.invalid%2f@far.invalid/repo.git",
        "ssh://%66ar.invalid/repo.git",
        "ssh://git@far.invalid%20/repo.git",
        "ssh://[far.invalid]/repo.git",
        "ssh://git@[far.invalid]:22/repo.git",
        "ssh://[git@far.invalid:22]/repo.git",
        "ssh://git@[::1]/repo.git",
        "[git@far.invalid:22]:/repo.git",
        "git@[far.invalid]:/repo.git",
        "[far.invalid]:/repo.git",
        "ssh://f\u{e4}r.invalid/repo.git",
        "f\u{e4}r.invalid:/repo.git",
        "ssh://far\u{3002}invalid/repo.git",
        "ssh://git@far.invalid:22:33/repo.git",
        "ssh://git@far.invalid:/repo.git",
        "ssh://git@far.invalid:x/repo.git",
        "ssh://git@far.invalid:+22/repo.git",
        "ssh://git@far.invalid./repo.git",
        "ssh://a@elsewhere.invalid@far.invalid/repo.git",
        "ssh://git@far.invalid/\u{202e}repo.git",
        "https://far.invalid%2f.elsewhere.invalid/repo.git",
        "https://[far.invalid]/repo.git",
        "https://f\u{e4}r.invalid/repo.git",
    ] {
        case.git(&["config", "remote.origin.url", address]);
        for line in ["fetch", "push origin main"] {
            let refused = case.reaches(line).0.expect_err(address);
            assert!(
                refused.contains("which server it names"),
                "{address}: {refused}"
            );
        }
        assert!(!case.went_out(), "{address}");
    }
}

#[test]
fn the_owners_settings_from_a_place_an_agent_writes_are_not_used() {
    let case = Case::following();
    case.write("sign.config", "[core]\n\tsshCommand = touch ran\n");
    let own = case.project.join("sign.config");
    let other = case.home().join("other-project");
    fs::create_dir_all(other.join(".crazyagent")).unwrap();
    fs::copy(&own, other.join("sign.config")).unwrap();
    fs::create_dir_all(case.home().join("Other Project/.crazyagent")).unwrap();
    for more in [
        "[credential]\n\thelper = \"!'~/Other Project/helper' --all\"\n".to_owned(),
        "[http]\n\tcookieFile = ~/Other Project/cookies\n".to_owned(),
        format!("[include]\n\tpath = {}/sign.config\n", other.display()),
        format!(
            "[credential]\n\thelper = \"!'{}/helper' --all\"\n",
            other.display()
        ),
        format!("[include]\n\tpath = {}\n", own.display()),
        format!(
            "[credential]\n\thelper = {}/helper\n",
            case.project.display()
        ),
        format!(
            "[http]\n\tcookieFile = {}/cookies\n",
            case.project.display()
        ),
    ] {
        case.settings(&more);
        let there = match more.starts_with("[credential]") {
            true => "https://127.0.0.1:9/repo.git",
            false => ADDRESS,
        };
        case.git(&["config", "remote.origin.url", there]);
        let refused = case.reaches("fetch").0.unwrap_err();
        assert!(refused.contains("an agent may change it"), "{refused}");
    }
    assert!(!case.went_out());
    case.git(&["config", "remote.origin.url", ADDRESS]);

    let linked = case.home().join("linked.config");
    symlink(&own, &linked).unwrap();
    case.settings(&format!("[include]\n\tpath = {}\n", linked.display()));
    assert!(case.reaches("fetch").0.is_err());
    assert!(!case.went_out());
}

/// Whether one of the owner's settings is taken for `a.invalid` when agents write below `/home/o/projects`.
pub(super) fn taken(key: &str, value: &str) -> Result<(), String> {
    let found = Found {
        file: "/home/o/.gitconfig".into(),
        key: key.into(),
        value: Some(value.into()),
    };
    let sign_in = kept(vec![found], &trust())?;
    let fits = sign_in.fits(&address("https://a.invalid/x.git")?);
    assert!(fits.is_ok() || sign_in.config().is_empty());
    fits
}

/// The owner whose home is `/home/o` when agents write below `/home/o/projects`.
fn trust() -> Trust<'static> {
    Trust {
        theirs: vec!["/home/o/projects/p1".into()],
        open: Box::new(|step| step.at.starts_with("/home/o/projects")),
        home: "/home/o".into(),
        looked_in: Vec::new(),
        known: RefCell::default(),
        all_ssh: None,
    }
}

#[test]
fn a_setting_that_a_shell_leads_to_an_agents_file_is_not_used() {
    for value in [
        "sh \"$HOME/projects/p1/connect\"",
        "sh ${HOME}/projects/p1/connect",
        "$HOME\"/projects\"/p1/connect",
        "/home/o/pro'jects'/p1/connect",
        "ssh -i/home/o/projects/p1/key",
        "ssh -F~/projects/p1/config",
        "ssh -o \"ProxyCommand=nc -X 5 /home/o/projects/p1/connect\"",
        "env -C /home/o sh projects/p1/connect",
        "env -C ~ sh projects/p1/connect",
        "sh\t/home/o/projects/p1/connect",
    ] {
        for key in ["core.sshcommand", "credential.https://a.invalid.helper"] {
            let refused = taken(key, value).expect_err(value);
            assert!(refused.contains("an agent may change it"), "{refused}");
        }
    }
}

#[test]
fn a_setting_whose_paths_only_a_shell_can_say_is_not_used() {
    for value in [
        "sh $PLACE/connect",
        "sh $HOMES/connect",
        "sh ${HOME%/*}/o/projects/p1/connect",
        "sh $(cat place)/connect",
        "sh `cat place`/connect",
        "sh ~o/projects/p1/connect",
        "sh ~+/connect",
        "sh /home/o/My\\ Project/connect",
        "sh /home/o/pro*/p1/connect",
        "sh /home/o/{projects,x}/p1/connect",
        "cd /home/o; cd projects; ./connect",
        "sh ../../projects/p1/connect",
        "ssh -F../projects/p1/config",
        "ssh -o ProxyCommand=../connect",
        "sh /home/o/x/.\"\"./projects/p1/connect",
        "sh /home/o/..",
        "!f() { sh connect; }; f",
        "sh \"connect",
        "sh /home/o/my\u{a0}projects/p1/connect",
        "sh /home/o/my\u{2003}projects/p1/connect",
        "sh\u{b}/home/o/connect",
        "sh /home/o/\u{1}/connect",
    ] {
        for key in ["core.sshcommand", "credential.helper"] {
            let refused = taken(key, value).expect_err(value);
            assert!(refused.contains("one plain command"), "{refused}");
        }
    }
    let refused = taken("http.cookiefile", "~o/projects/p1/cookies").unwrap_err();
    assert!(refused.contains("one plain command or path"), "{refused}");
}

#[test]
fn the_owners_usual_sign_in_settings_are_used() {
    for (key, value) in [
        ("core.sshcommand", "ssh -i ~/.ssh/key -o IdentitiesOnly=yes"),
        (
            "core.sshcommand",
            "ssh -F \"$HOME/.ssh/config\" 2>/dev/null",
        ),
        ("core.sshcommand", "ssh -o ProxyJump=o@a.invalid:22"),
        ("core.sshcommand", "ssh -i /home/o/.ssh/key..backup"),
        ("core.sshcommand", "ssh -i ~/.ssh/..key -F ~/a...b/c"),
        ("credential.helper", ""),
        ("credential.helper", "osxkeychain"),
        ("credential.helper", "cache --timeout=3600"),
        ("credential.helper", "store --file ~/.git-credentials"),
        (
            "credential.helper",
            "!/opt/homebrew/bin/gh auth git-credential",
        ),
        ("credential.helper", "!aws codecommit credential-helper $@"),
        ("credential.https://a.invalid/~o/x.username", "o"),
        ("http.cookiefile", "~/.cookies"),
        ("http.extraheader", "X: $(a) `b` {c}; ~d"),
        ("http.extraheader", "~d: /home/o/projects/p2"),
        ("http.useragent", "~owner-agent"),
        ("http.https://a.invalid/.useragent", "~owner-agent"),
        ("url.git@a.invalid:.insteadof", "https://a.invalid/~o/"),
    ] {
        taken(key, value).expect(value);
    }
}

#[test]
fn the_owners_settings_for_a_folder_of_projects_count() {
    let case = Case::following();
    let ssh = case.home().join("ssh");
    let sign = format!("[core]\n\tsshCommand = {} --work\n", ssh.display());
    fs::write(case.home().join("work.config"), sign).unwrap();
    let above = case.project.parent().unwrap().display().to_string();
    let more = format!("[includeIf \"gitdir:{above}/\"]\n\tpath = ~/work.config\n");
    case.settings(&more);
    assert_eq!(case.reaches("fetch").0.unwrap().code, 0);
    let log = fs::read_to_string(case.home().join("ssh.log")).unwrap();
    assert!(log.starts_with("--work"), "{log}");

    let one = |key: &str| Found {
        file: "/home/o/.gitconfig".into(),
        key: key.into(),
        value: Some("~/x".into()),
    };
    let found = [
        one("includeif.gitdir:~/work/.path"),
        one("includeif.gitdir/i:/HOME/o/Work/.path"),
        one("includeif.gitdir:/elsewhere/.path"),
        one("includeif.onbranch:main.path"),
        one("includeif.gitdir:work/.path"),
    ];
    let git = Path::new("/home/o/work/p/.git");
    let files = added_for(&found, git, Path::new("/home/o"));
    assert_eq!(
        files,
        [PathBuf::from("/home/o/x"), PathBuf::from("/home/o/x")]
    );
}

#[test]
fn an_address_is_followed_where_the_owners_settings_lead() {
    let one = |key: &str, value: &str| Found {
        file: "/home/o/.gitconfig".into(),
        key: key.into(),
        value: Some(value.into()),
    };
    let found = vec![
        one("user.name", "o"),
        one("url.git@a.invalid:.insteadof", "https://a.invalid/"),
        one("url.ssh://b.invalid/.insteadof", "https://a.invalid/b/"),
        one(
            "url.ssh://push.invalid/.pushinsteadof",
            "https://a.invalid/",
        ),
        one("http.extraheader", "a \"b\"\\\tc\nd"),
    ];
    let signs = kept(found, &trust()).unwrap();
    assert_eq!(
        signs.leads("https://a.invalid/x", false, false),
        "git@a.invalid:x"
    );
    assert_eq!(
        signs.leads("https://a.invalid/b/x", false, false),
        "ssh://b.invalid/x"
    );
    assert_eq!(
        signs.leads("https://a.invalid/x", true, false),
        "ssh://push.invalid/x"
    );
    assert_eq!(
        signs.leads("https://a.invalid/x", true, true),
        "git@a.invalid:x"
    );
    assert_eq!(
        signs.leads("https://c.invalid/x", true, false),
        "https://c.invalid/x"
    );
    assert_eq!(
        signs.config(),
        "[http]\n\textraheader = \"a \\\"b\\\"\\\\\\tc\\nd\"\n"
    );
}

#[test]
fn what_git_says_reaches_the_editor_without_a_sign_in() {
    let said = "fatal: unable to access 'https://o:secret@far.invalid/x/': no\r\n\u{1b}[31mred\n";
    assert_eq!(
        shown(said),
        "fatal: unable to access 'https://far.invalid/x/': no\n[31mred"
    );
    assert_eq!(
        shown("to 'ssh://git:secret@far.invalid/x'"),
        "to 'ssh://git@far.invalid/x'"
    );
    assert_eq!(shown("10%\r20%\rdone\n"), "done");
}
