use std::os::unix::fs::symlink;
use std::thread;

use super::*;

/// A project with a file, a folder, links in and out of it, and one agent's file.
fn filled() -> Place {
    let place = place();
    let tree = place.root.join(".crazyagent/worktrees/a1");
    fs::create_dir(place.root.join("src")).unwrap();
    fs::write(place.root.join("src/main.rs"), "fn main() {}").unwrap();
    fs::write(tree.join("lib.rs"), "").unwrap();
    let outside = place.root.parent().unwrap().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("secret"), "").unwrap();
    for (at, to) in [
        ("out", &outside),
        ("in", &place.root.join("src")),
        (".crazyagent/worktrees/a1/out", &outside),
        (".crazyagent/worktrees/a1/up", &place.root.join("src")),
        (".crazyagent/worktrees/a2", &tree),
    ] {
        symlink(to, place.root.join(at)).unwrap();
    }
    place
}

#[test]
fn a_reveal_reaches_the_editor_as_the_place_with_its_links_followed() {
    let place = filled();
    let session = place.session();
    let src = place.root.join("src");
    for (agent, path, shown) in [
        (None, "src/main.rs", src.join("main.rs")),
        (None, "in/main.rs", src.join("main.rs")),
        (None, "src", src.clone()),
        (None, "", place.root.clone()),
        (
            Some("a1"),
            "lib.rs",
            place.root.join(".crazyagent/worktrees/a1/lib.rs"),
        ),
    ] {
        let served = place.bridge.served();
        let asked = thread::spawn(move || served.reveal(agent, path, None));
        let given = place.ask(&session, "ide.next", json!({}))["data"].clone();
        assert_eq!(given["kind"], "reveal", "{given}");
        assert_eq!(given["path"], json!(shown), "{path}");
        assert_eq!(given.get("line"), None, "{given}");
        let answer = json!({"ask": given["ask"], "done": true});
        assert_eq!(place.ask(&session, "ide.answered", answer)["kind"], "ok");
        assert_eq!(asked.join().unwrap(), Ok(()));
    }
}

#[test]
fn a_reveal_out_of_the_project_or_through_a_link_out_is_refused_before_the_editor_hears_it() {
    let place = filled();
    let session = place.session();
    let served = place.bridge.served();
    let absolute = place.root.join("src/main.rs");
    for (agent, path, code) in [
        (None, "../outside/secret", "editor_path_invalid"),
        (None, "src/../../outside/secret", "editor_path_invalid"),
        (None, absolute.to_str().unwrap(), "editor_path_invalid"),
        (None, "src/main.rs\n", "editor_path_invalid"),
        (None, "out", "editor_path_outside"),
        (None, "out/secret", "editor_path_outside"),
        (None, "gone", "editor_path_missing"),
        (Some("a1"), "out/secret", "editor_path_outside"),
        (Some("a1"), "up/main.rs", "editor_path_outside"),
        (Some("a2"), "lib.rs", "ide_agent_unknown"),
        (Some("b1"), "lib.rs", "ide_agent_unknown"),
        (Some("../../src"), "main.rs", "ide_agent_unknown"),
    ] {
        assert_eq!(
            served.reveal(agent, path, None),
            Err(code.to_owned()),
            "{path}"
        );
    }
    served.asks.end();
    let next = place.ask(&session, "ide.next", json!({}));
    assert_eq!(
        next["data"],
        Value::Null,
        "something was asked of the editor"
    );
}

#[test]
fn edit_anyway_names_the_agent_and_takes_only_a_file_of_its_worktree() {
    let place = filled();
    let session = place.session();
    let edit = |agent: &str, path: &str| {
        place.ask(&session, "ide.edit", json!({"agent": agent, "path": path}))
    };
    assert_eq!(
        edit("a1", "lib.rs")["data"],
        json!({"name": "Fix the parser", "running": true})
    );
    for (agent, path, code) in [
        ("a1", "", "editor_path_invalid"),
        ("a1", "../../../src/main.rs", "editor_path_invalid"),
        ("a1", "out/secret", "editor_path_outside"),
        ("a1", "gone", "editor_path_missing"),
        ("a2", "lib.rs", "ide_agent_unknown"),
        ("b1", "lib.rs", "ide_agent_unknown"),
    ] {
        assert_eq!(edit(agent, path), refused(code), "{agent} {path}");
    }
    place.agents.closed.store(true, Ordering::SeqCst);
    assert_eq!(edit("a1", "lib.rs"), refused("ide_agent_files_closed"));
}

#[test]
fn a_reveal_of_a_line_tells_the_editor_the_line_and_refuses_no_line() {
    let place = filled();
    let session = place.session();
    let served = place.bridge.served();
    assert_eq!(
        served.reveal(None, "src/main.rs", Some(0)),
        Err("editor_path_invalid".to_owned())
    );
    let asked = thread::spawn(move || served.reveal(None, "src/main.rs", Some(12)));
    let given = place.ask(&session, "ide.next", json!({}))["data"].clone();
    assert_eq!(given["line"], 12, "{given}");
    let answer = json!({"ask": given["ask"], "done": true});
    assert_eq!(place.ask(&session, "ide.answered", answer)["kind"], "ok");
    assert_eq!(asked.join().unwrap(), Ok(()));
}
