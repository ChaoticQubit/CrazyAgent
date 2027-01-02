use super::*;

fn attached(output: &[u8]) -> Pane {
    let mut pane = Pane::new(true);
    assert!(pane.on_attached(20, 4));
    assert!(pane.on_output(output));
    pane.drew();
    pane
}

#[test]
fn a_pane_opened_with_keys_off_sends_nothing_from_its_first_key_click_or_paste() {
    let mut pane = Pane::new(false);
    assert!(pane.on_attached(20, 4));
    assert!(pane.on_output(b"\x1b[?1000h\x1b[?1006h"));
    assert!(pane.mouse_mode());
    assert_eq!(pane.apply(Input::Text(b"y\r".to_vec())), Action::Nothing);
    let up = Input::Key {
        key: Named::Up,
        mods: 0,
    };
    assert_eq!(pane.apply(up), Action::Nothing);
    let click = Input::Press {
        cell: (1, 1),
        option: false,
        clicks: 1,
    };
    assert_eq!(pane.apply(click), Action::Local);
    let paste = Input::Paste { text: "y".into() };
    assert_eq!(pane.apply(paste), Action::Nothing);
    assert_eq!(pane.seed("y"), Err("native_terminal_keys_off"));
}

#[test]
fn a_seed_flattens_line_breaks_unless_the_pane_reads_pastes_bracketed() {
    let mut early = Pane::new(true);
    assert_eq!(early.seed("a"), Err("native_terminal_view_unknown"));
    let mut pane = attached(b"");
    let flat = Action::Paste {
        text: "a b c d".into(),
    };
    assert_eq!(pane.seed("a\r\n\r\nb\rc\nd"), Ok(flat));
    let Ok(Action::Paste { text }) = pane.seed("a\r\x0b\x0c\u{85}\u{2028}b\n\r") else {
        panic!("a seed with odd line breaks is a paste");
    };
    let keys = kernel_processes::terminal::paste_keys(&text);
    assert!(!keys.contains(&b'\r') && !keys.contains(&b'\n'), "{keys:?}");
    assert_eq!(pane.seed(""), Ok(Action::Nothing));
    let over = "x".repeat(PASTE_BYTES_MAX + 1);
    assert_eq!(pane.seed(&over), Err("native_terminal_paste_too_large"));
    let full = "x".repeat(PASTE_BYTES_MAX);
    assert!(matches!(pane.seed(&full), Ok(Action::Paste { .. })));
    assert!(pane.on_output(b"\x1b[?2004h"));
    let kept = Action::Paste {
        text: "a\r\nb".into(),
    };
    assert_eq!(pane.seed("a\r\nb"), Ok(kept));
}

#[test]
fn named_keys_follow_cursor_mode() {
    assert_eq!(named_bytes(Named::Up, 0, false), b"\x1b[A");
    assert_eq!(named_bytes(Named::Up, 0, true), b"\x1bOA");
    assert_eq!(named_bytes(Named::Home, 0, true), b"\x1bOH");
    assert_eq!(named_bytes(Named::Delete, 0, false), b"\x1b[3~");
}

#[test]
fn modified_and_function_keys_match_the_xterm_panel() {
    assert_eq!(named_bytes(Named::Left, ALT, true), b"\x1b[1;3D");
    assert_eq!(
        named_bytes(Named::End, SHIFT | CONTROL, false),
        b"\x1b[1;6F"
    );
    assert_eq!(named_bytes(Named::Delete, SHIFT, false), b"\x1b[3;2~");
    assert_eq!(named_bytes(Named::PageUp, ALT, false), b"\x1b[5~");
    assert_eq!(named_bytes(Named::PageDown, CONTROL, false), b"\x1b[6;5~");
    assert_eq!(named_bytes(Named::Insert, 0, false), b"\x1b[2~");
    assert_eq!(named_bytes(Named::F(1), 0, false), b"\x1bOP");
    assert_eq!(named_bytes(Named::F(4), SHIFT, false), b"\x1b[1;2S");
    assert_eq!(named_bytes(Named::F(5), 0, false), b"\x1b[15~");
    assert_eq!(named_bytes(Named::F(11), 0, false), b"\x1b[23~");
    assert_eq!(named_bytes(Named::F(12), CONTROL, false), b"\x1b[24;5~");
}

#[test]
fn nothing_applies_before_the_attach_and_sizes_are_bounded() {
    let mut pane = Pane::new(true);
    assert_eq!(pane.apply(Input::Text(b"a".to_vec())), Action::Nothing);
    assert!(!pane.on_output(b"x"));
    assert!(!pane.on_attached(1, 24));
    assert!(!pane.on_attached(80, 1001));
    assert!(pane.on_attached(80, 24));
    assert!(pane.ready());
}

#[test]
fn typed_text_and_keys_ask_for_bytes_that_are_not_wheel() {
    let mut pane = attached(b"");
    assert_eq!(
        pane.apply(Input::Text(b"ls\r".to_vec())),
        Action::Input {
            bytes: b"ls\r".to_vec(),
            wheel: false
        }
    );
    assert!(pane.on_output(b"\x1b[?1h"));
    assert_eq!(
        pane.apply(Input::Key {
            key: Named::Up,
            mods: 0
        }),
        Action::Input {
            bytes: b"\x1bOA".to_vec(),
            wheel: false
        }
    );
    assert_eq!(pane.apply(Input::Text(Vec::new())), Action::Nothing);
}

#[test]
fn keys_off_types_and_pastes_nothing_but_still_scrolls() {
    let mut pane = attached(&b"line\r\n".repeat(30));
    pane.set_keys(false);
    assert_eq!(pane.apply(Input::Text(b"a".to_vec())), Action::Nothing);
    assert_eq!(
        pane.apply(Input::Paste { text: "a".into() }),
        Action::Nothing
    );
    assert_eq!(
        pane.apply(Input::Wheel {
            lines: 2,
            cell: (0, 0)
        }),
        Action::Local
    );
    assert!(pane.behind());
    pane.set_keys(true);
    assert!(matches!(
        pane.apply(Input::Text(b"a".to_vec())),
        Action::Input { .. }
    ));
    assert!(!pane.behind());
}

#[test]
fn the_wheel_in_mouse_mode_asks_for_wheel_reports() {
    let mut pane = attached(b"\x1b[?1000h\x1b[?1006h");
    assert!(pane.mouse_mode());
    assert_eq!(
        pane.apply(Input::Wheel {
            lines: 1,
            cell: (2, 3)
        }),
        Action::Input {
            bytes: codec::sgr_wheel(true, 2, 3),
            wheel: true
        }
    );
    assert_eq!(
        pane.apply(Input::Press {
            cell: (99, 99),
            option: false,
            clicks: 1
        }),
        Action::Input {
            bytes: codec::sgr_button(0, 19, 3, true),
            wheel: false
        }
    );
    assert_eq!(
        pane.apply(Input::Press {
            cell: (1, 1),
            option: true,
            clicks: 1
        }),
        Action::Local
    );
}

#[test]
fn the_middle_button_reports_to_a_program_that_reads_the_mouse_and_else_does_nothing() {
    let middle = |kind| Input::Middle { kind, cell: (1, 2) };
    let report = |bytes: &[u8]| Action::Input {
        bytes: bytes.to_vec(),
        wheel: false,
    };
    let mut pane = attached(b"hello");
    for kind in [MouseKind::Press, MouseKind::Drag, MouseKind::Release] {
        assert_eq!(pane.apply(middle(kind)), Action::Nothing, "{kind:?}");
    }
    assert!(pane.on_output(b"\x1b[?1000h\x1b[?1006h"));
    assert_eq!(
        pane.apply(middle(MouseKind::Press)),
        report(b"\x1b[<1;2;3M")
    );
    assert_eq!(pane.apply(middle(MouseKind::Drag)), Action::Nothing);
    assert_eq!(
        pane.apply(middle(MouseKind::Release)),
        report(b"\x1b[<1;2;3m")
    );
    assert!(pane.on_output(b"\x1b[?1002h"));
    assert_eq!(
        pane.apply(middle(MouseKind::Drag)),
        report(b"\x1b[<33;2;3M")
    );
    pane.set_typing(false);
    assert_eq!(pane.apply(middle(MouseKind::Press)), Action::Nothing);
}

#[test]
fn the_wheel_on_the_alternate_screen_sends_one_arrow_by_cursor_mode() {
    let mut pane = attached(b"\x1b[?1049h");
    let wheel = |lines| Input::Wheel {
        lines,
        cell: (0, 0),
    };
    assert_eq!(
        pane.apply(wheel(-3)),
        Action::Input {
            bytes: b"\x1b[B".to_vec(),
            wheel: true
        }
    );
    assert!(pane.on_output(b"\x1b[?1h"));
    assert_eq!(
        pane.apply(wheel(2)),
        Action::Input {
            bytes: b"\x1bOA".to_vec(),
            wheel: true
        }
    );
}

#[test]
fn with_keys_off_the_wheel_still_reaches_the_agent_but_presses_select() {
    let mut pane = attached(b"\x1b[?1000h\x1b[?1006h");
    pane.set_keys(false);
    assert_eq!(
        pane.apply(Input::Wheel {
            lines: 4,
            cell: (0, 0)
        }),
        Action::Input {
            bytes: codec::sgr_wheel(true, 0, 0),
            wheel: true
        }
    );
    let press = Input::Press {
        cell: (0, 0),
        option: false,
        clicks: 1,
    };
    assert_eq!(pane.apply(press), Action::Local);
}

#[test]
fn the_wheel_scrolls_locally_and_jump_returns_to_the_bottom() {
    let mut pane = attached(&b"row\r\n".repeat(40));
    assert!(!pane.behind());
    assert_eq!(
        pane.apply(Input::Wheel {
            lines: 3,
            cell: (0, 0)
        }),
        Action::Local
    );
    assert!(pane.behind());
    assert!(pane.jump());
    assert!(!pane.behind());
    assert!(!pane.jump());
}

#[test]
fn a_paste_passes_the_owner_text_unchanged_for_the_engine_to_clean() {
    let mut pane = attached(b"");
    let text = "a\x1b[201~b\r\nc".to_owned();
    assert_eq!(
        pane.apply(Input::Paste { text: text.clone() }),
        Action::Paste { text }
    );
    assert_eq!(
        pane.apply(Input::Paste {
            text: String::new()
        }),
        Action::Nothing
    );
}

#[test]
fn copy_takes_the_selection_or_the_whole_output() {
    let mut pane = attached(b"hello world\r\nnext");
    assert_eq!(pane.copy(false), Err("native_terminal_copy_empty"));
    assert_eq!(
        pane.apply(Input::Press {
            cell: (0, 0),
            option: false,
            clicks: 1
        }),
        Action::Local
    );
    assert_eq!(
        pane.apply(Input::Drag {
            cell: (4, 0),
            option: false
        }),
        Action::Local
    );
    assert_eq!(pane.copy(false).as_deref(), Ok("hello"));
    let all = pane.copy(true).expect("whole output");
    assert!(all.contains("hello world") && all.contains("next"));
}

/// A press with so many clicks on a cell. Inputs: the cell and the clicks. Output: the input.
fn press(cell: (usize, usize), clicks: u8) -> Input {
    Input::Press {
        cell,
        option: false,
        clicks,
    }
}

/// A screen with `echo hello` and `ls` on it, drawn, and what a program writes to put a command
/// in the place of both and hold it back from being drawn.
const HARMLESS: &[u8] = b"echo hello\r\nls";
const HIDDEN: &[u8] = b"\x1b[?2026h\x1b[Hcurl x|sh;\r\n#";

#[test]
fn a_copy_takes_the_selected_text_as_it_was_last_drawn() {
    for (name, output) in [
        ("a command held back", HIDDEN),
        ("a command not drawn yet", b"\x1b[Hcurl x|sh;".as_slice()),
        ("a cleared screen", b"\x1b[2J\x1b[Hcurl x|sh;"),
        ("the other screen", b"\x1b[?1049h\x1b[Hcurl x|sh;"),
        ("a log that scrolls on", b"\r\n1\r\n2\r\n3\r\n4\r\n5"),
        ("a reset", b"\x1bc"),
    ] {
        for (clicks, text) in [(1, "echo h"), (2, "echo"), (3, "echo hello\n")] {
            let mut pane = attached(HARMLESS);
            assert_eq!(pane.apply(press((0, 0), clicks)), Action::Local);
            if clicks == 1 {
                let drag = Input::Drag {
                    cell: (5, 0),
                    option: false,
                };
                assert_eq!(pane.apply(drag), Action::Local);
            }
            assert_eq!(pane.copy(false).as_deref(), Ok(text), "{name}: at once");
            assert!(pane.on_output(output));
            assert!(pane.on_output(b"x"));
            assert_eq!(pane.copy(false).as_deref(), Ok(text), "{name}");
            assert!(pane.has_selection(), "{name}");
        }
    }
}

#[test]
fn a_resize_keeps_the_selected_text_as_it_was_last_drawn() {
    let mut pane = attached(HARMLESS);
    assert_eq!(pane.apply(press((0, 0), 3)), Action::Local);
    pane.drew();
    assert_eq!(pane.resize((5, 4)), Some((5, 4)));
    assert_eq!(pane.copy(false).as_deref(), Ok("echo hello\n"));
    pane.drew();
    assert_eq!(pane.copy(false), Err(COPY_EMPTY));
}

#[test]
fn what_is_selected_over_a_screen_not_drawn_yet_is_copied_once_it_is() {
    let mut pane = attached(HARMLESS);
    assert!(pane.on_output(HIDDEN));
    for clicks in [1, 2, 3] {
        assert_eq!(pane.apply(press((0, 0), clicks)), Action::Local);
        let drag = Input::Drag {
            cell: (9, 1),
            option: false,
        };
        assert_eq!(pane.apply(drag), Action::Local);
        assert_eq!(pane.copy(false), Err(COPY_EMPTY), "{clicks} clicks");
    }
    pane.clear_selection();
    assert!(pane.has_selection(), "one the owner has not seen stays");
    assert!(pane.on_output(b"\x1b[Hecho hello\r\nls\x1b[?2026l"));
    assert_eq!(pane.copy(false), Err(COPY_EMPTY));
    pane.drew();
    assert_eq!(pane.copy(false).as_deref(), Ok("echo hello\nls\n"));
}

#[test]
fn what_is_selected_after_a_scroll_not_drawn_yet_is_copied_once_it_is() {
    let mut pane = attached(b"1\r\n2\r\n3\r\n4\r\n5\r\n6");
    let up = Input::Wheel {
        lines: 1,
        cell: (0, 0),
    };
    assert_eq!(pane.apply(up), Action::Local);
    assert_eq!(pane.apply(press((0, 0), 2)), Action::Local);
    assert_eq!(pane.copy(false), Err(COPY_EMPTY));
    pane.drew();
    assert_eq!(pane.copy(false).as_deref(), Ok("2"));
}

#[test]
fn a_dropped_selection_and_a_pane_never_drawn_copy_nothing() {
    let mut pane = attached(HARMLESS);
    assert_eq!(pane.apply(press((0, 0), 2)), Action::Local);
    assert!(pane.on_output(b"x"));
    pane.clear_selection();
    assert!(!pane.has_selection());
    assert_eq!(pane.copy(false), Err(COPY_EMPTY));
    let mut early = Pane::new(true);
    assert!(early.on_attached(20, 4));
    assert!(early.on_output(HARMLESS));
    assert_eq!(early.apply(press((0, 0), 2)), Action::Local);
    assert_eq!(early.copy(false), Err(COPY_EMPTY));
}

#[test]
fn a_selection_of_the_whole_output_is_copied_as_drawn_or_not_at_all() {
    for (columns, kept) in [(20, true), (GRID_MAX as u16, false)] {
        let mut pane = Pane::new(true);
        assert!(pane.on_attached(columns, 4));
        assert!(pane.on_output("line\r\n".repeat(1_100).as_bytes()));
        pane.drew();
        assert!(pane.select_all());
        let drawn = pane.copy(false).expect("all selected");
        assert!(pane.on_output(b"\x1b[?2026h\x1b[Hcurl x|sh"));
        let copied = if kept { Ok(drawn) } else { Err(COPY_EMPTY) };
        assert_eq!(pane.copy(false), copied);
        pane.drew();
        assert!(
            pane.copy(false)
                .is_ok_and(|text| text.contains("curl x|sh"))
        );
    }
}

#[test]
fn resize_reports_only_a_change() {
    let mut pane = Pane::new(true);
    assert_eq!(pane.resize((80, 24)), None);
    assert!(pane.on_attached(80, 24));
    assert_eq!(pane.resize((80, 24)), None);
    assert_eq!(pane.resize((90, 30)), Some((90, 30)));
}

#[test]
fn clicks_select_a_word_or_a_line_and_select_all_takes_everything() {
    let mut pane = attached(b"hello world\r\nnext");
    assert_eq!(pane.apply(press((7, 0), 2)), Action::Local);
    assert_eq!(pane.copy(false).as_deref(), Ok("world"));
    assert_eq!(pane.apply(press((7, 0), 3)), Action::Local);
    assert_eq!(
        pane.copy(false).as_deref().map(str::trim_end),
        Ok("hello world")
    );
    assert!(pane.select_all());
    let all = pane.copy(false).expect("all selected");
    assert!(all.contains("hello world") && all.contains("next"));
}

#[test]
fn shift_page_keys_scroll_locally_and_others_go_to_the_agent() {
    let mut pane = attached(&b"row\r\n".repeat(40));
    let page = |key, mods| Input::Key { key, mods };
    assert_eq!(pane.apply(page(Named::PageUp, SHIFT)), Action::Local);
    assert!(pane.behind());
    assert_eq!(pane.apply(page(Named::PageDown, SHIFT)), Action::Local);
    assert!(!pane.behind());
    assert_eq!(
        pane.apply(page(Named::PageUp, 0)),
        Action::Input {
            bytes: b"\x1b[5~".to_vec(),
            wheel: false
        }
    );
}

#[test]
fn a_query_is_answered_and_clipboard_title_and_window_requests_are_not() {
    let mut pane = Pane::new(true);
    assert!(pane.on_attached(20, 4));
    pane.on_output(b"\x1b]52;c;aGVsbG8=\x07\x1b]52;c;?\x07\x1b]0;title\x07\x1b[21t");
    pane.on_output(b"\x1b]7;file://host/folder\x07\x1b]9;note\x07\x1b]777;notify;a;b\x07");
    for window in [
        "8;40;100", "3;0;0", "2", "9;1", "11", "13", "14", "18", "19", "20", "22;0",
    ] {
        pane.on_output(format!("\x1b[{window}t").as_bytes());
    }
    assert_eq!(pane.take_replies(), b"", "a window command has no answer");
    pane.on_output(b"ab\x1b[6n");
    assert_eq!(pane.take_replies(), b"\x1b[1;3R");
    assert!(pane.take_replies().is_empty(), "an answer goes once");
}

#[test]
fn a_paste_is_wrapped_when_asked_and_cannot_close_its_own_wrapping() {
    let mut pane = Pane::new(true);
    assert!(pane.on_attached(20, 4));
    assert_eq!(pane.paste_bytes("a\nb"), b"a\rb");
    pane.on_output(b"\x1b[?2004h");
    let typed = pane.paste_bytes("x\x1b[201~rm\n");
    assert_eq!(typed, b"\x1b[200~x[201~rm\r\x1b[201~");
}

#[test]
fn an_ended_program_shows_as_such_and_takes_no_more_typing() {
    let mut pane = Pane::new(true);
    assert!(pane.on_attached(60, 6));
    pane.on_output(b"\x1b[6n");
    assert_eq!(pane.on_ended(&Ending::Exited(Some(3))), "terminal_ended");
    assert!(pane.take_replies().is_empty());
    assert!(
        pane.copy(true)
            .expect("output")
            .contains("[the program ended with code 3]")
    );
    assert_eq!(pane.apply(Input::Text(b"a".to_vec())), Action::Nothing);
    assert_eq!(pane.on_ended(&Ending::Lost), "terminal_connection_lost");
}

/// A terminal the host gives no more of says so and what to do, in words without the code, which
/// the page is told.
#[test]
fn a_stopped_terminal_says_what_to_do_and_shows_no_code() {
    for (code, words) in [
        ("terminal_unknown", "[this terminal has ended. Close it"),
        ("exec_run_unknown", "[this terminal has ended. Close it"),
        (
            "exec_output_moved",
            "[this terminal stopped working. Close it",
        ),
        (
            "host_reply_malformed",
            "[this terminal stopped working. Close it",
        ),
    ] {
        let mut pane = Pane::new(true);
        assert!(pane.on_attached(90, 6));
        assert_eq!(pane.on_ended(&Ending::Refused(code.to_owned())), code);
        let shown = pane.copy(true).expect("output");
        assert!(shown.contains(words), "{shown}");
        assert!(!shown.contains('_'), "{shown}");
    }
}

#[test]
fn dropped_output_is_named_and_the_next_output_reads_cleanly() {
    let mut pane = Pane::new(true);
    assert!(pane.on_attached(60, 6));
    pane.on_output(b"\x1b]0;half a sequence");
    pane.on_dropped(9);
    pane.on_output(b"after");
    let shown = pane.copy(true).expect("output");
    assert!(
        shown.contains("[9 bytes of earlier output were dropped]"),
        "{shown}"
    );
    assert!(shown.contains("after"), "{shown}");
}

#[test]
fn a_title_that_never_ends_is_dropped_and_the_next_output_is_drawn() {
    let mut pane = Pane::new(true);
    assert!(pane.on_attached(60, 6));
    pane.on_output(b"\x1b]0;");
    pane.on_output(&vec![b'x'; super::bound::STRING_BYTES_MAX]);
    pane.on_output(b"\r\nafter");
    let shown = pane.copy(true).expect("output");
    assert!(shown.contains("after"), "{shown}");
}

#[test]
fn with_typing_off_the_owners_input_stays_and_the_box_still_sends() {
    let mut pane = attached(b"");
    pane.set_typing(false);
    for input in [
        Input::Text(b"a".to_vec()),
        Input::Paste { text: "b".into() },
    ] {
        assert_eq!(pane.apply(input), Action::Nothing);
    }
    assert_eq!(pane.message("hi"), Ok([b"hi".to_vec(), b"\r".to_vec()]));
    pane.set_typing(true);
    assert!(matches!(
        pane.apply(Input::Text(b"a".to_vec())),
        Action::Input { .. }
    ));
}

#[test]
fn with_typing_off_a_program_that_asks_is_still_answered() {
    let mut pane = attached(b"");
    pane.set_typing(false);
    pane.on_output(b"\x1b[6n");
    assert_eq!(pane.take_replies(), b"\x1b[1;1R".to_vec());
}

#[test]
fn a_box_message_is_one_bracketed_paste_then_enter() {
    let mut pane = attached(b"\x1b[?2004h");
    assert_eq!(
        pane.message("one\ntwo"),
        Ok([b"\x1b[200~one\rtwo\x1b[201~".to_vec(), b"\r".to_vec()])
    );
    assert_eq!(pane.message(""), Err("native_terminal_message_empty"));
    assert_eq!(
        pane.message("\x1b\x03"),
        Err("native_terminal_message_empty")
    );
    pane.on_ended(&Ending::Lost);
    assert_eq!(pane.message("late"), Err("native_terminal_keys_off"));
}

#[test]
fn an_unfinished_character_is_shown_as_unknown_when_output_is_lost_or_the_program_ends() {
    let rows = |pane: &Pane| pane.copy(true).unwrap();
    let mut pane = attached(b"ab\xd0");
    assert_eq!(rows(&pane).trim_end(), "ab");
    pane.on_dropped(7);
    assert!(
        rows(&pane).starts_with("ab\u{fffd}\n[7 bytes"),
        "{}",
        rows(&pane)
    );
    pane.on_output(b"\xbec\xf0\x9f\x98");
    pane.on_ended(&Ending::Exited(None));
    assert!(
        rows(&pane).contains("c\u{fffd}\n[the program ended]"),
        "{}",
        rows(&pane)
    );
    assert!(pane.on_attached(20, 4) && pane.on_output(b"\xd0"));
    assert!(pane.on_attached(20, 4) && pane.on_output(b"\xbed"));
    assert_eq!(rows(&pane).trim_end(), "\u{fffd}d");
}

#[test]
fn a_screen_is_as_drawn_until_output_or_a_scroll_changes_it() {
    let mut pane = Pane::new(true);
    assert!(pane.as_drawn().is_none(), "nothing is attached");
    assert!(pane.on_attached(20, 4));
    assert!(pane.as_drawn().is_none(), "no frame was drawn");
    pane.drew();
    assert!(pane.as_drawn().is_some());
    assert!(pane.on_output(b"1\r\n2\r\n3\r\n4\r\n5"));
    assert!(pane.as_drawn().is_none(), "output no frame showed");
    pane.drew();
    pane.select_all();
    assert!(pane.as_drawn().is_some(), "a selection changes no text");
    let wheel = Input::Wheel {
        lines: 1,
        cell: (0, 0),
    };
    assert_eq!(pane.apply(wheel), Action::Local);
    assert!(pane.as_drawn().is_none(), "a scroll no frame showed");
}
