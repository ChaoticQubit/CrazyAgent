use landing::{Identity, IdentityKey, Verb};
use sdk::generated::agents::{Landing, LandingMode, Provide};

use super::putback_tests::{accept, finished, on_disk, put};
use crate::agents::tests::{Case, PLUGIN, git};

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
