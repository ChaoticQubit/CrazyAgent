use super::*;
use alloc::borrow::ToOwned;
use alloc::string::String;
use alloc::vec::Vec;

/// The version a test line must read as. Inputs: the line. Output: the version's numbers.
fn numbers_of(line: &str) -> Vec<u64> {
    version(line)
        .unwrap_or_else(|code| panic!("{line:?} did not read: {code}"))
        .parts()
        .to_vec()
}

/// The version a plain dotted text reads as. Input: the text. Output: the version.
fn plain(text: &str) -> Version {
    version(text).unwrap_or_else(|code| panic!("{text:?} did not read: {code}"))
}

/// The catalog lists Claude Code, then Codex, each with its id, name and program names.
#[test]
fn the_catalog_lists_claude_code_then_codex_with_their_programs() {
    let ids: Vec<&str> = catalog().iter().map(|harness| harness.id).collect();
    assert_eq!(ids, ["claude-code", "codex"]);
    let claude = &catalog()[0];
    assert_eq!(claude.name, "Claude Code");
    assert_eq!(claude.programs, ["claude", "claude.exe", "claude.cmd"]);
    let codex = &catalog()[1];
    assert_eq!(codex.name, "Codex");
    assert_eq!(codex.programs, ["codex", "codex.exe", "codex.cmd"]);
    assert_eq!(harness("codex").unwrap().id, "codex");
    assert_eq!(harness("claude-code").unwrap().name, "Claude Code");
}

/// An id outside the catalog is refused, a 2.4.4 alias and a case change included.
#[test]
fn a_harness_id_outside_the_catalog_is_refused() {
    for id in ["", "claude", "Codex", "opencode", "codex ", "claude-code\n"] {
        assert_eq!(harness(id).unwrap_err(), UNKNOWN, "{id:?}");
    }
}

/// The real version lines of both CLIs read as their numbers, as does a `v` prefix.
#[test]
fn the_version_line_of_each_harness_reads_as_its_numbers() {
    assert_eq!(numbers_of("2.1.322 (Claude Code)\n"), [2, 1, 322]);
    assert_eq!(numbers_of("codex-cli 0.167.1\n"), [0, 167, 1]);
    assert_eq!(numbers_of("codex-cli 0.167.1"), [0, 167, 1]);
    assert_eq!(numbers_of("tool v1.2.3.4.5.6 extra"), [1, 2, 3, 4, 5, 6]);
    assert_eq!(
        numbers_of("2.1.322 (Claude Code)\nsecond 9.9.9\n"),
        [2, 1, 322]
    );
}

/// A line with no version word is refused as unreadable, and a line over the line bound
/// is refused as too long, never cut to fit.
#[test]
fn a_version_line_with_no_version_or_over_the_bound_is_refused() {
    for line in [
        "",
        "no version here",
        "7 (single number)",
        "1..2",
        "1.2.",
        "1.2.3.4.5.6.7",
        "99999999999999999999.1",
        "a b c d e f g h 1.2.3",
        "\n1.2.3",
    ] {
        assert_eq!(version(line).unwrap_err(), VERSION_UNREADABLE, "{line:?}");
    }
    let long_word = "9".repeat(VERSION_BYTES_MAX - 1) + ".9";
    assert_eq!(version(&long_word).unwrap_err(), VERSION_UNREADABLE);
    let line = "1.2.3 ".repeat(VERSION_LINE_BYTES_MAX / 6 + 1);
    assert!(line.len() > VERSION_LINE_BYTES_MAX);
    assert_eq!(version(&line).unwrap_err(), VERSION_TOO_LONG);
    let at_bound = "1.2.3".to_owned() + &" ".repeat(VERSION_LINE_BYTES_MAX - 5);
    assert_eq!(at_bound.len(), VERSION_LINE_BYTES_MAX);
    assert_eq!(version(&at_bound).unwrap().parts(), [1, 2, 3]);
}

/// Compare reads part by part as numbers, so `0.9` is older than `0.10`, and a missing
/// part counts as zero.
#[test]
fn compare_gives_older_same_and_newer_with_numeric_parts() {
    assert_eq!(compare(&plain("0.9"), &plain("0.10")), Order::Older);
    assert_eq!(compare(&plain("0.10"), &plain("0.9")), Order::Newer);
    assert_eq!(compare(&plain("1.2"), &plain("1.2.0")), Order::Same);
    assert_eq!(compare(&plain("1.2.0.1"), &plain("1.2")), Order::Newer);
    assert_eq!(compare(&plain("2.1.322"), &plain("2.1.322")), Order::Same);
    assert_eq!(compare(&plain("2.1.300"), &plain("2.1.322")), Order::Older);
    assert_eq!(compare(&plain("10.0"), &plain("9.99.99")), Order::Newer);
}

/// The filter keeps, in order, only absolute paths of the harness's own programs outside
/// every refused folder, Windows paths compared without case, and stops at the bound.
#[test]
fn the_found_path_filter_keeps_only_absolute_program_paths_outside_refused_folders() {
    let claude = harness("claude-code").unwrap();
    let refused = [
        "/Users/o/Library/Application Support/CrazyAgent/engine/setup/harnesses",
        "C:\\Users\\o\\AppData\\Local\\CrazyAgent\\engine\\setup\\harnesses",
    ];
    let found = [
        "/opt/homebrew/bin/claude",
        "bin/claude",
        "/usr/local/bin/codex",
        "/usr/local/bin/claude-old",
        "/Users/o/Library/Application Support/CrazyAgent/engine/setup/harnesses/bin/claude",
        "/Users/o/Library/Application Support/CrazyAgent/engine/setup/harnesses-old/bin/claude",
        "C:\\Users\\o\\AppData\\Local\\crazyagent\\ENGINE\\setup\\harnesses\\claude.exe",
        "C:\\Users\\o\\AppData\\Roaming\\npm\\CLAUDE.EXE",
        "C:\\Users\\o\\AppData\\Roaming\\npm\\claude.cmd",
        "C:\\Users\\o\\AppData\\Roaming\\npm\\claude.bat",
        "/Users/o/.local/bin/../bin/claude",
        "/Users/o/.claude/local/Claude",
    ];
    assert_eq!(
        kept(claude, &found, &refused).unwrap(),
        [
            "/opt/homebrew/bin/claude",
            "/Users/o/Library/Application Support/CrazyAgent/engine/setup/harnesses-old/bin/claude",
            "C:\\Users\\o\\AppData\\Roaming\\npm\\CLAUDE.EXE",
            "C:\\Users\\o\\AppData\\Roaming\\npm\\claude.cmd",
        ]
    );
    let long = "/".to_owned() + &"a".repeat(PATH_BYTES_MAX) + "/claude";
    assert!(kept(claude, &[long.as_str()], &[]).unwrap().is_empty());
    let many: Vec<String> = (0..CANDIDATES_MAX + 4)
        .map(|index| alloc::format!("/bin{index}/claude"))
        .collect();
    let many: Vec<&str> = many.iter().map(|path| path.as_str()).collect();
    let kept_many = kept(claude, &many, &[]).unwrap();
    assert_eq!(kept_many.len(), CANDIDATES_MAX);
    assert_eq!(kept_many[..], many[..CANDIDATES_MAX]);
    let folders = ["/refused"; REFUSED_FOLDERS_MAX + 1];
    assert_eq!(
        kept(claude, &found, &folders).unwrap_err(),
        FOLDERS_TOO_MANY
    );
    assert!(kept(claude, &found, &folders[..REFUSED_FOLDERS_MAX]).is_ok());
}

/// A choice is accepted only when it is one of the harness's kept candidates; Windows
/// paths match without case. Every other choice is refused with its own code.
#[test]
fn a_path_choice_is_accepted_only_for_a_kept_candidate_of_that_harness() {
    let claude = harness("claude-code").unwrap();
    let codex = harness("codex").unwrap();
    let candidates = [
        "/opt/homebrew/bin/claude",
        "C:\\Users\\o\\AppData\\Roaming\\npm\\claude.exe",
        "/usr/local/bin/codex",
    ];
    let kept_claude = kept(claude, &candidates, &[]).unwrap();
    assert_eq!(
        chosen(claude, "/opt/homebrew/bin/claude", &kept_claude),
        Ok(())
    );
    assert_eq!(
        chosen(
            claude,
            "c:/users/O/appdata/roaming/NPM/Claude.EXE",
            &kept_claude
        ),
        Ok(())
    );
    assert_eq!(
        chosen(claude, "/opt/homebrew/bin/CLAUDE", &kept_claude).unwrap_err(),
        PATH_NOT_PROGRAM
    );
    assert_eq!(
        chosen(claude, "bin/claude", &kept_claude).unwrap_err(),
        PATH_NOT_ABSOLUTE
    );
    assert_eq!(
        chosen(claude, "/opt/homebrew/bin/../bin/claude", &kept_claude).unwrap_err(),
        PATH_PARENT
    );
    let long = "/".to_owned() + &"a".repeat(PATH_BYTES_MAX) + "/claude";
    assert_eq!(
        chosen(claude, &long, &kept_claude).unwrap_err(),
        PATH_TOO_LONG
    );
    assert_eq!(
        chosen(claude, "/usr/local/bin/codex", &kept_claude).unwrap_err(),
        PATH_NOT_PROGRAM
    );
    assert_eq!(
        chosen(claude, "/usr/local/bin/claude", &kept_claude).unwrap_err(),
        PATH_NOT_FOUND
    );
    let kept_codex = kept(codex, &candidates, &[]).unwrap();
    assert_eq!(kept_codex, ["/usr/local/bin/codex"]);
    assert_eq!(
        chosen(codex, "/opt/homebrew/bin/claude", &kept_codex).unwrap_err(),
        PATH_NOT_PROGRAM
    );
}

/// On a Unix path a backslash is part of a file name, not a separator: a name holding one
/// is not a program, matches no path spelled with `/` and does not put the path in a
/// folder. A Windows path still splits on both.
#[test]
fn a_unix_backslash_is_part_of_a_file_name() {
    let claude = harness("claude-code").unwrap();
    assert_eq!(
        kept(claude, &["/opt/tools\\claude", "/opt/tools/claude"], &[]).unwrap(),
        ["/opt/tools/claude"]
    );
    assert_eq!(
        chosen(claude, "/opt/tools\\claude", &["/opt/tools/claude"]).unwrap_err(),
        PATH_NOT_PROGRAM
    );
    assert_eq!(
        kept(claude, &["/opt/tools\\x/claude"], &["/opt/tools"]).unwrap(),
        ["/opt/tools\\x/claude"]
    );
    assert_eq!(
        kept(claude, &["C:\\tools/claude.exe"], &[]).unwrap(),
        ["C:\\tools/claude.exe"]
    );
}

/// Every refusal code and bound has its published value, so a rename the other rows
/// follow through the constants still fails here.
#[test]
fn the_refusal_codes_and_bounds_are_the_published_values() {
    assert_eq!(UNKNOWN, "harness_unknown");
    assert_eq!(VERSION_UNREADABLE, "harness_version_unreadable");
    assert_eq!(VERSION_TOO_LONG, "harness_version_too_long");
    assert_eq!(PATH_NOT_ABSOLUTE, "harness_path_not_absolute");
    assert_eq!(PATH_PARENT, "harness_path_parent");
    assert_eq!(PATH_TOO_LONG, "harness_path_too_long");
    assert_eq!(PATH_NOT_PROGRAM, "harness_path_not_program");
    assert_eq!(PATH_NOT_FOUND, "harness_path_not_found");
    assert_eq!(FOLDERS_TOO_MANY, "harness_folders_too_many");
    assert_eq!(CANDIDATES_MAX, 16);
    assert_eq!(PATH_BYTES_MAX, 1024);
    assert_eq!(VERSION_LINE_BYTES_MAX, 256);
    assert_eq!(VERSION_BYTES_MAX, 64);
    assert_eq!(VERSION_PARTS_MAX, 6);
    assert_eq!(VERSION_WORDS_MAX, 8);
    assert_eq!(REFUSED_FOLDERS_MAX, 8);
}
