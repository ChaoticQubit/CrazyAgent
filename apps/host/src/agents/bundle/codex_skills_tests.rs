use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::time::{Duration, Instant};

use sdk::generated::agents::Provide;

use super::Unapplied;
use super::codex_skills::{FOLDERS_MAX, switched_off};
use super::mcp_tests::Owner;
use crate::agents::AgentCaps;
use crate::agents::tests::PLUGIN;
use crate::poll_support::poll_until;

/// Keeps the words it was started with as `seen`.
const WORDS: &str = "#!/bin/sh\n\
    printf '%s\\n' \"$@\" > seen.part\n\
    /bin/mv seen.part seen\n\
    while read -r line; do :; done\n";

fn put(folder: &Path, name: &str) {
    let folder = folder.join(name);
    fs::create_dir_all(&folder).expect("folders");
    fs::write(
        folder.join("SKILL.md"),
        "---\nname: x\ndescription: X.\n---\n",
    )
    .expect("written");
}

/// The rule that switches one skill off, by its file.
fn rule(folder: &Path) -> String {
    let file = folder.join("SKILL.md");
    format!(
        "{{path=\"{}\",enabled=false}}",
        file.to_str().expect("text")
    )
}

#[test]
fn a_codex_agent_starts_with_its_own_and_the_projects_skills_switched_off() {
    let owner = Owner::with([WORDS, WORDS], |desk, _| desk);
    let caps = &owner.case.caps;
    let agent = caps
        .start(PLUGIN, "p1".into(), "codex".into(), "do".into())
        .expect("started");
    let record = AgentCaps::record(&caps.held(), &agent.id).expect("a record");
    let worktree = AgentCaps::worktree(&record);
    let seen = || {
        let file = worktree.join("seen");
        let until = Instant::now() + Duration::from_secs(60);
        assert!(poll_until(until, || file.exists()), "not started");
        let words = fs::read_to_string(&file).expect("seen");
        fs::remove_file(file).expect("taken");
        words
    };
    let first = seen();
    let bundled = "\n-c\nskills.bundled.enabled=false\n";
    assert!(first.contains(bundled), "{first}");
    assert!(!first.contains("skills.config"), "{first}");
    put(&worktree, ".agents/skills/late");
    put(&worktree, ".codex/skills/group/deep");
    caps.restart(PLUGIN, agent.id.clone()).expect("restarted");
    let second = seen();
    assert!(second.contains(bundled), "{second}");
    let real = worktree.canonicalize().expect("real");
    for name in [".agents/skills/late", ".codex/skills/group/deep"] {
        assert!(second.contains(&rule(&real.join(name))), "{name}: {second}");
    }
    caps.stop(PLUGIN, agent.id).expect("stopped");
}

#[test]
fn a_skill_a_link_leads_to_is_switched_off_once_and_a_loop_ends() {
    let root = tempfile::tempdir().expect("a folder");
    let base = root.path().canonicalize().expect("real");
    let project = base.join("project");
    put(&base, "outside/far");
    put(&project, ".agents/skills/own");
    put(&project, ".agents/skills");
    let skills = project.join(".agents/skills");
    symlink(base.join("outside"), skills.join("linked")).expect("linked");
    symlink(&skills, skills.join("own/loop")).expect("linked");
    symlink(base.join("nothing"), skills.join("dangling")).expect("linked");
    fs::create_dir(project.join(".codex")).expect("made");
    symlink(&skills, project.join(".codex/skills")).expect("linked");
    let words = switched_off(&project).expect("read").expect("some");
    let (_, rules) = words.split_once('=').expect("a setting");
    assert!(words.starts_with("skills.config=["), "{words}");
    for folder in [skills.join("own"), skills.clone(), base.join("outside/far")] {
        assert_eq!(rules.matches(&rule(&folder)).count(), 1, "{words}");
    }
    assert_eq!(rules.matches("enabled=false").count(), 3, "{words}");
    assert_eq!(switched_off(&base).expect("read"), None);
}

#[test]
fn a_skill_folder_that_cannot_be_read_whole_refuses_the_start() {
    use std::os::unix::fs::PermissionsExt as _;
    let root = tempfile::tempdir().expect("a folder");
    let skills = root.path().join(".codex/skills");
    put(&skills, "closed");
    let mode = |mode| fs::set_permissions(skills.join("closed"), fs::Permissions::from_mode(mode));
    mode(0o000).expect("closed");
    assert_eq!(switched_off(root.path()), Err(Unapplied::ProjectSkills));
    mode(0o700).expect("opened");
    assert!(switched_off(root.path()).expect("read").is_some());
    for at in 0..FOLDERS_MAX {
        fs::create_dir(skills.join(format!("n{at}"))).expect("made");
    }
    assert_eq!(switched_off(root.path()), Err(Unapplied::ProjectSkills));
}
