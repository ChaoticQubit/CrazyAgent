use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use kernel_security::error::StoreError;
use kernel_security::secret::SecretString;
use kernel_security::secrets::{Handles, Scopes, Secrets};
use kernel_security::store::{SecretRef, Store, reference};
use sdk::Refusal;
use sdk::generated::git_remote::Provide as _;
use sdk::generated::secrets::Secret;

use super::clone::sweep;
use super::{Cli, GitRemote, Limits, Setup, drain, git_in};
use crate::layout::{HostLayout, LayoutScope};
use crate::sdk_install::{Installs, Task};

#[path = "git_remote_tests/push_tests.rs"]
mod push;

/// A secret store that holds what was last put and builds no git helper.
#[derive(Default)]
struct Items(Mutex<Vec<(SecretRef, Vec<u8>)>>);

impl Store for Items {
    fn put(
        &self,
        service: &str,
        name: &str,
        secret: &SecretString,
    ) -> Result<SecretRef, StoreError> {
        let found = reference(service, name)?;
        let bytes = secret.expose().as_bytes().to_vec();
        self.0.lock().unwrap().push((found.clone(), bytes));
        Ok(found)
    }

    fn get(&self, found: &SecretRef) -> Result<SecretString, StoreError> {
        let items = self.0.lock().unwrap();
        let held = items.iter().rev().find(|(at, _)| at == found);
        held.map_or_else(
            || Err(StoreError::code("credential_missing")),
            |(_, bytes)| SecretString::stored(bytes.clone()),
        )
    }

    fn delete(&self, found: &SecretRef) -> Result<(), StoreError> {
        self.0.lock().unwrap().retain(|(at, _)| at != found);
        Ok(())
    }

    fn git_credential_helper(&self, _: &SecretRef, _: &str) -> Result<String, StoreError> {
        unreachable!("these rows run no git")
    }
}

struct Rig {
    _dir: tempfile::TempDir,
    root: PathBuf,
    items: Items,
    scopes: Scopes,
    handles: Mutex<Handles>,
    installs: Installs,
}

impl Rig {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::create_dir(root.join("projects")).unwrap();
        Self {
            _dir: dir,
            root,
            items: Items::default(),
            scopes: Scopes::new(&[("github", "github")]).unwrap(),
            handles: Mutex::new(Handles::new()),
            installs: Installs::default(),
        }
    }

    fn secrets(&self) -> Secrets<'_> {
        Secrets::for_request(
            &self.items,
            "dev.crazyagent.unit",
            &self.scopes,
            &self.handles,
            None,
        )
    }

    fn setup(&self, cli: Cli) -> Setup {
        Setup {
            web: url::Url::parse("https://github.com/").unwrap(),
            git: Box::new(|| panic!("git was reached")),
            home: Some(self.root.join("projects")),
            records: self.root.join("records"),
            pushes: self.root.join("pushes"),
            limits: Limits::default(),
            cli,
            on: true,
        }
    }

    fn refused(&self, setup: Setup, owner: &str, name: &str) -> String {
        let secrets = self.secrets();
        let stopping = || false;
        let remote = GitRemote::new(&secrets, setup, &self.installs, &stopping);
        let token = Secret::from_kernel(1);
        match remote.clone("github", owner.to_owned(), name.to_owned(), token) {
            Err(Refusal::Failed { code }) => code,
            other => panic!("{other:?}"),
        }
    }

    fn keep_cli_token(&self, cli: Cli) -> bool {
        let secrets = self.secrets();
        let stopping = || false;
        let remote = GitRemote::new(&secrets, self.setup(cli), &self.installs, &stopping);
        remote.keep_cli_token("github").unwrap()
    }

    fn script(&self, body: &str) -> PathBuf {
        let path = self.root.join("gh");
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        path
    }
}

#[test]
fn a_name_that_could_leave_the_projects_folder_is_refused_before_any_git() {
    let rig = Rig::new();
    let long = "n".repeat(101);
    for name in [
        "", ".", "..", ".b", "-b", "b/c", "b\\c", "b.git", "b.", "b c", "b\n", "é", &long,
    ] {
        for (owner, name) in [("a", name), (name, "b")] {
            let code = rig.refused(rig.setup(Cli::none()), owner, name);
            assert_eq!(code, "github_repo_name_invalid", "{owner:?}/{name:?}");
        }
    }
}

#[test]
fn a_taken_name_is_refused_before_any_git_and_left_as_it_was() {
    let rig = Rig::new();
    let home = rig.root.join("projects");
    std::fs::write(home.join("file"), "kept").unwrap();
    std::fs::create_dir(home.join("empty")).unwrap();
    symlink(rig.root.join("nowhere"), home.join("link")).unwrap();
    for name in ["file", "empty", "link"] {
        let code = rig.refused(rig.setup(Cli::none()), "a", name);
        assert_eq!(code, "clone_destination_exists", "{name}");
    }
    assert_eq!(std::fs::read(home.join("file")).unwrap(), b"kept");
    assert!(std::fs::read_link(home.join("link")).is_ok());
    assert!(!rig.root.join("nowhere").exists());
    assert!(!rig.root.join("records").exists());
}

#[test]
fn a_clone_needs_a_projects_folder_and_a_host_that_has_it_on() {
    let rig = Rig::new();
    let mut setup = rig.setup(Cli::none());
    setup.home = None;
    assert_eq!(rig.refused(setup, "a", "b"), "projects_home_unset");

    symlink(rig.root.join("projects"), rig.root.join("linked")).unwrap();
    let mut setup = rig.setup(Cli::none());
    setup.home = Some(rig.root.join("linked"));
    assert_eq!(rig.refused(setup, "a", "b"), "projects_home_missing");

    let mut setup = rig.setup(Cli::none());
    setup.on = false;
    assert_eq!(rig.refused(setup, "a", "b"), "github_clone_unsupported");
}

#[test]
#[should_panic(expected = "only over https")]
fn a_plain_http_address_off_this_computer_is_never_built() {
    let rig = Rig::new();
    let mut setup = rig.setup(Cli::none());
    setup.web = url::Url::parse("http://github.com/").unwrap();
    let secrets = rig.secrets();
    GitRemote::new(&secrets, setup, &rig.installs, &|| false);
}

#[test]
fn a_start_removes_only_the_folders_a_clone_recorded() {
    let rig = Rig::new();
    let home = rig.root.join("projects");
    let records = rig.root.join("records");
    std::fs::create_dir(&records).unwrap();
    let record = |id: &str, path: &Path| {
        std::fs::write(records.join(id), path.to_str().unwrap()).unwrap();
    };
    let folder = |name: &str| {
        let path = home.join(name);
        std::fs::create_dir_all(path.join("repo")).unwrap();
        path
    };
    let left = folder(".crazyagent-cloning-00aa");
    record("00aa", &left);
    let planted = folder(".crazyagent-cloning-ffff");
    let mine = folder("mine");
    record("11bb", &mine);
    let linked = home.join(".crazyagent-cloning-22cc");
    symlink(&mine, &linked).unwrap();
    record("22cc", &linked);
    let placing = records.with_extension("placing");
    let unrenamed = format!("clone.1\0{}\0{}", mine.display(), mine.display());
    std::fs::write(&placing, unrenamed).unwrap();

    sweep(&records);

    assert!(!placing.exists(), "a clone never renamed is not in place");

    assert!(!left.exists());
    assert!(planted.join("repo").is_dir());
    assert!(mine.join("repo").is_dir());
    assert!(std::fs::read_link(&linked).is_ok());
    assert_eq!(std::fs::read_dir(&records).unwrap().count(), 0);
}

#[test]
fn the_cli_token_is_kept_for_github_only_and_gh_gets_only_what_it_was_given() {
    let rig = Rig::new();
    let seen = rig.root.join("seen");
    let gh = rig.script(&format!(
        "{{ echo \"$*\"; /usr/bin/env; }} > '{}'; echo gho_FromTheCli",
        seen.display()
    ));
    let env = vec![("GH_CONFIG_DIR", rig.root.clone().into_os_string())];

    assert!(rig.keep_cli_token(Cli::at(vec![gh], env)));

    let shown = std::fs::read_to_string(&seen).unwrap();
    let mut names: Vec<&str> = shown
        .lines()
        .skip(1)
        .filter_map(|line| line.split_once('=').map(|(name, _)| name))
        .filter(|name| !["PWD", "SHLVL", "_", "OLDPWD"].contains(name))
        .collect();
    names.sort_unstable();
    assert_eq!(names, ["GH_CONFIG_DIR", "PATH"]);
    assert_eq!(
        shown.lines().next(),
        Some("auth token --hostname github.com")
    );
    let secrets = rig.secrets();
    let id = secrets.find("github", "token").unwrap().expect("kept");
    for host in ["github.com", "api.github.com"] {
        let value = secrets.value("github", id, host).unwrap();
        assert_eq!(value.expose(), "gho_FromTheCli");
    }
    assert!(secrets.value("github", id, "example.com").is_err());
}

#[test]
fn a_cli_that_a_link_leads_into_a_project_is_not_started() {
    use crate::layout::{HostLayout, LayoutScope};
    let rig = Rig::new();
    let home = rig.root.join("home");
    std::fs::create_dir(&home).unwrap();
    let layout = HostLayout::from_env(|name| {
        ["HOME", "LOCALAPPDATA"]
            .contains(&name)
            .then(|| home.clone().into_os_string())
    })
    .unwrap();
    layout.prepare().unwrap();
    let _scope = LayoutScope::enter(&layout);
    let project = rig.root.join("projects/p1");
    std::fs::create_dir_all(project.join(".crazyagent")).unwrap();
    let ran = rig.root.join("ran");
    let gh = rig.script(&format!(": > '{}'; echo gho_FromTheCli", ran.display()));
    let (theirs, own) = (project.join("gh"), rig.root.join("tools/gh"));
    std::fs::create_dir(rig.root.join("tools")).unwrap();
    std::fs::copy(&gh, &theirs).unwrap();
    std::fs::rename(&gh, &own).unwrap();

    symlink(&theirs, &gh).unwrap();
    assert!(!rig.keep_cli_token(Cli::at(vec![gh.clone()], Vec::new()).checked()));
    assert!(!ran.exists());

    std::fs::remove_file(&gh).unwrap();
    symlink(&own, &gh).unwrap();
    assert!(rig.keep_cli_token(Cli::at(vec![gh], Vec::new()).checked()));
}

#[test]
fn a_cli_that_is_missing_signed_out_or_noisy_keeps_nothing() {
    let rig = Rig::new();
    assert!(!rig.keep_cli_token(Cli::none()));
    for body in [
        "echo gho_x; exit 1",
        "true",
        "echo 'two words'",
        "/usr/bin/yes a | /usr/bin/head -c 100000",
    ] {
        let gh = rig.script(body);
        assert!(!rig.keep_cli_token(Cli::at(vec![gh], Vec::new())), "{body}");
    }
    assert!(rig.items.0.lock().unwrap().is_empty());
}

#[test]
fn a_host_that_has_cloning_off_takes_no_cli_token() {
    let rig = Rig::new();
    let gh = rig.script("echo gho_FromTheCli");
    let secrets = rig.secrets();
    let stopping = || false;
    let mut setup = rig.setup(Cli::at(vec![gh], Vec::new()));
    setup.on = false;
    let remote = GitRemote::new(&secrets, setup, &rig.installs, &stopping);

    assert!(!remote.keep_cli_token("github").unwrap());
    assert!(rig.items.0.lock().unwrap().is_empty());
}

#[test]
fn the_git_the_host_finds_starts() {
    let rig = Rig::new();
    let layout = HostLayout::from_env(|name| {
        ["HOME", "LOCALAPPDATA"]
            .contains(&name)
            .then(|| rig.root.clone().into_os_string())
    })
    .expect("the fixture layout resolves");
    layout.prepare().expect("prepared");
    let _scope = LayoutScope::enter(&layout);

    let seed = crate::layout::host_finding_seed(&layout);
    let folders = match std::env::var_os("ProgramFiles") {
        Some(files) if cfg!(windows) => vec![std::path::Path::new(&files).join("Git").join("cmd")],
        _ => vec!["/usr/bin".into(), "/bin".into()],
    };
    let places = kernel_processes::finding::Places::new(folders, None, seed);

    let words = git_in(&places).expect("this computer has a git");

    let mut command = std::process::Command::new(&words[0]);
    command.args(&words[1..]).arg("--version").env_clear();
    let ran = kernel_processes::spawn_gate::collected(&mut command).unwrap();
    assert!(ran.stdout.starts_with(b"git version "), "{words:?}");
}

#[test]
fn a_stop_waits_for_the_counted_work_to_end() {
    let installs = Installs::default();
    let running = installs.begin(Task::Clones).expect("counted");
    let (done, drained) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            drain(&installs);
            done.send(()).unwrap();
        });
        let early = drained.recv_timeout(std::time::Duration::from_millis(200));
        assert!(early.is_err(), "drained while work ran");
        drop(running);
        drained
            .recv_timeout(std::time::Duration::from_secs(4))
            .expect("drained once the work ended");
    });
}

/// A program leading a process group of its own, ended when dropped.
struct Left(std::process::Child);

impl Left {
    fn start(script: &str) -> Self {
        let mut command = std::process::Command::new("/bin/sh");
        command.args(["-c", script]);
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        Self(kernel_processes::spawn_gate::spawn(&mut command).unwrap())
    }

    fn running(&mut self) -> bool {
        self.0.try_wait().unwrap().is_none()
    }
}

impl Drop for Left {
    fn drop(&mut self) {
        let group = i32::try_from(self.0.id()).unwrap();
        let group = rustix::process::Pid::from_raw(group).unwrap();
        let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
        let _ = self.0.wait();
    }
}

/// Records an unfinished clone whose git led `group`, started at `started`.
fn recorded(rig: &Rig, id: &str, group: u32, started: &str) -> PathBuf {
    let records = rig.root.join("records");
    std::fs::create_dir_all(&records).unwrap();
    let folder = rig.root.join(format!("projects/.crazyagent-cloning-{id}"));
    std::fs::create_dir(&folder).unwrap();
    let text = format!("{}\0{group}\0{started}", folder.display());
    std::fs::write(records.join(id), text).unwrap();
    folder
}

#[test]
fn a_start_ends_the_git_a_dead_host_left_and_then_removes_its_folder() {
    let rig = Rig::new();
    let mut left = Left::start("sleep 30 & wait");
    let started = super::command::started(left.0.id()).unwrap();
    let folder = recorded(&rig, "00000000000000aa", left.0.id(), &started);
    sweep(&rig.root.join("records"));
    assert!(!left.running(), "the recorded group outlived the start");
    assert!(!folder.exists());
    assert!(!rig.root.join("records/00000000000000aa").exists());
}

#[test]
fn a_start_ends_no_group_that_only_has_the_recorded_number() {
    let rig = Rig::new();
    let mut other = Left::start("exec sleep 30");
    let folder = recorded(
        &rig,
        "00000000000000bb",
        other.0.id(),
        "Mon Jan  1 00:00:00 2001",
    );
    sweep(&rig.root.join("records"));
    assert!(other.running(), "a group with another start was ended");
    assert!(!folder.exists());
}

#[test]
fn a_clone_being_measured_is_given_up_when_the_host_stops() {
    let rig = Rig::new();
    std::fs::write(rig.root.join("projects/file"), "x").unwrap();
    let limits = Limits::default();
    let folder = rig.root.join("projects");
    let stopped = super::clone::oversize(&folder, limits, &|| Some("github_clone_stopped"));
    assert_eq!(stopped, Some("github_clone_stopped"));
    assert_eq!(super::clone::oversize(&folder, limits, &|| None), None);
}

fn said(command: &std::process::Command) -> Vec<String> {
    command
        .get_args()
        .map(|word| word.to_string_lossy().into_owned())
        .collect()
}

#[test]
fn git_runs_with_nothing_of_the_users_and_reaches_only_its_one_protocol() {
    let rig = Rig::new();
    let home = rig.root.join("home");
    let words = ["/usr/bin/env".into(), "first".into()];
    let mut git = super::command::git(&words, &home, "https");
    assert_eq!(git.get_program(), "/usr/bin/env");
    assert_eq!(said(&git), ["first"]);
    assert_eq!(git.get_current_dir(), Some(home.as_path()));
    let mut set: std::collections::BTreeMap<String, String> = git
        .get_envs()
        .filter_map(|(name, value)| {
            Some((
                name.to_string_lossy().into_owned(),
                value?.to_string_lossy().into_owned(),
            ))
        })
        .collect();
    for bus in ["DBUS_SESSION_BUS_ADDRESS", "XDG_RUNTIME_DIR"] {
        set.remove(bus);
    }
    let at = |path: &Path| path.to_str().unwrap().to_owned();
    let want: std::collections::BTreeMap<String, String> = [
        ("HOME", at(&home)),
        ("XDG_CONFIG_HOME", at(&home)),
        ("GIT_CONFIG_GLOBAL", at(&home.join("gitconfig"))),
        ("GIT_CONFIG_NOSYSTEM", "1".to_owned()),
        ("GIT_ATTR_NOSYSTEM", "1".to_owned()),
        ("GIT_TERMINAL_PROMPT", "0".to_owned()),
        ("GIT_NO_LAZY_FETCH", "1".to_owned()),
        ("GIT_ASKPASS", String::new()),
        ("GIT_ALLOW_PROTOCOL", "https".to_owned()),
        ("PATH", "/usr/bin:/bin".to_owned()),
    ]
    .into_iter()
    .map(|(name, value)| (name.to_owned(), value))
    .collect();
    assert_eq!(set, want);
    super::command::reach(&mut git, "!helper", &home.join("none"), "https");
    let settings = [
        format!("core.hooksPath={}", at(&home.join("none"))),
        "credential.helper=".to_owned(),
        "credential.helper=!helper".to_owned(),
        "credential.interactive=never".to_owned(),
        "core.fsmonitor=false".to_owned(),
        "core.pager=cat".to_owned(),
        "core.askPass=".to_owned(),
        "submodule.recurse=false".to_owned(),
        "protocol.allow=never".to_owned(),
        "protocol.https.allow=always".to_owned(),
        "http.followRedirects=false".to_owned(),
    ];
    let mut want = vec!["first".to_owned()];
    for setting in settings {
        want.extend(["-c".to_owned(), setting]);
    }
    assert_eq!(said(&git), want);
}

#[test]
fn a_started_program_leads_its_own_group_which_is_ended_with_it() {
    let rig = Rig::new();
    let marker = rig.root.join("late");
    let mut shell = std::process::Command::new("/bin/sh");
    let script = "read x; echo \"in $?\"; echo err >&2; (/bin/sleep 1; : > \"$1\") & exit 3";
    shell
        .args(["-c", script, "sh"])
        .arg(&marker)
        .stdout(std::process::Stdio::piped());
    let mut child = super::command::start(&mut shell).unwrap();
    let group = rustix::process::Pid::from_raw(i32::try_from(child.id()).unwrap()).unwrap();
    assert_eq!(rustix::process::getpgid(Some(group)).unwrap(), group);
    assert!(child.stderr.is_none() && child.stdin.is_none());
    let mut told = child.stdout.take().unwrap();
    let status = super::command::wait(child, "failed", || None).unwrap();
    assert_eq!(status.code(), Some(3));
    let mut said = String::new();
    std::io::Read::read_to_string(&mut told, &mut said).unwrap();
    assert_eq!(said, "in 1\n");
    assert!(!marker.exists(), "the group outlived its leader");
}

#[test]
fn only_a_plain_owner_or_name_passes() {
    use super::clone::plain;
    for good in ["a", "A.b_c-9", &"x".repeat(100), "a..b", "git", "a.gitx"] {
        assert!(plain(good), "{good}");
    }
    let long = "x".repeat(101);
    for bad in [
        "", ".a", "-a", "a.", "a.git", "a/b", "a b", "é", "a\0", &long,
    ] {
        assert!(!plain(bad), "{bad:?}");
    }
}

#[test]
fn a_cloned_config_holds_the_one_address_and_no_credential_key() {
    let rig = Rig::new();
    let git = vec![std::ffi::OsString::from("/usr/bin/git")];
    let home = rig.root.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let config = rig.root.join("config");
    let address = url::Url::parse("https://github.com/o/n.git").unwrap();
    let origin = "[remote \"origin\"]\n\turl = https://github.com/o/n.git\n";
    let verify = |text: &str| {
        std::fs::write(&config, text).unwrap();
        super::clone::verify_config(&git, &home, &config, &address)
    };
    let failed = Err("github_clone_failed");
    assert_eq!(verify(origin), Ok(()));
    assert_eq!(verify(&format!("{origin}[core]\n\tbare\n")), Ok(()));
    assert_eq!(verify(""), failed);
    assert_eq!(verify(&format!("{origin}{origin}")), failed);
    assert_eq!(verify(&origin.replace("/n.git", "/m.git")), failed);
    assert_eq!(
        verify(&format!("{origin}[Credential]\n\thelper = x\n")),
        failed
    );
    assert_eq!(
        verify(&format!("{origin}[credential \"u\"]\n\tname = x\n")),
        failed
    );
    assert_eq!(
        verify(&format!("{origin}[remote \"origin\"]\n\turl\n")),
        failed
    );
    assert_eq!(verify(&format!("{origin}[broken\n")), failed);
    assert_eq!(
        verify(&format!("{origin}{}", "#\n".repeat(33 << 10))),
        failed
    );
    let elsewhere = rig.root.join("real");
    std::fs::rename(&config, &elsewhere).unwrap();
    std::fs::write(&elsewhere, origin).unwrap();
    symlink(&elsewhere, &config).unwrap();
    assert_eq!(
        super::clone::verify_config(&git, &home, &config, &address),
        failed
    );
}

#[test]
fn a_folder_is_measured_by_its_files_and_their_bytes_without_following_links() {
    let rig = Rig::new();
    let folder = rig.root.join("measured");
    std::fs::create_dir_all(folder.join("in")).unwrap();
    std::fs::write(folder.join("in/a"), [0_u8; 10]).unwrap();
    symlink(&rig.root, folder.join("out")).unwrap();
    let link = std::fs::symlink_metadata(folder.join("out")).unwrap().len();
    let measured = |bytes: u64, files: u64| {
        let limits = Limits {
            bytes,
            files,
            ..Limits::default()
        };
        super::clone::oversize(&folder, limits, &|| None)
    };
    assert_eq!(measured(10 + link, 3), None);
    assert_eq!(measured(9 + link, 3), Some("github_clone_too_large"));
    assert_eq!(measured(10 + link, 2), Some("github_clone_too_large"));
}

#[test]
fn a_private_folder_is_the_users_alone_and_never_one_that_is_there() {
    let rig = Rig::new();
    let folder = rig.root.join("private");
    super::clone::private_folder(&folder).unwrap();
    let mode = std::fs::metadata(&folder).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700);
    assert!(super::clone::private_folder(&folder).is_err());
    assert!(super::clone::private_folder(&rig.root.join("no/such")).is_err());
}

#[test]
fn a_finished_clone_replaces_nothing() {
    let rig = Rig::new();
    let (from, to) = (rig.root.join("from"), rig.root.join("to"));
    std::fs::create_dir(&from).unwrap();
    std::fs::create_dir(&to).unwrap();
    assert_eq!(
        super::clone::place(&from, &to),
        Err("clone_destination_exists")
    );
    let gone = rig.root.join("gone");
    let free = rig.root.join("free");
    assert_eq!(
        super::clone::place(&gone, &free),
        Err("github_clone_failed")
    );
    assert_eq!(super::clone::place(&from, &free), Ok(()));
}
