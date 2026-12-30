use super::*;
use crate::generated::permissions::BUNDLED_GRANTS;
use crate::registry::{code_key, prepare, set_flag_row};
use crate::{sources, store_log};

#[test]
fn bundled_plugins_turn_on_and_off_and_unknown_names_are_refused() {
    let case = case();
    set_enabled(&case.db, &case.engine(), "ollama", Switch::On).unwrap();
    set_enabled(&case.db, &case.engine(), "voyage", off()).unwrap();
    let listing = list(&case.db, &case.engine()).unwrap();
    assert!(plugin(&listing, "ollama").enabled);
    assert!(!plugin(&listing, "voyage").enabled);
    set_enabled(&case.db, &case.engine(), "ollama", off()).unwrap();
    assert!(!plugin(&list(&case.db, &case.engine()).unwrap(), "ollama").enabled);
    assert_eq!(
        code(set_enabled(&case.db, &case.engine(), "nope", Switch::On)),
        "app_plugin_not_found"
    );
    assert_eq!(
        code(ready(&case.db, &case.engine(), "ollama")),
        "app_plugin_off"
    );
    assert_eq!(
        code(trust_file(
            &case.db,
            &case.engine(),
            "openai",
            &"0".repeat(64),
            1
        )),
        "app_plugin_bundled"
    );
}

#[test]
fn a_ready_plugin_loads_with_its_manifest_and_a_needs_key_or_off_one_is_refused() {
    let case = case();
    trusted(&case, NEAR);
    add_text(&case, ACME, false, 2).unwrap();
    set_enabled(&case.db, &case.engine(), "ollama", Switch::On).unwrap();
    let ollama = ready(&case.db, &case.engine(), "ollama").unwrap();
    assert_eq!(
        (ollama.manifest.name.as_str(), ollama.origin),
        ("ollama", Origin::Bundled)
    );
    assert!(ollama.bindings.is_empty());
    let near = ready(&case.db, &case.engine(), "near").unwrap();
    assert_eq!(
        (near.manifest.name.as_str(), near.origin),
        ("near", Origin::User)
    );
    assert!(near.bindings.is_empty());
    assert_eq!(
        code(ready(&case.db, &case.engine(), "acme")),
        "app_plugin_needs_key"
    );
    set_enabled(&case.db, &case.engine(), "near", off()).unwrap();
    assert_eq!(
        code(ready(&case.db, &case.engine(), "near")),
        "app_plugin_off"
    );
    assert_eq!(
        code(set_enabled(&case.db, &case.engine(), "nope", Switch::On)),
        "app_plugin_not_found"
    );
    assert_eq!(
        code(ready(&case.db, &case.engine(), "missing")),
        "app_plugin_not_found"
    );
}

/// Turning a plugin off writes the off state first: the next call is refused with
/// `app_plugin_off`, while a run already holding the plugin keeps it, is not stopped under
/// the default setting, and stays listed until it ends.
#[test]
fn turning_off_refuses_the_next_call_and_lets_a_running_one_finish() {
    let case = case();
    trusted(&case, NEAR);
    let usage = Usage::default();
    let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (loaded, lease) = hold(
        &case.db,
        &case.engine(),
        &usage,
        "near",
        holder("r1"),
        counted(&calls),
    )
    .unwrap();
    assert_eq!(loaded.manifest.name, "near");
    set_enabled(
        &case.db,
        &case.engine(),
        "near",
        Switch::Off {
            usage: &usage,
            when_off: TurnOff::RefuseNewCalls,
            essential_unlocked: false,
        },
    )
    .unwrap();
    assert_eq!(
        code(hold(
            &case.db,
            &case.engine(),
            &usage,
            "near",
            holder("r2"),
            counted(&calls)
        )),
        "app_plugin_off"
    );
    assert_eq!(
        code(ready(&case.db, &case.engine(), "near")),
        "app_plugin_off"
    );
    assert_eq!(usage.users("near"), [holder("r1")]);
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 0);
    drop(lease);
    assert!(usage.users("near").is_empty());
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 0);
}

/// With `stop_runs`, turning a plugin off stops each run holding it once, after the off
/// state is written; turning it off again stops none, and other plugins' runs go on.
#[test]
fn stop_runs_calls_each_holders_stop_once() {
    let case = case();
    trusted(&case, NEAR);
    add_text(
        &case,
        &NEAR.replace("plugin = \"near\"", "plugin = \"far\""),
        false,
        2,
    )
    .unwrap();
    let usage = Usage::default();
    let near_calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let far_calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let held = |name: &str, run: &str, calls: &std::sync::Arc<std::sync::atomic::AtomicUsize>| {
        hold(
            &case.db,
            &case.engine(),
            &usage,
            name,
            holder(run),
            counted(calls),
        )
        .unwrap()
        .1
    };
    let _first = held("near", "r1", &near_calls);
    let _second = held("near", "r2", &near_calls);
    let _far = held("far", "r3", &far_calls);
    let stop_runs = Switch::Off {
        usage: &usage,
        when_off: TurnOff::StopRuns,
        essential_unlocked: false,
    };
    set_enabled(&case.db, &case.engine(), "near", stop_runs).unwrap();
    assert_eq!(near_calls.load(std::sync::atomic::Ordering::SeqCst), 2);
    assert_eq!(
        code(ready(&case.db, &case.engine(), "near")),
        "app_plugin_off"
    );
    set_enabled(&case.db, &case.engine(), "near", stop_runs).unwrap();
    assert_eq!(near_calls.load(std::sync::atomic::Ordering::SeqCst), 2);
    assert_eq!(far_calls.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert_eq!(usage.users("far"), [holder("r3")]);
}

/// A trusted plugin whose plugin.toml changed is refused with `app_plugin_changed` from the
/// next call, and that change gives one notice naming the trusted and the current SHA-256:
/// a second call for the same change gives none, a further change gives a new one, and
/// approving it runs the plugin again.
#[test]
fn a_changed_plugin_notifies_once_per_change() {
    let case = case();
    trusted(&case, NEAR);
    let usage = Usage::default();
    let call = || {
        hold(
            &case.db,
            &case.engine(),
            &usage,
            "near",
            holder("r1"),
            Box::new(|| {}),
        )
    };
    drop(call().unwrap());
    assert!(usage.take_notices().is_empty());
    let path = case.root.join(FOLDER).join("near").join(MANIFEST_FILE);
    let first = NEAR.replace("dimensions = 128", "dimensions = 256");
    std::fs::write(&path, &first).unwrap();
    assert_eq!(code(call()), "app_plugin_changed");
    assert_eq!(code(call()), "app_plugin_changed");
    let notice = |current: &str| ChangeNotice {
        plugin: "near".to_owned(),
        trusted_sha256: sha(NEAR),
        current_sha256: sha(current),
    };
    assert_eq!(usage.take_notices(), [notice(&first)]);
    assert_eq!(code(call()), "app_plugin_changed");
    assert!(usage.take_notices().is_empty());
    let second = NEAR.replace("dimensions = 128", "dimensions = 512");
    std::fs::write(&path, &second).unwrap();
    assert_eq!(code(call()), "app_plugin_changed");
    assert_eq!(usage.take_notices(), [notice(&second)]);
    trust_file(&case.db, &case.engine(), "near", &sha(&second), 3).unwrap();
    drop(call().unwrap());
    assert!(usage.take_notices().is_empty());
    assert!(usage.users("near").is_empty());
}

/// Turning a bundled code plugin off with the setting `unlocked`. Input: whether the
/// essential lock is lifted. Output: the switch.
fn code_off(unlocked: bool) -> Switch<'static> {
    static IDLE: std::sync::OnceLock<Usage> = std::sync::OnceLock::new();
    Switch::Off {
        usage: IDLE.get_or_init(Usage::default),
        when_off: TurnOff::RefuseNewCalls,
        essential_unlocked: unlocked,
    }
}

/// An essential bundled code plugin cannot be turned off while the lock holds: the switch
/// is refused with `app_plugin_essential` and no off state is written.
#[test]
fn an_essential_plugin_cannot_be_turned_off_while_locked() {
    let case = case();
    assert_eq!(
        code(set_enabled(
            &case.db,
            &case.engine(),
            "app-settings",
            code_off(false)
        )),
        "app_plugin_essential"
    );
    assert!(off_code_plugins(&case.db).unwrap().is_empty());
    assert!(cells(&case.db, "app_plugin_state").is_empty());
}

/// With the lock lifted an essential bundled code plugin turns off, is listed in the off
/// set under its plugin id, turns back on, and never shows as an app plugin.
#[test]
fn an_unlocked_essential_plugin_turns_off_and_back_on() {
    let case = case();
    set_enabled(&case.db, &case.engine(), "app-settings", code_off(true)).unwrap();
    assert_eq!(
        off_code_plugins(&case.db)
            .unwrap()
            .into_iter()
            .collect::<Vec<_>>(),
        ["app-settings"]
    );
    let listing = list(&case.db, &case.engine()).unwrap();
    assert!(
        listing
            .plugins
            .iter()
            .all(|view| view.name != "app-settings")
    );
    set_enabled(&case.db, &case.engine(), "app-settings", Switch::On).unwrap();
    assert!(off_code_plugins(&case.db).unwrap().is_empty());
}

/// A switch row an older version left under a bundled code plugin's id, an unreviewed
/// drop-in turned off with no trust record, never turns that code plugin off: the off set
/// stays empty, the grants list it as on, and the next registry call drops the row. The
/// owner's own switch-off with the lock lifted still lands in the off set.
#[test]
fn an_old_drop_in_off_row_does_not_turn_off_a_code_plugin() {
    let case = case();
    case.db
        .execute(
            "INSERT INTO app_plugin_state (name, enabled) VALUES ('app-settings', 0)",
            [],
        )
        .unwrap();
    let left = |case: &Case| -> i64 {
        case.db
            .query_row(
                "SELECT COUNT(*) FROM app_plugin_state WHERE name='app-settings'",
                [],
                |row| row.get(0),
            )
            .unwrap()
    };
    assert_eq!(left(&case), 1);
    assert!(off_code_plugins(&case.db).unwrap().is_empty());
    let grants = crate::grants::list(&case.db, &case.engine()).unwrap();
    let quit = grants
        .iter()
        .find(|grant| grant.plugin == "app-settings")
        .unwrap();
    assert_eq!(quit.state, crate::grants::GrantState::On);
    list(&case.db, &case.engine()).unwrap();
    assert_eq!(left(&case), 0);
    assert!(off_code_plugins(&case.db).unwrap().is_empty());

    set_enabled(&case.db, &case.engine(), "app-settings", code_off(true)).unwrap();
    assert_eq!(
        off_code_plugins(&case.db)
            .unwrap()
            .into_iter()
            .collect::<Vec<_>>(),
        ["app-settings"]
    );
    assert_eq!(left(&case), 0, "the owner's switch is not a bare row");
    list(&case.db, &case.engine()).unwrap();
    assert_eq!(
        off_code_plugins(&case.db).unwrap().len(),
        1,
        "the next registry call keeps the owner's switch"
    );
}

/// A user plugin named like a bundled code plugin is refused, so it never shares that
/// plugin's on and off state: adding it is `app_plugin_name_taken`, and one dropped into
/// the folder lists with that problem.
#[test]
fn a_user_plugin_named_like_a_code_plugin_is_refused() {
    let case = case();
    let named = ACME.replace("plugin = \"acme\"", "plugin = \"app-settings\"");
    assert_ne!(named, ACME);
    assert_eq!(
        code(add_text(&case, &named, false, 1)),
        "app_plugin_name_taken"
    );
    drop_in(&case, "app-settings", &named);
    let listing = list(&case.db, &case.engine()).unwrap();
    assert_eq!(
        refused_code(plugin(&listing, "app-settings")),
        "app_plugin_name_taken"
    );
    assert!(off_code_plugins(&case.db).unwrap().is_empty());
}

/// The manifest of a page plugin the owner adds from a folder, under the name `acme`.
const PAGE: &str = "plugin = \"acme\"\ntier = \"t3\"\nkind = \"ui\"\nversion = 1\npermissions = []\nmodule = \"page.js\"\nfiles = [\"page.js\"]\n";

/// A folder the owner picks, holding the page plugin. Input: the case. Output: the folder.
fn page_folder(case: &Case) -> PathBuf {
    let source = picked(case, "page", PAGE);
    std::fs::write(source.join("page.js"), "export const render = 1;\n").unwrap();
    source
}

/// Reviews and approves the page plugin. Input: the case.
fn approve_page(case: &Case) {
    let source = page_folder(case);
    let review = crate::sources::stage(&case.db, &case.root, &source).unwrap();
    crate::sources::approve(&case.db, &case.root, "acme", &review.sha256, 1).unwrap();
}

/// Everything in the folder that keeps the app's copies.
fn kept_copies(case: &Case) -> Vec<String> {
    std::fs::read_dir(case.root.join(crate::sources::CODE_FOLDER))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect()
}

/// Removing a plugin added from a folder takes its approval, its switch, its copy and a newer
/// copy still waiting for an answer, and leaves every other plugin; removing it again is
/// refused as unknown.
#[test]
fn removing_a_page_plugin_leaves_nothing_of_it() {
    let case = case();
    trusted(&case, NEAR);
    let rows = |table| cells(&case.db, table);
    let before = (rows("app_plugin_trust"), rows("app_plugin_state"));
    approve_page(&case);
    crate::registry::set_flag_row(&case.db, "code:acme", false).unwrap();
    let newer = page_folder(&case);
    std::fs::write(newer.join("page.js"), "export const render = 2;\n").unwrap();
    crate::sources::stage(&case.db, &case.root, &newer).unwrap();
    assert_eq!(kept_copies(&case).len(), 2);
    remove(&case.db, &case.engine(), "acme").unwrap();
    assert!(kept_copies(&case).is_empty());
    assert_eq!((rows("app_plugin_trust"), rows("app_plugin_state")), before);
    assert!(ready(&case.db, &case.engine(), "near").is_ok());
    assert_eq!(
        code(remove(&case.db, &case.engine(), "acme")),
        "app_plugin_not_found"
    );
}

/// A removal stopped once its copies are gone leaves an approval that never runs, and the next
/// removal finishes; another plugin's waiting copy stays.
#[test]
fn a_removal_that_stopped_part_way_is_finished_by_the_next() {
    let case = case();
    approve_page(&case);
    let other = picked(&case, "other", &PAGE.replace("acme", "other"));
    std::fs::write(other.join("page.js"), "export const render = 1;\n").unwrap();
    crate::sources::stage(&case.db, &case.root, &other).unwrap();
    for name in kept_copies(&case) {
        if name.starts_with("acme.") {
            std::fs::remove_dir_all(case.root.join(crate::sources::CODE_FOLDER).join(name))
                .unwrap();
        }
    }
    let loaded = crate::sources::load(&case.db, &case.root, "acme");
    assert_eq!(loaded.unwrap_err().code, "plugin_code_changed");
    remove(&case.db, &case.engine(), "acme").unwrap();
    assert!(cells(&case.db, "app_plugin_trust").is_empty());
    assert_eq!(kept_copies(&case), [".waiting"]);
}

/// A page plugin whose name an embedding plugin of the owner's holds, trusted or only dropped
/// into the plugins folder, is refused, so removing one never takes the other's rows or keys.
#[test]
fn a_page_plugin_never_takes_an_embedding_plugins_name() {
    let case = case();
    drop_in(&case, "acme", ACME);
    let source = page_folder(&case);
    let review = || crate::sources::stage(&case.db, &case.root, &source);
    assert_eq!(review().unwrap_err().code, "app_plugin_name_shared");
    trust_file(&case.db, &case.engine(), "acme", &sha(ACME), 1).unwrap();
    std::fs::remove_dir_all(case.root.join(FOLDER).join("acme")).unwrap();
    assert_eq!(
        review().unwrap_err().code,
        "app_plugin_name_shared",
        "its rows alone hold the name"
    );
}

/// An embedding plugin whose name an approved page plugin holds is refused on its trust screen,
/// when it is added and when a dropped-in folder is trusted.
#[test]
fn an_embedding_plugin_never_takes_a_page_plugins_name() {
    let case = case();
    approve_page(&case);
    assert_eq!(
        code(add_text(&case, ACME, false, 2)),
        "app_plugin_name_shared"
    );
    let source = picked(&case, "acme", ACME);
    let shown = preview(&case.db, &case.engine(), &source).unwrap();
    assert!(matches!(
        shown,
        Preview::Refused { problem } if problem.code == "app_plugin_name_shared"
    ));
    drop_in(&case, "acme", ACME);
    assert_eq!(
        code(trust_file(&case.db, &case.engine(), "acme", &sha(ACME), 3)),
        "app_plugin_name_shared"
    );
    assert!(crate::sources::load(&case.db, &case.root, "acme").is_ok());
}

/// Every bundled plugin keeps its answer to a removal: the ones with a switch of their own are
/// unknown to it, the embedding ones can only be turned off.
#[test]
fn a_bundled_plugin_is_never_removed() {
    let case = case();
    for grant in &crate::generated::permissions::BUNDLED_GRANTS {
        assert_eq!(
            code(remove(&case.db, &case.engine(), grant.plugin)),
            "app_plugin_not_found",
            "{}",
            grant.plugin
        );
    }
    assert_eq!(
        code(remove(&case.db, &case.engine(), "ollama")),
        "app_plugin_bundled"
    );
}

/// Writes a copy of the approved page plugin as another one of the store folder would be kept.
/// Inputs: the copy to take, the folder to make and the id its `plugin.toml` names.
fn copy_as(from: &Path, to: &Path, id: &str) {
    std::fs::create_dir(to).unwrap();
    std::fs::set_permissions(to, std::fs::Permissions::from_mode(0o700)).unwrap();
    for file in ["plugin.toml", "page.js"] {
        std::fs::copy(from.join(file), to.join(file)).unwrap();
    }
    let manifest = to.join("plugin.toml");
    let text = std::fs::read_to_string(&manifest).unwrap();
    std::fs::write(manifest, text.replace("tally", id)).unwrap();
}

#[test]
fn an_approval_under_a_name_now_bundled_goes_with_its_copy_and_switch() {
    let case = case();
    let source = case.temp.path().join("picked");
    std::fs::create_dir(&source).unwrap();
    std::fs::write(
        source.join("plugin.toml"),
        "plugin = \"tally\"\ntier = \"t3\"\nkind = \"ui\"\nversion = 1\npermissions = []\nmodule = \"page.js\"\nfiles = [\"page.js\"]\n",
    )
    .unwrap();
    std::fs::write(source.join("page.js"), "export const render = () => [];\n").unwrap();
    let review = sources::stage(&case.db, &case.root, &source).unwrap();
    sources::approve(&case.db, &case.root, "tally", &review.sha256, 1).unwrap();
    let store = case.root.join(sources::CODE_FOLDER);
    let tally = format!("tally.{}", review.sha256);
    let code = BUNDLED_GRANTS[0].plugin;
    for name in ["openai", code] {
        let approved = store_log::Event::CodeApproved {
            plugin: name.into(),
            sha256: review.sha256.clone(),
            revision: 1,
            approved_ms: 1,
        };
        store_log::apply(&case.db, &approved).unwrap();
        set_flag_row(&case.db, name, false).unwrap();
        copy_as(
            &store.join(&tally),
            &store.join(format!("{name}.{}", review.sha256)),
            name,
        );
    }
    set_flag_row(&case.db, &code_key(code), false).unwrap();
    copy_as(&store.join(&tally), &store.join(".waiting"), "openai");
    let listed = || -> Vec<String> {
        let approvals = sources::approvals(&case.db).unwrap();
        approvals.into_iter().map(|kept| kept.plugin).collect()
    };
    assert_eq!(listed(), ["tally"]);

    prepare(&case.db, &case.engine()).unwrap();

    let mut kept: Vec<String> = std::fs::read_dir(&store)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    kept.sort();
    assert_eq!(kept, [tally]);
    let trust = cells(&case.db, "app_plugin_trust");
    let state = cells(&case.db, "app_plugin_state");
    assert_eq!((trust.len(), state.len()), (4, 2), "{trust:?} {state:?}");
    assert!(trust[0].contains("code:tally"), "{trust:?}");
    assert!(state[0].contains(&code_key(code)), "{state:?}");
    assert!(off_code_plugins(&case.db).unwrap().contains(code));
}

#[test]
fn a_copy_store_that_cannot_be_opened_never_stops_the_bundled_plugins() {
    let case = case();
    let approved = store_log::Event::CodeApproved {
        plugin: "openai".into(),
        sha256: "a".repeat(64),
        revision: 1,
        approved_ms: 1,
    };
    store_log::apply(&case.db, &approved).unwrap();
    std::fs::write(case.root.join(sources::CODE_FOLDER), b"not a folder").unwrap();
    list(&case.db, &case.engine()).unwrap();
    assert!(cells(&case.db, "app_plugin_trust").is_empty());
}
