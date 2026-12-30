use landing::{Identity, IdentityKey, Verb};
use sdk::generated::agents::{Landing, LandingMode, Provide};

use super::putback_tests::{accept, finished, on_disk, put};
use crate::agents::tests::{Case, PLUGIN, git};

/// Makes every git that reads a project's branches, files or commits start with a warning.
const WARNED: &[&str] = &["config", "core.fsyncObjectFiles", "true"];

/// The identity as git gives it when it is asked for one key at a time, else the engine's.
fn key_by_key(case: &Case) -> Identity {
    let host = case.caps.git(&case.project);
    let read = |key| {
        let ran = host.run(&Verb::IdentityGet { key }).expect("ran");
        let text = String::from_utf8_lossy(&ran.out).into_owned();
        let value = text.lines().next_back().unwrap_or_default().to_owned();
        Some(value).filter(|value| ran.code == 0 && !value.trim().is_empty())
    };
    match (read(IdentityKey::Name), read(IdentityKey::Email)) {
        (Some(name), Some(email)) => Identity { name, email },
        _ => landing::engine_identity(),
    }
}

#[test]
fn the_owners_identity_is_what_git_gives_for_each_key() {
    let case = Case::new();
    let config = case.project.join(".git/config");
    let plain = std::fs::read_to_string(&config).expect("the config");
    let (head, _) = plain.split_once("[user]").expect("a user section");
    let included = case.project.join(".git/more");
    std::fs::write(&included, "[user]\n\tname = Included\n").expect("a file");
    let owner = Some(("Owner", "o@example.invalid"));
    for (user, wanted) in [
        ("name = Owner\n\temail = o@example.invalid", owner),
        ("NAME = Owner\n\tEmail = o@example.invalid", owner),
        (
            "name = Old\n\tname = Owner\n\temail = o@example.invalid",
            owner,
        ),
        ("name = Owner", None),
        ("email = o@example.invalid", None),
        ("name\n\temail = o@example.invalid", None),
        ("name = \n\temail = o@example.invalid", None),
        ("name = \"  \"\n\temail = o@example.invalid", None),
        (
            "name = Owner\n\tname = \"\"\n\temail = o@example.invalid",
            None,
        ),
        ("nameless = 1", None),
        (
            "name = \"First\\nOwner\"\n\temail = o@example.invalid",
            owner,
        ),
        (
            "name = \"a\\nuser.email\\nOwner\"\n\temail = o@example.invalid",
            owner,
        ),
        ("name = \"Owner\\n\"\n\temail = o@example.invalid", None),
        (
            "name = Jos\u{e9} = \\\"J\\\" \n\temail = o@example.invalid",
            Some(("Jos\u{e9} = \"J\"", "o@example.invalid")),
        ),
        (
            "name = Owner\n\temail = o@example.invalid\n[include]\n\tpath = more",
            Some(("Included", "o@example.invalid")),
        ),
        ("name = Owner\n\temail = \"open", None),
    ] {
        std::fs::write(&config, format!("{head}[user]\n\t{user}\n")).expect("a config");
        let wanted = wanted.map_or_else(landing::engine_identity, |(name, email)| Identity {
            name: name.to_owned(),
            email: email.to_owned(),
        });
        let read = case.caps.git(&case.project).owner_identity();
        assert_eq!(read.expect("read"), wanted, "{user}");
        assert_eq!(key_by_key(&case), wanted, "{user}");
    }
}

#[test]
fn an_accept_says_why_its_branch_cannot_take_the_change() {
    let detached: &[&[&str]] = &[&["checkout", "-q", "--detach"]];
    let other: &[&[&str]] = &[&["checkout", "-q", "-b", "other"]];
    let tagged: &[&[&str]] = &[&["tag", "main"]];
    let gone: &[&[&str]] = &[&["branch", "-D", "stage"]];
    let below: &[&[&str]] = &[&["branch", "-D", "stage"], &["branch", "stage/below"]];
    for (chosen, changed, steps, wanted) in [
        (false, true, detached, "agents_head_detached"),
        (false, true, other, "agents_target_not_checked_out"),
        (false, true, tagged, "agents_target_not_checked_out"),
        (true, true, gone, "agents_landing_branch_gone"),
        (true, true, below, "agents_landing_branch_gone"),
        (false, false, detached, "agents_nothing_to_accept"),
        (true, false, gone, "agents_nothing_to_accept"),
    ] {
        let case = Case::new();
        git(&case.project, &["branch", "stage"]);
        let landing = Landing {
            branch: chosen.then(|| "stage".to_owned()),
            mode: LandingMode::Squash,
        };
        let saved = case.caps.save_landing(PLUGIN, "p1".into(), landing);
        saved.expect("saved");
        let (agent, copy) = finished(&case);
        if changed {
            put(&copy, "new.txt", "new\n");
        } else {
            git(&copy, &["reset", "-q", "--hard"]);
            git(&copy, &["clean", "-qfd"]);
        }
        for step in steps {
            git(&case.project, step);
        }
        let before = on_disk(&case.project);
        assert_eq!(accept(&case, &agent), Err(wanted.to_owned()), "{steps:?}");
        assert_eq!(on_disk(&case.project), before, "{steps:?}");
    }
}

#[test]
fn what_the_owner_staged_decides_whether_a_file_is_in_the_way() {
    const WAY: &str = "agents_your_files_in_the_way";
    let out: &[&str] = &["rm", "-q", "--cached", "kept.txt"];
    let meant: &[&str] = &["add", "-N", "kept.txt"];
    let new: &[&str] = &["add", "-f", "new.txt"];
    let new_meant: &[&str] = &["add", "-f", "-N", "new.txt"];
    let rows = [
        ("kept.txt", "first\n", &[][..], Ok("changed\n")),
        ("kept.txt", "mine\n", &[], Err(WAY)),
        ("kept.txt", "first\n", &[out], Err(WAY)),
        ("kept.txt", "changed\n", &[out], Err(WAY)),
        ("kept.txt", "first\n", &[out, meant], Err(WAY)),
        ("new.txt", "mine\n", &[], Err(WAY)),
        ("new.txt", "new\n", &[], Err(WAY)),
        ("new.txt", "mine\n", &[new], Err(WAY)),
        ("new.txt", "new\n", &[new], Ok("new\n")),
        ("new.txt", "new\n", &[new_meant], Err(WAY)),
    ];
    let twice = rows.into_iter().flat_map(|row| [(row, false), (row, true)]);
    for ((name, mine, steps, wanted), warned) in twice {
        let case = Case::new();
        if warned {
            git(&case.project, WARNED);
        }
        let (agent, copy) = finished(&case);
        put(&copy, "kept.txt", "changed\n");
        put(&copy, "new.txt", "new\n");
        put(&case.project, name, mine);
        for step in steps {
            git(&case.project, step);
        }
        let index = git(&case.project, &["ls-files", "-s"]);
        let done = accept(&case, &agent).map(|_| ());
        let now = std::fs::read_to_string(case.project.join(name)).expect("still there");
        let said = format!("{name} {mine:?} {steps:?} {warned} {done:?}");
        match wanted {
            Ok(text) => assert_eq!((done, now.as_str()), (Ok(()), text), "{said}"),
            Err(why) => {
                assert_eq!((done, now.as_str()), (Err(why.to_owned()), mine), "{said}");
                assert_eq!(git(&case.project, &["ls-files", "-s"]), index, "{said}");
            }
        }
    }
}

#[test]
fn what_git_answers_is_the_same_when_it_warns_first() {
    let case = Case::new();
    let root = &case.project;
    git(root, &["branch", "side"]);
    put(root, "new.txt", "new\n");
    git(root, &["add", "new.txt"]);
    let host = case.caps.git(root);
    let commit = host.id(&Verb::Head).expect("a commit");
    let branch = || "main".to_owned();
    let verbs = [
        Verb::Head,
        Verb::BranchRefs { branch: branch() },
        Verb::BranchCommit { branch: branch() },
        Verb::BranchTip { branch: branch() },
        Verb::Branches,
        Verb::CurrentBranch,
        Verb::List,
        Verb::StagedNames {
            commit: commit.clone(),
        },
        Verb::StagedEntries {
            paths: vec!["new.txt".to_owned()],
        },
        Verb::MergeTree {
            base: commit.clone(),
            ours: commit.clone(),
            theirs: commit.clone(),
        },
        Verb::TreeOf {
            commit: commit.clone(),
        },
    ];
    let answers = || {
        let asked = verbs.each_ref().map(|verb| host.run(verb).expect("ran"));
        asked.map(|ran| (ran.code, ran.out, !ran.said.data.is_empty()))
    };
    let plain = answers();
    git(root, WARNED);
    let warned = answers();
    for ((verb, had), has) in verbs.iter().zip(plain).zip(warned) {
        let (code, out, _) = had;
        assert!(code == 0 && !out.is_empty(), "{verb:?}");
        assert_eq!(has, (code, out, true), "{verb:?}");
    }
}

#[test]
fn an_accept_lands_on_a_moved_branch_of_a_project_git_warns_about() {
    let case = Case::new();
    git(&case.project, WARNED);
    git(&case.project, &["branch", "stage"]);
    let landing = Landing {
        branch: Some("stage".to_owned()),
        mode: LandingMode::Squash,
    };
    let saved = case.caps.save_landing(PLUGIN, "p1".into(), landing);
    saved.expect("saved");
    let (agent, copy) = finished(&case);
    put(&copy, "new.txt", "new\n");
    let tree = git(&case.project, &["rev-parse", "stage^{tree}"]);
    let moved = ["commit-tree", "-p", "stage", "-m", "moved", &tree];
    let moved = git(&case.project, &moved);
    git(&case.project, &["update-ref", "refs/heads/stage", &moved]);
    accept(&case, &agent).expect("landed");
    assert_eq!(git(&case.project, &["show", "stage:new.txt"]), "new");
    assert_eq!(git(&case.project, &["rev-parse", "stage^"]), moved);
}
