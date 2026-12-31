use std::fs;
use std::path::PathBuf;

use super::{Record, Records, Removal, State};

fn record(id: &str, project: &str, state: State) -> Record {
    Record {
        id: id.to_owned(),
        project: project.to_owned(),
        root: PathBuf::from("/"),
        harness: "claude-code".to_owned(),
        task: "t".to_owned(),
        state,
        branch: format!("agent/{id}"),
        base: "b".to_owned(),
        target: "main".to_owned(),
        account: 1,
        terminal: false,
        started_ms: 1,
        own_branch: false,
        kept: None,
        kept_head: None,
        accepted: None,
        accepted_at_ms: 0,
        copy_changed: false,
        removal: Removal::None,
        removal_ms: 0,
        read_ms: 0,
        landed_on: None,
        started_from: None,
        brought: Vec::new(),
        session: None,
        writer: Default::default(),
    }
}

#[test]
fn only_running_agents_are_counted_each_in_its_own_project() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut records = Records::open(folder.path()).expect("opens");
    for (id, project, state) in [
        ("ag-1", "one", State::Running),
        ("ag-2", "one", State::Running),
        ("ag-3", "one", State::Stopped),
        ("ag-4", "two", State::Running),
        ("ag-5", "three", State::Finished),
    ] {
        records.put(record(id, project, state)).expect("written");
    }
    let mut session = record("ag-6", "three", State::Running);
    session.task = "Interactive session".into();
    records.put(session).expect("written");
    let counted: Vec<(&str, u32)> = records.running().into_iter().collect();
    assert_eq!(counted, [("one", 2), ("two", 1)]);
}

#[test]
fn a_record_without_a_terminal_or_a_start_time_loads_as_headless_at_an_unknown_time() {
    let folder = tempfile::tempdir().expect("a folder");
    for (id, task) in [("ag-1", "fix the bug"), ("ag-2", "Interactive session")] {
        let old = format!(
            r#"{{"id":"{id}","project":"one","root":"/","harness":"claude-code","task":"{task}","state":"finished","branch":"agent/{id}","base":"b","target":"main","account":1}}"#
        );
        fs::write(folder.path().join(format!("{id}.json")), old).expect("written");
    }
    let records = Records::open(folder.path()).expect("opens");
    let task = records.get("ag-1").expect("a task agent loads");
    assert_eq!((task.terminal, task.started_ms), (false, 0));
    assert_eq!((task.removal_ms, task.read_ms), (0, 0));
    let session = records.get("ag-2").expect("a session loads");
    assert_eq!((session.terminal, session.started_ms), (true, 0));
}

#[test]
fn how_far_a_deletion_is_outlives_a_reopen_and_an_old_begun_one_counts_as_failed() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut records = Records::open(folder.path()).expect("opens");
    let all = [Removal::None, Removal::Going, Removal::Failed];
    for (at, removal) in all.into_iter().enumerate() {
        let mut made = record(&format!("ag-{at}"), "one", State::Accepted);
        made.removal = removal;
        records.put(made).expect("written");
    }
    let new = fs::read_to_string(folder.path().join("ag-1.json")).expect("the record");
    let old = [
        ("ag-3", r#""copy_goes":true"#),
        ("ag-4", r#""copy_goes":false"#),
    ];
    for (id, begun) in old {
        let text = new.replace("ag-1", id);
        let text = text.replace(r#""removal":"going""#, begun);
        assert!(text.contains(begun), "{text}");
        fs::write(folder.path().join(format!("{id}.json")), text).expect("written");
    }
    let records = Records::open(folder.path()).expect("opens again");
    let read = |at: usize| records.get(&format!("ag-{at}")).expect("kept").removal;
    assert_eq!([0, 1, 2].map(read), all);
    assert_eq!([3, 4].map(read), [Removal::Failed, Removal::None]);
}

#[test]
fn the_role_a_record_was_written_with_outlives_a_reopen_and_an_old_one_is_read_by_its_task() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut records = Records::open(folder.path()).expect("opens");
    for (id, session) in [("ag-1", Some(false)), ("ag-2", Some(true)), ("ag-3", None)] {
        let mut made = record(id, "one", State::Finished);
        made.task = "Interactive session".into();
        made.session = session;
        records.put(made).expect("written");
    }
    let records = Records::open(folder.path()).expect("opens again");
    let read = |id| {
        let kept = records.get(id).expect("kept");
        (kept.is_session(), kept.terminal)
    };
    assert_eq!(read("ag-1"), (false, false));
    assert_eq!(read("ag-2"), (true, true));
    assert_eq!(read("ag-3"), (true, true));
}

#[test]
fn a_workflow_start_is_kept_as_an_empty_file_of_the_owners_alone() {
    use std::os::unix::fs::PermissionsExt;
    let folder = tempfile::tempdir().expect("tempdir");
    let records = Records::open(folder.path()).expect("opens");
    assert!(!records.workflow("ag-1"));
    records.note_workflow("ag-1").expect("noted");
    assert!(records.workflow("ag-1"));
    let file = folder.path().join("ag-1.workflow");
    let mode = std::fs::metadata(&file).expect("made").permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    std::fs::write(&file, b"old").expect("old bytes");
    records.note_workflow("ag-1").expect("noted again");
    assert_eq!(std::fs::read(&file).expect("read"), b"");
}

#[test]
fn a_new_graph_note_takes_the_last_ones_place_whole_and_is_the_owners_alone() {
    use std::io::Read as _;
    use std::os::unix::fs::PermissionsExt;
    let folder = tempfile::tempdir().expect("a folder");
    let records = Records::open(folder.path()).expect("opens");
    records.note_graph("ag-1", "first").expect("noted");
    let file = folder.path().join("ag-1.graph");
    let mut last = fs::File::open(&file).expect("the note");
    records.note_graph("ag-1", "").expect("noted again");
    let mut text = String::new();
    last.read_to_string(&mut text).expect("read");
    assert_eq!(text, "first");
    let note = records.graph_note("ag-1").expect("read");
    assert_eq!(note.as_deref(), Some(""));
    let mode = fs::metadata(&file).expect("made").permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
}
