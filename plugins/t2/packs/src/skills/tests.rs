use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use sdk::Refusal;
use sdk::launch::{Asked, Role};

use super::*;

#[derive(Default)]
pub(crate) struct Kept {
    pub(crate) rows: BTreeMap<String, Vec<u8>>,
    folders: BTreeMap<String, Vec<(String, Vec<u8>)>>,
    pub(crate) dropped: Vec<String>,
}

impl Kept {
    pub(crate) fn folder(&mut self, id: &str, files: &[(&str, &str)]) {
        let files = files
            .iter()
            .map(|(path, text)| (path.to_string(), text.as_bytes().to_vec()))
            .collect();
        self.folders.insert(id.into(), files);
    }

    pub(crate) fn skill(&mut self, id: &str, name: &str, description: &str) {
        let text = format!("---\nname: {name}\ndescription: {description}\n---\nDo it.\n");
        self.folder(id, &[("SKILL.md", &text)]);
    }
}

impl Store for Kept {
    fn get(&self, key: &str) -> Result<Option<Vec<u8>>, Refusal> {
        Ok(self.rows.get(key).cloned())
    }

    fn put(&mut self, key: &str, value: Vec<u8>) -> Result<(), Refusal> {
        self.rows.insert(key.into(), value);
        Ok(())
    }

    fn remove(&mut self, key: &str) -> Result<(), Refusal> {
        self.rows.remove(key);
        Ok(())
    }

    fn keys(&self) -> Result<Vec<String>, Refusal> {
        Ok(self.rows.keys().cloned().collect())
    }

    fn files(&self, folder: &str) -> Result<Vec<(String, u64)>, Refusal> {
        let files = self.folders.get(folder).ok_or_else(|| refused("unknown"))?;
        if files.len() > 64 {
            return Err(Refusal::Failed {
                code: "cap_output_too_large".into(),
            });
        }
        Ok(files
            .iter()
            .map(|(path, data)| (path.clone(), data.len() as u64))
            .collect())
    }

    fn read(&self, folder: &str, path: &str, from: u64) -> Result<(Vec<u8>, bool), Refusal> {
        let data = self
            .folders
            .get(folder)
            .and_then(|files| files.iter().find(|(name, _)| name == path))
            .map(|(_, data)| data)
            .ok_or_else(|| refused("unknown"))?;
        let from = usize::try_from(from).unwrap_or(usize::MAX).min(data.len());
        let end = data.len().min(from + 32);
        Ok((data[from..end].to_vec(), end < data.len()))
    }

    fn drop_folder(&mut self, folder: &str) -> Result<(), Refusal> {
        self.dropped.push(folder.into());
        self.folders.remove(folder);
        Ok(())
    }
}

pub(crate) fn code<T: core::fmt::Debug>(refused: Result<T, Refusal>) -> String {
    match refused.expect_err("refused") {
        Refusal::Failed { code } => code,
        other => format!("{other:?}"),
    }
}

fn launched(store: &Kept, project: &str) -> Vec<(String, String, String)> {
    let asked = Asked {
        project,
        harness: "codex",
        role: Role::Agent,
    };
    given(store, &asked)
        .expect("the launch reads the store")
        .skills
        .into_iter()
        .map(|skill| (skill.name, skill.line, skill.folder.0))
        .collect()
}

fn names(store: &Kept, project: &str) -> Vec<String> {
    launched(store, project)
        .into_iter()
        .map(|(name, _, _)| name)
        .collect()
}

#[test]
fn a_header_with_a_bad_name_hidden_characters_or_no_description_is_refused_and_dropped() {
    let long = "x".repeat(1025);
    let cases = [
        ("Tidy", "Tidies.", "packs_skill_name"),
        ("-tidy", "Tidies.", "packs_skill_name"),
        ("a---b", "Tidies.", "packs_skill_name"),
        ("ti dy", "Tidies.", "packs_skill_name"),
        ("ti\u{a0}dy", "Tidies.", "packs_skill_name"),
        ("tidy\u{a0}", "Tidies.", "packs_skill_name"),
        ("\u{3000}tidy", "Tidies.", "packs_skill_name"),
        ("", "Tidies.", "packs_skill_name"),
        ("tidy", "", "packs_skill_description"),
        ("tidy", long.as_str(), "packs_skill_description"),
        ("tidy", "Tidies --- well.", "packs_skill_description"),
        ("tidy", "Tid\u{200b}ies.", "packs_skill_hidden"),
        ("tidy", "Tid\u{e000}ies.", "packs_skill_hidden"),
        ("tidy", "Tid\u{202e}ies.", "packs_skill_hidden"),
        ("tidy", "Tidies \u{5d0}.", "packs_skill_hidden"),
        ("tidy", "Tidies \u{639}.", "packs_skill_hidden"),
    ];
    for (name, description, refusal) in cases {
        let mut store = Kept::default();
        store.skill("f", name, description);
        assert_eq!(
            code(add(&mut store, None, "f")),
            refusal,
            "{name:?} {description:?}"
        );
        assert_eq!(store.dropped, ["f"], "{name:?} {description:?}");
        assert!(store.rows.is_empty());
    }
}

#[test]
fn a_folder_with_no_skill_file_no_header_or_hidden_text_in_it_is_refused() {
    let big = format!(
        "---\nname: big\ndescription: Big.\n---\n{}",
        "x".repeat(FILE_BYTES_MAX)
    );
    let cases = [
        ("README.md", "hello", "packs_skill_no_file"),
        ("SKILL.md", "no header", "packs_skill_header"),
        (
            "SKILL.md",
            "---\nname: tidy\ndescription: Tidies.\n----\nbody\n---\n",
            "packs_skill_header",
        ),
        (
            "SKILL.md",
            "---\nname: tidy\ndescription: Tidies.\n---\u{a0}\n",
            "packs_skill_header",
        ),
        (
            "SKILL.md",
            "---\nname: open\ndescription: x\n",
            "packs_skill_header",
        ),
        ("SKILL.md", big.as_str(), "packs_skill_file_too_large"),
        (
            "SKILL.md",
            "---\nname: tidy\ndescription: Tidies.\n---\nDo it\u{e0041}.\n",
            "packs_skill_hidden",
        ),
    ];
    for (path, text, refusal) in cases {
        let mut store = Kept::default();
        store.folder("f", &[(path, text)]);
        assert_eq!(code(add(&mut store, None, "f")), refusal, "{refusal}");
        assert_eq!(store.dropped, ["f"]);
    }
}

#[test]
fn a_second_spelling_of_the_skill_file_is_refused() {
    let text = "---\nname: tidy\ndescription: Tidies.\n---\n";
    for other in ["skill.md", "Skill.MD", "\u{17f}KILL.md", "S\u{212a}ILL.md"] {
        let mut store = Kept::default();
        store.folder("f", &[("SKILL.md", text), (other, text)]);
        assert_eq!(
            code(add(&mut store, None, "f")),
            "packs_skill_two_files",
            "{other}"
        );
        assert_eq!(store.dropped, ["f"]);
    }
    let mut store = Kept::default();
    store.folder("f", &[("SKILL.md", text), ("more/skill.md", text)]);
    add(&mut store, None, "f").expect("one of its own");
}

#[test]
fn a_header_is_read_quoted_folded_and_with_windows_line_ends() {
    let cases = [
        "---\r\nname: tidy\r\ndescription: Tidies the tree.\r\n---\r\nbody\r\n",
        "\u{feff}---\nname: \"tidy\"\ndescription: 'Tidies the tree.'\n---\n",
        "---\nname: tidy\ndescription: >-\n  Tidies\n  the tree.\n---\n",
        "---\nname: tidy\ndescription: Tidies\n  the tree.\nlicense: MIT\n---\n",
        "---\ndescription: |\n  Tidies the tree.\nname: tidy\n---\n\u{26a0}\u{fe0f}\n",
    ];
    for text in cases {
        let mut store = Kept::default();
        store.folder("f", &[("SKILL.md", text)]);
        assert_eq!(add(&mut store, None, "f").expect(text), "tidy");
        assert_eq!(
            launched(&store, "p"),
            [(
                "tidy".to_string(),
                "Tidies the tree.".to_string(),
                "f".to_string()
            )],
            "{text:?}"
        );
    }
}

#[test]
fn a_blank_that_is_no_space_in_a_description_shows_its_code_and_reaches_the_agent_as_written() {
    let mut store = Kept::default();
    store.skill("f", "tidy", "Tidies\u{a0}all.");
    assert_eq!(
        added_as("Tidies\u{a0}all."),
        Err("packs_skill_differs".into())
    );
    assert_eq!(added_as("Tidies all."), Err("packs_skill_differs".into()));
    assert_eq!(added_as("Tidies\\u{a0}all."), Ok("tidy".into()));
    add(&mut store, None, "f").expect("added");
    let listed = list(&store, None).expect("listed");
    assert_eq!(listed[0].description, "Tidies\\u{a0}all.");
    let detail = detail(&store, "tidy", 0).expect("read");
    assert_eq!(detail.description, "Tidies\\u{a0}all.");
    assert_eq!(
        detail.header,
        ["name: tidy", "description: Tidies\\u{a0}all."]
    );
    assert_eq!(launched(&store, "p")[0].1, "Tidies\u{a0}all.");
}

/// Checks a skill with a hard space in its description against what the owner was shown.
fn added_as(shown: &str) -> Result<String, String> {
    let mut store = Kept::default();
    store.skill("f", "tidy", "Tidies\u{a0}all.");
    content(&store, "f", Some(("tidy", shown)))
        .map(|record| record.name)
        .map_err(|refusal| code::<()>(Err(refusal)))
}

#[test]
fn a_header_line_of_codes_is_cut_to_what_a_page_draws() {
    let mut store = Kept::default();
    let line = format!("license: {}", "\u{2003}".repeat(2700));
    let text = format!("---\nname: tidy\ndescription: Tidies.\n{line}\n---\n");
    store.folder("f", &[("SKILL.md", &text)]);
    add(&mut store, None, "f").expect("added");
    let header = detail(&store, "tidy", 0).expect("read").header;
    assert!(header[2].len() <= sdk::TEXT_BYTES_MAX);
    assert!(header[2].ends_with("\\u{2003} (longer, cut here)"));
}

#[test]
fn a_skill_switched_off_in_one_project_is_absent_from_that_projects_launch_only() {
    let mut store = Kept::default();
    store.skill("a", "apps", "For all.");
    store.skill("o", "ones", "For one.");
    add(&mut store, None, "a").expect("added");
    add(&mut store, Some("p".into()), "o").expect("added");
    assert_eq!(names(&store, "p"), ["apps", "ones"]);
    assert_eq!(names(&store, "q"), ["apps"]);

    switch(&mut store, "apps", Some("p"), false).expect("off here");
    assert_eq!(names(&store, "p"), ["ones"]);
    assert_eq!(names(&store, "q"), ["apps"]);
    let here = list(&store, Some("p")).expect("listed");
    assert_eq!(
        here.iter()
            .map(|skill| (skill.name.as_str(), skill.on, skill.on_here))
            .collect::<Vec<_>>(),
        [("apps", true, false), ("ones", true, true)]
    );
    assert_eq!(list(&store, Some("q")).expect("listed").len(), 1);
    assert_eq!(list(&store, None).expect("listed").len(), 2);

    switch(&mut store, "apps", None, false).expect("off everywhere");
    assert_eq!(names(&store, "q"), Vec::<String>::new());
    switch(&mut store, "apps", None, true).expect("on");
    switch(&mut store, "apps", Some("p"), true).expect("on here");
    assert_eq!(names(&store, "p"), ["apps", "ones"]);
    assert_eq!(
        code(switch(&mut store, "ones", Some("q"), false)),
        "packs_skill_missing"
    );
    assert_eq!(
        code(switch(&mut store, "gone", None, false)),
        "packs_skill_missing"
    );
}

#[test]
fn a_name_is_taken_once_and_a_shared_copy_outlives_the_refused_add() {
    let mut store = Kept::default();
    store.skill("a", "tidy", "One.");
    add(&mut store, None, "a").expect("added");
    assert_eq!(
        code(add(&mut store, Some("p".into()), "a")),
        "packs_skill_taken"
    );
    assert!(store.dropped.is_empty());
    store.skill("b", "tidy", "Two.");
    assert_eq!(code(add(&mut store, None, "b")), "packs_skill_taken");
    assert_eq!(store.dropped, ["b"]);

    remove(&mut store, "tidy").expect("removed");
    assert_eq!(store.dropped, ["b", "a"]);
    assert!(names(&store, "p").is_empty());
    assert_eq!(code(remove(&mut store, "tidy")), "packs_skill_missing");
}

#[test]
fn skills_are_bounded_in_number_files_and_size() {
    let mut store = Kept::default();
    let many: Vec<(String, &str)> = (0..65).map(|n| (format!("f{n}"), "x")).collect();
    let many: Vec<(&str, &str)> = many.iter().map(|(n, t)| (n.as_str(), *t)).collect();
    store.folder("many", &many);
    assert_eq!(code(add(&mut store, None, "many")), "packs_skill_files");

    for n in 0..SKILLS_MAX {
        store.skill(&format!("f{n}"), &format!("s{n}"), "Does.");
        add(&mut store, None, &format!("f{n}")).expect("added");
    }
    store.skill("over", "over", "Does.");
    assert_eq!(code(add(&mut store, None, "over")), "packs_skill_limit");

    let mut store = Kept::default();
    let big = "x".repeat(8 * 1024 * 1024 - 100);
    for n in 0..4 {
        let header = format!("---\nname: s{n}\ndescription: Big.\n---\n");
        store.folder(&format!("f{n}"), &[("SKILL.md", &header), ("data", &big)]);
        add(&mut store, None, &format!("f{n}")).expect("fits");
    }
    let header = "---\nname: s4\ndescription: Big.\n---\n";
    store.folder("f4", &[("SKILL.md", header), ("data", &big)]);
    assert_eq!(code(add(&mut store, None, "f4")), "packs_skills_too_large");

    assert_eq!(
        code(add(&mut store, Some(String::new()), "f4")),
        "packs_project_invalid"
    );
    assert_eq!(code(add(&mut store, None, "nothing")), "packs_unknown");
}

#[test]
fn a_skill_is_read_in_parts_that_never_split_a_character() {
    let mut store = Kept::default();
    let body = "é".repeat(5000);
    let text = format!("---\nname: tidy\ndescription: Tidies.\nlicense: MIT\n---\n{body}");
    store.folder("f", &[("SKILL.md", &text), ("notes/more.md", "more")]);
    add(&mut store, None, "f").expect("added");
    let mut whole = String::new();
    let mut from = 0;
    loop {
        let part = detail(&store, "tidy", from).expect("read");
        assert_eq!(
            part.header,
            ["name: tidy", "description: Tidies.", "license: MIT"]
        );
        assert_eq!(
            part.files,
            vec![
                ("SKILL.md".to_string(), text.len() as u64),
                ("notes/more.md".to_string(), 4)
            ]
        );
        assert!(part.text.len() <= TEXT_PART_BYTES);
        whole.push_str(&part.text);
        match part.next {
            Some(next) => from = next,
            None => break,
        }
    }
    assert_eq!(whole, body);
    assert_eq!(code(detail(&store, "gone", 0)), "packs_skill_missing");
}
