use crate::sys::CREATE_NO_WINDOW;
use crazyagent_win_sandbox::profile::BoundaryProfile;
use std::fs;
use std::io::Read;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

const POLL: Duration = Duration::from_millis(20);
const DRAIN: Duration = Duration::from_secs(5);

/// The folders one question works in, laid out as the app lays out an agent's: a project the
/// box writes, its home and temp folder, and an owner's folder the box is given nothing on.
pub struct Case {
    pub project: PathBuf,
    pub home: PathBuf,
    pub tmp: PathBuf,
    pub owner: PathBuf,
    pub profile: PathBuf,
    pub container: String,
}

/// What a bounded run left: its exit code, none when it was stopped at its limit, its output
/// and how long it took.
pub struct Ran {
    pub code: Option<i32>,
    pub out: String,
    pub err: String,
    pub took: Duration,
}

impl Ran {
    /// The run as one line: exit code, time and the start of both outputs.
    pub fn line(&self) -> String {
        self.said(160, 240)
    }

    /// The run as one line with at most so many characters of its output and of its errors.
    pub fn said(&self, out: usize, err: usize) -> String {
        format!(
            "exit={} ms={} out=\"{}\" err=\"{}\"",
            exit(self.code),
            self.took.as_millis(),
            short(&self.out, out),
            short(&self.err, err)
        )
    }
}

/// An exit code as text, with the hexadecimal form Windows documents for a large one.
pub fn exit(code: Option<i32>) -> String {
    match code {
        None => "stopped-at-limit".into(),
        Some(code) if (0..=255).contains(&code) => code.to_string(),
        Some(code) => format!("{code}(0x{:08X})", code as u32),
    }
}

/// The first `limit` characters of a text on one line, control characters read as spaces.
pub fn short(text: &str, limit: usize) -> String {
    let clean: String = text
        .chars()
        .filter(|unit| *unit != '\0')
        .map(|unit| if unit.is_control() { ' ' } else { unit })
        .collect();
    let line = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    line.chars().take(limit).collect()
}

/// A path as text; every folder the probes make has a plain name.
pub fn text(path: &Path) -> String {
    path.to_str().expect("a probe path is Unicode").to_owned()
}

/// The folder every probe works under, in the user's own profile folder as the app's data is.
pub fn base() -> PathBuf {
    PathBuf::from(std::env::var("USERPROFILE").expect("USERPROFILE is set")).join("ca-probe")
}

/// A program of the Windows system folder by its full path.
pub fn system(program: &str) -> String {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    format!(r"{root}\System32\{program}")
}

fn collect(stream: Option<impl Read + Send + 'static>) -> Receiver<Vec<u8>> {
    let (send, receive) = channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(mut stream) = stream {
            let _ = stream.read_to_end(&mut bytes);
        }
        let _ = send.send(bytes);
    });
    receive
}

/// Runs a command with no console window and no input, stops it at `limit`, and waits a fixed
/// time for its output, so a program that keeps a pipe open cannot hold the probe.
pub fn bounded(command: &mut Command, limit: Duration) -> Ran {
    let started = Instant::now();
    let spawned = command
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    let mut child = match spawned {
        Ok(child) => child,
        Err(error) => {
            return Ran {
                code: None,
                out: String::new(),
                err: format!("not started: {error}"),
                took: started.elapsed(),
            };
        }
    };
    let out = collect(child.stdout.take());
    let err = collect(child.stderr.take());
    let code = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.code(),
            Ok(None) if started.elapsed() < limit => std::thread::sleep(POLL),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let took = started.elapsed();
    let read = |from: Receiver<Vec<u8>>| {
        String::from_utf8_lossy(&from.recv_timeout(DRAIN).unwrap_or_default()).into_owned()
    };
    Ran {
        code,
        out: read(out),
        err: read(err),
        took,
    }
}

impl Case {
    /// Makes the folders of one question afresh and writes the box's profile, with no network
    /// capability and with `read` as its read roots.
    pub fn new(name: &str, read: &[String]) -> Self {
        let root = base().join(name);
        let _ = fs::remove_dir_all(&root);
        let case = Self {
            project: root.join("project"),
            home: root.join("agent").join("home"),
            tmp: root.join("agent").join("tmp"),
            owner: root.join("owner"),
            profile: root.join("profiles").join("agent.profile"),
            container: format!("crazyagent.probe.{name}"),
        };
        let grants = root.join("grants");
        let profiles = root.join("profiles");
        for folder in [
            &case.project,
            &case.home,
            &case.tmp,
            &case.owner,
            &grants,
            &profiles,
        ] {
            fs::create_dir_all(folder).expect("make a probe folder");
        }
        let profile = BoundaryProfile {
            container: case.container.clone(),
            capabilities: Vec::new(),
            read_roots: read.to_vec(),
            write_roots: vec![text(&case.project), text(&case.home), text(&case.tmp)],
            guarded: Vec::new(),
            active_processes: 512,
            grants: text(&grants),
        };
        let encoded = profile.encode().expect("a valid probe profile");
        fs::write(&case.profile, encoded).expect("write the probe profile");
        case
    }

    /// The command that starts `program` in the box through the real helper, in the project.
    pub fn command(&self, helper: &str, program: &str, args: &[&str]) -> Command {
        let mut command = Command::new(helper);
        command
            .arg("--profile")
            .arg(&self.profile)
            .arg("--")
            .arg(program)
            .args(args)
            .current_dir(&self.project);
        command
    }

    /// Starts the box once with a program that only exits, which makes the container and puts
    /// its access entries in place.
    pub fn warm(&self, helper: &str, limit: Duration) -> Ran {
        bounded(
            &mut self.command(helper, &system("cmd.exe"), &["/C", "exit", "0"]),
            limit,
        )
    }

    /// Copies this program into the box's home, where the box may start it.
    pub fn place_probe(&self) -> String {
        let target = self.home.join("win-probes.exe");
        let own = std::env::current_exe().expect("this program's path");
        fs::copy(own, &target).expect("copy this program into the box's home");
        text(&target)
    }

    /// Takes every entry of this case's container back and says how that went.
    pub fn release(&self) -> String {
        match crazyagent_win_sandbox::release(&self.profile, &self.container) {
            Ok(()) => "released".into(),
            Err(error) => format!("not-released {error}"),
        }
    }

    /// The container's identifier as bytes and in the form access lists print.
    pub fn sid(&self) -> (Vec<u8>, String) {
        let sid = crazyagent_win_sandbox::container_sid(&self.container).expect("a container SID");
        let mut printed = format!("S-1-{}", sid[7]);
        for part in sid[8..].as_chunks::<4>().0 {
            let part = u32::from_le_bytes(*part);
            printed.push_str(&format!("-{part}"));
        }
        (sid, printed)
    }
}
