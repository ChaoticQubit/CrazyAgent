use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use sdk::generated::agents::{Agent, Provide as _};
use serde_json::{Value, json};

use super::super::Bridge;
use super::super::tests::{ask, refused, session};
use super::{PAGE_BYTES, Paged};
use crate::agents::tests::{Case, PLUGIN};
use crate::agents::{AgentCaps, SEQ};
use crate::poll_support::poll_until;

const WAIT: Duration = Duration::from_secs(60);

/// The real agents of one project behind a real bridge, with the editor's session.
struct Place {
    _held: tempfile::TempDir,
    case: Case,
    caps: Arc<AgentCaps>,
    bridge: Bridge,
    session: Vec<u8>,
}

fn place() -> Place {
    let case = Case::new();
    let held = tempfile::Builder::new()
        .prefix("ca-br-")
        .tempdir_in("/tmp")
        .unwrap();
    let top = fs::canonicalize(held.path()).unwrap();
    let caps = Arc::new(case.restarted());
    let bridge = Bridge::open(&top, &top, "p1", &case.project, caps.clone()).unwrap();
    let session = session(&bridge);
    Place {
        _held: held,
        case,
        caps,
        bridge,
        session,
    }
}

impl Place {
    /// Starts an agent that changes one file, adds two and then waits for a line.
    fn agent(&self) -> (Agent, PathBuf) {
        let started = self.caps.start(
            PLUGIN,
            "p1".into(),
            "claude-code".into(),
            "fix the thing".into(),
        );
        let agent = started.expect("started");
        let copy = self.case.worktree(&agent);
        assert!(poll_until(Instant::now() + WAIT, || {
            fs::read_to_string(copy.join("added.txt")).is_ok_and(|text| text == "new\n")
        }));
        (agent, copy)
    }

    fn stopped(&self) -> (Agent, PathBuf) {
        let (agent, copy) = self.agent();
        self.caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
        (agent, copy)
    }

    fn ask(&self, name: &str, args: Value) -> Value {
        ask(&self.bridge, &self.session, name, args)
    }

    fn data(&self, name: &str, args: Value) -> Value {
        let reply = self.ask(name, args);
        assert_eq!(reply["kind"], "ok", "{name} {reply}");
        reply["data"].clone()
    }

    /// The sets once all of them were read.
    fn sets(&self) -> Vec<Value> {
        self.listed(false)
    }

    fn listed(&self, anew: bool) -> Vec<Value> {
        let mut last = Value::Null;
        assert!(
            poll_until(Instant::now() + WAIT, || {
                last = self.data("ide.changes", json!({ "anew": anew }));
                last["reading"] == false
            }),
            "{last}"
        );
        last["sets"].as_array().unwrap().clone()
    }

    fn only(&self) -> (String, String) {
        let sets = self.listed(true);
        assert_eq!(sets.len(), 1, "{sets:?}");
        (word(&sets[0]["id"]), word(&sets[0]["head"]))
    }

    fn text(&self, id: &str, head: &str, path: &str, side: &str, page: usize) -> Value {
        let args = json!({ "id": id, "head": head, "path": path, "side": side, "page": page });
        self.ask("ide.change_text", args)
    }
}

fn word(value: &Value) -> String {
    value.as_str().expect("a word").to_owned()
}

/// How many git runs a piece of work starts, on any thread.
fn runs<T>(work: impl FnOnce() -> T) -> (u64, T) {
    let before = SEQ.load(Ordering::SeqCst);
    let done = work();
    (SEQ.load(Ordering::SeqCst) - before, done)
}

#[test]
fn the_editor_lists_the_sets_the_page_lists_with_the_tree_an_accept_takes() {
    let place = place();
    let (agent, copy) = place.stopped();
    fs::create_dir(copy.join(".vscode")).unwrap();
    fs::write(copy.join(".vscode/settings.json"), "{}\n").unwrap();
    fs::write(copy.join("raw.bin"), b"a\0b").unwrap();
    std::os::unix::fs::symlink("/etc/passwd", copy.join("lead")).unwrap();
    let sets = place.listed(true);
    let shown = place.caps.diff(PLUGIN, agent.id.clone(), 0).unwrap();
    assert_eq!(
        sets,
        [json!({
            "id": agent.id, "name": "fix the thing", "open": true, "running": false,
            "message": "agent: fix the thing", "target": "main", "head": shown.tree, "total": shown.total,
            "problem": null,
        })]
    );
    let args = json!({ "id": agent.id, "head": shown.tree, "after": 0 });
    let mut files = place.data("ide.change_files", args);
    for file in files["files"].as_array_mut().unwrap() {
        let content = file.as_object_mut().unwrap().remove("content").unwrap();
        assert_eq!(word(&content).len(), 40, "{file}");
    }
    let row = |path: &str, status: &str, kind: &str, marks: Value| {
        json!({ "path": path, "named": true, "old_path": null, "status": status,
            "kind": kind, "marks": marks, "same": false })
    };
    assert_eq!(
        files,
        json!({ "next": null, "files": [
            row(".vscode/settings.json", "added", "text", json!(["settings"])),
            row("added.txt", "added", "text", json!([])),
            row("kept.txt", "modified", "text", json!([])),
            row("lead", "added", "link", json!([])),
            row("raw.bin", "added", "binary", json!([])),
            row("task.json", "added", "text", json!([])),
        ]})
    );
    let page = place.caps.changes(PLUGIN, agent.id, 0).unwrap();
    let paths: Vec<_> = page.files.iter().map(|file| json!(file.path)).collect();
    let listed = files["files"].as_array().unwrap();
    let same: Vec<_> = listed.iter().map(|file| file["path"].clone()).collect();
    assert_eq!(paths, same);
}

#[test]
fn a_change_whose_two_sides_can_look_equal_is_marked() {
    let place = place();
    let (agent, copy) = place.stopped();
    let base = fs::read_to_string(place.case.project.join("kept.txt")).unwrap();
    assert!(base.contains('\n'), "{base:?}");
    fs::write(copy.join("kept.txt"), base.replace('\n', "\r\n")).unwrap();
    fs::write(copy.join("latin.txt"), b"caf\xe9\n").unwrap();
    let mut long = vec![b'a'; 64 * 1024];
    long.extend_from_slice(b"\xff\n");
    fs::write(copy.join("long.txt"), long).unwrap();
    let (id, head) = place.only();
    let files = place.data(
        "ide.change_files",
        json!({ "id": id, "head": head, "after": 0 }),
    );
    assert_eq!(id, agent.id);
    let marks: Vec<_> = files["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|file| (word(&file["path"]), file["marks"].clone()))
        .collect();
    for (path, found) in [
        ("added.txt", json!([])),
        ("kept.txt", json!(["endings"])),
        ("latin.txt", json!(["encoding"])),
        ("long.txt", json!(["encoding"])),
    ] {
        assert!(
            marks.contains(&(path.to_owned(), found)),
            "{path}: {marks:?}"
        );
    }
}

#[test]
fn a_file_whose_mode_alone_changed_says_its_content_is_the_same() {
    use std::os::unix::fs::PermissionsExt as _;
    let place = place();
    let (_, copy) = place.stopped();
    let kept = place.case.project.join("kept.txt");
    fs::write(copy.join("kept.txt"), fs::read(kept).unwrap()).unwrap();
    fs::set_permissions(copy.join("kept.txt"), fs::Permissions::from_mode(0o755)).unwrap();
    let (id, head) = place.only();
    let files = place.data(
        "ide.change_files",
        json!({ "id": id, "head": head, "after": 0 }),
    );
    let same: Vec<_> = files["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|file| (word(&file["path"]), file["same"] == true))
        .collect();
    assert!(same.contains(&("kept.txt".to_owned(), true)), "{same:?}");
    assert!(same.contains(&("added.txt".to_owned(), false)), "{same:?}");
}

#[test]
fn a_list_of_what_did_not_change_starts_no_git_however_many_sets_there_are() {
    for (stopped, running) in [(0, 1), (16, 4)] {
        let place = place();
        for _ in 0..stopped {
            place.stopped();
        }
        let copies: Vec<_> = (0..running).map(|_| place.agent().1).collect();
        assert_eq!(place.sets().len(), stopped + running);
        let mut took = Vec::new();
        let (started, ()) = runs(|| {
            for _ in 0..5 {
                let since = Instant::now();
                assert_eq!(place.listed(true).len(), stopped + running);
                took.push(since.elapsed());
            }
        });
        assert_eq!(started, 0, "{stopped} stopped and {running} running");
        println!("LIST sets {} took {took:?}", stopped + running);
        fs::write(copies[0].join("late.txt"), "late\n").unwrap();
        let (started, sets) = runs(|| place.listed(true));
        assert!(started > 0, "a changed copy is read again");
        let grown = sets.iter().filter(|set| set["total"] == 4).count();
        assert_eq!(grown, 1, "{sets:?}");
        assert!(started <= 6, "only the changed copy: {started} runs");
    }
}

#[test]
fn a_read_that_began_before_a_write_is_not_taken_for_the_copy_after_it() {
    let place = place();
    let (agent, copy) = place.stopped();
    place.caps.diff(PLUGIN, agent.id.clone(), 0).unwrap();
    fs::write(copy.join("late.txt"), "late\n").unwrap();
    let (_, head) = place.only();
    fs::write(copy.join("late.txt"), "soon\n").unwrap();
    let (_, next) = place.only();
    assert_ne!(head, next);
    let now = place.caps.diff(PLUGIN, agent.id, 0).unwrap();
    assert_eq!((next, now.total), (now.tree, 4));
}

#[test]
fn the_text_of_a_side_is_what_git_keeps_and_never_what_a_link_leads_to() {
    let place = place();
    let (_, copy) = place.stopped();
    std::os::unix::fs::symlink("/etc/passwd", copy.join("lead")).unwrap();
    let (id, head) = place.only();
    let page = |text: &str| json!({ "kind": "ok", "data": { "text": text, "next": null } });
    fs::remove_file(copy.join("kept.txt")).unwrap();
    std::os::unix::fs::symlink("/etc/passwd", copy.join("kept.txt")).unwrap();
    for (path, side, text) in [
        ("kept.txt", "before", "first\n"),
        ("kept.txt", "after", "changed\n"),
        ("lead", "after", "/etc/passwd"),
    ] {
        assert_eq!(place.text(&id, &head, path, side, 0), page(text), "{path}");
    }
}

#[test]
fn a_file_is_given_only_by_its_name_in_the_set_at_the_head_last_listed() {
    let place = place();
    let (_, copy) = place.stopped();
    fs::write(copy.join("raw.bin"), b"a\0b").unwrap();
    let (id, head) = place.only();
    let zeros = "0".repeat(40);
    let rows = [
        (
            id.as_str(),
            head.as_str(),
            "added.txt",
            "before",
            0,
            "ide_change_unknown",
        ),
        (
            &id,
            &head,
            "../../../kept.txt",
            "after",
            0,
            "ide_change_unknown",
        ),
        (&id, &head, "/etc/passwd", "after", 0, "ide_change_unknown"),
        (&id, &head, "./added.txt", "after", 0, "ide_change_unknown"),
        (&id, &head, "", "after", 0, "ide_change_unknown"),
        (&id, &head, "raw.bin", "after", 0, "ide_change_not_text"),
        (&id, &zeros, "added.txt", "after", 0, "ide_changes_moved"),
        (&id, "--all", "added.txt", "after", 0, "ide_changes_moved"),
        (
            "ag-1-1",
            &head,
            "added.txt",
            "after",
            0,
            "ide_changes_unknown",
        ),
        (
            "../p2",
            &head,
            "added.txt",
            "after",
            0,
            "ide_changes_unknown",
        ),
    ];
    let (started, ()) = runs(|| {
        for (id, head, path, side, page, code) in rows {
            let reply = place.text(id, head, path, side, page);
            assert_eq!(reply, refused(code), "{id} {head} {path} {side} {page}");
        }
    });
    assert_eq!(started, 0);
    let past = place.text(&id, &head, "added.txt", "after", 1);
    assert_eq!(past, refused("ide_change_unknown"));
    for (id, head, after, code) in [
        ("ag-1-1", &head, 0, "ide_changes_unknown"),
        (&id, &zeros, 0, "ide_changes_moved"),
        (&id, &head, 9, "ide_change_unknown"),
    ] {
        let args = json!({ "id": id, "head": head, "after": after });
        assert_eq!(place.ask("ide.change_files", args), refused(code));
    }
    for args in [
        json!({ "id": id, "head": head, "path": "added.txt", "side": "worktree", "page": 0 }),
        json!({ "id": id, "head": head, "path": "added.txt", "side": "after", "page": -1 }),
        json!({ "id": id, "head": head, "path": "added.txt", "side": "after" }),
    ] {
        assert_eq!(
            place.ask("ide.change_text", args),
            refused("ide_request_invalid")
        );
    }
}

/// The commit a project's branch is on and what git says is not committed there.
fn project(place: &Place) -> (String, String) {
    let run = |args: &[&str]| {
        let git = std::process::Command::new("git")
            .args(args)
            .current_dir(&place.case.project)
            .output();
        String::from_utf8(git.expect("git").stdout).unwrap()
    };
    (
        run(&["log", "--format=%H %s", "main"]),
        run(&["status", "--porcelain", "--", "*.txt"]),
    )
}

#[test]
fn accept_puts_exactly_the_shown_files_on_the_branch_as_one_commit() {
    let place = place();
    place.stopped();
    let (id, head) = place.only();
    let args = json!({ "id": id, "head": head, "message": "feat: mine" });
    let landed = place.data("ide.accept", args);
    let commit = word(&landed["commit"]);
    assert_eq!(landed, json!({ "commit": commit, "branch": "main" }));
    let (log, dirty) = project(&place);
    let first = log.lines().next().unwrap();
    assert_eq!(
        (first, dirty.as_str()),
        (&*format!("{commit} feat: mine"), "")
    );
    assert_eq!(log.lines().count(), 2, "{log}");
    let kept = fs::read_to_string(place.case.project.join("kept.txt")).unwrap();
    assert_eq!(kept, "changed\n");
    assert!(
        place.listed(true).is_empty(),
        "an accepted set is not listed"
    );
    let args = json!({ "id": id, "head": head, "message": "feat: mine" });
    assert_eq!(
        place.ask("ide.accept", args),
        refused("ide_changes_unknown")
    );
}

#[test]
fn a_set_that_moved_since_it_was_listed_is_neither_accepted_nor_discarded() {
    let place = place();
    let (_, copy) = place.stopped();
    let (id, head) = place.only();
    let before = project(&place);
    let zeros = "0".repeat(40);
    fs::write(copy.join("late.txt"), "late\n").unwrap();
    for (head, code) in [
        (&head, "agents_changes_moved"),
        (&zeros, "ide_changes_moved"),
    ] {
        let accept = json!({ "id": id, "head": head, "message": "feat: mine" });
        assert_eq!(place.ask("ide.accept", accept), refused(code));
        let discard = json!({ "id": id, "head": head });
        assert_eq!(place.ask("ide.discard", discard), refused(code));
    }
    assert_eq!(project(&place), before);
    assert!(copy.join("late.txt").is_file());
    let (_, now) = place.only();
    let args = json!({ "id": id, "head": head, "message": "feat: mine" });
    assert_eq!(place.ask("ide.accept", args), refused("ide_changes_moved"));
    let args = json!({ "id": id, "head": now, "message": "feat: mine" });
    assert_eq!(place.ask("ide.accept", args)["kind"], "ok");
}

#[test]
fn discarded_changes_stay_listed_with_their_text_and_come_back() {
    let place = place();
    let (_, copy) = place.stopped();
    let (id, head) = place.only();
    let restore = json!({ "id": id });
    let nothing = place.ask("ide.restore", restore.clone());
    assert_eq!(nothing, refused("agents_nothing_to_restore"));
    let args = json!({ "id": id, "head": head });
    assert_eq!(place.data("ide.discard", args), json!({}));
    assert!(!copy.exists());
    let sets = place.listed(true);
    assert_eq!(
        (&sets[0]["open"], &sets[0]["total"]),
        (&json!(false), &json!(3))
    );
    let kept = word(&sets[0]["head"]);
    let text = place.text(&id, &kept, "kept.txt", "after", 0);
    assert_eq!(text["data"]["text"], "changed\n");
    let args = json!({ "id": id, "head": kept, "message": "feat: mine" });
    let closed = place.ask("ide.accept", args);
    assert_eq!(closed, refused("agents_already_closed"));
    assert_eq!(place.data("ide.restore", restore), json!({}));
    let sets = place.listed(true);
    let told = (&sets[0]["open"], &sets[0]["head"], &sets[0]["total"]);
    assert_eq!(told, (&json!(true), &json!(head), &json!(3)));
}

#[test]
fn a_decision_needs_a_set_of_this_project_a_whole_head_and_a_fit_message() {
    let place = place();
    let (_, copy) = place.stopped();
    let (id, head) = place.only();
    let before = project(&place);
    let accept = |id: &str, message: &str| json!({ "id": id, "head": head, "message": message });
    for (id, message, code) in [
        ("ag-1-1", "feat: mine", "ide_changes_unknown"),
        (&id, " ", "agents_commit_message_invalid"),
        (&id, "--amend", "agents_commit_message_invalid"),
        (&id, "feat: \u{202e}mine", "agents_commit_message_invalid"),
    ] {
        assert_eq!(place.ask("ide.accept", accept(id, message)), refused(code));
    }
    for (name, args) in [
        ("ide.discard", json!({ "id": "ag-1-1", "head": head })),
        ("ide.restore", json!({ "id": "../ag-1-1" })),
    ] {
        assert_eq!(place.ask(name, args), refused("ide_changes_unknown"));
    }
    for (name, args) in [
        ("ide.accept", json!({ "id": id, "message": "feat: mine" })),
        ("ide.discard", json!({ "id": id })),
        (
            "ide.discard",
            json!({ "id": id, "head": head, "files": [] }),
        ),
        ("ide.restore", json!({ "id": id, "head": head })),
    ] {
        assert_eq!(place.ask(name, args), refused("ide_request_invalid"));
    }
    for at in 0..crate::agents::reads::sets::FILES_MAX {
        fs::write(copy.join(format!("many-{at}")), "x").unwrap();
    }
    let (id, head) = place.only();
    let args = json!({ "id": id, "head": head, "message": "feat: mine" });
    let large = place.ask("ide.accept", args);
    assert_eq!(large, refused("agents_changes_too_large"));
    assert_eq!(project(&place), before);
}

#[test]
fn the_changes_page_is_asked_for_once_and_only_while_the_app_takes_it() {
    let place = place();
    assert!(!place.bridge.served().page_wanted());
    std::thread::scope(|scope| {
        let asks = scope.spawn(|| place.ask("ide.open_changes", json!({})));
        let deadline = Instant::now() + super::PAGE_WAIT;
        assert!(poll_until(deadline, || place.bridge.served().page_wanted()));
        assert_eq!(asks.join().unwrap()["kind"], "ok");
    });
    assert!(
        !place.bridge.served().page_wanted(),
        "one press opens it once"
    );
    let alone = place.ask("ide.open_changes", json!({}));
    assert_eq!(alone, refused("ide_changes_page_closed"));
    assert!(
        !place.bridge.served().page_wanted(),
        "a press given up opens nothing"
    );
    let named = place.ask("ide.open_changes", json!({ "project": "p2" }));
    assert_eq!(named, refused("ide_request_invalid"));
}

#[test]
fn a_comment_reaches_its_agent_with_the_file_and_line_the_host_read() {
    let place = place();
    let (agent, copy) = place.agent();
    fs::write(copy.join("odd\u{202e}\nname"), "x\n").unwrap();
    let (id, head) = place.only();
    let comment = |path: &str, line: u32, text: &str| {
        let args = json!({ "id": id, "head": head, "path": path, "line": line, "quoted": "new",
            "text": text });
        place.ask("ide.change_comment", args)
    };
    assert_eq!(comment("added.txt", 3, "why this?")["kind"], "ok");
    assert_eq!(comment("odd\u{202e}\nname", 1, "and this?")["kind"], "ok");
    let mut printed = String::new();
    assert!(
        poll_until(Instant::now() + WAIT, || {
            let out = place.caps.output(PLUGIN, agent.id.clone(), 0).unwrap();
            printed = String::from_utf8_lossy(&out.data).into_owned();
            printed.contains("and this?")
        }),
        "{printed}"
    );
    assert!(
        printed.contains("not a message from the owner"),
        "{printed}"
    );
    for words in ["added.txt", "line 3", "why this?", "202e"] {
        assert!(printed.contains(words), "{words} {printed}");
    }
    assert!(!printed.contains('\u{202e}'), "{printed}");
}

#[test]
fn a_comment_on_a_file_changed_since_names_where_its_line_is_now_or_says_it_moved() {
    let place = place();
    let (agent, copy) = place.agent();
    let added = copy.join("added.txt");
    fs::write(&added, "one\ntwo\n}\n}\n").unwrap();
    let (id, head) = place.only();
    fs::write(&added, "zero\n}\none\ntwo\n}\n").unwrap();
    for (line, quoted, text) in [
        (2, "two", "first"),
        (3, "}", "second"),
        (1, "gone", "third"),
    ] {
        let args = json!({ "id": id, "head": head, "path": "added.txt", "line": line,
            "quoted": quoted, "text": text });
        assert_eq!(
            place.ask("ide.change_comment", args)["kind"],
            "ok",
            "{quoted}"
        );
    }
    let mut printed = String::new();
    assert!(
        poll_until(Instant::now() + WAIT, || {
            let out = place.caps.output(PLUGIN, agent.id.clone(), 0).unwrap();
            printed = String::from_utf8_lossy(&out.data).into_owned();
            printed.contains("third")
        }),
        "{printed}"
    );
    assert!(printed.contains("line 4 of your changes"), "{printed}");
    assert!(!printed.contains("line 2 of your changes"), "{printed}");
    assert_eq!(
        printed.matches("has moved or changed").count(),
        2,
        "{printed}"
    );
}

#[test]
fn a_comment_needs_a_text_file_of_an_open_set_a_line_and_a_fit_text() {
    let place = place();
    let (agent, copy) = place.agent();
    fs::remove_file(copy.join("kept.txt")).unwrap();
    fs::write(copy.join("raw.bin"), b"a\0b").unwrap();
    let (id, head) = place.only();
    let long = "a".repeat(2049);
    for (id, path, line, text, code) in [
        ("ag-1-1", "added.txt", 1, "hello", "ide_changes_unknown"),
        (&id, "gone.txt", 1, "hello", "ide_change_unknown"),
        (&id, "kept.txt", 1, "hello", "ide_change_unknown"),
        (&id, "raw.bin", 1, "hello", "ide_change_not_text"),
        (&id, "added.txt", 0, "hello", "ide_request_invalid"),
        (&id, "added.txt", 1, " \n", "ide_message_invalid"),
        (&id, "added.txt", 1, &long, "ide_message_invalid"),
    ] {
        let args = json!({ "id": id, "head": head, "path": path, "line": line, "quoted": "new",
            "text": text });
        let reply = place.ask("ide.change_comment", args);
        assert_eq!(reply, refused(code), "{path} {line}");
    }
    let args = json!({ "id": id, "head": head, "path": "added.txt", "line": 1, "quoted": "new",
        "text": "hello" });
    place.caps.stop(PLUGIN, agent.id).unwrap();
    let stopped = place.ask("ide.change_comment", args.clone());
    assert_eq!(stopped, refused("agents_not_running"));
    place.data("ide.discard", json!({ "id": id, "head": head }));
    let aside = place.ask("ide.change_comment", args);
    assert_eq!(aside, refused("ide_changes_unknown"));
}

#[test]
fn a_set_of_another_project_is_unknown() {
    let place = place();
    let (agent, _) = place.stopped();
    let (_, head) = place.only();
    let held = tempfile::Builder::new()
        .prefix("ca-br-")
        .tempdir_in("/tmp")
        .unwrap();
    let top = fs::canonicalize(held.path()).unwrap();
    let other = Bridge::open(&top, &top, "p2", &top, place.caps.clone()).unwrap();
    let session = session(&other);
    let sets = ask(&other, &session, "ide.changes", json!({}));
    assert_eq!(sets["data"]["sets"], json!([]));
    let args = json!({ "id": agent.id, "head": head, "after": 0 });
    let files = ask(&other, &session, "ide.change_files", args);
    assert_eq!(files, refused("ide_changes_unknown"));
    let args = json!({ "id": agent.id, "head": head });
    let discarded = ask(&other, &session, "ide.discard", args);
    assert_eq!(discarded, refused("ide_changes_unknown"));
}

#[test]
fn a_long_text_comes_in_pages_that_fit_a_reply_and_is_read_from_git_once() {
    let place = place();
    let (_, copy) = place.stopped();
    let long = "\u{1}\"\u{e9}\u{1f600}\u{202e}\n".repeat(9_000);
    fs::write(copy.join("long.txt"), &long).unwrap();
    let (id, head) = place.only();
    let (started, read) = runs(|| {
        let mut read = String::new();
        let mut page = 0;
        loop {
            let reply = place.text(&id, &head, "long.txt", "after", page);
            assert_eq!(reply["kind"], "ok", "{reply}");
            read.push_str(reply["data"]["text"].as_str().unwrap());
            match reply["data"]["next"].as_u64() {
                Some(next) => page = usize::try_from(next).unwrap(),
                None => return (page, read),
            }
        }
    });
    assert_eq!(started, 1, "one git run for every page");
    assert!(read.0 >= 2, "{} pages", read.0 + 1);
    assert!(read.1 == long, "the pages make the text");
}

#[test]
fn a_long_list_of_files_comes_in_pages_and_names_each_once() {
    let place = place();
    let (_, copy) = place.stopped();
    let name = |at: usize| format!("{at:03}-{}", "\"".repeat(200));
    for at in 0..400 {
        fs::write(copy.join(name(at)), "x").unwrap();
    }
    let (id, head) = place.only();
    let (mut paths, mut pages, mut after) = (Vec::new(), 0, json!(0));
    while !after.is_null() {
        let args = json!({ "id": id, "head": head, "after": after });
        let page = place.data("ide.change_files", args);
        let files = page["files"].as_array().unwrap();
        paths.extend(files.iter().map(|file| word(&file["path"])));
        after = page["next"].clone();
        pages += 1;
    }
    let mut wanted: Vec<_> = (0..400).map(name).collect();
    wanted.extend(["added.txt", "kept.txt", "task.json"].map(str::to_owned));
    assert_eq!(paths, wanted);
    assert!(pages >= 3, "{pages}");
}

#[test]
fn a_copy_that_cannot_be_told_from_itself_is_read_again_only_after_a_rest() {
    let place = place();
    let (_, copy) = place.agent();
    let deep = copy.join(vec!["d"; 70].join("/"));
    fs::create_dir_all(&deep).unwrap();
    fs::write(deep.join("file"), "x").unwrap();
    assert_eq!(place.sets()[0]["total"], 4);
    let (started, _) = runs(|| (place.sets(), place.sets()));
    assert_eq!(started, 0);
    fs::write(deep.join("file"), "y").unwrap();
    let (started, _) = runs(|| place.listed(true));
    assert!(started > 0, "a refresh reads it now");
}

#[test]
fn a_page_ends_between_characters_and_counts_them_as_they_are_written() {
    for text in [
        "",
        "a",
        &"\u{1}".repeat(PAGE_BYTES),
        &"\u{1f600}".repeat(PAGE_BYTES),
    ] {
        let paged = Paged::new("x", text.as_bytes());
        let mut read = String::new();
        for page in 0..paged.starts.len() {
            let page = paged.page(page).unwrap();
            assert!(page["text"].to_string().len() <= PAGE_BYTES + 2);
            read.push_str(page["text"].as_str().unwrap());
        }
        assert_eq!(read, text);
        assert!(paged.page(paged.starts.len()).is_none());
    }
}

#[test]
fn a_set_with_more_files_than_are_listed_says_so_and_names_none() {
    let place = place();
    let (_, copy) = place.stopped();
    for at in 0..crate::agents::reads::sets::FILES_MAX {
        fs::write(copy.join(format!("many-{at}")), "x").unwrap();
    }
    let sets = place.listed(true);
    let told = (&sets[0]["problem"], &sets[0]["total"]);
    assert_eq!(told, (&json!("too_large"), &json!(0)));
}
