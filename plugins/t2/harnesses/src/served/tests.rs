use super::*;
use alloc::collections::BTreeMap;
use alloc::vec;

#[derive(Default)]
struct Memory {
    found: Vec<Program>,
    open: Option<String>,
    asked: Vec<String>,
    records: BTreeMap<String, Vec<u8>>,
    events: Vec<String>,
}

impl Shelf for Memory {
    fn find(&mut self, program: &str) -> Result<Vec<Program>, Refusal> {
        self.asked.push(String::from(program));
        Ok(self
            .found
            .iter()
            .filter(|one| one.path.ends_with(program))
            .cloned()
            .collect())
    }

    fn refused(&mut self, program: &str) -> Result<Option<String>, Refusal> {
        self.asked.push(String::from(program));
        Ok(self.open.clone())
    }

    fn get(&mut self, key: &str) -> Result<Option<Vec<u8>>, Refusal> {
        Ok(self.records.get(key).cloned())
    }

    fn put(&mut self, key: &str, value: Vec<u8>) -> Result<(), Refusal> {
        self.records.insert(String::from(key), value);
        Ok(())
    }

    fn remove(&mut self, key: &str) -> Result<(), Refusal> {
        self.records.remove(key);
        Ok(())
    }

    fn chosen_event(&mut self, id: &str) -> Result<(), Refusal> {
        self.events.push(String::from(id));
        Ok(())
    }
}

fn program(path: &str, version: &str) -> Program {
    Program {
        path: String::from(path),
        version: Some(String::from(version)),
    }
}

fn two_codex() -> Memory {
    Memory {
        found: vec![
            program("/opt/a/codex", "1.0.0"),
            program("/opt/b/codex", "2.0.0"),
        ],
        ..Memory::default()
    }
}

#[test]
fn the_list_shows_each_harness_with_its_first_found_file() {
    let mut memory = two_codex();
    let rows = list(&mut memory).unwrap();
    assert_eq!(memory.asked, ["claude", "codex"]);
    assert_eq!(rows.len(), 2);
    assert_eq!((rows[0].id.as_str(), &rows[0].path), ("claude-code", &None));
    assert_eq!(rows[1].path.as_deref(), Some("/opt/a/codex"));
    assert_eq!(rows[1].version.as_deref(), Some("1.0.0"));
    assert!(!rows[1].chosen);
}

#[test]
fn a_chosen_file_is_kept_and_cleared_and_emits() {
    let mut memory = two_codex();
    let found = choose(&mut memory, "codex", Some(String::from("/opt/b/codex"))).unwrap();
    assert_eq!(found.path.as_deref(), Some("/opt/b/codex"));
    assert!(found.chosen && !found.gone);
    assert_eq!(found.candidates, ["/opt/a/codex", "/opt/b/codex"]);
    let versions = versions(&mut memory, "codex").unwrap();
    assert_eq!(versions.installed.as_deref(), Some("2.0.0"));
    assert_eq!(versions.latest, None);
    let cleared = choose(&mut memory, "codex", None).unwrap();
    assert_eq!(cleared.path.as_deref(), Some("/opt/a/codex"));
    assert!(!cleared.chosen);
    assert_eq!(memory.events, ["codex", "codex"]);
}

#[test]
fn a_file_the_search_does_not_return_is_refused_and_saves_nothing() {
    for (path, code) in [
        ("/tmp/codex", spec::PATH_NOT_FOUND),
        ("/opt/a/../b/codex", spec::PATH_PARENT),
        ("opt/a/codex", spec::PATH_NOT_ABSOLUTE),
        ("/opt/a/claude", spec::PATH_NOT_PROGRAM),
    ] {
        let mut memory = two_codex();
        assert_eq!(
            choose(&mut memory, "codex", Some(String::from(path))),
            Err(failed(code)),
            "{path}"
        );
        assert!(memory.records.is_empty() && memory.events.is_empty());
    }
    let mut memory = two_codex();
    assert_eq!(
        choose(&mut memory, "codex", Some("/".repeat(PATH_BYTES_MAX + 1))),
        Err(failed(spec::PATH_TOO_LONG))
    );
    assert_eq!(find(&mut memory, "pi"), Err(failed(spec::UNKNOWN)));
}

#[test]
fn a_chosen_file_that_is_gone_gives_way_to_the_first_found_and_says_so() {
    let mut memory = two_codex();
    choose(&mut memory, "codex", Some(String::from("/opt/b/codex"))).unwrap();
    memory.found.pop();
    let found = find(&mut memory, "codex").unwrap();
    assert_eq!(found.path.as_deref(), Some("/opt/a/codex"));
    assert!(found.chosen && found.gone);
    assert_eq!(found.candidates, ["/opt/a/codex"]);
    let row = &list(&mut memory).unwrap()[1];
    assert!(row.gone && row.path == found.path);
    assert_eq!(row.version.as_deref(), Some("1.0.0"));
}

#[test]
fn a_harness_passed_over_names_the_part_others_may_change() {
    let mut host = Memory {
        open: Some(String::from("C:\\nvm4w")),
        ..Memory::default()
    };
    let part = refused(&mut host, "claude-code").expect("a harness");
    assert_eq!(part.as_deref(), Some("C:\\nvm4w"));
    assert_eq!(host.asked, ["claude"]);
    assert_eq!(refused(&mut host, "other"), Err(failed("harness_unknown")));
}
