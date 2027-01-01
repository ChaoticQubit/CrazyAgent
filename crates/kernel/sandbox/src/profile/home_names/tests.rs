use super::holds::HomeHolds;
use crate::net::SandboxNetwork;
use crate::profile::ProjectSandbox;
use crate::profile::seatbelt::{agent_config_denies, launch_denies, make_config_parents};
use crate::test_hooks::STAND_IN;
use crate::toolchains::{CARGO_SHARED, ToolHomes, prepare_cargo_home};
use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

/// An agent home with the folders a launch makes in it, a skill and codex's own ones.
fn agent() -> (tempfile::TempDir, PathBuf, ProjectSandbox) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let [project, home, tmp] = ["project", "home", "tmp"].map(|name| root.join(name));
    for folder in [&project, &home.join("skills/.bundle"), &tmp] {
        fs::create_dir_all(folder).unwrap();
    }
    make_config_parents(&STAND_IN, &home, false).unwrap();
    let network = SandboxNetwork::Only(Vec::new());
    let sandbox = ProjectSandbox::new(&STAND_IN, &project, &home, &tmp, network).unwrap();
    (temp, home, sandbox)
}

fn named(paths: &[PathBuf], home: &Path) -> BTreeSet<String> {
    let name = |path: &PathBuf| path.strip_prefix(home).unwrap().display().to_string();
    let names: BTreeSet<String> = paths.iter().map(name).collect();
    assert_eq!(names.len(), paths.len(), "a name is held twice");
    names
}

fn set(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

#[test]
fn an_agent_home_holds_what_its_next_launch_reads_and_leaves_codexs_own_skills() {
    let (_temp, home, sandbox) = agent();
    let holds = sandbox.home_holds().unwrap();
    let trees = [
        "stand-in-state",
        "stand-in-relay",
        "agents",
        "commands",
        "output-styles",
        "rules",
        ".agents",
        "skills",
        "Library",
        ".cargo/config",
        ".cargo/config.toml",
        ".cargo/bin",
        ".config/git",
        ".gitconfig",
        ".npmrc",
        ".yarnrc",
        ".yarnrc.yml",
    ];
    assert_eq!(named(&holds.trees, &home), set(&trees));
    let entries = [
        "STAND-IN-CLAUDE.md",
        "STAND-IN-AGENTS.md",
        "AGENTS.override.md",
        "config.toml",
        "settings.json",
        "stand-in.lock",
        ".zshrc",
        ".zshrc.zwc",
        ".profile",
        ".cargo",
        ".cargo/registry",
        ".cargo/git",
        ".config",
    ];
    assert_eq!(named(&holds.entries, &home), set(&entries));
    assert_eq!(holds.openings, vec![home.join("skills/.bundle")]);
}

/// A name whose folder is not there is held by the first folder missing above it, which is then
/// never made, so every held name's own folder is there.
#[test]
fn a_name_in_a_folder_that_is_not_there_is_held_by_that_folder() {
    let (_temp, home, sandbox) = agent();
    for folder in [".cargo", ".config", "skills/.bundle", "skills"] {
        fs::remove_dir(home.join(folder)).unwrap();
    }
    let holds = sandbox.home_holds().unwrap();
    let trees = named(&holds.trees, &home);
    for whole in [".cargo", ".config", "Library", "skills"] {
        assert!(trees.contains(whole), "{whole}");
    }
    for paths in [&holds.trees, &holds.entries] {
        assert!(paths.iter().all(|path| path.parent().unwrap().is_dir()));
    }
    fs::create_dir_all(home.join("Library/Keychains")).unwrap();
    let holds = sandbox.home_holds().unwrap();
    let trees = named(&holds.trees, &home);
    assert!(trees.contains("Library/Keychains") && !trees.contains("Library"));
    assert!(named(&holds.entries, &home).contains("Library"));
    assert!(trees.contains("Library/Preferences"));
}

#[test]
fn a_folder_of_a_held_name_that_is_a_link_refuses_the_launch() {
    let (temp, home, sandbox) = agent();
    fs::remove_dir(home.join(".config")).unwrap();
    symlink(temp.path(), home.join(".config")).unwrap();
    let refused = sandbox.home_holds().map(|holds: HomeHolds| holds.trees);
    assert!(refused.is_err(), "{refused:?}");
}

/// A held name that is a link, to something there or not, refuses the launch, as what it leads to
/// would stay free to change.
#[test]
fn a_held_name_that_is_a_link_refuses_the_launch() {
    for name in [
        "settings.json",
        "rules",
        ".cargo/config.toml",
        "config.toml",
    ] {
        for target in ["free", "nothing"] {
            let (_temp, home, sandbox) = agent();
            fs::create_dir(home.join("free")).unwrap();
            assert!(sandbox.home_holds().is_ok());
            symlink(home.join(target), home.join(name)).unwrap();
            let refused = sandbox.home_holds();
            assert!(refused.is_err(), "{name} to {target}: {refused:?}");
        }
    }
}

/// An agent whose launch linked its cargo home to an owner's crate caches, and that owner's cargo
/// home.
fn linked() -> (tempfile::TempDir, PathBuf, ProjectSandbox, PathBuf) {
    let (temp, home, sandbox) = agent();
    let owner = temp.path().canonicalize().unwrap().join("owner");
    for name in CARGO_SHARED {
        fs::create_dir_all(owner.join(".cargo").join(name)).unwrap();
    }
    let links = prepare_cargo_home(STAND_IN.toolchain, &home, &ToolHomes::at(&owner)).unwrap();
    assert_eq!(links.len(), CARGO_SHARED.len());
    let again = prepare_cargo_home(STAND_IN.toolchain, &home, &ToolHomes::at(&owner)).unwrap();
    assert_eq!(links, again);
    let sandbox = sandbox.keep_cache_links(links);
    (temp, home, sandbox, owner.join(".cargo"))
}

#[test]
fn the_links_a_launch_makes_to_the_crate_caches_are_held_with_what_they_lead_to() {
    let (_temp, home, sandbox, cargo) = linked();
    let holds = sandbox.home_holds().unwrap();
    for name in CARGO_SHARED {
        let link = home.join(".cargo").join(name);
        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        assert!(holds.entries.contains(&link), "{name}");
        assert!(holds.trees.contains(&cargo.join(name)), "{name}");
    }
    let inside = holds.trees.iter().filter(|path| !path.starts_with(&home));
    assert_eq!(inside.count(), CARGO_SHARED.len());
}

/// A link at a crate cache name that is not the launch's own refuses the launch, also one that
/// leads to the same folder by another spelling, and so does the launch's target at another name or
/// a link the launch did not name.
#[test]
fn only_the_launchs_own_link_to_a_crate_cache_is_held_as_a_link() {
    let (_temp, home, sandbox, cargo) = linked();
    let link = home.join(".cargo/registry");
    let registry = cargo.join("registry");
    let spelled = |text: String| PathBuf::from(text);
    for target in [
        home.clone(),
        home.join("nothing"),
        cargo.join("git"),
        spelled(format!("{}/", registry.display())),
        spelled(format!("{}/./registry", cargo.display())),
        spelled("../../owner/.cargo/registry".into()),
    ] {
        fs::remove_file(&link).unwrap();
        symlink(&target, &link).unwrap();
        let refused = sandbox.home_holds();
        assert!(refused.is_err(), "{target:?}: {refused:?}");
    }
    fs::remove_file(&link).unwrap();
    symlink(&registry, &link).unwrap();
    assert!(sandbox.home_holds().is_ok());
    for name in ["rules", "settings.json", ".cargo/bin", "Library"] {
        symlink(&registry, home.join(name)).unwrap();
        let refused = sandbox.home_holds();
        assert!(refused.is_err(), "{name}: {refused:?}");
        fs::remove_file(home.join(name)).unwrap();
    }
    let (_temp, home, untold) = agent();
    symlink(&registry, home.join(".cargo/registry")).unwrap();
    assert!(untold.home_holds().is_err());
}

#[test]
fn a_home_the_owner_keeps_holds_no_tool_config() {
    let (_temp, home, sandbox) = agent();
    let holds = sandbox.keep_owner_config().home_holds().unwrap();
    let trees = named(&holds.trees, &home);
    assert!(!trees.contains(".gitconfig") && !trees.contains(".cargo/config"));
    assert!(trees.contains("agents") && trees.contains("skills"));
}

/// The two boundaries hold the same names: each name of the profile's write denies is held here
/// and the other way round.
#[test]
fn every_name_the_seatbelt_profile_denies_is_held_and_no_other() {
    let (_temp, home, sandbox) = agent();
    fs::create_dir_all(home.join("Library/Preferences")).unwrap();
    let holds = sandbox.home_holds().unwrap();
    let mut text = launch_denies(&STAND_IN, &home);
    text.push_str(&agent_config_denies(&STAND_IN, &home));
    let held: Vec<&PathBuf> = holds.trees.iter().chain(&holds.entries).collect();
    for path in &held {
        let name = path.strip_prefix(&home).unwrap().to_str().unwrap();
        let spelled = crate::paths::any_case(name.trim_end_matches(".zwc"));
        assert!(text.contains(&spelled), "{name}");
    }
    let walked = STAND_IN.pinned_entries;
    let names = 8 + 7 + 3 + 1 + 8 + walked().len();
    assert_eq!(held.len(), names);
}
