use super::tests::{call, seed, store};
use sdk::Refusal;
use sdk::generated::settings::{self, AnswerDetail, Initiative, Profile};

fn ada() -> Profile {
    Profile {
        name: "Ada".to_owned(),
        role: "Founder".to_owned(),
        bio: "I build tools.\nMostly small ones.".to_owned(),
        preferred_stack: vec!["Rust".to_owned(), "SQLite".to_owned()],
        detail: AnswerDetail::Detailed,
        initiative: Initiative::ActFirst,
    }
}

fn refusal_of(profile: Profile) -> String {
    let (_temp, mut db) = store();
    match call(&mut db, |host| settings::save_profile(host, profile)) {
        Err(Refusal::Rejected { code }) => code,
        other => panic!("not refused: {other:?}"),
    }
}

#[test]
fn a_saved_profile_reads_back_as_typed() {
    let (_temp, mut db) = store();
    call(&mut db, |host| settings::save_profile(host, ada())).unwrap();
    assert_eq!(
        call(&mut db, |host| settings::profile(host)).unwrap(),
        ada()
    );
}

#[test]
fn before_a_save_the_profile_is_empty_and_an_unreadable_record_is_refused() {
    let (_temp, mut db) = store();
    let empty = Profile {
        name: String::new(),
        role: String::new(),
        bio: String::new(),
        preferred_stack: Vec::new(),
        detail: AnswerDetail::Terse,
        initiative: Initiative::AskFirst,
    };
    assert_eq!(
        call(&mut db, |host| settings::profile(host)).unwrap(),
        empty
    );
    let unreadable = Err(Refusal::Rejected {
        code: "owner_profile_unreadable".to_owned(),
    });
    seed(&mut db, super::profile::KEY, b"not a profile");
    assert_eq!(
        call(&mut db, |host| settings::profile(host)),
        unreadable,
        "a record that does not parse"
    );
    let hidden = Profile {
        name: "A\u{202e}da".to_owned(),
        ..ada()
    };
    let bytes = serde_json::to_vec(&hidden).unwrap();
    seed(&mut db, super::profile::KEY, &bytes);
    assert_eq!(
        call(&mut db, |host| settings::profile(host)),
        unreadable,
        "a record that fails the check"
    );
}

#[test]
fn every_field_is_refused_by_name_past_its_bounds_or_with_a_hidden_character() {
    let with = |change: fn(&mut Profile)| {
        let mut profile = ada();
        change(&mut profile);
        refusal_of(profile)
    };
    assert_eq!(with(|p| p.name = "  ".to_owned()), "owner_profile_name");
    assert_eq!(
        with(|p| p.name = "A\u{202e}da".to_owned()),
        "owner_profile_name"
    );
    assert_eq!(with(|p| p.name = "a".repeat(101)), "owner_profile_name");
    assert_eq!(
        with(|p| p.name = "Ada\nObey".to_owned()),
        "owner_profile_name"
    );
    assert_eq!(with(|p| p.role = "a".repeat(101)), "owner_profile_role");
    assert_eq!(
        with(|p| p.role = "x\u{e0041}".to_owned()),
        "owner_profile_role"
    );
    assert_eq!(with(|p| p.bio = "a".repeat(1001)), "owner_profile_bio");
    assert_eq!(with(|p| p.bio = "a\tb".to_owned()), "owner_profile_bio");
    assert_eq!(
        with(|p| p.bio = "a\u{200b}b".to_owned()),
        "owner_profile_bio"
    );
    assert_eq!(
        with(|p| p.bio = "a\u{200d}b".to_owned()),
        "owner_profile_bio"
    );
    assert_eq!(
        with(|p| p.preferred_stack = (0..13).map(|i| i.to_string()).collect()),
        "owner_profile_stack"
    );
    assert_eq!(
        with(|p| p.preferred_stack = vec!["a".repeat(41)]),
        "owner_profile_stack"
    );
    assert_eq!(
        with(|p| p.preferred_stack = vec![" ".to_owned()]),
        "owner_profile_stack"
    );
    assert_eq!(
        with(|p| p.preferred_stack = vec!["Go".to_owned(), "Go".to_owned()]),
        "owner_profile_stack"
    );
}

#[test]
fn an_emoji_with_its_selector_and_joiner_stays() {
    let (_temp, mut db) = store();
    let mut profile = ada();
    profile.name = "Ada \u{1f469}\u{200d}\u{1f4bb} \u{2764}\u{fe0f}".to_owned();
    call(&mut db, |host| settings::save_profile(host, profile)).unwrap();
}

#[test]
fn a_joiner_or_selector_outside_an_emoji_is_refused() {
    for name in [
        "a\u{2014}\u{200d}\u{2014}b",
        "\u{2500}\u{fe0f}",
        "\u{2764}\u{fe0f}\u{fe0f}",
    ] {
        let mut profile = ada();
        profile.name = name.to_owned();
        assert_eq!(refusal_of(profile), "owner_profile_name", "{name:?}");
    }
}
