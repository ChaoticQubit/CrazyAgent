use crate::permission::Tier;

#[test]
fn a_tier_word_maps_to_its_tier() {
    assert_eq!(Tier::from_word("t1"), Some(Tier::T1));
    assert_eq!(Tier::from_word("t2"), Some(Tier::T2));
    assert_eq!(Tier::from_word("t3"), Some(Tier::T3));
    for word in ["kernel", "t0", "t4", "T1", "", "t1 "] {
        assert_eq!(Tier::from_word(word), None, "{word:?}");
    }
    assert!(Tier::Kernel < Tier::T1 && Tier::T1 < Tier::T2 && Tier::T2 < Tier::T3);
}

/// A permission table with one plugin-served stem `note` emitting two kinds and one
/// stem `clock` emitting nothing. Output: the table.
fn table() -> [crate::permission::Permission; 3] {
    use crate::permission::Permission;
    [
        Permission {
            name: "note.write",
            tier: Tier::T1,
            needs: "note.call",
            emits: &["NoteWritten"],
        },
        Permission {
            name: "note.clear",
            tier: Tier::T1,
            needs: "note.call",
            emits: &["NoteCleared"],
        },
        Permission {
            name: "clock.now",
            tier: Tier::T1,
            needs: "clock.call",
            emits: &[],
        },
    ]
}

#[test]
fn a_subscription_outside_the_grants_is_refused() {
    use crate::permission::check_subscribes;
    let table = table();
    let none: [&str; 0] = [];
    assert_eq!(
        check_subscribes(
            &["note.events"],
            &none,
            &["note.NoteWritten", "note.NoteCleared"],
            &table
        ),
        Ok(())
    );
    assert_eq!(
        check_subscribes(&none, &["note"], &["note.NoteWritten"], &table),
        Ok(())
    );
    assert_eq!(check_subscribes(&none, &none, &none, &table), Ok(()));
    for permissions in [&["note.call"][..], &["clock.events"][..], &none[..]] {
        assert_eq!(
            check_subscribes(permissions, &none, &["note.NoteWritten"], &table),
            Err("subscribes_stem_not_granted"),
            "{permissions:?}"
        );
    }
    assert_eq!(
        check_subscribes(&none, &["clock"], &["note.NoteWritten"], &table),
        Err("subscribes_stem_not_granted")
    );
}

#[test]
fn a_subscription_to_a_kind_its_stem_does_not_emit_is_refused() {
    use crate::permission::check_subscribes;
    let table = table();
    let none: [&str; 0] = [];
    for subscribes in ["note.NoteRead", "note.Ping", "clock.NoteWritten"] {
        let stem = subscribes.split('.').next().unwrap_or_default();
        let held = format!("{stem}.events");
        assert_eq!(
            check_subscribes(&[held.as_str()], &[stem], &[subscribes], &table),
            Err("subscribes_kind_not_emitted"),
            "{subscribes}"
        );
    }
    assert_eq!(
        check_subscribes(&["note.events"], &none, &["noteNoteWritten"], &table),
        Err("subscribes_malformed")
    );
}

/// The capabilities each permission of a plugin from outside the app opens.
const OUTSIDE: [(&str, &[&str]); 5] = [
    (
        "projects.read",
        &[
            "projects.cards",
            "projects.commands",
            "projects.found",
            "projects.home",
            "projects.list",
            "projects.overview",
            "projects.roadmap",
            "projects.roadmap_status",
            "projects.setup",
        ],
    ),
    ("questions.read", &["questions.counts", "questions.list"]),
    ("sandbox.settings_read", &["sandbox.settings"]),
    ("service.read", &["service.status"]),
    ("update.read", &["update.progress", "update.settings"]),
];

#[test]
fn a_plugin_from_outside_opens_exactly_these_reads() {
    use crate::generated::permissions::{CONFIRMED, PERMISSIONS};
    use crate::manifest::OUTSIDE_PERMISSIONS;
    assert_eq!(
        OUTSIDE_PERMISSIONS,
        OUTSIDE.map(|(permission, _)| permission)
    );
    let writes = crate::tests::unconfirmed_writes::write_capabilities();
    for (permission, opens) in OUTSIDE {
        let mut opened: Vec<&str> = PERMISSIONS
            .iter()
            .filter(|row| row.needs == permission)
            .map(|row| row.name)
            .collect();
        opened.sort_unstable();
        assert_eq!(opened, opens, "{permission}");
        for name in opened {
            assert!(!writes.contains(name), "{name} writes");
            assert!(!CONFIRMED.contains(&name), "{name} asks the owner");
        }
    }
}

#[test]
fn a_plugin_from_outside_is_refused_every_other_permission() {
    use crate::generated::permissions::{EVENT_PERMISSIONS, PERMISSIONS};
    use crate::manifest::{OUTSIDE_PERMISSIONS, check_outside, parse};
    let page = "plugin = \"tally\"\ntier = \"t3\"\nkind = \"ui\"\nversion = 1\npermissions = []\nmodule = \"page.js\"\nfiles = [\"page.js\"]\n";
    let mut manifest = parse(page).expect("a page manifest reads");
    let mut refused = 0;
    let words = PERMISSIONS.iter().map(|row| row.needs);
    for word in words.chain(EVENT_PERMISSIONS.iter().map(|row| row.name)) {
        manifest.permissions = vec![word.to_owned()];
        let allowed = OUTSIDE_PERMISSIONS.contains(&word);
        assert_eq!(check_outside(&manifest).is_ok(), allowed, "{word}");
        refused += usize::from(!allowed);
    }
    assert!(refused > 100);
}
