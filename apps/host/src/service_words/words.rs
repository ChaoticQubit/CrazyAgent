use std::time::{Duration, Instant};

use kernel_processes::service::{Service, ServiceError, Status};

use super::control::{Control, Engine};

const REPLACE: &str = "crazyagent service install --replace";
const ASKS_MAX: usize = 50;
/// How often it is asked whether an engine has let go, or has begun to serve, and for how long.
const SERVES_MAX: usize = 300;
const SERVES_WAIT: Duration = Duration::from_secs(30);

/// What the service manager and the engine say before a word changes anything.
struct Now {
    status: Status,
    engine: Option<Engine>,
}

impl Now {
    fn read(service: &Service, control: &dyn Control) -> Result<Self, ServiceError> {
        Ok(Self {
            status: control.status(service)?,
            engine: control.engine(service),
        })
    }

    /// The engine that answers when the service manager did not start it.
    fn others(&self) -> Option<&Engine> {
        let engine = self.engine.as_ref()?;
        let own = self.status.running
            && (engine.pid.is_none() || self.status.pid.is_none() || engine.pid == self.status.pid);
        (!own).then_some(engine)
    }

    /// Whether an engine gave an answer. One that holds its endpoint and says nothing names no
    /// process.
    fn answers(&self) -> bool {
        self.engine.as_ref().is_some_and(|it| it.pid.is_some())
    }

    /// The work that ends with the engine that runs, or none when nothing would be lost.
    fn work(&self) -> Option<String> {
        let nothing = Engine {
            pid: None,
            work: self.engine.is_none().then_some(0),
        };
        match self.engine.as_ref().unwrap_or(&nothing).work {
            Some(0) => None,
            Some(1) => Some("1 piece of work".to_owned()),
            Some(count) => Some(format!("{count} pieces of work")),
            None => Some("work that couldn't be counted".to_owned()),
        }
    }

    fn ended(&self) -> String {
        self.work()
            .map_or(String::new(), |work| format!(" It ended {work}."))
    }
}

fn process(engine: &Engine) -> String {
    engine.pid.map_or("an unknown process".to_owned(), |pid| {
        format!("process {pid}")
    })
}

/// Asks the manager until the service runs or not, as wanted. Output: whether it came to that.
fn settled(service: &Service, control: &dyn Control, runs: bool) -> Result<bool, ServiceError> {
    for _ in 0..ASKS_MAX {
        if control.status(service)?.running == runs {
            return Ok(true);
        }
        control.pause();
    }
    Ok(false)
}

/// Waits until no engine holds the data folder. An engine closes its endpoint before it has
/// ended its work, and one started until then would end at once.
///
/// # Errors
///
/// That it is still held after the bound, with what was not done for it.
fn let_go(service: &Service, control: &dyn Control, undone: &str) -> Result<(), ServiceError> {
    for _ in 0..SERVES_MAX {
        if !control.held(service) {
            return Ok(());
        }
        control.pause();
    }
    Err(ServiceError(format!(
        "An engine that was asked to end still holds the data folder, so {undone}. Try again \
         when it has ended. Look again: crazyagent service status"
    )))
}

/// Waits until the service's own engine answers. Output: whether it does before the bound.
fn serves(service: &Service, control: &dyn Control) -> Result<bool, ServiceError> {
    let asked = Instant::now();
    for _ in 0..SERVES_MAX {
        let now = Now::read(service, control)?;
        if now.status.running && now.answers() && now.others().is_none() {
            return Ok(true);
        }
        if asked.elapsed() >= SERVES_WAIT {
            break;
        }
        control.pause();
    }
    Ok(false)
}

/// Runs one word over this app's service and says only what came of it. Inputs: the word,
/// whether the owner said to replace what is there, the service and its control. Output: what
/// to say, or why it was refused or failed.
pub(super) fn act(
    word: &str,
    replace: bool,
    service: &Service,
    control: &dyn Control,
) -> Result<String, String> {
    let did = match word {
        "start" => start(service, control),
        "stop" => stop(service, control),
        "install" => install(service, control, replace),
        "uninstall" => uninstall(service, control),
        "status" => status(service, control),
        _ => unreachable!("the caller takes the words it knows"),
    };
    did.map_err(|error| error.0)
}

fn start(service: &Service, control: &dyn Control) -> Result<String, ServiceError> {
    let now = Now::read(service, control)?;
    if !now.status.installed {
        return Ok(
            "The background service is not installed, so nothing was started. CrazyAgent \
             starts its engine when it opens. To run it at login: crazyagent service install"
                .to_owned(),
        );
    }
    if let Some(engine) = now.others() {
        return Ok(format!(
            "The engine already runs ({}), started by the app, so the service was not started. \
             It starts at the next login. To let it run the engine now: crazyagent service stop, \
             then crazyagent service start",
            process(engine)
        ));
    }
    if !now.status.running {
        let_go(service, control, "the service was not started")?;
        control.start(service)?;
    }
    if !serves(service, control)? {
        return Err(ServiceError(format!(
            "{} was asked to run and its engine doesn't answer yet. Look again: crazyagent \
             service status",
            service.name
        )));
    }
    Ok(match now.status.running {
        true => "The background service is already running.".to_owned(),
        false => format!("Started {}.", service.name),
    })
}

fn stop(service: &Service, control: &dyn Control) -> Result<String, ServiceError> {
    let now = Now::read(service, control)?;
    if now.status.installed || now.status.running {
        control.stop(service)?;
        if !settled(service, control, false)? {
            return Err(ServiceError(format!(
                "{} was asked to stop and still runs.",
                service.name
            )));
        }
    }
    if let Some(engine) = now.others() {
        control.end(service, engine)?;
        let_go(service, control, "it has not stopped yet")?;
        return Ok(format!(
            "Stopped the engine the app started ({}).{}",
            process(engine),
            now.ended()
        ));
    }
    if now.status.running {
        let_go(service, control, "it has not stopped yet")?;
        let name = &service.name;
        return Ok(format!(
            "Stopped {name}.{} It runs again at the next login.",
            now.ended()
        ));
    }
    let kept = if now.status.installed {
        "The background service was not running, so nothing was stopped."
    } else {
        "The background service is not installed and no engine runs, so nothing was stopped."
    };
    Ok(kept.to_owned())
}

/// Why an install has to be asked for twice: another program's service, an engine the app
/// started, or running work. Output: none when nothing is lost by it.
fn refusal(service: &Service, now: &Now) -> Option<String> {
    let runs = service.runs_another_program() && service.broken_program().is_none();
    let what = if runs {
        let program = service.installed_program();
        let named = program.map_or("another program".to_owned(), |path| {
            path.display().to_string()
        });
        format!("The background service of this data folder runs {named}")
    } else if let Some(engine) = now.others() {
        format!("The app started the engine that runs ({})", process(engine))
    } else {
        now.work()?;
        "The background service is running".to_owned()
    };
    let work = now.work().map_or(String::new(), |work| {
        format!(" That ends the engine and {work}.")
    });
    Some(format!(
        "{what}, so nothing was installed. To put this program in its place: {REPLACE}.{work}"
    ))
}

fn install(
    service: &Service,
    control: &dyn Control,
    replace: bool,
) -> Result<String, ServiceError> {
    let now = Now::read(service, control)?;
    let (name, program) = (&service.name, service.executable.display());
    if now.status.running && now.answers() && now.others().is_none() && service.current() {
        return Ok(format!(
            "{name} is already installed and running; it runs {program}."
        ));
    }
    if !replace && let Some(refused) = refusal(service, &now) {
        return Err(ServiceError(refused));
    }
    service.installable()?;
    if now.status.running {
        control.stop(service)?;
    }
    if let Some(engine) = now.others() {
        control.end(service, engine)?;
    }
    let_go(service, control, "nothing was installed")?;
    if !settled(service, control, false)? {
        return Err(ServiceError(format!(
            "{name} was asked to stop and still runs, so nothing was installed. Look again: \
             crazyagent service status"
        )));
    }
    control.install(service)?;
    let file = service.definition.display();
    if serves(service, control)? {
        return Ok(format!(
            "Installed {name} ({file}); it runs now, with {program}.{}",
            now.ended()
        ));
    }
    Err(ServiceError(format!(
        "Installed {name} ({file}), but the engine {program} doesn't answer yet. Look again: \
         crazyagent service status"
    )))
}

fn uninstall(service: &Service, control: &dyn Control) -> Result<String, ServiceError> {
    let now = Now::read(service, control)?;
    control.uninstall(service)?;
    let left = now.others().map_or(String::new(), |engine| {
        format!(
            " The engine the app started still runs ({}). To stop it: crazyagent service stop",
            process(engine)
        )
    });
    if !now.status.installed && !now.status.running {
        return Ok(format!(
            "The background service is not installed, so nothing was removed.{left}"
        ));
    }
    if service.definition.is_file() || !settled(service, control, false)? {
        return Err(ServiceError(format!(
            "{} was asked to go and is still there. Look again: crazyagent service status",
            service.name
        )));
    }
    let stopped = if left.is_empty() { now.ended() } else { left };
    Ok(format!("Removed {}.{stopped}", service.name))
}

fn status(service: &Service, control: &dyn Control) -> Result<String, ServiceError> {
    let now = Now::read(service, control)?;
    let running = match (now.status.running, now.status.pid) {
        (true, Some(pid)) => format!("yes (process {pid})"),
        (true, None) => "yes".to_owned(),
        (false, _) => "no".to_owned(),
    };
    let kept = if now.status.installed {
        "installed"
    } else {
        "not installed"
    };
    let mut lines = vec![
        format!("service: {}", service.name),
        format!("definition: {} ({kept})", service.definition.display()),
        format!("running: {running}"),
        format!("data folder: {}", service.root.display()),
    ];
    if let Some(program) = service.installed_program() {
        lines.push(format!("program: {}", program.display()));
    }
    if let Some(engine) = now.others() {
        lines.push(format!("engine: {}, the app started it", process(engine)));
    }
    Ok(lines.join("\n"))
}
