use std::path::{Path, PathBuf};

use rusqlite::Connection;

use crate::manifest::OUTSIDE_REVISION;
use crate::problem::Problem;
use crate::sources::{
    self, APPROVED_MAX, Approved, CODE_FOLDER, FileChange, MODULE_BYTES_MAX, Review, bundle_sha,
};
use crate::store::initialize;
use crate::store_log::{Event, apply, capture};

/// The manifest of the sample page plugin.
const MANIFEST: &str = "plugin = \"tally\"\ntier = \"t3\"\nkind = \"ui\"\nversion = 1\npermissions = [\"projects.read\"]\nmodule = \"dist/page.js\"\nfiles = [\"dist/page.js\"]\n";
const MODULE: &str = "export const render = () => [];\n";
const NEWER: &str = "export const render = () => [1];\n";

/// One way to touch a kept copy: what it is called and what it does to the copy's folder.
type Touch = (&'static str, fn(&Path));

/// An engine root, a picked folder holding the sample plugin and an open store, all below one
/// folder deleted with the case.
struct Case {
    temp: tempfile::TempDir,
    root: PathBuf,
    source: PathBuf,
    db: Connection,
}

fn case() -> Case {
    let temp = tempfile::tempdir().expect("a folder is made");
    let base = temp.path().canonicalize().expect("the folder resolves");
    let (root, source) = (base.join("root"), base.join("picked"));
    std::fs::create_dir(&root).expect("the root is made");
    write_plugin(&source, MANIFEST, MODULE);
    let db = Connection::open_in_memory().expect("the store opens");
    initialize(&db).expect("the store tables exist");
    Case {
        temp,
        root,
        source,
        db,
    }
}

/// Writes a plugin's two files into a folder. Inputs: the folder, the `plugin.toml` text and
/// the module, kept at `dist/page.js`.
fn write_plugin(folder: &Path, manifest: &str, module: &str) {
    std::fs::create_dir_all(folder.join("dist")).expect("the folder is made");
    std::fs::write(folder.join("plugin.toml"), manifest).expect("the manifest is written");
    std::fs::write(folder.join("dist/page.js"), module).expect("the module is written");
}

impl Case {
    fn stage(&self) -> Result<Review, Problem> {
        sources::stage(&self.db, &self.root, &self.source)
    }

    /// Runs store work inside a capture opened in a transaction, as the engine does, and ends
    /// the transaction as told. Inputs: how it ends and the work. Output: the work's result and
    /// the events it recorded.
    fn within<T>(&self, end: &str, work: impl FnOnce() -> T) -> (T, Vec<Event>) {
        self.db.execute_batch("BEGIN").expect("a transaction opens");
        let (result, captured) = capture(&self.db, work);
        self.db.execute_batch(end).expect("the transaction ends");
        (result, captured.events)
    }

    fn approve(&self, plugin: &str, sha256: &str) -> Result<Approved, Problem> {
        self.within("COMMIT", || {
            sources::approve(&self.db, &self.root, plugin, sha256, 5)
        })
        .0
    }

    /// Reviews the picked folder and approves what the review showed. Output: the review.
    fn add(&self) -> Review {
        let review = self.stage().expect("the folder is reviewed");
        self.approve(&review.plugin, &review.sha256)
            .expect("the shown copy is approved");
        review
    }

    fn load(&self) -> Result<sources::Copy, Problem> {
        sources::load(&self.db, &self.root, "tally")
    }

    fn store(&self) -> PathBuf {
        self.root.join(CODE_FOLDER)
    }

    fn copy(&self, sha256: &str) -> PathBuf {
        self.store().join(format!("tally.{sha256}"))
    }

    /// The names in the store folder, sorted.
    fn names(&self) -> Vec<String> {
        let Ok(entries) = std::fs::read_dir(self.store()) else {
            return Vec::new();
        };
        let mut names: Vec<String> = entries
            .map(|entry| entry.expect("an entry reads").file_name())
            .map(|name| name.into_string().expect("a name is text"))
            .collect();
        names.sort();
        names
    }
}

fn code<T>(result: Result<T, Problem>) -> Option<String> {
    result.err().map(|problem| problem.code)
}

fn refusal<T>(result: Result<T, Problem>) -> (String, Option<String>) {
    let problem = result.err().expect("refused");
    (problem.code, problem.field)
}

fn named(code: &str, field: &str) -> (String, Option<String>) {
    (code.to_owned(), Some(field.to_owned()))
}

#[test]
fn a_review_lists_every_file_and_permission_and_writes_nothing_an_approval_would_run() {
    let case = case();
    let review = case.stage().expect("the folder is reviewed");
    assert_eq!(
        (review.plugin.as_str(), review.kind.as_str()),
        ("tally", "ui")
    );
    assert_eq!((review.tier.as_str(), review.version), ("t3", 1));
    assert_eq!(Some(review.source.as_str()), case.source.to_str());
    assert!(!review.replaces);
    assert_eq!(review.approved_version, None);
    let files: Vec<(&str, u64, &str)> = review
        .files
        .iter()
        .map(|file| (file.path.as_str(), file.bytes, file.sha256.as_str()))
        .collect();
    let (manifest_sha, module_sha) = (
        kernel_common::hash(MANIFEST.as_bytes()),
        kernel_common::hash(MODULE.as_bytes()),
    );
    assert_eq!(
        files,
        [
            ("plugin.toml", MANIFEST.len() as u64, manifest_sha.as_str()),
            ("dist/page.js", MODULE.len() as u64, module_sha.as_str()),
        ]
    );
    let permissions: Vec<(&str, &str)> = review
        .permissions
        .iter()
        .map(|asked| (asked.name.as_str(), asked.tier.as_str()))
        .collect();
    assert_eq!(permissions, [("projects.read", "t1")]);
    assert_eq!(code(case.load()), Some("plugin_code_needs_approval".into()));
    assert_eq!(case.names(), [".waiting"]);
}

#[test]
fn the_shown_hash_covers_the_path_the_size_and_the_bytes_of_every_file() {
    let case = case();
    let text = format!(
        "{} {} plugin.toml\n{} {} dist/page.js\n",
        kernel_common::hash(MANIFEST.as_bytes()),
        MANIFEST.len(),
        kernel_common::hash(MODULE.as_bytes()),
        MODULE.len(),
    );
    let shown = case.stage().unwrap().sha256;
    assert_eq!(shown, kernel_common::hash(text.as_bytes()));
    assert_eq!(shown, case.stage().unwrap().sha256);
}

#[test]
#[should_panic(expected = "a hashed path holds no space or line break")]
fn a_hashed_path_holds_no_separator() {
    let _ = bundle_sha(&[("a b", b"x")]);
}

#[test]
fn approving_what_was_shown_keeps_it_and_records_that_hash() {
    let case = case();
    let review = case.stage().unwrap();
    let (approved, events) = case.within("COMMIT", || {
        sources::approve(&case.db, &case.root, "tally", &review.sha256, 5)
    });
    assert_eq!(
        approved.unwrap(),
        Approved {
            plugin: "tally".into(),
            sha256: review.sha256.clone(),
        }
    );
    assert_eq!(
        events,
        [Event::CodeApproved {
            plugin: "tally".into(),
            sha256: review.sha256.clone(),
            revision: OUTSIDE_REVISION,
            approved_ms: 5,
        }]
    );
    let copy = case.load().expect("the approved copy loads");
    assert_eq!(copy.module, MODULE.as_bytes());
    assert_eq!(copy.sha256, review.sha256);
    assert_eq!(copy.manifest.permissions, ["projects.read"]);
    assert_eq!(case.names(), [format!("tally.{}", review.sha256)]);
}

#[test]
fn an_approval_of_anything_but_the_waiting_copy_is_refused() {
    let case = case();
    let stale = Some("plugin_code_review_stale".to_owned());
    assert_eq!(code(case.approve("tally", &"0".repeat(64))), stale);
    let review = case.stage().unwrap();
    for (plugin, sha256) in [
        ("tally", "0".repeat(64)),
        ("tally", String::new()),
        ("tally", review.sha256.to_uppercase()),
        ("other", review.sha256.clone()),
        ("../tally", review.sha256.clone()),
    ] {
        assert_eq!(
            code(case.approve(plugin, &sha256)),
            stale,
            "{plugin} {sha256}"
        );
    }
    assert_eq!(code(case.load()), Some("plugin_code_needs_approval".into()));
    case.approve("tally", &review.sha256)
        .expect("the shown copy still waits");
    assert_eq!(code(case.approve("tally", &review.sha256)), stale);
}

#[test]
fn a_waiting_copy_changed_after_its_review_is_never_approved() {
    let changes: [Touch; 5] = [
        ("module", |kept| {
            std::fs::write(kept.join("page.js"), NEWER).unwrap();
        }),
        ("manifest", |kept| {
            let asks = MANIFEST.replace("[\"projects.read\"]", "[\"service.read\"]");
            std::fs::write(kept.join("plugin.toml"), asks).unwrap();
        }),
        ("missing", |kept| {
            std::fs::remove_file(kept.join("page.js")).unwrap();
        }),
        ("second name", |kept| {
            std::fs::hard_link(kept.join("page.js"), kept.join("again.js")).unwrap();
        }),
        ("gone", |kept| std::fs::remove_dir_all(kept).unwrap()),
    ];
    for (what, change) in changes {
        let case = case();
        let review = case.stage().unwrap();
        change(&case.store().join(".waiting"));
        assert_eq!(
            code(case.approve("tally", &review.sha256)),
            Some("plugin_code_review_stale".into()),
            "{what}"
        );
        assert_eq!(
            code(case.load()),
            Some("plugin_code_needs_approval".into()),
            "{what}"
        );
    }
}

#[test]
fn a_folder_that_changes_after_its_review_changes_nothing_approved() {
    let case = case();
    let review = case.stage().unwrap();
    write_plugin(&case.source, &MANIFEST.replace("= 1", "= 2"), NEWER);
    case.approve("tally", &review.sha256).unwrap();
    assert_eq!(case.load().unwrap().module, MODULE.as_bytes());
    std::fs::remove_dir_all(&case.source).unwrap();
    assert_eq!(case.load().unwrap().sha256, review.sha256);
}

#[test]
fn a_folder_that_changes_while_it_is_read_keeps_only_what_the_review_shows() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let case = case();
    let done = AtomicBool::new(false);
    let shown = std::thread::scope(|scope| {
        scope.spawn(|| {
            while !done.load(Ordering::Relaxed) {
                for module in [MODULE, NEWER, "// longer than both of the others\n"] {
                    let _ = std::fs::write(case.source.join("dist/page.js"), module);
                }
            }
        });
        let shown: Result<Vec<bool>, Problem> = (0..40)
            .map(|_| {
                let review = case.stage()?;
                case.approve("tally", &review.sha256)?;
                let kept = kernel_common::hash(&case.load()?.module);
                Ok(review.files.iter().any(|file| file.sha256 == kept))
            })
            .collect();
        done.store(true, Ordering::Relaxed);
        shown
    });
    let shown = shown.expect("every read is approved as it was shown");
    assert_eq!(shown, [true; 40]);
}

#[test]
fn a_newer_pick_shows_what_changed_first_while_the_old_copy_runs() {
    let case = case();
    let first = case.add();
    let asks = MANIFEST.replace("version = 1", "version = 2").replace(
        "[\"projects.read\"]",
        "[\"projects.read\", \"service.read\"]",
    );
    write_plugin(&case.source, &asks, MODULE);
    let review = case.stage().unwrap();
    assert!(review.replaces);
    assert_eq!((review.approved_version, review.version), (Some(1), 2));
    let files: Vec<(&str, FileChange)> = review
        .files
        .iter()
        .map(|file| (file.path.as_str(), file.change))
        .collect();
    assert_eq!(
        files,
        [
            ("plugin.toml", FileChange::Changed),
            ("dist/page.js", FileChange::Same),
        ]
    );
    let permissions: Vec<(&str, bool)> = review
        .permissions
        .iter()
        .map(|asked| (asked.name.as_str(), asked.added))
        .collect();
    assert_eq!(
        permissions,
        [("service.read", true), ("projects.read", false)]
    );
    assert_eq!(case.load().unwrap().sha256, first.sha256);
    assert_eq!(case.names().len(), 2, "loading leaves the waiting copy");
    case.approve("tally", &review.sha256).unwrap();
    assert_eq!(case.load().unwrap().sha256, review.sha256);
    sources::sweep(&case.db, &case.root).unwrap();
    assert_eq!(case.names(), [format!("tally.{}", review.sha256)]);
}

#[test]
fn the_same_plugin_picked_again_shows_no_change_and_leaves_one_copy() {
    let case = case();
    let first = case.add();
    let again = case.add();
    assert_eq!(
        (again.sha256.as_str(), again.replaces),
        (first.sha256.as_str(), true)
    );
    assert!(
        again
            .files
            .iter()
            .all(|file| file.change == FileChange::Same)
    );
    assert!(again.permissions.iter().all(|asked| !asked.added));
    assert_eq!(case.names(), [format!("tally.{}", first.sha256)]);
}

#[test]
fn a_changed_module_comes_first_and_a_module_that_went_is_named() {
    let case = case();
    case.add();
    write_plugin(&case.source, MANIFEST, NEWER);
    let changed = case.stage().unwrap();
    assert_eq!(changed.files[0].path, "dist/page.js");
    assert_eq!(changed.files[0].change, FileChange::Changed);
    assert!(changed.removed_files.is_empty());

    let moved = MANIFEST.replace("dist/page.js", "dist/other.js");
    write_plugin(&case.source, &moved, MODULE);
    std::fs::write(case.source.join("dist/other.js"), MODULE).unwrap();
    let moved = case.stage().unwrap();
    assert_eq!(moved.files[0].path, "dist/other.js");
    assert_eq!(moved.files[0].change, FileChange::Added);
    assert_eq!(moved.removed_files, ["dist/page.js"]);
}

#[test]
fn an_older_version_is_reviewed_with_the_approved_one_beside_it() {
    let case = case();
    write_plugin(&case.source, &MANIFEST.replace("= 1", "= 7"), MODULE);
    case.add();
    write_plugin(&case.source, MANIFEST, MODULE);
    let review = case.stage().unwrap();
    assert_eq!((review.approved_version, review.version), (Some(7), 1));
}

#[test]
fn an_approved_copy_that_no_longer_reads_makes_everything_new() {
    let case = case();
    let first = case.add();
    std::fs::write(case.copy(&first.sha256).join("page.js"), NEWER).unwrap();
    let review = case.stage().unwrap();
    assert!(review.replaces);
    assert_eq!(review.approved_version, None);
    assert!(
        review
            .files
            .iter()
            .all(|file| file.change == FileChange::Added)
    );
    assert!(review.permissions.iter().all(|asked| asked.added));
    case.approve("tally", &review.sha256).unwrap();
    assert_eq!(
        case.load().unwrap().module,
        MODULE.as_bytes(),
        "the same bytes approved again repair the copy"
    );
}

#[test]
fn a_kept_copy_that_is_touched_loses_its_trust() {
    let changes: [Touch; 6] = [
        ("one byte", |kept| {
            std::fs::write(kept.join("page.js"), MODULE.replace('[', "(")).unwrap();
        }),
        ("manifest", |kept| {
            std::fs::write(
                kept.join("plugin.toml"),
                MANIFEST.replace("version = 1", "version = 2"),
            )
            .unwrap();
        }),
        ("missing", |kept| {
            std::fs::remove_file(kept.join("page.js")).unwrap();
        }),
        ("no manifest", |kept| {
            std::fs::remove_file(kept.join("plugin.toml")).unwrap();
        }),
        ("second name", |kept| {
            std::fs::hard_link(kept.join("page.js"), kept.join("again.js")).unwrap();
        }),
        ("gone", |kept| std::fs::remove_dir_all(kept).unwrap()),
    ];
    for (what, change) in changes {
        let case = case();
        let review = case.add();
        change(&case.copy(&review.sha256));
        assert_eq!(
            code(case.load()),
            Some("plugin_code_changed".into()),
            "{what}"
        );
    }
}

#[cfg(unix)]
#[test]
fn a_link_in_the_kept_copy_loses_its_trust() {
    use std::os::unix::fs::symlink;
    let case = case();
    let review = case.add();
    let kept = case.copy(&review.sha256);
    let aside = case.temp.path().join("aside");
    std::fs::rename(kept.join("page.js"), &aside).unwrap();
    symlink(&aside, kept.join("page.js")).unwrap();
    assert_eq!(code(case.load()), Some("plugin_code_changed".into()));
    std::fs::remove_file(kept.join("page.js")).unwrap();
    std::fs::rename(&aside, kept.join("page.js")).unwrap();
    case.load().expect("the same bytes back in place load");
    std::fs::rename(&kept, &aside).unwrap();
    symlink(&aside, &kept).unwrap();
    assert_eq!(code(case.load()), Some("plugin_code_changed".into()));
}

#[cfg(unix)]
#[test]
fn a_link_anywhere_in_the_picked_folder_is_refused() {
    use std::os::unix::fs::symlink;
    let unsafe_at = |field| named("plugin_code_file_unsafe", field);
    let inner = case();
    let outside = inner.temp.path().join("outside");
    write_plugin(&outside, MANIFEST, MODULE);
    std::fs::remove_dir_all(inner.source.join("dist")).unwrap();
    symlink(outside.join("dist"), inner.source.join("dist")).unwrap();
    assert_eq!(refusal(inner.stage()), unsafe_at("dist/page.js"));
    std::fs::remove_file(inner.source.join("dist")).unwrap();
    std::fs::create_dir(inner.source.join("dist")).unwrap();
    symlink(
        outside.join("dist/page.js"),
        inner.source.join("dist/page.js"),
    )
    .unwrap();
    assert_eq!(refusal(inner.stage()), unsafe_at("dist/page.js"));

    let manifest = case();
    std::fs::remove_file(manifest.source.join("plugin.toml")).unwrap();
    symlink(
        outside.join("plugin.toml"),
        manifest.source.join("plugin.toml"),
    )
    .unwrap();
    assert_eq!(refusal(manifest.stage()), unsafe_at("plugin.toml"));

    let whole = case();
    let linked = whole.source.with_file_name("linked");
    symlink(&whole.source, &linked).unwrap();
    assert_eq!(
        refusal(sources::stage(&whole.db, &whole.root, &linked)),
        unsafe_at("folder")
    );
    for refused in [&inner, &manifest, &whole] {
        assert!(refused.names().is_empty(), "a refused pick writes nothing");
    }
}

#[test]
fn a_file_with_a_second_name_is_refused() {
    for file in ["plugin.toml", "dist/page.js"] {
        let case = case();
        let again = case.temp.path().join("again");
        std::fs::hard_link(case.source.join(file), again).unwrap();
        assert_eq!(
            refusal(case.stage()),
            named("plugin_code_file_unsafe", file)
        );
        assert!(case.names().is_empty());
    }
}

#[cfg(unix)]
#[test]
fn a_pipe_or_a_folder_in_place_of_a_file_is_refused_without_waiting() {
    for file in ["plugin.toml", "dist/page.js"] {
        let case = case();
        let path = case.source.join(file);
        std::fs::remove_file(&path).unwrap();
        let made = std::process::Command::new("mkfifo").arg(&path).status();
        assert!(made.expect("mkfifo runs").success());
        assert_eq!(
            refusal(case.stage()),
            named("plugin_code_file_unsafe", file)
        );
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert_eq!(
            refusal(case.stage()),
            named("plugin_code_file_unsafe", file)
        );
        std::fs::remove_dir(&path).unwrap();
        assert_eq!(
            refusal(case.stage()),
            named("plugin_code_file_missing", file)
        );
    }
}

#[test]
fn a_file_past_its_size_is_refused_and_one_at_it_is_kept() {
    let case = case();
    let max = usize::try_from(MODULE_BYTES_MAX).unwrap();
    assert_eq!(max, 1024 * 1024);
    write_plugin(&case.source, MANIFEST, &" ".repeat(max + 1));
    assert_eq!(
        refusal(case.stage()),
        named("plugin_code_too_large", "dist/page.js")
    );
    write_plugin(&case.source, MANIFEST, &" ".repeat(max));
    case.add();
    assert_eq!(case.load().unwrap().module.len(), max);
    let long = format!("{MANIFEST}# {}\n", "x".repeat(64 * 1024));
    write_plugin(&case.source, &long, MODULE);
    assert_eq!(
        refusal(case.stage()),
        named("plugin_code_too_large", "plugin.toml")
    );
}

#[test]
fn a_plugin_that_is_more_than_one_reading_page_is_refused_whole() {
    let wasm = MANIFEST
        .replace("\"ui\"", "\"wasm\"")
        .replace("page.js", "page.wasm");
    let setting =
        "plugin = \"tally\"\ntier = \"t3\"\nkind = \"setting\"\nversion = 1\npermissions = []\n";
    let asking = |list: &str| MANIFEST.replace("[\"projects.read\"]", list);
    let files = |list: &str| MANIFEST.replace("files = [\"dist/page.js\"]", list);
    for (text, code, field) in [
        (wasm, "plugin_outside_kind", Some("kind")),
        (setting.to_owned(), "plugin_outside_kind", Some("kind")),
        (
            asking("[\"projects.read\", \"model.write\"]"),
            "plugin_outside_permission",
            Some("permissions"),
        ),
        (
            asking("[\"questions.read\", \"model.read\", \"model.events\"]"),
            "plugin_outside_permission",
            Some("permissions"),
        ),
        (
            asking("[\"net.request\"]"),
            "plugin_manifest_not_allowed",
            None,
        ),
        (
            format!("{MANIFEST}[net]\nhosts = [\"a.example\"]\n"),
            "plugin_manifest_invalid",
            None,
        ),
        (
            format!("essential = true\n{MANIFEST}"),
            "plugin_manifest_invalid",
            None,
        ),
        (
            format!("capabilities = [\"tally\"]\n{MANIFEST}"),
            "plugin_manifest_invalid",
            None,
        ),
        (
            MANIFEST.replace("\"t3\"", "\"t2\""),
            "plugin_manifest_not_allowed",
            None,
        ),
        (
            MANIFEST.replace("= 1", "= 4294967296"),
            "plugin_manifest_invalid",
            Some("version"),
        ),
        (
            files("files = [\"dist/page.js\", \"notes.md\"]"),
            "plugin_outside_files",
            Some("files"),
        ),
        (
            files("files = [\"dist/page.js\", \"DIST/PAGE.js\"]"),
            "plugin_manifest_invalid",
            None,
        ),
        (
            MANIFEST.replace("dist/page.js", "../page.js"),
            "plugin_manifest_invalid",
            None,
        ),
        (
            format!("{MANIFEST}plugin = \"other\"\n"),
            "plugin_manifest_invalid",
            None,
        ),
        (
            MANIFEST.replace("\"tally\"", "\"Tally\""),
            "plugin_id_invalid",
            None,
        ),
        (
            MANIFEST.replace("\"tally\"", "\"7tally\""),
            "plugin_id_invalid",
            Some("plugin"),
        ),
    ] {
        let case = case();
        write_plugin(&case.source, &text, MODULE);
        assert_eq!(
            refusal(case.stage()),
            (code.to_owned(), field.map(str::to_owned)),
            "{text}"
        );
        assert!(case.names().is_empty(), "a refused pick writes nothing");
    }
}

#[test]
fn a_name_the_app_holds_is_refused() {
    for name in [
        "settings-ui",
        "projects",
        "ollama",
        "crazyagent",
        "crazyagent-tools",
        "host",
        "questions",
    ] {
        let case = case();
        write_plugin(&case.source, &MANIFEST.replace("tally", name), MODULE);
        assert_eq!(
            refusal(case.stage()),
            named("plugin_outside_name", "plugin"),
            "{name}"
        );
    }
}

#[test]
fn a_character_that_does_not_show_refuses_the_review() {
    for mark in [
        '\u{0}',
        '\u{1b}',
        '\u{7f}',
        '\u{ad}',
        '\u{200b}',
        '\u{202e}',
        '\u{2028}',
        '\u{2066}',
        '\u{3164}',
        '\u{fe0f}',
        '\u{feff}',
        '\u{e0041}',
        '\u{2800}',
        '\u{fffc}',
        '\u{13430}',
        '\u{13441}',
        '\u{16fe4}',
        '\u{1d159}',
    ] {
        let case = case();
        write_plugin(&case.source, &format!("# a{mark}b\n{MANIFEST}"), MODULE);
        assert_eq!(
            refusal(case.stage()),
            named("plugin_code_hidden_text", "plugin.toml"),
            "{mark:?}"
        );
        write_plugin(&case.source, MANIFEST, &format!("// a{mark}b\n{MODULE}"));
        assert_eq!(
            refusal(case.stage()),
            named("plugin_code_hidden_text", "dist/page.js"),
            "{mark:?}"
        );
        assert!(case.names().is_empty());
    }
}

#[test]
fn a_line_end_shows_and_a_lone_carriage_return_does_not() {
    let case = case();
    let windows = |text: &str| text.replace('\n', "\r\n");
    write_plugin(&case.source, &windows(MANIFEST), &windows(MODULE));
    case.add();
    write_plugin(&case.source, MANIFEST, "// quiet\rimport(\"x\");\n");
    assert_eq!(
        refusal(case.stage()),
        named("plugin_code_hidden_text", "dist/page.js")
    );
    write_plugin(&case.source, MANIFEST, MODULE);
    std::fs::write(case.source.join("dist/page.js"), b"// \xff\n").unwrap();
    assert_eq!(
        refusal(case.stage()),
        named("plugin_code_hidden_text", "dist/page.js")
    );
}

#[test]
fn a_folder_whose_path_does_not_show_is_refused() {
    let case = case();
    let hidden = case.temp.path().join("pic\u{202e}ked");
    write_plugin(&hidden, MANIFEST, MODULE);
    assert_eq!(
        refusal(sources::stage(&case.db, &case.root, &hidden)),
        named("plugin_code_hidden_text", "folder")
    );
}

#[test]
fn a_folder_named_with_another_space_or_right_to_left_text_is_refused() {
    let case = case();
    for mark in [
        '\u{a0}',
        '\u{2009}',
        '\u{202f}',
        '\u{3000}',
        '\u{2800}',
        '\u{5d0}',
        '\u{639}',
        '\u{660}',
        '\u{fb2a}',
        '\u{fe8d}',
        '\u{10800}',
        '\u{1e900}',
    ] {
        let folder = case.temp.path().join(format!("pic{mark}ked"));
        write_plugin(&folder, MANIFEST, MODULE);
        assert_eq!(
            refusal(sources::stage(&case.db, &case.root, &folder)),
            named("plugin_code_hidden_text", "folder"),
            "{mark:?}"
        );
    }
    assert!(case.names().is_empty());
}

#[test]
fn an_ordinary_folder_name_with_accents_or_in_japanese_is_reviewed() {
    let case = case();
    for name in [
        "my tools",
        "\u{c9}l\u{e9}onore",
        "cafe\u{301}",
        "\u{30d7}\u{30e9}\u{30b0}\u{30a4}\u{30f3} \u{65e5}\u{672c}\u{8a9e}",
        "\u{304b}\u{3099}",
    ] {
        let folder = case.temp.path().join(name);
        write_plugin(&folder, MANIFEST, MODULE);
        let review = sources::stage(&case.db, &case.root, &folder).expect(name);
        assert!(review.source.ends_with(name), "{name}");
    }
}

#[test]
fn files_the_manifest_does_not_list_are_never_kept() {
    let case = case();
    std::fs::write(case.source.join("notes.txt"), b"\x00not listed").unwrap();
    std::fs::create_dir(case.source.join("extra")).unwrap();
    let review = case.add();
    let mut kept: Vec<_> = std::fs::read_dir(case.copy(&review.sha256))
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    kept.sort();
    assert_eq!(kept, ["page.js", "plugin.toml"]);
}

#[test]
fn one_more_plugin_than_the_app_keeps_is_refused() {
    let case = case();
    let approved = |at: usize| Event::CodeApproved {
        plugin: format!("held-{at}"),
        sha256: "a".repeat(64),
        revision: 1,
        approved_ms: 1,
    };
    let review = case.stage().unwrap();
    for at in 0..APPROVED_MAX {
        apply(&case.db, &approved(at)).unwrap();
    }
    let full = Some("plugin_code_past_cap".to_owned());
    assert_eq!(code(case.stage()), full);
    assert_eq!(code(case.approve("tally", &review.sha256)), full);
    case.db
        .execute("DELETE FROM app_plugin_trust WHERE name='code:held-0'", [])
        .unwrap();
    case.add();
    write_plugin(&case.source, MANIFEST, NEWER);
    case.add();
}

#[test]
fn an_approval_outside_a_capture_is_refused_and_the_copy_still_waits() {
    let case = case();
    let review = case.stage().unwrap();
    let unavailable = Some("plugin_code_store_unavailable".to_owned());
    let approve = || sources::approve(&case.db, &case.root, "tally", &review.sha256, 5);
    assert_eq!(code(approve()), unavailable);
    assert_eq!(
        code(capture(&case.db, approve).0),
        unavailable,
        "a capture outside a transaction holds no file work"
    );
    case.approve("tally", &review.sha256).unwrap();
}

#[test]
fn an_approval_that_rolls_back_leaves_the_older_one_approved_and_whole() {
    let case = case();
    let first = case.add();
    write_plugin(&case.source, MANIFEST, NEWER);
    let second = case.stage().unwrap();
    case.within("ROLLBACK", || {
        sources::approve(&case.db, &case.root, "tally", &second.sha256, 5)
    })
    .0
    .unwrap();
    assert_eq!(case.load().unwrap().sha256, first.sha256);
    assert_eq!(
        code(case.approve("tally", &second.sha256)),
        Some("plugin_code_review_stale".into()),
        "an approval that did not commit asks for the folder again"
    );
    case.add();
    assert_eq!(case.load().unwrap().sha256, second.sha256);
}

#[test]
fn an_approval_the_store_refuses_leaves_the_copy_waiting() {
    let case = case();
    let review = case.stage().unwrap();
    case.db
        .execute_batch(
            "CREATE TRIGGER refuse BEFORE INSERT ON app_plugin_trust
             BEGIN SELECT RAISE(ABORT, 'refused'); END",
        )
        .unwrap();
    assert_eq!(
        code(case.approve("tally", &review.sha256)),
        Some("plugin_code_store_unavailable".into())
    );
    assert_eq!(case.names(), [".waiting"]);
    case.db.execute_batch("DROP TRIGGER refuse").unwrap();
    case.approve("tally", &review.sha256).unwrap();
}

#[test]
fn a_copy_cut_short_is_never_run_or_approved_and_the_next_pick_clears_it() {
    let case = case();
    let first = case.add();
    let staged = case.store().join(".staging");
    std::fs::create_dir(&staged).unwrap();
    std::fs::write(staged.join("plugin.toml"), MANIFEST).unwrap();
    std::fs::write(staged.join("page.js"), "export con").unwrap();
    assert_eq!(case.load().unwrap().sha256, first.sha256);
    assert_eq!(
        code(case.approve("tally", &first.sha256)),
        Some("plugin_code_review_stale".into())
    );
    write_plugin(&case.source, MANIFEST, NEWER);
    let second = case.add();
    assert_eq!(case.load().unwrap().sha256, second.sha256);
    std::fs::create_dir(&staged).unwrap();
    sources::sweep(&case.db, &case.root).unwrap();
    assert_eq!(case.names(), [format!("tally.{}", second.sha256)]);
}

#[test]
fn a_refused_pick_leaves_the_copy_that_waits() {
    let case = case();
    let review = case.stage().unwrap();
    write_plugin(&case.source, "plugin = 1", MODULE);
    assert!(case.stage().is_err());
    case.approve("tally", &review.sha256).unwrap();
}

#[test]
fn a_new_pick_takes_the_place_of_the_one_that_waited() {
    let case = case();
    let first = case.stage().unwrap();
    write_plugin(&case.source, &MANIFEST.replace("tally", "other"), MODULE);
    let second = case.stage().unwrap();
    assert_eq!(case.names(), [".waiting"]);
    assert_eq!(
        code(case.approve("tally", &first.sha256)),
        Some("plugin_code_review_stale".into())
    );
    case.approve("other", &second.sha256).unwrap();
}

#[test]
fn declining_a_review_leaves_no_copy_of_it_and_keeps_what_is_approved() {
    let case = case();
    sources::discard(&case.root).expect("nothing waits and nothing is made");
    assert!(!case.store().exists());
    let first = case.add();
    write_plugin(&case.source, MANIFEST, NEWER);
    let second = case.stage().unwrap();
    sources::discard(&case.root).unwrap();
    assert_eq!(case.names(), [format!("tally.{}", first.sha256)]);
    assert_eq!(
        code(case.approve("tally", &second.sha256)),
        Some("plugin_code_review_stale".into())
    );
    case.load().expect("the approved copy runs on");
}

#[test]
fn a_sweep_keeps_every_approved_and_waiting_copy_and_what_is_not_a_copy() {
    let case = case();
    let first = case.add();
    write_plugin(&case.source, &MANIFEST.replace("tally", "other"), MODULE);
    case.stage().unwrap();
    for at in 0..130 {
        std::fs::create_dir(case.store().join(format!("gone.{at:064x}"))).unwrap();
    }
    std::fs::write(case.store().join("notes"), "mine").unwrap();
    sources::sweep(&case.db, &case.root).unwrap();
    assert_eq!(
        case.names(),
        [
            ".waiting".to_owned(),
            "notes".to_owned(),
            format!("tally.{}", first.sha256),
        ]
    );
}

#[cfg(unix)]
#[test]
fn a_store_folder_others_may_open_or_that_is_a_link_is_refused() {
    use std::os::unix::fs::PermissionsExt;
    let case = case();
    case.add();
    let unavailable = Some("plugin_code_store_unavailable".to_owned());
    let mode = |bits| std::fs::set_permissions(case.store(), PermissionsExt::from_mode(bits));
    mode(0o755).unwrap();
    assert_eq!(code(case.load()), unavailable);
    assert_eq!(code(case.stage()), unavailable);
    mode(0o700).unwrap();
    let aside = case.temp.path().join("aside");
    std::fs::rename(case.store(), &aside).unwrap();
    std::os::unix::fs::symlink(&aside, case.store()).unwrap();
    assert_eq!(code(case.load()), unavailable);
    assert_eq!(code(case.stage()), unavailable);
}

#[test]
fn an_approved_copy_the_app_no_longer_takes_stops() {
    let case = case();
    case.stage().unwrap();
    let waiting = case.store().join(".waiting");
    let asks = MANIFEST.replace("projects.read", "settings.read");
    std::fs::write(waiting.join("plugin.toml"), &asks).unwrap();
    let sha256 = bundle_sha(&[
        ("plugin.toml", asks.as_bytes()),
        ("dist/page.js", MODULE.as_bytes()),
    ]);
    assert_eq!(
        refusal(case.approve("tally", &sha256)),
        named("plugin_outside_permission", "permissions")
    );
    std::fs::rename(&waiting, case.copy(&sha256)).unwrap();
    let approved = Event::CodeApproved {
        plugin: "tally".into(),
        sha256,
        revision: 1,
        approved_ms: 1,
    };
    apply(&case.db, &approved).unwrap();
    assert_eq!(
        refusal(case.load()),
        named("plugin_outside_permission", "permissions")
    );
}

#[test]
fn a_forgotten_plugin_needs_approval_again() {
    let case = case();
    case.add();
    let forgotten = Event::Forgotten {
        plugin: "tally".into(),
    };
    apply(&case.db, &forgotten).unwrap();
    assert_eq!(
        code(case.load()),
        Some("plugin_code_needs_approval".into()),
        "the same bytes added again ask again"
    );
}

#[test]
fn an_approval_under_an_older_list_asks_again_and_shows_its_permissions_as_grown() {
    let case = case();
    let first = case.add();
    case.db
        .execute(
            "UPDATE app_plugin_trust SET hosts='0' WHERE name='code:tally'",
            [],
        )
        .unwrap();
    assert_eq!(code(case.load()), Some("plugin_code_needs_approval".into()));
    let review = case.stage().unwrap();
    assert!(review.replaces);
    assert_eq!(review.sha256, first.sha256);
    let grown: Vec<(&str, bool)> = review
        .permissions
        .iter()
        .map(|asked| (asked.name.as_str(), asked.added))
        .collect();
    assert_eq!(grown, [("projects.read", true)]);
    case.approve("tally", &review.sha256).unwrap();
    assert_eq!(case.load().unwrap().sha256, first.sha256);
    let again = case.stage().unwrap();
    assert!(!again.permissions[0].added);
}
