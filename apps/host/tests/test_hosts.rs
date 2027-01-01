use std::fs;
use std::path::{Path, PathBuf};

/// The folders holding every source that builds, starts or links the host.
const PACKAGES: [&str; 4] = [
    "apps/host",
    "apps/tui",
    "apps/desktop-shell",
    "crates/host_client",
];
/// The files that may build places from what this computer has.
const OWN_SEARCH: [&str; 2] = [
    "apps/host/src/search_places.rs",
    "apps/host/src/layout/search/tests.rs",
];
/// The test files that may name a folder of installed programs: the five that start the
/// installed agents on purpose, the live driver, which links the installed tmux, the Linux
/// live driver, which gives the installed app a desktop's search path, and a row whose path is
/// only text.
const INSTALLED: [&str; 8] = [
    "apps/host/src/agents/tests/installed.rs",
    "apps/desktop-shell/test/live/agents.mjs",
    "apps/desktop-shell/test/live/editor-reload.mjs",
    "apps/desktop-shell/test/live/harness.mjs",
    "apps/desktop-shell/test/live/linux/harness.mjs",
    "apps/desktop-shell/test/live/mcp-sealed.mjs",
    "apps/desktop-shell/test/live/slow-start.mjs",
    "apps/desktop-shell/test/mcp-ui.test.mjs",
];
const THIS_FILE: &str = "apps/host/tests/test_hosts.rs";
const BUILD_WORDS_CHARS: usize = 200;

/// What a source does that could give a test a host that finds programs it did not name.
/// Inputs: the file's path in the repository and its text. Output: one line for each fault.
fn faults(path: &str, text: &str) -> Vec<String> {
    let mut faults = Vec::new();
    let own = ["Places::from_environment", "Places::engine("]
        .iter()
        .any(|call| text.contains(call));
    if own && !OWN_SEARCH.contains(&path) {
        faults.push(format!(
            "{path} searches this computer; take the host's places from search_places"
        ));
    }
    let words = text.split_whitespace().collect::<Vec<_>>().join(" ");
    for (at, _) in words.match_indices("\"-p\", \"crazyagent-host\"") {
        let build: String = words[at..].chars().take(BUILD_WORDS_CHARS).collect();
        if !build.contains("test-support") {
            faults.push(format!("{path} builds a host without test-support"));
        }
    }
    let manifest = path.ends_with("Cargo.toml");
    let dev = text.split_once("dev-dependencies]").map(|(_, dev)| dev);
    let unnamed = dev.is_some_and(|dev| {
        dev.lines()
            .any(|line| line.starts_with("crazyagent-host =") && !line.contains("test-support"))
    });
    if manifest && unnamed {
        faults.push(format!("{path} tests with a host without test-support"));
    }
    let test = path.contains("/test/") || path.contains("/tests/") || path.ends_with("tests.rs");
    let installed = ["/opt/homebrew", "/usr/local/bin"]
        .iter()
        .any(|folder| text.contains(folder));
    if test && installed && !INSTALLED.contains(&path) {
        faults.push(format!("{path} names a folder of installed programs"));
    }
    faults
}

fn sources(folder: &Path, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(folder).expect("a source folder") {
        let path = entry.expect("an entry").path();
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("");
        if path.is_dir() {
            if !["target", "node_modules", "gen"].contains(&name) {
                sources(&path, found);
            }
        } else if name == "Cargo.toml" || name.ends_with(".rs") || name.ends_with(".mjs") {
            found.push(path);
        }
    }
}

#[test]
fn every_test_host_searches_only_named_folders() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = Vec::new();
    for package in PACKAGES {
        sources(&root.join(package), &mut files);
    }
    let mut read = Vec::new();
    let mut found = Vec::new();
    for file in &files {
        let path = file.strip_prefix(&root).expect("inside");
        let path = path.to_str().expect("text").replace('\\', "/");
        if path != THIS_FILE {
            found.extend(faults(&path, &fs::read_to_string(file).expect("a source")));
            read.push(path);
        }
    }
    let named = OWN_SEARCH.iter().chain(&INSTALLED);
    for path in named {
        assert!(read.iter().any(|read| read == path), "{path} is gone");
    }
    assert_eq!(found, Vec::<String>::new());
}

#[test]
fn the_host_these_tests_start_reads_the_named_folders() {
    let host = fs::read(env!("CARGO_BIN_EXE_crazyagent-host")).expect("the host");
    let name = b"CRAZYAGENT_TEST_SEARCH";
    assert!(
        host.windows(name.len()).any(|bytes| bytes == name),
        "the host under test searches this computer"
    );
}

#[test]
fn each_way_to_an_unnamed_search_is_a_fault() {
    let planted = [
        (
            "apps/host/src/new.rs",
            "Places::from_environment(None, seed)",
        ),
        (
            "apps/tui/tests/new.rs",
            "Places::engine(None, None, None, None, seed)",
        ),
        (
            "crates/host_client/src/new_tests.rs",
            "args([\"build\", \"-p\",\n \"crazyagent-host\", \"--locked\"])",
        ),
        (
            "apps/tui/Cargo.toml",
            "[dev-dependencies]\ncrazyagent-host = { path = \"../host\" }\n",
        ),
        ("apps/host/src/new/tests.rs", "[\"/opt/homebrew/bin\"]"),
    ];
    for (path, text) in planted {
        assert_eq!(faults(path, text).len(), 1, "{path}");
    }
}
