use std::fs;
use std::io::Write as _;
use std::process::Command;
use std::sync::mpsc;
use std::time::Duration;

use sdk::generated::agents::Provide as _;

use super::super::{Case, PLUGIN, git, layout_of};
use super::Hiding;
use crate::agents::terminal::{Action, Answer};
use crate::layout::LayoutScope;

/// The longest a row waits before it counts an event as never coming.
const NEVER: Duration = Duration::from_secs(120);

#[test]
fn a_call_is_answered_while_a_project_shells_profile_installs() {
    let mut case = Case::new();
    let project = case.project.clone();
    fs::create_dir(project.join("private")).expect("a folder to hide");
    case.caps.projects = Box::new(Hiding(project.clone()));
    let door = project.join(".git/door");
    let made = Command::new("/usr/bin/mkfifo").arg(&door).status();
    assert!(made.expect("mkfifo runs").success());
    git(&project, &["config", "include.path", "door"]);
    let (caps, env) = (&case.caps, &case.env);
    std::thread::scope(|scope| {
        let (opened, shell) = mpsc::channel();
        scope.spawn(move || {
            let _scope = LayoutScope::enter(&layout_of(env));
            let asked = Action::Shell {
                project: "p1".into(),
                rows: 24,
                cols: 80,
            };
            let _ = opened.send(caps.terminal(asked));
        });
        let (reached, waits) = mpsc::channel();
        let shut = door.clone();
        scope.spawn(move || reached.send(fs::File::options().write(true).open(shut)));
        let writer = waits
            .recv_timeout(NEVER)
            .expect("the install reads the door");
        let mut writer = writer.expect("the door opens for writing");
        let (answered, listed) = mpsc::channel();
        scope.spawn(move || answered.send(caps.list(PLUGIN, "p1".into(), 0)));
        let listed = listed.recv_timeout(NEVER);
        let waiting = writer.write_all(b"\n").is_ok();
        let plain = project.join(".git/plain");
        fs::write(&plain, "").expect("an empty file");
        fs::rename(plain, &door).expect("the door stands open");
        drop(writer);
        listed
            .expect("answered while the install waits")
            .expect("a list");
        assert!(
            waiting,
            "the install had ended before the list was answered"
        );
        let shell = shell.recv_timeout(NEVER).expect("the shell is answered");
        assert!(matches!(shell, Ok(Answer::Opened(_))), "{shell:?}");
    });
    case.caps.close(true).expect("closed");
}
