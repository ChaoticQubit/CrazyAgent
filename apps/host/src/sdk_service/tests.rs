use super::{Manager, ServiceCaps};
use kernel_common::Platform;
use kernel_processes::service::{Service, ServiceError, Status, write_definition};
use sdk::Refusal;
use sdk::generated::service::{Provide, ServiceState};
use std::cell::RefCell;
use std::path::Path;

struct Fake {
    status: Result<Status, ServiceError>,
    calls: RefCell<Vec<&'static str>>,
}

impl Fake {
    fn of(installed: bool, running: bool, pid: Option<u32>) -> Self {
        Self {
            status: Ok(Status {
                installed,
                running,
                pid,
            }),
            calls: RefCell::default(),
        }
    }
}

impl Manager for Fake {
    fn status(&self, _: &Service) -> Result<Status, ServiceError> {
        self.status.clone()
    }

    fn install(&self, _: &Service) -> Result<(), ServiceError> {
        self.calls.borrow_mut().push("install");
        Ok(())
    }

    fn refuse(&self, _: &Service) {
        self.calls.borrow_mut().push("refuse");
    }
}

fn service(folder: &Path) -> Service {
    Service {
        platform: Platform::CURRENT,
        name: "dev.crazyagent.engine.0123456789ab".to_owned(),
        executable: std::env::current_exe().unwrap(),
        root: folder.join("host"),
        path: "/usr/bin:/bin".into(),
        home: Some(folder.to_path_buf()),
        definition: folder.join("definition"),
        user: None,
    }
}

fn described(service: &Service) -> impl Fn() -> Option<Service> + use<> {
    let service = service.clone();
    move || Some(service.clone())
}

fn install_definition(service: &Service) {
    let text = service.definition_text().unwrap();
    write_definition(&service.definition, &text, service.platform).unwrap();
}

fn failed(code: &str) -> Refusal {
    Refusal::Failed {
        code: code.to_owned(),
    }
}

#[test]
fn status_reads_installed_running_and_current() {
    let folder = tempfile::tempdir().unwrap();
    let service = service(folder.path());
    install_definition(&service);
    let manager = Fake::of(true, true, Some(1));
    let found = described(&service);
    let caps = ServiceCaps::new(&found, &manager);
    assert_eq!(
        caps.status("screen").unwrap(),
        ServiceState {
            installed: true,
            running: true,
            current: true
        }
    );
    for unread in [&b"another program"[..], &[0xff, 0xfe, 0x41]] {
        std::fs::write(&service.definition, unread).unwrap();
        assert!(!caps.status("screen").unwrap().current, "{unread:?}");
    }
}

#[test]
fn a_status_the_manager_cannot_give_fails() {
    let folder = tempfile::tempdir().unwrap();
    let mut manager = Fake::of(false, false, None);
    manager.status = Err(ServiceError("no".to_owned()));
    let found = described(&service(folder.path()));
    let caps = ServiceCaps::new(&found, &manager);
    assert_eq!(caps.status("screen"), Err(failed("host_service_failed")));
    assert_eq!(caps.repair("screen"), Err(failed("host_service_failed")));
    let none = ServiceCaps::new(&|| None, &manager);
    assert_eq!(none.status("screen"), Err(failed("host_service_failed")));
    assert!(manager.calls.borrow().is_empty());
}

#[test]
fn repair_installs_a_missing_service_and_leaves_a_current_one() {
    let folder = tempfile::tempdir().unwrap();
    let service = service(folder.path());
    let missing = Fake::of(false, false, None);
    ServiceCaps::new(&described(&service), &missing)
        .repair("screen")
        .unwrap();
    assert_eq!(*missing.calls.borrow(), ["install"]);
    install_definition(&service);
    let current = Fake::of(true, true, Some(1));
    ServiceCaps::new(&described(&service), &current)
        .repair("screen")
        .unwrap();
    assert!(current.calls.borrow().is_empty());
}

#[test]
fn repair_never_reinstalls_the_service_that_runs_this_host() {
    let folder = tempfile::tempdir().unwrap();
    let manager = Fake::of(false, true, Some(std::process::id()));
    let found = described(&service(folder.path()));
    let caps = ServiceCaps::new(&found, &manager);
    assert_eq!(caps.repair("screen"), Err(failed("service_runs_this_host")));
    assert!(manager.calls.borrow().is_empty());
}
