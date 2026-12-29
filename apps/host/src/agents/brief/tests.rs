use std::path::Path;

use super::*;
use kernel_sandbox::shared_folders::SharedScope;

#[test]
fn the_set_is_the_2_4_4_text_in_its_order() {
    let set = instruction_set(
        Path::new("/w/projects/demo"),
        AgentAccess::Sandboxed,
        &SharedFolders::default(),
        "\n## Asking the owner\n\nrule\n",
    );
    assert!(
        set.starts_with(
            "# Project context from CrazyAgent\n\nYou are working on the project \"demo\".\n\
             Project folder: /w/projects/demo\n\n## How your work lands\n\n"
        ),
        "{set}"
    );
    let landing = set.find("## How your work lands").expect("landing");
    let shared = set.find("## Shared project folders").expect("folders");
    let asking = set.find("## Asking the owner").expect("asking");
    assert!(landing < shared && shared < asking);
    assert!(set.ends_with("rule\n"));
    assert!(!set.contains("Context folder"));
}

#[test]
fn the_set_names_the_folders_the_project_shares() {
    let told = |scope| {
        let shared = SharedFolders {
            scope,
            chosen: vec!["data".to_owned()],
            ..SharedFolders::default()
        };
        instruction_set(Path::new("/w/demo"), AgentAccess::Sandboxed, &shared, "")
    };

    assert!(told(SharedScope::All).contains("the folders git ignores. Read them there."));
    assert!(told(SharedScope::Chosen).contains("only these are shared with you: `data`."));
    assert!(told(SharedScope::None).contains("are not shared with you. Work in your worktree."));
}

#[test]
fn the_owners_text_follows_the_set_and_an_empty_one_adds_nothing() {
    assert_eq!(whole("set\n", ""), "set\n");
    assert_eq!(whole("set\n", "mine\n"), "set\n\nmine\n");
}

#[test]
fn an_edit_is_told_by_its_changed_sections_and_no_edit_is_not() {
    assert_eq!(edited("# A\n\nsame\n", "# A\n\nsame\n"), None);
    let block = edited("# A\n\nold\n", "# A\n\nnew\n").expect("changed");
    assert!(block.contains("new") && !block.contains("old"), "{block}");
}
