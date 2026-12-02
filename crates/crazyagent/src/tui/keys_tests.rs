use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::keys::Key;

/// The key a crossterm event becomes. Inputs: the key code and modifiers. Output: the key,
/// or None for an event the TUI ignores.
fn press(code: KeyCode, modifiers: KeyModifiers) -> Option<Key> {
    Key::from_event(KeyEvent::new(code, modifiers))
}

#[test]
fn shift_enter_is_the_new_line_key_a_terminal_sends_as_a_line_feed() {
    assert_eq!(
        press(KeyCode::Enter, KeyModifiers::SHIFT),
        Some(Key::Ctrl('j')),
        "a terminal reporting Shift+Enter (CSI 13;2u) gets a new line, never a send"
    );
    assert_eq!(press(KeyCode::Enter, KeyModifiers::NONE), Some(Key::Enter));
    let line_feed = crate::tui::terminal_pane::encode(&Key::Ctrl('j'), false, false);
    assert_eq!(
        line_feed, b"\n",
        "the byte Claude Code and Codex read as a new line in the message"
    );
    assert_eq!(
        crate::tui::terminal_pane::encode(&Key::Enter, false, false),
        b"\r"
    );
}

/// N-T1 C: under the enhanced keyboard protocol (disambiguated escape codes) a terminal
/// reports Ctrl and Shift chords as CSI u, which crossterm 0.28 gives as the plain key
/// with the modifier; each reaches an agent's terminal as the bytes the same key sends
/// from a legacy terminal today.
#[test]
fn keys_from_the_enhanced_keyboard_protocol_reach_an_agent_as_legacy_bytes() {
    let control = KeyModifiers::CONTROL;
    let shift = KeyModifiers::SHIFT;
    let none = KeyModifiers::NONE;
    let pairs = [
        (
            "Ctrl-Enter",
            press(KeyCode::Enter, control),
            press(KeyCode::Enter, none),
        ),
        (
            "Ctrl-Shift-Enter",
            press(KeyCode::Enter, control | shift),
            press(KeyCode::Enter, none),
        ),
        (
            "Ctrl-Tab",
            press(KeyCode::Tab, control),
            press(KeyCode::Tab, none),
        ),
        (
            "Ctrl-Shift-Tab",
            press(KeyCode::BackTab, control | shift),
            press(KeyCode::BackTab, shift),
        ),
        (
            "Ctrl-Backspace",
            press(KeyCode::Backspace, control),
            press(KeyCode::Char('h'), control),
        ),
        (
            "Ctrl-Esc",
            press(KeyCode::Esc, control),
            press(KeyCode::Esc, none),
        ),
        (
            "Ctrl-[",
            press(KeyCode::Char('['), control),
            press(KeyCode::Esc, none),
        ),
        (
            "Ctrl-3",
            press(KeyCode::Char('3'), control),
            press(KeyCode::Esc, none),
        ),
        (
            "Ctrl-8",
            press(KeyCode::Char('8'), control),
            press(KeyCode::Backspace, none),
        ),
        (
            "Ctrl-]",
            press(KeyCode::Char(']'), control),
            press(KeyCode::Char('5'), control),
        ),
        (
            "Ctrl-Shift-A",
            press(KeyCode::Char('A'), control | shift),
            press(KeyCode::Char('a'), control),
        ),
        (
            "Shift-Esc",
            press(KeyCode::Esc, shift),
            press(KeyCode::Esc, none),
        ),
        (
            "Shift-Backspace",
            press(KeyCode::Backspace, shift),
            press(KeyCode::Backspace, none),
        ),
    ];
    for (name, enhanced, legacy) in pairs {
        let legacy = legacy.unwrap_or_else(|| panic!("{name}: a legacy terminal sends it"));
        let enhanced =
            enhanced.unwrap_or_else(|| panic!("{name}: dropped under the enhanced protocol"));
        assert_eq!(
            crate::tui::terminal_pane::encode(&enhanced, false, false),
            crate::tui::terminal_pane::encode(&legacy, false, false),
            "{name}"
        );
    }
}
