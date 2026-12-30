use std::ffi::OsStr;
use std::net::TcpListener;
use std::process::{Command, Output, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use super::*;

#[cfg(target_os = "macos")]
mod confined;
#[cfg(target_os = "macos")]
pub(crate) use confined::Desk;

const GIT: &str = "/usr/bin/git";

/// A git that says how it was started, and a node that says what it is told besides.
const TOLD_GIT: &str = "#!/bin/sh\necho \"git ${GIT_ALLOW_PROTOCOL-any}: $*\"\n";
const TOLD_NODE: &str = "#!/bin/sh\nshift\necho \"$CRAZYAGENT_IDE_GIT_KIND \
     $CRAZYAGENT_IDE_GIT_LEAD ${GIT_ALLOW_PROTOCOL-any}: $*\"\n";

/// The program the editor starts as git, with no sandbox around it.
struct Alone {
    held: tempfile::TempDir,
    shim: PathBuf,
}

impl Alone {
    fn new(git: Option<&str>) -> Self {
        let held = tempfile::tempdir().unwrap();
        let place = |name: &str, text: &str| {
            let file = held.path().join(name);
            fs::write(&file, text).unwrap();
            fs::set_permissions(&file, fs::Permissions::from_mode(0o700)).unwrap();
            file
        };
        let told = place("told-git", TOLD_GIT);
        place("node", TOLD_NODE);
        let shim = place("shim", &script(git.map_or(&told, Path::new)).unwrap());
        fs::create_dir(held.path().join("project")).unwrap();
        Self { held, shim }
    }

    fn project(&self) -> PathBuf {
        self.held.path().join("project")
    }

    /// Runs one command in the project. Inputs: its words and more variables.
    fn run<V: AsRef<OsStr>>(&self, args: &[&str], more: &[(&str, V)]) -> Output {
        let mut command = Command::new(&self.shim);
        command
            .args(args)
            .current_dir(self.project())
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", self.held.path())
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_EDITOR", "true")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_AUTHOR_NAME", "o")
            .env("GIT_AUTHOR_EMAIL", "o@example.invalid")
            .env("GIT_COMMITTER_NAME", "o")
            .env("GIT_COMMITTER_EMAIL", "o@example.invalid")
            .envs(more.iter().map(|(name, value)| (name, value.as_ref())))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        kernel_processes::spawn_gate::output(&mut command).unwrap()
    }
}

const NONE: &[(&str, &str)] = &[];

#[test]
fn only_a_command_that_stays_on_this_machine_runs_without_the_host() {
    let alone = Alone::new(None);
    let node = alone.held.path().join("node");
    let connected = [
        ("CRAZYAGENT_IDE_GIT_NODE", node.as_path()),
        ("CRAZYAGENT_IDE_GIT_FORWARD", Path::new("forward.js")),
    ];
    let told = |out: &Output| String::from_utf8_lossy(&out.stdout).trim_end().to_owned();
    for (line, wanted) in [
        ("status --short", None),
        ("-C . -c a.b=c --no-pager log -1", None),
        ("--git-dir=.git diff", None),
        ("remote update", None),
        ("", None),
        ("--version", None),
        ("--exec-path", None),
        ("add a.txt", Some("local 0")),
        ("-c push.default=simple commit -m x", Some("local 2")),
        ("--bare stash list", Some("local 1")),
        ("archive --remote=x HEAD", Some("local 0")),
        ("-C . fetch origin", Some("remote 2")),
        ("push", Some("remote 0")),
        ("p origin main", Some("other 0")),
        ("-c alias.p=push p", Some("other 2")),
        ("submodule update", Some("other 0")),
        ("remote-https origin x", Some("other 0")),
        ("http-fetch x", Some("other 0")),
        ("send-pack x", Some("other 0")),
        ("imap-send", Some("other 0")),
        ("--attr-source status push origin", Some("other 0")),
        ("--shallow-file status push origin", Some("other 0")),
        ("--exec-path=x status", Some("other 0")),
    ] {
        let words: Vec<&str> = line.split(' ').filter(|word| !word.is_empty()).collect();
        let alike = format!("git : {line}").trim_end().to_owned();
        let there = alone.run(&words, &connected);
        let away = alone.run(&words, NONE);
        match wanted {
            None => assert_eq!((told(&there), told(&away)), (alike.clone(), alike)),
            Some(kind) => {
                assert_eq!(told(&there), format!("{kind} : {line}"));
                if kind.starts_with("local") {
                    assert_eq!(told(&away), alike);
                    continue;
                }
                assert_eq!(
                    (away.status.code(), told(&away)),
                    (Some(128), String::new())
                );
                let said = String::from_utf8_lossy(&away.stderr).into_owned();
                assert!(
                    said.starts_with("fatal: The editor is not connected to CrazyAgent"),
                    "{line}: {said}"
                );
            }
        }
    }
}

#[test]
fn no_command_that_runs_opens_a_connection() {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = server.local_addr().unwrap().port();
    let (came, seen) = mpsc::channel();
    std::thread::spawn(move || {
        while let Ok((connection, _)) = server.accept() {
            drop(connection);
            if came.send(()).is_err() {
                return;
            }
        }
    });
    let (web, plain) = (
        format!("http://127.0.0.1:{port}/x"),
        format!("git://127.0.0.1:{port}/x"),
    );
    let alone = Alone::new(Some(GIT));
    let missing = "1".repeat(40);
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["commit", "-q", "--allow-empty", "-m", "first"],
        &["remote", "add", "origin", &web],
        &["config", "remote.origin.promisor", "true"],
        &["config", "extensions.partialClone", "origin"],
        &["config", "alias.sent", "push origin main"],
    ] {
        let out = alone.run(args, NONE);
        assert!(out.status.success(), "{args:?}: {out:?}");
    }
    let archive = format!("--remote={plain}");
    let open = "protocol.allow=always";
    for args in [
        &["remote", "update"][..],
        &[
            "-c",
            open,
            "-c",
            "protocol.http.allow=always",
            "remote",
            "update",
        ],
        &["remote", "show", "origin"],
        &["remote", "prune", "origin"],
        &["remote", "set-head", "origin", "--auto"],
        &["remote", "add", "-f", "other", &web],
        &["archive", &archive, "HEAD"],
        &["show", &missing],
        &["-c", "alias.p=push", "p", "origin", "main"],
        &["-c", "alias.p=!git push origin main", "p"],
        &["sent"],
        &["set"],
        &["parameters"],
        &["fetch-pack", &plain, "main"],
        &["http-fetch", "-a", &missing, &web],
        &["submodule", "add", &web, "x"],
        &["--attr-source", "HEAD", "push", "origin", "main"],
        &["--attr-source", "status", "push", "origin", "main"],
    ] {
        let more = [
            ("GIT_CONFIG_COUNT", "1"),
            ("GIT_CONFIG_KEY_0", "alias.set"),
            ("GIT_CONFIG_VALUE_0", "push origin main"),
            (
                "GIT_CONFIG_PARAMETERS",
                "'alias.parameters'='push origin main'",
            ),
            ("GIT_ALLOW_PROTOCOL", "http:git"),
        ];
        let out = alone.run(args, &more);
        assert!(!out.status.success(), "{args:?}");
        let came = seen.recv_timeout(Duration::from_millis(50));
        assert!(came.is_err(), "{args:?} connected: {out:?}");
    }
}

#[test]
fn no_alias_takes_the_place_of_a_command_that_runs() {
    let alone = Alone::new(Some(GIT));
    assert!(alone.run(&["init", "-q"], NONE).status.success());
    let ran = alone.project().join("ran");
    let real = |verb: &str| {
        let alias = format!("alias.{verb}=!touch ran");
        let mut git = Command::new(GIT);
        git.args(["-c", &alias, verb])
            .current_dir(alone.project())
            .envs([("GIT_EDITOR", "true"), ("GIT_CONFIG_NOSYSTEM", "1")])
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        kernel_processes::spawn_gate::output(&mut git).unwrap();
        ran.exists()
    };
    for verb in READS.split(" | ").chain(WRITES.split(" | ")) {
        assert!(!real(verb), "{verb}");
    }
    assert!(real("not-a-command"));
}

#[test]
fn a_git_whose_path_would_end_the_quoted_word_is_refused() {
    for path in ["/a'b/git", "git", "/a\nb/git"] {
        assert_eq!(script(Path::new(path)), None);
    }
    assert!(
        script(Path::new(GIT))
            .unwrap()
            .contains("exec \"$git\" \"$@\"")
    );
}
