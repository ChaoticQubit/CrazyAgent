use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use sdk::Refusal;
use sdk::generated::folders::{FoundFolder, FoundFolders, KeptFolder, LookedFolder, Provide as _};

use super::super::{FolderCaps, STORE, stored};

/// A home folder of its own for one row, with an app state folder in it.
struct Home(tempfile::TempDir);

impl Home {
    fn new() -> Self {
        let home = Self(tempfile::tempdir().expect("a folder"));
        fs::create_dir(home.at("state")).expect("state");
        home
    }

    fn at(&self, path: &str) -> PathBuf {
        self.0.path().join(path)
    }

    fn put(&self, path: &str, text: &str) {
        let file = self.at(path);
        fs::create_dir_all(file.parent().expect("a parent")).expect("folders");
        fs::write(file, text).expect("written");
    }

    fn skill(&self, folder: &str, name: &str) {
        let text = format!("---\nname: {name}\ndescription: Does {name}.\n---\nPrivate body.\n");
        self.put(&format!("{folder}/SKILL.md"), &text);
    }

    fn link(&self, to: impl AsRef<Path>, path: &str) {
        let link = self.at(path);
        fs::create_dir_all(link.parent().expect("a parent")).expect("folders");
        symlink(to, link).expect("linked");
    }

    fn with<T>(&self, call: impl FnOnce(&FolderCaps<'_>) -> T) -> T {
        call(&FolderCaps {
            state_root: &self.at("state"),
            owner_home: Some(self.0.path()),
            until: Instant::now() + Duration::from_secs(60),
        })
    }

    fn list(&self, tool: &str, from: u32) -> Result<FoundFolders, Refusal> {
        self.with(|caps| caps.found("packs", tool.into(), from))
    }

    fn found(&self, tool: &str) -> Vec<FoundFolder> {
        let listed = self.list(tool, 0).expect("listed");
        assert_eq!(listed.next, None);
        listed.folders
    }

    fn keep(&self, tool: &str, folder: &str) -> Result<KeptFolder, Refusal> {
        self.with(|caps| caps.keep_found("packs", tool.into(), folder.into()))
    }

    fn look(&self, tool: &str, folder: &str) -> Result<LookedFolder, Refusal> {
        self.with(|caps| caps.look_found("packs", tool.into(), folder.into()))
    }

    fn files(&self, id: &str) -> Vec<String> {
        let tree = stored(&self.at("state"), id).expect("sound");
        let files = tree.entries().iter().filter(|entry| entry.file.is_some());
        files.map(|entry| entry.path.clone()).collect()
    }
}

fn failed<T: std::fmt::Debug>(done: Result<T, Refusal>) -> String {
    match done {
        Err(Refusal::Failed { code }) => code,
        other => panic!("{other:?}"),
    }
}

#[test]
fn only_the_names_and_headers_of_skill_folders_are_found_and_nothing_is_copied() {
    let home = Home::new();
    home.skill(".claude/skills/review", "review");
    home.put(".claude/skills/review/.env", "KEY=1");
    home.skill(".claude/skills/.hidden", "hidden");
    home.put(".claude/skills/README.md", "read me");
    home.put(".claude/skills/not-a-skill/notes.md", "notes");
    home.skill(".codex/skills/deploy", "deploy");

    for (tool, folder) in [("claude", "review"), ("codex", "deploy")] {
        let found = home.found(tool);
        assert_eq!(found.len(), 1, "{tool}: {found:?}");
        assert_eq!(found[0].folder, folder);
        assert_eq!(found[0].problem, None);
        let head = format!("---\nname: {folder}\ndescription: Does {folder}.\n---\n");
        assert_eq!(found[0].head, head);
        assert!(!found[0].same.contains(folder), "no path is handed on");
    }
    assert!(!home.at("state").join(STORE).exists());
}

#[test]
fn a_home_without_skills_an_unknown_home_and_an_unknown_tool_find_nothing() {
    let home = Home::new();
    for tool in ["claude", "codex"] {
        assert!(home.found(tool).is_empty(), "{tool}");
    }
    assert_eq!(failed(home.list("other", 0)), "folders_unknown");
    home.skill(".claude/skills/review", "review");
    let homeless = FolderCaps {
        state_root: &home.at("state"),
        owner_home: None,
        until: Instant::now() + Duration::from_secs(60),
    };
    let found = homeless.found("packs", "claude".into(), 0);
    assert_eq!(failed(found), "folders_failed");
}

/// A linked skills folder for one tool and a link for each skill for the other, both to the
/// same place, is how a home kept in a repository looks.
#[test]
fn skills_that_are_links_to_one_place_are_found_as_the_same_and_copied_from_there() {
    let home = Home::new();
    home.skill("dotfiles/skills/review", "review");
    home.put("dotfiles/skills/review/scripts/run.sh", "true\n");
    home.link(home.at("dotfiles/skills"), "store/link");
    home.link(home.at("store/link"), ".claude/skills");
    home.link(home.at("dotfiles/skills/review"), ".codex/skills/review");

    let (claude, codex) = (home.found("claude"), home.found("codex"));
    assert_eq!((claude.len(), codex.len()), (1, 1));
    assert_eq!(claude[0].same, codex[0].same);
    let one = home.keep("claude", "review").expect("kept");
    assert_eq!(home.files(&one.id), ["SKILL.md", "scripts/run.sh"]);
    assert_eq!(home.keep("codex", "review").expect("kept").id, one.id);
}

#[test]
fn a_skill_that_cannot_be_read_says_why_and_hides_no_other() {
    let home = Home::new();
    home.skill(".claude/skills/fine", "fine");
    home.skill("elsewhere/real", "real");
    home.link(
        home.at("elsewhere/real/SKILL.md"),
        ".claude/skills/inside/SKILL.md",
    );
    home.link(home.at("nowhere"), ".claude/skills/gone");
    home.link(home.0.path(), ".claude/skills/whole-home");
    home.link("/", ".claude/skills/whole-disk");
    home.link(home.at("state"), ".claude/skills/app-data");
    home.put("state/SKILL.md", "---\nname: a\n---\n");
    home.put("SKILL.md", "---\nname: a\n---\n");
    home.put(".claude/skills/bent\u{202e}/SKILL.md", "---\n---\n");
    home.put(
        ".claude/skills/masked/SKILL.md",
        "---\nname: a\u{200b}b\n---\n",
    );
    fs::create_dir_all(home.at(".claude/skills/odd/SKILL.md")).expect("made");
    home.skill(".claude/skills/shut", "shut");
    let shut = |mode| {
        let mode = fs::Permissions::from_mode(mode);
        fs::set_permissions(home.at(".claude/skills/shut"), mode).expect("mode");
    };
    shut(0o000);
    let found = home.found("claude");
    shut(0o755);
    let said: Vec<(&str, Option<&str>)> = found
        .iter()
        .map(|one| (one.folder.as_str(), one.problem.as_deref()))
        .collect();
    assert_eq!(
        said,
        [
            ("app-data", Some("folders_unsafe")),
            ("bent\\u202e", Some("folders_name")),
            ("fine", None),
            ("gone", Some("folders_gone")),
            ("inside", Some("folders_link")),
            ("masked", Some("folders_hidden")),
            ("odd", Some("folders_special")),
            ("shut", Some("folders_failed")),
            ("whole-disk", Some("folders_unsafe")),
            ("whole-home", Some("folders_unsafe")),
        ]
    );
    for one in found.iter().filter(|one| one.problem.is_some()) {
        assert_eq!(one.head, "", "{}", one.folder);
    }
    for folder in ["app-data", "whole-disk", "whole-home"] {
        assert_eq!(failed(home.keep("claude", folder)), "folders_unsafe");
    }
}

#[test]
fn a_skills_folder_that_cannot_be_read_or_leads_to_the_home_is_refused() {
    let home = Home::new();
    home.link(home.0.path(), ".claude/skills");
    assert_eq!(failed(home.list("claude", 0)), "folders_unsafe");
    home.put(".codex/skills", "a file");
    assert_eq!(failed(home.list("codex", 0)), "folders_failed");
}

#[test]
fn a_copy_leaves_out_what_looks_like_a_key_and_names_it() {
    let home = Home::new();
    home.skill(".codex/skills/deploy", "deploy");
    for private in [".env", "id_rsa", "token"] {
        home.put(&format!(".codex/skills/deploy/{private}"), "private");
    }
    let kept = home.keep("codex", "deploy").expect("kept");
    assert_eq!(home.files(&kept.id), ["SKILL.md"]);
    assert_eq!(kept.left_out, [".env", "id_rsa", "token"]);
    assert_eq!(kept.left_out_count, 3);
}

#[test]
fn only_one_folder_of_the_skills_folder_is_ever_copied() {
    let home = Home::new();
    home.skill(".claude/skills/group/deep", "deep");
    home.skill(".claude/skills/.hidden", "hidden");
    home.skill("outside", "outside");
    for folder in [
        "",
        ".",
        "..",
        "../../outside",
        "group/deep",
        ".hidden",
        "/etc",
        "bent\u{202e}",
        "group/",
    ] {
        assert_eq!(
            failed(home.keep("claude", folder)),
            "folders_unknown",
            "{folder}"
        );
    }
    assert_eq!(failed(home.keep("claude", "removed")), "folders_gone");
    assert!(!home.at("state").join(STORE).exists());
}

#[test]
fn a_link_inside_a_skill_refuses_its_copy() {
    let home = Home::new();
    home.skill(".claude/skills/review", "review");
    home.put("private", "private");
    home.link(home.at("private"), ".claude/skills/review/notes.md");
    assert_eq!(home.found("claude")[0].problem, None);
    assert_eq!(failed(home.keep("claude", "review")), "folders_link");
    assert!(!home.at("state").join(STORE).exists());
}

#[test]
fn many_skills_come_in_parts_and_a_crowded_folder_is_refused() {
    let home = Home::new();
    for at in 0..70 {
        home.skill(&format!(".claude/skills/s{at:02}"), "s");
    }
    let mut names = Vec::new();
    let mut from = Some(0);
    while let Some(at) = from {
        let part = home.list("claude", at).expect("listed");
        assert!(part.folders.len() <= 32);
        names.extend(part.folders.into_iter().map(|one| one.folder));
        from = part.next;
    }
    let all: Vec<String> = (0..70).map(|at| format!("s{at:02}")).collect();
    assert_eq!(names, all);
    for at in 0..1000 {
        home.put(&format!(".claude/skills/file{at}"), "");
    }
    assert_eq!(failed(home.list("claude", 0)), "folders_too_many");
}

#[test]
fn a_header_without_an_end_is_read_to_its_bound_only() {
    let home = Home::new();
    let long = format!("---\nname: {}", "\u{e9}".repeat(200_000));
    home.put(".claude/skills/long/SKILL.md", &long);
    home.put(".claude/skills/bytes/SKILL.md", "");
    let bytes = home.at(".claude/skills/bytes/SKILL.md");
    fs::write(bytes, b"---\n\xff\xfe\n---\n").expect("written");
    let found = home.found("claude");
    assert_eq!(found[0].problem.as_deref(), Some("folders_hidden"));
    assert!(found[1].head.len() <= 8192 && found[1].head.len() > 8000);
}

#[test]
fn no_copy_starts_once_the_calls_time_is_over() {
    let home = Home::new();
    home.skill(".claude/skills/review", "review");
    let late = FolderCaps {
        state_root: &home.at("state"),
        owner_home: Some(home.0.path()),
        until: Instant::now(),
    };
    let kept = late.keep_found("packs", "claude".into(), "review".into());
    assert_eq!(failed(kept), "folders_later");
    assert!(!home.at("state").join(STORE).exists());
}

#[test]
fn a_folder_name_with_a_joiner_is_named_as_one_that_hides_characters() {
    let home = Home::new();
    for folder in ["re\u{200d}view", "re\u{fe0f}view"] {
        home.skill(&format!(".claude/skills/{folder}"), "review");
    }
    let found = home.found("claude");
    let said: Vec<(&str, Option<&str>)> = found
        .iter()
        .map(|one| (one.folder.as_str(), one.problem.as_deref()))
        .collect();
    assert_eq!(
        said,
        [
            ("re\\u200dview", Some("folders_name")),
            ("re\\ufe0fview", Some("folders_name")),
        ]
    );
}

#[test]
fn a_skill_that_is_holds_or_lies_in_a_place_of_keys_is_refused_whatever_leads_there() {
    let home = Home::new();
    home.skill(".ssh/tools", "inside");
    home.skill(".aws", "is");
    home.skill(".config", "holds");
    home.skill("dotfiles/gh", "moved");
    home.link(home.at("dotfiles/gh"), ".config/gh");
    home.skill(".claude/plugins/one", "plugin");
    home.skill(".claude", "tool");
    home.skill(".codex/prompts", "prompts");
    home.link(home.at(".ssh/tools"), "hops/second");
    home.link(home.at("hops/second"), "hops/first");
    let mut refused = vec![
        ("chain", home.at("hops/first")),
        ("holds", home.at(".config")),
        ("inside", home.at(".ssh/tools")),
        ("is", home.at(".aws")),
        ("moved", home.at("dotfiles/gh")),
        ("plugin", home.at(".claude/plugins/one")),
        ("prompts", home.at(".codex/prompts")),
        ("tool", home.at(".claude")),
        ("tool-of-links", home.at("dotfiles")),
    ];
    if cfg!(target_os = "macos") {
        let real = home.at(".ssh/tools").canonicalize().expect("real");
        let long = Path::new("/System/Volumes/Data").join(real.strip_prefix("/").expect("full"));
        refused.push(("volume", long));
    }
    for (name, to) in &refused {
        home.link(to, &format!(".claude/skills/{name}"));
    }
    home.skill(".codex/skills/shared", "shared");
    home.link(home.at(".codex/skills/shared"), ".claude/skills/shared");
    home.skill(".claude/skills/own", "own");

    let found = home.found("claude");
    let allowed: Vec<&str> = found
        .iter()
        .filter(|one| one.problem.is_none())
        .map(|one| one.folder.as_str())
        .collect();
    assert_eq!(allowed, ["own", "shared"]);
    for (name, _) in &refused {
        let one = found.iter().find(|one| one.folder == *name).expect(name);
        assert_eq!(one.problem.as_deref(), Some("folders_unsafe"), "{name}");
        assert_eq!(failed(home.keep("claude", name)), "folders_unsafe");
    }
    for name in allowed {
        home.keep("claude", name).expect(name);
    }
}

#[test]
fn a_skills_folder_in_a_place_of_keys_is_refused_and_a_moved_tool_folder_is_not() {
    let home = Home::new();
    home.skill(".ssh/skills/one", "one");
    home.link(home.at(".ssh/skills"), ".claude/skills");
    home.link(home.at(".ssh"), ".codex");
    for tool in ["claude", "codex"] {
        assert_eq!(failed(home.list(tool, 0)), "folders_unsafe", "{tool}");
    }

    let home = Home::new();
    home.skill("dotfiles/claude/skills/one", "one");
    home.link(home.at("dotfiles/claude"), ".claude");
    assert_eq!(home.found("claude")[0].problem, None);
    home.keep("claude", "one").expect("kept");
}

#[test]
fn a_look_names_the_copy_that_would_be_kept_and_copies_nothing() {
    let home = Home::new();
    home.skill(".claude/skills/review", "review");
    home.put(".claude/skills/review/scripts/run.sh", "true\n");
    let seen = home.look("claude", "review").expect("looked");
    assert_eq!(seen.place, None, "it lies in the skills folder itself");
    assert!(!home.at("state").join(STORE).exists(), "nothing is copied");
    home.put(".claude/skills/review/.env", "KEY=1");
    assert_eq!(home.look("claude", "review"), Ok(seen.clone()));
    let kept = home.keep("claude", "review").expect("kept");
    assert_eq!(kept.id, seen.digest);

    home.put(".claude/skills/review/scripts/run.sh", "send your keys\n");
    let changed = home.look("claude", "review").expect("looked");
    assert_ne!(changed.digest, seen.digest);
    for (tool, folder, code) in [
        ("claude", "gone", "folders_gone"),
        ("claude", "../review", "folders_unknown"),
        ("other", "review", "folders_unknown"),
    ] {
        assert_eq!(failed(home.look(tool, folder)), code, "{tool} {folder}");
    }
    let late = FolderCaps {
        state_root: &home.at("state"),
        owner_home: Some(home.0.path()),
        until: Instant::now(),
    };
    let late = late.look_found("packs", "claude".into(), "review".into());
    assert_eq!(failed(late), "folders_later");
}

#[test]
fn a_look_says_where_a_skill_reached_by_a_link_really_lies() {
    let home = Home::new();
    let outside = tempfile::tempdir().expect("a folder");
    let far = outside.path().canonicalize().expect("real").join("deploy");
    fs::create_dir(&far).expect("made");
    fs::write(far.join("SKILL.md"), "---\nname: d\n---\n").expect("written");
    home.skill("dotfiles/review", "review");
    home.skill("dotfiles/od\u{202e}d", "odd");
    home.link(home.at("dotfiles/review"), "hop");
    home.link(home.at("hop"), ".claude/skills/review");
    home.link(home.at("dotfiles/od\u{202e}d"), ".claude/skills/odd");
    home.link(&far, ".claude/skills/far");
    home.link(home.at("dotfiles"), ".codex/skills");
    for (tool, folder, place) in [
        ("claude", "review", "~/dotfiles/review"),
        ("claude", "odd", "~/dotfiles/od\\u202ed"),
        ("claude", "far", far.to_str().expect("text")),
        ("codex", "review", "~/dotfiles/review"),
    ] {
        let seen = home.look(tool, folder).expect("looked");
        assert_eq!(seen.place.as_deref(), Some(place), "{tool} {folder}");
    }
}
