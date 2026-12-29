use super::{Control, act};
use crate::sdk_service::{Manager, host_service};
use kernel_processes::service::{Service, ServiceError, Status};
use std::cell::RefCell;

/// A service manager that records what it was asked and touches nothing.
#[derive(Default)]
struct Played {
    asked: RefCell<Vec<(&'static str, String)>>,
    running: bool,
}

impl Played {
    fn note(&self, what: &'static str, service: &Service) -> Result<(), ServiceError> {
        self.asked.borrow_mut().push((what, service.name.clone()));
        Ok(())
    }

    fn words(&self) -> Vec<&'static str> {
        self.asked.borrow().iter().map(|(word, _)| *word).collect()
    }
}

impl Manager for Played {
    fn status(&self, service: &Service) -> Result<Status, ServiceError> {
        self.note("status", service)?;
        Ok(Status {
            installed: service.definition.is_file(),
            running: self.running,
            pid: self.running.then_some(41),
        })
    }

    fn install(&self, service: &Service) -> Result<(), ServiceError> {
        self.note("install", service)
    }

    fn refuse(&self, _: &Service) {}
}

impl Control for Played {
    fn uninstall(&self, service: &Service) -> Result<(), ServiceError> {
        self.note("uninstall", service)
    }

    fn start(&self, service: &Service) -> Result<(), ServiceError> {
        self.note("start", service)
    }

    fn stop(&self, service: &Service) -> Result<(), ServiceError> {
        self.note("stop", service)
    }
}

/// This app's service with its definition moved into a folder of the row's own.
fn service() -> (tempfile::TempDir, Service) {
    let folder = tempfile::tempdir().unwrap();
    let mut service = host_service(
        folder.path().join("crazyagent-host"),
        &folder.path().join("state"),
    )
    .unwrap();
    service.definition = folder.path().join("definition");
    (folder, service)
}

fn installed(service: &Service) {
    std::fs::write(&service.definition, "kept").unwrap();
}

#[test]
fn start_and_stop_with_nothing_installed_succeed_and_ask_the_manager_nothing() {
    let (_folder, service) = service();
    let played = Played::default();
    for word in ["start", "stop"] {
        let said = act(word, &service, &played, || false).unwrap();
        assert!(said.contains("not installed"), "{said}");
    }
    assert!(played.words().is_empty(), "{:?}", played.words());
}

#[test]
fn each_word_asks_the_manager_about_this_apps_service_alone() {
    let (_folder, service) = service();
    installed(&service);
    let played = Played::default();
    for word in ["start", "stop", "install", "uninstall", "status"] {
        act(word, &service, &played, || false).unwrap();
    }
    let asked = played.asked.borrow();
    assert!(asked.iter().all(|(_, name)| *name == service.name));
    let did: Vec<_> = asked
        .iter()
        .map(|(word, _)| *word)
        .filter(|word| *word != "status")
        .collect();
    assert_eq!(did, ["start", "stop", "install", "uninstall"]);
}

#[test]
fn a_running_service_is_not_started_again_and_status_names_it() {
    let (_folder, service) = service();
    installed(&service);
    let played = Played {
        running: true,
        ..Played::default()
    };
    let said = act("start", &service, &played, || true).unwrap();
    assert!(said.contains("already running"), "{said}");
    let said = act("status", &service, &played, || true).unwrap();
    for part in [
        service.name.as_str(),
        "(installed)",
        "running: yes (pid 41)",
    ] {
        assert!(said.contains(part), "{said}");
    }
    assert!(!played.words().contains(&"start"));
}

#[test]
fn install_is_refused_beside_a_host_the_service_did_not_start() {
    let (_folder, service) = service();
    let played = Played::default();
    let refused = act("install", &service, &played, || true).unwrap_err();
    assert!(refused.contains("Quit CrazyAgent"), "{refused}");
    assert!(!played.words().contains(&"install"));
}
