use super::control::{answering, end_process};
#[cfg(unix)]
use super::refuse_other_link;
use super::{Control, Engine, act, may_run, program_for};
use crate::layout::HostLayout;
use crate::sdk_service::{HOOKS, Manager, OsManager, host_service};
use crate::start_checks::RunBy;
use kernel_common::Platform;
use kernel_processes::service::{Service, ServiceError, Status, write_definition};
use sha2::{Digest, Sha256};
use std::cell::{Cell, RefCell};
use std::path::Path;

/// A service manager and an engine that do what they are asked to in memory and touch nothing.
#[derive(Default)]
struct Played {
    asked: RefCell<Vec<(&'static str, String)>>,
    running: Cell<bool>,
    engine: RefCell<Option<Engine>>,
    /// The manager takes each request and nothing comes of it.
    idle: bool,
    /// How many more looks an engine that no longer answers holds the data folder for.
    leaving: Cell<usize>,
    /// The program ends as soon as the manager has started it.
    dies: bool,
}

const SERVICE_PID: u32 = 41;
const APP_PID: u32 = 77;

impl Played {
    fn serving(work: u64) -> Self {
        let played = Self::default();
        played.run(SERVICE_PID, work);
        played.running.set(true);
        played
    }

    fn beside_the_app(work: u64) -> Self {
        let played = Self::default();
        played.run(APP_PID, work);
        played
    }

    fn run(&self, pid: u32, work: u64) {
        *self.engine.borrow_mut() = Some(Engine {
            pid: Some(pid),
            work: Some(work),
        });
    }

    fn note(&self, what: &'static str, service: &Service) {
        self.asked.borrow_mut().push((what, service.name.clone()));
    }

    fn serves(&self, runs: bool) {
        if self.idle {
            return;
        }
        if runs && self.dies {
            return self.running.set(true);
        }
        if runs && self.leaving.get() > 0 {
            return;
        }
        if runs && self.engine.borrow().is_none() {
            self.run(SERVICE_PID, 0);
        }
        if !runs && self.running.get() {
            *self.engine.borrow_mut() = None;
        }
        self.running.set(runs);
    }

    /// What was changed, the questions left out.
    fn did(&self) -> Vec<&'static str> {
        self.asked.borrow().iter().map(|(word, _)| *word).collect()
    }
}

impl Manager for Played {
    fn status(&self, service: &Service) -> Result<Status, ServiceError> {
        Ok(Status {
            installed: service.definition.is_file(),
            running: self.running.get(),
            pid: self.running.get().then_some(SERVICE_PID),
        })
    }

    fn install(&self, service: &Service) -> Result<(), ServiceError> {
        self.note("install", service);
        installed(service);
        self.serves(true);
        Ok(())
    }

    fn refuse(&self, _: &Service) {}
}

impl Control for Played {
    fn uninstall(&self, service: &Service) -> Result<(), ServiceError> {
        self.note("uninstall", service);
        if !self.idle && service.definition.is_file() {
            std::fs::remove_file(&service.definition).unwrap();
        }
        self.serves(false);
        Ok(())
    }

    fn start(&self, service: &Service) -> Result<(), ServiceError> {
        self.note("start", service);
        self.serves(true);
        Ok(())
    }

    fn stop(&self, service: &Service) -> Result<(), ServiceError> {
        self.note("stop", service);
        self.serves(false);
        Ok(())
    }

    fn engine(&self, _: &Service) -> Option<Engine> {
        self.engine.borrow().clone()
    }

    fn held(&self, _: &Service) -> bool {
        let left = self.leaving.get();
        self.leaving.set(left.saturating_sub(1));
        left > 0 || self.engine.borrow().is_some()
    }

    fn end(&self, service: &Service, engine: &Engine) -> Result<(), ServiceError> {
        assert_eq!(engine.pid, Some(APP_PID), "only an engine the app started");
        self.note("end", service);
        *self.engine.borrow_mut() = None;
        Ok(())
    }

    fn pause(&self) {}
}

/// A folder for the row's program that no other user can change: beside the test binary, or
/// on Windows, where others may write to the checkout's disk, in the user's temp folder.
fn own_folder() -> tempfile::TempDir {
    if cfg!(windows) {
        return tempfile::tempdir().unwrap();
    }
    let beside = std::env::current_exe().unwrap();
    tempfile::tempdir_in(beside.parent().unwrap()).unwrap()
}

/// This app's service with its definition moved into a folder of the row's own.
fn service() -> (tempfile::TempDir, Service) {
    service_in(own_folder())
}

fn service_in(folder: tempfile::TempDir) -> (tempfile::TempDir, Service) {
    let program = folder.path().join("crazyagent-host");
    std::fs::write(&program, "").unwrap();
    let mut service = host_service(program, &folder.path().join("state")).unwrap();
    service.definition = folder.path().join("definition");
    (folder, service)
}

fn installed(service: &Service) {
    let text = service.definition_text().unwrap();
    write_definition(&service.definition, &text, Platform::CURRENT).unwrap();
}

/// The service with a definition that another program of the same data folder wrote.
fn installed_by(service: &Service, program: &Path) {
    let other = Service {
        executable: program.to_path_buf(),
        ..service.clone()
    };
    installed(&other);
}

fn says(said: &str, parts: &[&str]) {
    for part in parts {
        assert!(said.contains(part), "{part:?} in {said:?}");
    }
}

#[test]
fn with_nothing_installed_and_nothing_running_no_word_says_it_did_something() {
    let (_folder, service) = service();
    let played = Played::default();
    for word in ["start", "stop", "uninstall"] {
        let said = act(word, false, &service, &played).unwrap();
        says(&said, &["not installed", "nothing was"]);
        for done in ["Started", "Stopped", "Removed"] {
            assert!(!said.contains(done), "{word}: {said}");
        }
    }
    assert!(!played.did().contains(&"start"));
}

#[test]
fn each_word_does_what_it_says_to_this_apps_service_alone() {
    let (_folder, service) = service();
    let played = Played::default();
    for (word, says_so) in [
        ("install", "Installed"),
        ("stop", "Stopped"),
        ("start", "Started"),
        ("uninstall", "Removed"),
    ] {
        let said = act(word, false, &service, &played).unwrap();
        says(&said, &[says_so, &service.name]);
    }
    let asked = played.asked.borrow();
    assert!(asked.iter().all(|(_, name)| *name == service.name));
    drop(asked);
    assert_eq!(played.did(), ["install", "stop", "start", "uninstall"]);
}

#[test]
fn a_manager_that_did_nothing_is_never_reported_as_done() {
    for (word, wrong) in [
        ("start", "Started"),
        ("stop", "Stopped"),
        ("uninstall", "Removed"),
        ("install", "it runs now"),
    ] {
        let (_folder, service) = service();
        if word != "install" {
            installed(&service);
        }
        let played = Played {
            idle: true,
            ..Played::default()
        };
        played.running.set(word == "stop");
        let said = act(word, false, &service, &played).unwrap_err();
        assert!(!said.contains(wrong), "{word}: {said}");
    }
}

#[test]
fn a_running_service_is_not_started_again_and_status_names_it() {
    let (_folder, service) = service();
    installed(&service);
    let played = Played::serving(0);
    let said = act("start", false, &service, &played).unwrap();
    says(&said, &["already running"]);
    let said = act("install", false, &service, &played).unwrap();
    says(&said, &["already installed", "running"]);
    let said = act("status", false, &service, &played).unwrap();
    says(&said, &[&service.name, "(installed)", "yes (process 41)"]);
    #[cfg(not(windows))]
    says(&said, &[service.executable.to_str().unwrap()]);
    assert!(played.did().is_empty());
}

#[test]
fn beside_an_engine_the_app_started_each_word_says_whose_it_is() {
    let (_folder, service) = service();
    installed(&service);
    let played = Played::beside_the_app(2);
    let said = act("status", false, &service, &played).unwrap();
    says(&said, &["running: no", "process 77", "the app started"]);
    let said = act("start", false, &service, &played).unwrap();
    says(&said, &["process 77", "was not started"]);
    assert!(played.did().is_empty());
    let said = act("uninstall", false, &service, &played).unwrap();
    says(&said, &["Removed", "process 77", "still runs"]);
    assert_eq!(played.did(), ["uninstall"]);
    let said = act("stop", false, &service, &played).unwrap();
    says(
        &said,
        &["the app started", "process 77", "2 pieces of work"],
    );
    assert_eq!(played.did(), ["uninstall", "end"]);
    let said = act("stop", false, &service, &played).unwrap();
    says(&said, &["nothing was"]);
}

#[test]
fn install_beside_the_apps_engine_names_a_way_that_works() {
    let (_folder, service) = service();
    let played = Played::beside_the_app(1);
    let said = act("install", false, &service, &played).unwrap_err();
    says(
        &said,
        &["process 77", "1 piece of work", "install --replace"],
    );
    assert!(!said.contains("Quit"), "{said}");
    assert!(played.did().is_empty());
    let said = act("install", true, &service, &played).unwrap();
    says(&said, &["Installed", "it runs now"]);
    assert_eq!(played.did(), ["end", "install"]);
}

#[test]
fn the_service_starts_only_once_the_engine_before_it_has_let_go() {
    for word in ["install", "stop"] {
        let (_folder, service) = service();
        installed(&service);
        let played = Played::beside_the_app(0);
        played.leaving.set(40);
        let said = act(word, true, &service, &played).unwrap();
        assert_eq!(played.leaving.get(), 0, "{word} waits: {said}");
        if word == "install" {
            says(&said, &["it runs now"]);
        }
    }
    let (_folder, service) = service();
    installed(&service);
    let played = Played::default();
    played.leaving.set(40);
    let said = act("start", false, &service, &played).unwrap();
    says(&said, &["Started"]);
    assert_eq!(played.did(), ["start"]);
}

#[test]
fn an_engine_that_never_lets_go_is_told_and_nothing_starts_beside_it() {
    for (word, wrong) in [
        ("start", "Started"),
        ("stop", "Stopped"),
        ("install", "Installed"),
    ] {
        let (_folder, service) = service();
        installed(&service);
        let played = match word {
            "start" => Played::default(),
            _ => Played::beside_the_app(0),
        };
        played.leaving.set(usize::MAX);
        let said = act(word, true, &service, &played).unwrap_err();
        says(&said, &["still holds the data folder"]);
        assert!(!said.contains(wrong), "{word}: {said}");
        let did = played.did();
        assert!(!did.contains(&"start") && !did.contains(&"install"));
    }
}

#[test]
fn a_program_the_manager_started_that_serves_nothing_is_not_said_to_run() {
    for (word, wrong) in [("start", "Started"), ("install", "it runs now")] {
        let (_folder, service) = service();
        installed(&service);
        let played = Played {
            dies: true,
            ..Played::default()
        };
        let said = act(word, false, &service, &played).unwrap_err();
        assert!(!said.contains(wrong), "{word}: {said}");
        says(&said, &["doesn't answer yet"]);
        let again = act("start", false, &service, &played).unwrap_err();
        says(&again, &["doesn't answer yet"]);
    }
}

/// An engine that holds its endpoint open and says nothing is there, and does not serve.
#[test]
fn an_engine_that_gives_no_answer_is_not_said_to_run() {
    let (_folder, service) = service();
    installed(&service);
    let played = Played::serving(0);
    *played.engine.borrow_mut() = Some(Engine::default());
    let said = act("start", true, &service, &played).unwrap_err();
    says(&said, &["doesn't answer yet"]);
    let said = act("install", true, &service, &played).unwrap();
    assert_eq!(played.did(), ["stop", "install"]);
    says(&said, &["it runs now"]);
}

/// The words look for the lock where a real host of the same environment takes it.
#[test]
fn the_real_manager_sees_the_lock_of_the_host_of_this_environment() {
    let base = tempfile::tempdir().unwrap();
    let base = base.path().canonicalize().unwrap();
    let var =
        |name: &str| matches!(name, "HOME" | "LOCALAPPDATA").then(|| base.clone().into_os_string());
    let root = kernel_processes::host_root::host_data_root_from(var).unwrap();
    let service = host_service(base.join("crazyagent-host"), &root).unwrap();
    let layout = HostLayout::from_env(var).unwrap();
    assert!(!OsManager.held(&service));
    let held = layout.lock_instance().unwrap();
    assert!(OsManager.held(&service));
    drop(held);
    assert!(!OsManager.held(&service));
}

#[test]
fn an_install_that_cannot_happen_leaves_the_apps_engine_running() {
    let (_folder, service) = service();
    std::fs::remove_file(&service.executable).unwrap();
    let played = Played::beside_the_app(1);
    let said = act("install", true, &service, &played).unwrap_err();
    says(&said, &["the engine executable is missing"]);
    assert!(played.did().is_empty(), "{:?}", played.did());
}

#[cfg(unix)]
#[test]
fn install_replace_from_a_folder_others_can_change_refuses_before_it_stops_anything() {
    use std::os::unix::fs::PermissionsExt as _;
    let (_folder, service) = service();
    let shared = service.executable.parent().unwrap();
    std::fs::set_permissions(shared, std::fs::Permissions::from_mode(0o777)).unwrap();
    let played = Played::beside_the_app(1);
    let said = act("install", true, &service, &played).unwrap_err();
    std::fs::set_permissions(shared, std::fs::Permissions::from_mode(0o700)).unwrap();
    says(&said, &["other users can change"]);
    assert!(played.did().is_empty(), "{:?}", played.did());
}

#[cfg(unix)]
#[test]
fn install_of_a_program_under_tmp_is_refused() {
    let (_folder, service) = service_in(tempfile::tempdir_in("/tmp").unwrap());
    let played = Played::default();
    let said = act("install", false, &service, &played).unwrap_err();
    says(&said, &["other users can change"]);
    assert!(played.did().is_empty(), "{:?}", played.did());
}

#[test]
fn install_keeps_the_service_of_another_copy_until_told_to_replace_it() {
    let (folder, service) = service();
    let other = folder.path().join("other-copy");
    std::fs::write(&other, "").unwrap();
    installed_by(&service, &other);
    let played = Played::serving(3);
    let said = act("install", false, &service, &played).unwrap_err();
    #[cfg(not(windows))]
    says(&said, &[other.to_str().unwrap()]);
    says(&said, &["3 pieces of work", "install --replace"]);
    assert!(played.did().is_empty());
    let said = act("install", true, &service, &played).unwrap();
    assert_eq!(played.did(), ["stop", "install"]);
    says(&said, &["it runs now", "It ended 3 pieces of work"]);
    assert!(!service.runs_another_program());
}

#[test]
fn install_replace_installs_nothing_beside_a_service_that_does_not_stop() {
    let (folder, service) = service();
    let other = folder.path().join("other-copy");
    std::fs::write(&other, "").unwrap();
    installed_by(&service, &other);
    let played = Played {
        idle: true,
        ..Played::serving(0)
    };
    for says_why in ["still holds the data folder", "still runs"] {
        let said = act("install", true, &service, &played).unwrap_err();
        says(&said, &[says_why, "nothing was installed"]);
        *played.engine.borrow_mut() = None;
    }
    assert_eq!(played.did(), ["stop", "stop"]);
}

#[cfg(not(windows))]
#[test]
fn install_takes_over_from_a_program_that_is_gone() {
    let (folder, service) = service();
    installed_by(&service, &folder.path().join("gone"));
    let played = Played::default();
    act("install", false, &service, &played).unwrap();
    assert_eq!(played.did(), ["install"]);
}

#[test]
fn install_ends_running_work_only_when_told_and_says_when_it_cannot_count_it() {
    let (_folder, service) = service();
    let text = service.definition_text().unwrap() + "\n";
    write_definition(&service.definition, &text, Platform::CURRENT).unwrap();
    assert!(!service.current() && !service.runs_another_program());
    let played = Played::serving(0);
    played.engine.borrow_mut().as_mut().unwrap().work = None;
    let said = act("install", false, &service, &played).unwrap_err();
    says(&said, &["couldn't be counted", "install --replace"]);
    assert!(played.did().is_empty());
}

#[test]
fn the_service_is_named_for_its_data_folder_and_never_the_old_engines() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().canonicalize().unwrap();
    let service = host_service(root.join("crazyagent-host"), &root).unwrap();
    let digest = Sha256::digest(root.as_os_str().as_encoded_bytes());
    let short: String = digest[..6]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let expected = if cfg!(target_os = "macos") {
        format!("dev.crazyagent.engine.{short}")
    } else if cfg!(windows) {
        format!("CrazyAgent Engine {short}")
    } else {
        format!("crazyagent-engine-{short}.service")
    };
    assert_eq!(service.name, expected);
    if cfg!(windows) {
        assert_eq!(service.definition.parent(), Some(root.as_path()));
    } else {
        assert!(service.definition.to_str().unwrap().contains(&short));
    }
}

#[cfg(unix)]
#[test]
fn a_link_to_another_program_stays_until_told_to_replace_it() {
    let folder = tempfile::tempdir().unwrap();
    let home = folder.path().canonicalize().unwrap();
    let bin = home.join(".local/bin");
    std::fs::create_dir_all(&bin).unwrap();
    let (mine, other) = (home.join("mine"), home.join("other"));
    std::fs::write(&mine, "").unwrap();
    std::fs::write(&other, "").unwrap();
    let link = bin.join("crazyagent");
    assert_eq!(refuse_other_link(&home, &mine), Ok(()));
    std::os::unix::fs::symlink(&mine, &link).unwrap();
    assert_eq!(refuse_other_link(&home, &mine), Ok(()));
    std::fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(&other, &link).unwrap();
    let refused = refuse_other_link(&home, &mine).unwrap_err();
    says(
        &refused,
        &[other.to_str().unwrap(), "link-cli --replace", "nothing was"],
    );
    std::fs::remove_file(&other).unwrap();
    assert_eq!(refuse_other_link(&home, &mine), Ok(()));
}

#[test]
fn no_engine_answers_in_an_empty_folder_and_one_that_names_no_process_is_not_ended() {
    let folder = tempfile::tempdir().unwrap();
    assert_eq!(answering(folder.path()), None);
    for pid in [None, Some(0), Some(1), Some(std::process::id())] {
        let engine = Engine { pid, work: None };
        end_process(folder.path(), &engine).unwrap_err();
    }
}

#[test]
fn only_an_install_copies_the_program_out_of_an_appimage() {
    let folder = tempfile::tempdir().unwrap();
    let base = folder.path().canonicalize().unwrap();
    let (mount, root) = (base.join("mount"), base.join("state"));
    std::fs::create_dir(&mount).unwrap();
    (HOOKS.private_folder)(&root).unwrap();
    let program = mount.join(format!("crazyagent-host{}", std::env::consts::EXE_SUFFIX));
    std::fs::write(&program, "host").unwrap();
    let asked = program_for(false, program.clone(), &root, Some(&mount)).unwrap();
    assert_eq!(asked, program);
    assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
    let kept = program_for(true, program, &root, Some(&mount)).unwrap();
    assert!(kept.starts_with(&root) && kept.is_file(), "{kept:?}");
}

/// The words that write files or start the login service are refused for an administrator, and
/// the words that only read, stop or remove still run. Asks for the decision alone.
#[test]
fn a_service_word_that_writes_is_refused_as_an_administrator() {
    for word in ["install", "start", "link-cli"] {
        assert_eq!(may_run(word, RunBy::Owner), Ok(()), "{word}");
        for by in [
            RunBy::Administrator,
            RunBy::AlwaysAdministrator,
            RunBy::Unknown,
        ] {
            let words = may_run(word, by).expect_err("refused");
            assert!(words.contains("changed nothing"), "{word} {by:?}");
        }
    }
    for word in ["status", "stop", "uninstall", "other", ""] {
        assert_eq!(may_run(word, RunBy::Administrator), Ok(()), "{word}");
    }
}
