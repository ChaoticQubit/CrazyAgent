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
use super::{Cli, GitRemote, Limits, Setup, drain, host_git};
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

    let words = host_git().expect("this computer has a git");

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
