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
const OUTSIDE: [(&str, &[&str]); 4] = [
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

/// What each read of [`OUTSIDE`] replies with, then every declared type those replies hold.
const HANDED: [&str; 46] = [
    "projects.cards -> CardPage",
    "projects.commands -> CommandList",
    "projects.found -> FoundPage",
    "projects.home -> HomeStatus",
    "projects.list -> ProjectPage",
    "projects.overview -> Overview",
    "projects.roadmap -> Roadmap",
    "projects.roadmap_status -> RoadmapStatus",
    "projects.setup -> SetupFields",
    "sandbox.settings -> StoredSandboxSettings",
    "service.status -> ServiceState",
    "update.progress -> UpdateProgress",
    "update.settings -> UpdateSettings",
    "enum ApplyWhen { always_ask, when_unedited }",
    "enum CommandMode { type_and_run, type_only, off }",
    "enum CommandProblem { part_of_longer_command, too_long, line_break, hidden_character, look_alike_character, chaining, redirect, variable, substitution, backslash, wildcard, comment, history, open_quote, leading_dash, assignment, keyword, not_a_program }",
    "enum LinuxSockets { tcp_only, refuse, tcp_ports }",
    "enum LinuxStrict { off, on }",
    "enum LinuxSupervisor { on, off }",
    "enum OverviewTabId { quick_info, features, competitors, install_and_use }",
    "enum ProjectPlatform { website, mobile_app, desktop_app, cli, api_backend, other }",
    "enum RefreshWhen { after_landing, refresh_only, off }",
    "enum RoadmapItemStatus { pending, in_progress, done, tested }",
    "enum UpdateChannel { stable, dev }",
    "enum UpdateStage { unavailable, idle, downloading, installing, installed, failed }",
    "type CardPage { cards: list<ProjectCard>, more: bool }",
    "type CommandList { items: list<ProjectCommand>, mode: CommandMode, version: u64 }",
    "type FoundPage { folders: list<text>, more: bool, readable: bool }",
    "type HomeStatus { set: bool, readable: bool, unfinished: bool, path: option<text> }",
    "type Overview { tabs: list<OverviewTab>, refresh: RefreshSettings }",
    "type OverviewTab { tab: OverviewTabId, text: bytes, version: u64, edited: bool, proposal: option<bytes>, proposal_version: u64 }",
    "type ProjectCard { id: text, name: text, folder: text }",
    "type ProjectCommand { text: text, problem: option<CommandProblem> }",
    "type ProjectPage { items: list<ProjectView>, more: bool }",
    "type ProjectView { id: text, name: text, repository_count: u16 }",
    "type RefreshSettings { overview: RefreshWhen, apply: ApplyWhen, roadmap: RefreshWhen }",
    "type Roadmap { text: bytes, version: u64, edited: bool, proposal: option<bytes>, proposal_version: u64 }",
    "type RoadmapItemPage { items: list<RoadmapItemState> }",
    "type RoadmapItemState { section: text, text: text, status: RoadmapItemStatus, evidence: text }",
    "type RoadmapStatus { pages: list<RoadmapItemPage>, checked_ms: option<u64>, running: bool, stale: bool, refresh: RefreshWhen, problem: option<text> }",
    "type SandboxSettings { linux_sockets: LinuxSockets, linux_supervisor: LinuxSupervisor, linux_strict: LinuxStrict }",
    "type ServiceState { installed: bool, running: bool, current: bool }",
    "type SetupFields { about: text, tech_stack: list<text>, platforms: list<ProjectPlatform>, research: list<text>, pool: option<text> }",
    "type StoredSandboxSettings { settings: SandboxSettings, version: u64 }",
    "type UpdateProgress { stage: UpdateStage, version: option<text>, downloaded: u64, total: option<u64>, failure: option<text> }",
    "type UpdateSettings { current_version: text, channel: UpdateChannel }",
];

/// Each `.cap` file's lines; a type name means what its own file declares. Output: the files.
fn cap_files() -> Vec<Vec<String>> {
    let caps = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../sdk/caps");
    std::fs::read_dir(caps)
        .expect("the caps folder is read")
        .map(|entry| entry.expect("a caps entry is read").path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "cap"))
        .map(|path| {
            let text = std::fs::read_to_string(path).expect("a cap file is read");
            text.lines().map(str::to_owned).collect()
        })
        .collect()
}

/// The declared types one line names, each with the line that declares it. Inputs: the text
/// and the lines. Output: the declarations; a type with none fails the row.
fn named_types<'a>(text: &str, lines: &'a [String]) -> Vec<&'a String> {
    text.split(|mark: char| !mark.is_ascii_alphanumeric() && mark != '_')
        .filter(|word| word.starts_with(|first: char| first.is_ascii_uppercase()))
        .map(|word| {
            let declares = [format!("type {word} "), format!("enum {word} ")];
            lines
                .iter()
                .find(|line| declares.iter().any(|head| line.starts_with(head)))
                .unwrap_or_else(|| panic!("no declaration of {word}"))
        })
        .collect()
}

#[test]
fn a_plugin_from_outside_is_handed_exactly_these_fields() {
    use std::collections::BTreeSet;
    let files = cap_files();
    let mut replies = Vec::new();
    let mut types = BTreeSet::new();
    for name in OUTSIDE.iter().flat_map(|(_, opens)| opens.iter()) {
        let head = format!("capability {name}(");
        let (lines, line) = files
            .iter()
            .find_map(|lines| {
                let line = lines.iter().find(|line| line.starts_with(&head))?;
                Some((lines, line))
            })
            .expect(name);
        let (_, reply) = line.split_once(" -> ").expect(name);
        replies.push(format!("{name} -> {reply}"));
        let mut left = named_types(reply, lines);
        while let Some(declared) = left.pop() {
            if types.insert(declared.as_str()) && declared.starts_with("type ") {
                let (_, body) = declared.split_once('{').expect("a type has a body");
                left.extend(named_types(body, lines));
            }
        }
    }
    let handed: Vec<&str> = replies.iter().map(String::as_str).chain(types).collect();
    assert_eq!(
        (crate::manifest::OUTSIDE_REVISION, handed),
        (1, HANDED.to_vec()),
        "a plugin from outside is handed something else: raise OUTSIDE_REVISION if it is more"
    );
}

#[test]
fn a_plugin_from_outside_never_reaches_the_owners_notes() {
    use crate::generated::permissions::PERMISSIONS;
    use crate::manifest::{OUTSIDE_PERMISSIONS, check_outside, parse};
    let page = "plugin = \"tally\"\ntier = \"t3\"\nkind = \"ui\"\nversion = 1\npermissions = []\nmodule = \"page.js\"\nfiles = [\"page.js\"]\n";
    let mut manifest = parse(page).expect("a page manifest reads");
    let notes: Vec<&str> = PERMISSIONS
        .iter()
        .filter(|row| row.name.starts_with("memory."))
        .map(|row| row.needs)
        .collect();
    assert!(!notes.is_empty());
    for needed in notes {
        assert!(!OUTSIDE_PERMISSIONS.contains(&needed), "{needed}");
        manifest.permissions = vec![needed.to_owned()];
        assert!(check_outside(&manifest).is_err(), "{needed}");
    }
}

#[test]
fn only_the_skills_page_may_look_for_or_import_the_owners_skills() {
    use crate::generated::permissions::{BUNDLED_GRANTS, CONFIRMED, PERMISSIONS};
    use crate::manifest::{CODE_PERMISSIONS, OUTSIDE_PERMISSIONS, UI_PERMISSIONS};
    let holders = |name: &str| -> Vec<&str> {
        let row = PERMISSIONS.iter().find(|row| row.name == name);
        let needs = row.expect(name).needs;
        assert!(!OUTSIDE_PERMISSIONS.contains(&needs), "{name}: {needs}");
        assert!(!CODE_PERMISSIONS.contains(&needs), "{name}: {needs}");
        let holds = BUNDLED_GRANTS.iter();
        holds
            .filter(|grant| grant.permissions.contains(&needs))
            .map(|grant| grant.plugin)
            .collect()
    };
    for page in [
        "packs.find_skills",
        "packs.import_skills",
        "packs.look_skills",
    ] {
        assert_eq!(holders(page), ["packs-ui"], "{page}");
    }
    assert!(CONFIRMED.contains(&"packs.import_skills"));
    for host in ["folders.found", "folders.keep_found", "folders.look_found"] {
        assert_eq!(holders(host), ["packs"], "{host}");
    }
    assert!(!UI_PERMISSIONS.contains(&"folders.write"));
}
