use std::fs;
use std::path::Path;

use super::*;

pub(in crate::agents) const CLAUDE: (bool, &str) = (false, "claude-2.1.358");
pub(in crate::agents) const CODEX: (bool, &str) = (true, "codex-0.180.0");
const BOTH: [(bool, &str); 2] = [CLAUDE, CODEX];

/// What an installed harness drew, recorded in the running app. Inputs: the harness's folder
/// of recordings and the name of the state it was in.
pub(in crate::agents) fn recorded(harness: &str, state: &str) -> Vec<u8> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/agents/live_box/recorded");
    let file = folder.join(harness).join(format!("{state}.ansi"));
    fs::read(&file).unwrap_or_else(|error| panic!("{}: {error}", file.display()))
}

fn seen(codex: bool, output: &[u8]) -> Option<Holds> {
    holds(codex, Drawn::new(output).screen(), false)
}

fn told(codex: bool, output: &[u8], from: &str, to: &str) -> Option<Holds> {
    let text = String::from_utf8(output.to_vec()).expect("text");
    assert!(text.contains(from), "{from:?}");
    seen(codex, text.replace(from, to).as_bytes())
}

#[test]
fn an_empty_box_of_an_installed_harness_is_seen_idle_and_at_work() {
    for (codex, harness) in BOTH {
        for state in ["idle", "at-work", "queued", "wide"] {
            let holds = seen(codex, &recorded(harness, state));
            assert_eq!(holds, Some(Holds::Nothing), "{harness} {state}");
        }
    }
    let (codex, harness) = CODEX;
    let narrow = seen(codex, &recorded(harness, "narrow"));
    assert_eq!(narrow, Some(Holds::Nothing), "its last line is cut short");
}

#[test]
fn a_box_is_seen_in_output_whose_beginning_is_gone() {
    for (codex, harness) in BOTH {
        let holds = seen(codex, &recorded(harness, "cut"));
        assert_eq!(holds, Some(Holds::Nothing), "{harness}");
    }
}

#[test]
fn a_text_in_the_box_is_seen_whole_folded_and_under_a_list() {
    let states = [
        "pasted",
        "long",
        "lines",
        "draft",
        "command-list",
        "file-list",
    ];
    for (codex, harness) in BOTH {
        for state in states {
            let holds = seen(codex, &recorded(harness, state));
            assert_eq!(holds, Some(Holds::Text), "{harness} {state}");
        }
    }
}

#[test]
fn a_question_a_picker_and_a_panel_show_no_box() {
    for (codex, harness) in BOTH {
        for state in ["model-picker", "status-panel"] {
            assert_eq!(
                seen(codex, &recorded(harness, state)),
                None,
                "{harness} {state}"
            );
        }
    }
    let (codex, harness) = CODEX;
    assert_eq!(seen(codex, &recorded(harness, "folder-question")), None);
}

#[test]
fn a_box_in_shell_mode_is_seen_only_for_a_text_that_turned_it_on() {
    for (codex, harness) in BOTH {
        let output = recorded(harness, "shell-mode");
        let drawn = Drawn::new(&output);
        assert_eq!(
            holds(codex, drawn.screen(), true),
            Some(Holds::Text),
            "{harness}"
        );
        assert_eq!(holds(codex, drawn.screen(), false), None, "{harness}");
    }
}

#[test]
fn output_that_comes_in_pieces_draws_the_same_screen() {
    for (codex, harness) in BOTH {
        for (state, expected) in [("queued", Holds::Nothing), ("draft", Holds::Text)] {
            let mut drawn = Drawn::new(&[]);
            for byte in recorded(harness, state) {
                drawn.add(&[byte]);
            }
            assert_eq!(
                holds(codex, drawn.screen(), false),
                Some(expected),
                "{harness} {state}"
            );
        }
    }
}

#[test]
fn only_a_folded_paste_lets_another_line_stand_under_claude_codes_box() {
    let (codex, harness) = CLAUDE;
    let folded = recorded(harness, "long");
    assert_eq!(told(codex, &folded, "[Pasted", "[Another"), None);
    assert_eq!(told(codex, &folded, "paste again", "press again"), None);
}

#[test]
fn codex_shows_its_box_only_with_the_cursor_in_it() {
    let (codex, harness) = CODEX;
    let idle = recorded(harness, "idle");
    let hidden = [idle.as_slice(), b"\x1b[?25l"].concat();
    assert_eq!(seen(codex, &hidden), None);
    let elsewhere = [idle.as_slice(), b"\x1b[1;1H"].concat();
    assert_eq!(seen(codex, &elsewhere), None);
}

/// Claude Code's box around one row. Input: the row after the mark.
fn boxed(row: &str) -> String {
    let rule = "\u{2500}".repeat(8);
    format!("{rule}\r\n\u{276f} {row}\r\n{rule}\r\n  bypass permissions on")
}

#[test]
fn only_faint_words_are_the_programs_own() {
    use Holds::{Nothing, Text};
    for (row, expected) in [
        ("\x1b[2mTry a thing\x1b[22m", Nothing),
        ("\x1b[7mT\x1b[27m\x1b[2mry a thing\x1b[22m", Nothing),
        ("\x1b[0;2;38;5;8mTry\x1b[0m", Nothing),
        ("\x1b[7mT\x1b[27mry a thing", Text),
        ("\x1b[7mT\x1b[27m", Text),
        ("\x1b[4mTry\x1b[24m", Text),
        ("\x1b[38;5;2mTry\x1b[39m", Text),
        ("\x1b[38;2;2;2;2mTry\x1b[39m", Text),
        ("\x1b[2mTry\x1b[22m it", Text),
        ("\x1b[7m \x1b[27m", Nothing),
    ] {
        let holds = seen(false, boxed(row).as_bytes());
        assert_eq!(holds, Some(expected), "{row:?}");
    }
}

#[test]
fn a_text_taller_than_the_box_is_text() {
    for (codex, harness, state) in [
        (CLAUDE.0, CLAUDE.1, "tall"),
        (CLAUDE.0, CLAUDE.1, "tall-low"),
        (CODEX.0, CODEX.1, "tall-low"),
    ] {
        let holds = seen(codex, &recorded(harness, state));
        assert_eq!(holds, Some(Holds::Text), "{harness} {state}");
    }
}

#[test]
fn only_a_rule_that_counts_rows_stands_for_the_mark_out_of_sight() {
    let rule = "\u{2500}".repeat(8);
    let foot = format!("{rule}\r\n  bypass permissions on");
    let under = |words: &str, below: &str| {
        let above = format!("\u{2500}\u{2500} {words} {rule}");
        seen(
            false,
            format!("{above}\r\n  the last\r\n{below}").as_bytes(),
        )
    };
    for below in ["", &rule, &foot] {
        assert_eq!(
            under("\u{2191} 12 more", below),
            Some(Holds::Text),
            "{below}"
        );
        for words in ["\u{2191} more", "\u{2193} 1 more", "\u{2191} 1 more choice"] {
            assert_eq!(under(words, below), None, "{words} {below}");
        }
    }
    assert_eq!(under("\u{2191} 12 more", "\u{276f} 1. Yes"), None);
    assert_eq!(
        under("\u{2191} 12 more", "\u{276f} 1. Yes\r\n  2. No"),
        None
    );
}
