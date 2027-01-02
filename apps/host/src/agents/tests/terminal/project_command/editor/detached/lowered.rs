use super::*;

/// The project's activity rows of a kind, newest first.
fn rows(host: &Host, kind: &str) -> Vec<String> {
    let page = host.caps.activity(PLUGIN, host.project.clone(), 0);
    let rows = page.expect("the activity").items.into_iter();
    rows.filter(|row| row.kind == kind)
        .map(|row| row.text)
        .collect()
}

fn saved(host: &Host, level: &str, version: u64) {
    let saved = host.save(level, version);
    assert!(saved["output"].is_string(), "{saved}");
}

/// Puts a file in the place of a folder, so that nothing can be told by it.
struct Hidden {
    folder: PathBuf,
    aside: PathBuf,
}

impl Hidden {
    fn of(folder: PathBuf) -> Self {
        let aside = folder.with_extension("aside");
        fs::rename(&folder, &aside).expect("aside");
        fs::write(&folder, "").expect("a file in its place");
        Self { folder, aside }
    }

    fn back(self) {
        fs::remove_file(&self.folder).expect("removed");
        fs::rename(&self.aside, &self.folder).expect("back");
    }
}

/// Opens a tab of the app, which is at the project's level whatever the editor's terminals were at.
fn tab(host: &Host) -> String {
    let (project, rows, cols) = (host.project.clone(), 24, 200);
    let opened = host.caps.terminal(Action::Shell {
        project,
        rows,
        cols,
    });
    match opened {
        Ok(Answer::Opened(id)) => id,
        other => panic!("{other:?}"),
    }
}

fn open(host: &Host, id: &str) -> bool {
    let id = id.to_owned();
    host.caps.terminal(Action::Read { id, from: 0 }).is_ok()
}

#[test]
fn a_lowering_ends_what_a_terminal_left_running_whether_it_or_another_is_open() {
    for closed in [false, true] {
        for another in [false, true] {
            let held = tempfile::tempdir().expect("a folder");
            let place = Place::at(held.path(), "kept/alpha");
            let host = place.host();
            let left = Left::unguarded(&host, &place);
            if closed {
                assert!(!left.close(), "the end was confirmed");
            }
            let other = another.then(|| tab(&host));
            assert!(
                DETACHED
                    .iter()
                    .all(|way| !running(&place.root, way).is_empty())
            );
            saved(&host, "sandboxed", 2);
            let case = format!("closed {closed}, another {another}");
            let left = living(&place.root);
            assert!(left.is_empty(), "{case}: {left:?} keeps the old access");
            assert_eq!(rows(&host, "end_unknown"), [""; 0], "{case}");
            let told = rows(&host, "stopped");
            match other {
                None => assert_eq!(told, [""; 0], "{case}"),
                Some(other) => {
                    assert!(!open(&host, &other), "{case}");
                    assert_eq!(
                        told,
                        [
                            "CrazyAgent closed this project's sandboxed terminals, because a program that one of them had left running with the access from before could only be ended together with them"
                        ],
                        "{case}"
                    );
                }
            }
        }
    }
}

#[test]
fn a_lowering_that_closes_no_wider_terminal_leaves_the_others_open() {
    let held = tempfile::tempdir().expect("a folder");
    let place = Place::at(held.path(), "kept/alpha");
    let host = place.host();
    let wide = Left::open(&host, &place, "own_branch", Shown::Editor);
    let other = tab(&host);
    saved(&host, "sandboxed", 2);
    assert!(!open(&host, &wide.terminal) && open(&host, &other));
    assert_eq!(rows(&host, "stopped"), [""; 0]);
}

#[test]
fn a_save_that_lowers_nothing_closes_no_terminal_for_what_another_left() {
    let held = tempfile::tempdir().expect("a folder");
    let place = Place::at(held.path(), "kept/alpha");
    let host = place.host();
    let left = Left::unguarded(&host, &place);
    assert!(!left.close(), "the end was confirmed");
    let other = tab(&host);
    saved(&host, "own_branch", 2);
    assert!(open(&host, &other));
    assert_eq!(living(&place.root), DETACHED);
    assert_eq!(rows(&host, "stopped"), [""; 0]);
    assert_eq!(rows(&host, "end_unknown"), [""; 0]);
}

const TERMINAL_UNTOLD: &str = "CrazyAgent can't tell whether everything that a closed terminal of this project started has ended, so a program may still be running with the access the project had before. Restart this computer to end it for sure";

#[test]
fn a_lowering_that_cannot_tell_says_that_the_old_access_may_go_on_and_the_next_save_ends_it() {
    let held = tempfile::tempdir().expect("a folder");
    let place = Place::at(held.path(), "kept/alpha");
    let host = place.host();
    let _left = Left::unguarded(&host, &place);
    let hidden = Hidden::of(shell_folder(&place, &host));
    saved(&host, "sandboxed", 2);
    assert_eq!(living(&place.root), DETACHED);
    assert_eq!(rows(&host, "end_unknown"), [TERMINAL_UNTOLD]);
    hidden.back();
    saved(&host, "sandboxed", 3);
    assert_eq!(living(&place.root), [""; 0]);
    assert_eq!(rows(&host, "end_unknown"), [TERMINAL_UNTOLD]);
}

#[test]
fn a_terminal_opened_since_the_lowering_stays_open_until_the_access_changes_again() {
    let held = tempfile::tempdir().expect("a folder");
    let place = Place::at(held.path(), "kept/alpha");
    let host = place.host();
    let _left = Left::unguarded(&host, &place);
    let hidden = Hidden::of(shell_folder(&place, &host));
    for version in 2..5 {
        saved(&host, "sandboxed", version);
        assert_eq!(rows(&host, "end_unknown"), [TERMINAL_UNTOLD], "{version}");
    }
    hidden.back();
    let other = tab(&host);
    saved(&host, "sandboxed", 5);
    assert!(open(&host, &other), "a save that changes nothing closed it");
    assert_eq!(rows(&host, "stopped"), [""; 0]);
    assert_eq!(living(&place.root), DETACHED);
    let policy = json!({ "access": "sandboxed", "toolchains": [], "network": "none" });
    let input = json!({
        "project": host.project, "policy": policy.to_string(),
        "read_paths": [], "hidden_paths": [], "version": "6",
    });
    let lower = act(&host.dispatch, "project-ui", "project_policy.save", &input);
    assert!(lower["output"].is_string(), "{lower}");
    assert!(!open(&host, &other));
    assert_eq!(living(&place.root), [""; 0]);
}

/// Saves a project's choices. Inputs: the host, the level, the network, the hidden folders and the
/// version.
fn chosen(host: &Host, level: &str, network: &str, hidden: &[&Path], version: u64) {
    let policy = json!({ "access": level, "toolchains": [], "network": network });
    let input = json!({
        "project": host.project, "policy": policy.to_string(),
        "read_paths": [], "hidden_paths": hidden, "version": version.to_string(),
    });
    let saved = act(&host.dispatch, "project-ui", "project_policy.save", &input);
    assert!(saved["output"].is_string(), "{saved}");
}

#[test]
fn a_save_back_to_what_an_open_terminal_has_ends_what_was_left_with_more_meanwhile() {
    for what in ["level", "network", "hidden folders"] {
        let held = tempfile::tempdir().expect("a folder");
        let place = Place::at(held.path(), "kept/alpha");
        let host = place.host();
        let shut = place.root.join("shut");
        fs::create_dir(&shut).expect("a folder to hide");
        let less = |version| match what {
            "level" => chosen(&host, "sandboxed", "open", &[], version),
            "network" => chosen(&host, "sandboxed", "none", &[], version),
            _ => chosen(&host, "sandboxed", "open", &[&shut], version),
        };
        less(1);
        let earlier = tab(&host);
        let (level, shown) = match what {
            "level" => ("own_branch", Shown::Editor),
            _ => ("sandboxed", Shown::Tab),
        };
        chosen(&host, level, "open", &[], 2);
        let left = Left::shown(&host, &place, level, shown);
        left.unguards(&place);
        left.starts(&place);
        assert!(open(&host, &earlier), "{what}");
        less(3);
        let lives = living(&place.root);
        assert!(lives.is_empty(), "{what}: {lives:?} keeps the old access");
        assert!(!open(&host, &earlier), "{what}");
        assert_eq!(rows(&host, "stopped").len(), 1, "{what}");
        assert_eq!(rows(&host, "end_unknown"), [""; 0], "{what}");
        let later = tab(&host);
        less(4);
        assert!(open(&host, &later), "{what}: nothing was left");
    }
}

/// Saves at Sandboxed by a second host process, which has no terminals to look at.
fn lowered_elsewhere(place: &Place, host: &Host, version: u64) {
    let state = layout_of(&place.env).state_root().to_path_buf();
    let writer = store::open(&state).expect("the store");
    let switches = HostSwitches::load(&writer);
    let serving = Arc::new(Serving::new());
    let elsewhere = Dispatch::new(state, bundled_grants(), switches, writer, serving);
    let input = json!({
        "project": host.project, "policy": r#"{"access":"sandboxed","toolchains":[]}"#,
        "read_paths": [], "hidden_paths": [], "version": version.to_string(),
    });
    let saved = act(&elsewhere, "project-ui", "project_policy.save", &input);
    assert!(saved["output"].is_string(), "{saved}");
}

#[test]
fn a_terminal_opened_between_a_save_and_its_look_hides_nothing_left_with_more() {
    let held = tempfile::tempdir().expect("a folder");
    let place = Place::at(held.path(), "kept/alpha");
    let host = place.host();
    let _left = Left::unguarded(&host, &place);
    lowered_elsewhere(&place, &host, 2);
    let between = tab(&host);
    assert_eq!(living(&place.root), WAYS);
    host.caps.enforce_access();
    assert_eq!(living(&place.root), [""; 0]);
    assert!(!open(&host, &between));
    assert_eq!(rows(&host, "stopped").len(), 1);
}

#[test]
fn what_is_not_looked_for_because_a_terminal_is_open_is_told_of() {
    let held = tempfile::tempdir().expect("a folder");
    let place = Place::at(held.path(), "kept/alpha");
    let host = place.host();
    let _left = Left::unguarded(&host, &place);
    let hidden = Hidden::of(shell_folder(&place, &host));
    saved(&host, "sandboxed", 2);
    hidden.back();
    let other = tab(&host);
    let activity = layout_of(&place.env).state_root().join("activity");
    fs::remove_dir_all(activity).expect("no row is left");
    saved(&host, "sandboxed", 3);
    assert!(open(&host, &other));
    assert_eq!(living(&place.root), DETACHED);
    assert_eq!(rows(&host, "end_unknown"), [TERMINAL_UNTOLD]);
}

#[test]
fn where_the_projects_cannot_be_told_what_may_keep_the_access_is() {
    let held = tempfile::tempdir().expect("a folder");
    let place = Place::at(held.path(), "kept/alpha");
    drop(place.host());
    let state = layout_of(&place.env).state_root().to_path_buf();
    fs::create_dir_all(state.join("agent-records")).expect("the records' folder");
    fs::write(state.join("agent-records/terminals.unended"), "[{").expect("a file");
    let host = place.host();
    let listed = state.join("ide-shell");
    fs::create_dir_all(&listed).expect("the terminals' folder");
    fs::write(listed.join("another"), "").expect("what nothing can be told by");
    let _left = Left::unguarded(&host, &place);
    let hidden = Hidden::of(listed);
    saved(&host, "sandboxed", 2);
    assert_eq!(rows(&host, "end_unknown"), [TERMINAL_UNTOLD]);
    hidden.back();
    saved(&host, "sandboxed", 3);
    assert_eq!(living(&place.root), [""; 0]);
}

#[test]
fn a_terminal_whose_shell_ended_by_itself_holds_no_move_back() {
    for (root, goes) in [
        ("kept/alpha", (|_, host| host.moved()) as Going),
        ("projects/alpha", home_moved),
    ] {
        for shown in [Shown::Tab, Shown::Editor] {
            let held = tempfile::tempdir().expect("a folder");
            let place = Place::at(held.path(), root);
            let host = place.host();
            let left = Left::open(&host, &place, "own_branch", shown);
            let stays = goes(&place, &host);
            assert!(refused(&stays), "{root} {shown:?}: {stays}");
            left.typed("exit\r");
            let mut gone = Value::Null;
            let went = poll_until(Instant::now() + WAIT / 3, || {
                gone = goes(&place, &host);
                !refused(&gone)
            });
            assert!(went, "{root} {shown:?}: {gone}");
            assert!(open(&host, &left.terminal), "its output can still be read");
        }
    }
}

/// Ends the warden of the project's running editor. Output: the editor's data folder.
pub(super) fn unguarded_editor(place: &Place, host: &Host) -> PathBuf {
    let data = editor_folder(place, host).join("server-data");
    let leader = fs::read_to_string(data.join("leader")).expect("its number");
    end_warden(leader.trim().parse().expect("a number"), &[]);
    data
}

#[test]
fn a_lowering_ends_what_an_editor_left_running_or_says_that_the_old_access_may_go_on() {
    for stopped_before in [false, true] {
        let held = tempfile::tempdir().expect("a folder");
        let place = Place::at(held.path(), "kept/alpha");
        let host = place.host();
        editing(&place, &host, "own_branch");
        let hidden = Hidden::of(unguarded_editor(&place, &host));
        if stopped_before {
            let stop = json!({ "do": "stop", "project": host.project });
            let stopped = String::from_utf8(host.dispatch.editor(stop)).expect("a reply");
            assert!(stopped.contains("editor_stop_unconfirmed"), "{stopped}");
        } else {
            saved(&host, "sandboxed", 2);
            let untold = TERMINAL_UNTOLD
                .replace("a closed terminal of this project", "this project's editor");
            assert_eq!(rows(&host, "end_unknown"), [untold]);
        }
        assert_eq!(living(&place.root), ["double"]);
        hidden.back();
        saved(&host, "sandboxed", if stopped_before { 2 } else { 3 });
        let left = living(&place.root);
        assert!(left.is_empty(), "{stopped_before}: {left:?} lives on");
        let told = rows(&host, "end_unknown").len();
        assert_eq!(told, usize::from(!stopped_before));
    }
}

/// Asks the system, from inside a sandbox, to start a program outside it: with `launchctl` and with
/// `at`. Each answer's code is written beside the script.
const HANDS_OVER: &str = r#"my ($label, $top, $out) = @ARGV;
sub answer { open(my $f, '>', "$top/$_[0].part") or die; print $f $?; close $f; rename("$top/$_[0].part", "$top/$_[0].code") }
system('/bin/launchctl', 'submit', '-l', $label, '--', '/usr/bin/touch', "$out/launchd"); answer('launchd');
open(my $at, '|-', '/usr/bin/at', 'now') and do { print $at "/usr/bin/touch $out/at\n"; close $at }; answer('at');
"#;

/// Takes a label from the owner's launchd, should the row have put it there.
struct Label(String);

impl Label {
    fn known(&self) -> bool {
        let mut asked = Command::new("/bin/launchctl");
        let asked = asked.args(["list", &self.0]);
        let asked = asked.stdout(Stdio::null()).stderr(Stdio::null());
        spawn_gate::spawn(asked)
            .and_then(|mut asked| asked.wait())
            .expect("launchctl answers")
            .success()
    }
}

impl Drop for Label {
    fn drop(&mut self) {
        if self.known() {
            let mut remove = Command::new("/bin/launchctl");
            let _ = remove.args(["remove", &self.0]).status();
        }
    }
}

#[test]
fn a_confined_terminal_and_editor_cannot_have_the_system_start_a_program_for_them() {
    for shown in [Shown::Tab, Shown::Editor] {
        let held = tempfile::tempdir().expect("a folder");
        let place = Place::at(held.path(), "kept/alpha");
        let host = place.host();
        let label = Label(format!("crazyagent.row.{}.{shown:?}", std::process::id()));
        let script = place.root.join("over.pl");
        fs::write(&script, HANDS_OVER).expect("the program");
        let (top, out) = (place.root.display(), place.other());
        let words = [label.0.clone(), top.to_string(), out.display().to_string()];
        let _left = match shown {
            Shown::Tab => {
                let left = Left::open(&host, &place, "own_branch", shown);
                let line = format!("/usr/bin/perl {} {}\r", script.display(), words.join(" "));
                left.typed(&line);
                Some(left)
            }
            Shown::Editor => {
                let task = format!("{}\n{}\n", script.display(), words.join("\n"));
                editing_with(&place, &host, "own_branch", &task);
                None
            }
        };
        for way in ["launchd", "at"] {
            let answer = place.root.join(format!("{way}.code"));
            assert!(poll_until(Instant::now() + WAIT, || answer.exists()));
            let code = fs::read_to_string(answer).expect("its code");
            assert_ne!(code, "0", "{shown:?}: {way} took a program");
            assert!(!out.join(way).exists(), "{shown:?}: {way} started it");
        }
        assert!(!label.known(), "{shown:?}: launchd has it");
    }
}

#[test]
fn what_a_terminal_left_is_looked_for_before_a_move_takes_the_store() {
    for picking in [
        Picking::PlanProjectMove,
        Picking::MoveProject,
        Picking::MoveHome,
    ] {
        let held = tempfile::tempdir().expect("a folder");
        let place = Place::at(held.path(), "kept/alpha");
        let host = place.host();
        let target = place.base.join("projects/alpha");
        let value = match picking {
            Picking::MoveProject => json!([host.project, place.root, target, "move"]).to_string(),
            Picking::MoveHome => place.base.join("next").display().to_string(),
            _ => host.project.clone(),
        };
        let left = Left::unguarded(&host, &place);
        assert!(!left.close(), "the end was confirmed");
        std::thread::scope(|scope| {
            let ended = host.dispatch.holding_the_store(|| {
                scope.spawn(|| host.pick(picking, &value));
                poll_until(Instant::now() + WAIT / 3, || living(&place.root).is_empty())
            });
            assert!(ended, "{picking:?} looks with the store held");
        });
    }
}
