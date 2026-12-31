use std::path::PathBuf;

use super::{Tip, branch_tip, identity};
use crate::{BRANCH_INVALID, Identity, OPTION_SHAPED, Prefix, Verb, argv};

const COMMIT: &str = "1111111111111111111111111111111111111111";
const TREE: &str = "2222222222222222222222222222222222222222";

fn words(verb: &Verb) -> Result<Vec<String>, &'static str> {
    let prefix = Prefix {
        repo: PathBuf::from(if cfg!(windows) {
            r"C:\srv\project"
        } else {
            "/srv/project"
        }),
        none: "/dev/null".to_owned(),
        hooks: Vec::new(),
    };
    let built = argv(&prefix, verb)?;
    let text = built.into_iter().map(|word| word.into_string().unwrap());
    Ok(text.collect())
}

#[test]
fn the_two_reads_end_in_their_fixed_words_and_a_checked_branch() {
    let tip = |branch: &str| Verb::BranchTip {
        branch: branch.to_owned(),
    };
    let built = words(&tip("feat/x")).unwrap();
    let format = "--format=%(refname)%00%(refname:short)%00%(HEAD)%00%(objectname)%00%(tree)";
    assert!(built.ends_with(&["for-each-ref", format, "refs/heads/feat/x"].map(str::to_owned)));
    assert_eq!(words(&tip("a*")), Err(BRANCH_INVALID));
    assert_eq!(words(&tip("-x")), Err(OPTION_SHAPED));
    let built = words(&Verb::OwnerIdentity).unwrap();
    let wanted = ["config", "--null", "--get-regexp", "^user\\.(name|email)$"];
    assert!(built.ends_with(&wanted.map(str::to_owned)));
}

#[test]
fn a_tip_is_read_from_one_line_about_the_branch_alone() {
    let line = |name: &str, short: &str, head: &str| {
        format!("refs/heads/{name}\0{short}\0{head}\0{COMMIT}\0{TREE}\n")
    };
    let tip = |checked_out| {
        Some(Tip {
            commit: COMMIT.to_owned(),
            tree: TREE.to_owned(),
            checked_out,
        })
    };
    let on = line("main", "main", "*");
    for (out, wanted) in [
        (on.clone(), tip(true)),
        (line("main", "main", " "), tip(false)),
        (line("main", "heads/main", "*"), tip(false)),
        (line("main/below", "main/below", " "), None),
        (line("main", "main", ""), None),
        (String::new(), None),
        (format!("{on}{on}"), None),
        (format!("warning: a word\n{on}"), None),
        (on.trim_end().to_owned(), None),
        (on.replace(TREE, ""), None),
        (on.replace(COMMIT, "11"), None),
    ] {
        assert_eq!(branch_tip("main", out.as_bytes()), wanted, "{out:?}");
    }
}

#[test]
fn an_identity_is_the_last_line_of_the_last_value_of_each_key() {
    let both = Some(("Owner", "o@x.invalid"));
    for (out, wanted) in [
        ("user.name\nOwner\0user.email\no@x.invalid\0", both),
        ("user.email\no@x.invalid\0user.name\nOwner\0", both),
        (
            "user.name\nOld\0user.name\nOwner\0user.email\no@x.invalid\0",
            both,
        ),
        (
            "warning: a word\nuser.name\nOwner\0user.email\no@x.invalid\0",
            None,
        ),
        (
            "user.name\nuser.email\nOwner\0user.email\no@x.invalid\0",
            both,
        ),
        ("user.name\nOwner\r\0user.email\no@x.invalid\0", both),
        (
            "user.name\nOwner\0user.name\0user.email\no@x.invalid\0",
            None,
        ),
        ("user.name\nOwner\n\0user.email\no@x.invalid\0", None),
        ("user.name\n \0user.email\no@x.invalid\0", None),
        ("user.name\nOwner\0", None),
        ("", None),
    ] {
        let wanted = wanted.map(|(name, email)| Identity {
            name: name.to_owned(),
            email: email.to_owned(),
        });
        assert_eq!(identity(out.as_bytes()), wanted, "{out:?}");
    }
}
