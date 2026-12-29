use kernel_common::Platform;
use kernel_processes::service::{
    Hooks, Repair, Service, ServiceError, Status, persistable, service_name,
};
use sdk::Refusal;
use sdk::generated::service;
use std::path::{Path, PathBuf};

#[cfg(test)]
mod tests;

const FAILED: &str = "host_service_failed";
const LOG_FOLDER: &str = "logs";

/// The calls that reach the OS service manager, apart from the decisions about them.
pub trait Manager {
    /// Asks the service manager about the service. Input: the service. Output: its status.
    ///
    /// # Errors
    ///
    /// The manager's refusal.
    fn status(&self, service: &Service) -> Result<Status, ServiceError>;

    /// Writes and registers the definition. Input: the service. Output: done.
    ///
    /// # Errors
    ///
    /// The install's refusal.
    fn install(&self, service: &Service) -> Result<(), ServiceError>;

    /// Removes the definition of a service whose program is gone. Input: the service.
    fn refuse(&self, service: &Service);
}

/// The real OS service manager.
pub struct OsManager;

impl crate::service_words::Control for OsManager {
    fn uninstall(&self, service: &Service) -> Result<(), ServiceError> {
        service.uninstall()
    }

    fn start(&self, service: &Service) -> Result<(), ServiceError> {
        service.start()
    }

    fn stop(&self, service: &Service) -> Result<(), ServiceError> {
        service.stop()
    }
}

impl Manager for OsManager {
    fn status(&self, service: &Service) -> Result<Status, ServiceError> {
        service.status()
    }

    fn install(&self, service: &Service) -> Result<(), ServiceError> {
        service.install(&HOOKS)
    }

    fn refuse(&self, service: &Service) {
        service.refuse();
    }
}

pub(crate) static HOOKS: Hooks = Hooks {
    reported_version: |_| None,
    prepare_root: |root| private_folder(&root.join(LOG_FOLDER)),
    private_folder,
    is_private_folder,
};

fn private_folder(path: &Path) -> Result<(), ServiceError> {
    let made = crate::layout::private_dirs().recursive(true).create(path);
    if made.is_ok() && is_private_folder(path) {
        return Ok(());
    }
    let shown = path.display();
    Err(ServiceError(format!("{shown}: not a private folder")))
}

fn is_private_folder(path: &Path) -> bool {
    crate::layout::private_folder(path).unwrap_or(false)
}

/// The login service that starts the host of one state root, named for that root so it
/// never replaces the 2.4.4 engine's service. Inputs: this program and the state root.
/// Output: the service, built from this process's environment without running anything.
///
/// # Errors
///
/// The environment names no home for the definition.
pub fn host_service(executable: PathBuf, state_root: &Path) -> Result<Service, ServiceError> {
    let platform = Platform::CURRENT;
    let mut built = Service::current_user(platform, executable, state_root, None)?;
    assert_eq!(built.name, service_name(platform, state_root, None));
    built.root = state_root.to_path_buf();
    Ok(built)
}

/// The `service.*` provider of the host's login service.
pub struct ServiceCaps<'m> {
    describe: &'m dyn Fn() -> Option<Service>,
    manager: &'m dyn Manager,
}

impl<'m> ServiceCaps<'m> {
    /// The provider over a service described only when a `service.*` call arrives, none
    /// when this process cannot describe one. Inputs: the description and the manager.
    /// Output: the provider.
    pub fn new(describe: &'m dyn Fn() -> Option<Service>, manager: &'m dyn Manager) -> Self {
        Self { describe, manager }
    }

    fn observed(&self) -> Result<(Service, Status), Refusal> {
        let service = (self.describe)().ok_or_else(|| failed(FAILED))?;
        let status = self.manager.status(&service).map_err(|_| failed(FAILED))?;
        Ok((service, status))
    }
}

fn failed(code: &str) -> Refusal {
    Refusal::Failed {
        code: code.to_owned(),
    }
}

impl service::Provide for ServiceCaps<'_> {
    fn status(&self, _: &'static str) -> Result<service::ServiceState, Refusal> {
        let (service, status) = self.observed()?;
        Ok(service::ServiceState {
            installed: status.installed,
            running: status.running,
            current: status.installed && !service.runs_another_program(),
        })
    }

    fn repair(&self, _: &'static str) -> Result<(), Refusal> {
        let (service, status) = self.observed()?;
        let bundled = service.executable.clone();
        let appdir = std::env::var_os("APPDIR").map(PathBuf::from);
        let kept = Service {
            executable: persistable(&bundled, &service.root, appdir.as_deref(), &HOOKS)
                .map_err(|_| failed(FAILED))?,
            ..service
        };
        match kept.repair(&bundled, status.installed, false, &HOOKS) {
            Repair::Refuse => {
                self.manager.refuse(&kept);
                Err(failed("host_app_not_installed"))
            }
            Repair::Keep => Err(failed("host_newer_than_app")),
            Repair::Install if status.pid == Some(std::process::id()) => {
                Err(failed("service_runs_this_host"))
            }
            Repair::Install => self.manager.install(&kept).map_err(|_| failed(FAILED)),
            Repair::Start => Ok(()),
        }
    }

    fn install(&self, _: &'static str) -> Result<(), Refusal> {
        Err(failed("cap_provider_absent"))
    }

    fn uninstall(&self, _: &'static str) -> Result<(), Refusal> {
        Err(failed("cap_provider_absent"))
    }
}

#[cfg(all(test, unix))]
mod folder_tests {
    #[test]
    fn a_log_folder_is_made_private_with_its_parents_and_a_shared_one_is_refused() {
        use std::os::unix::fs::PermissionsExt as _;
        let temp = tempfile::tempdir().expect("a folder");
        let folder = temp.path().join("a/b");
        super::private_folder(&folder).expect("made");
        super::private_folder(&folder).expect("there");
        for made in [temp.path().join("a"), folder.clone()] {
            let mode = std::fs::metadata(made).expect("there").permissions().mode();
            assert_eq!(mode & 0o777, 0o700);
        }
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o750)).expect("shared");
        let refused = super::private_folder(&folder).expect_err("shared");
        assert!(
            refused.0.ends_with(": not a private folder"),
            "{}",
            refused.0
        );
    }
}
