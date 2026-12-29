use crossterm::event::{KeyCode as Code, KeyEvent, KeyEventKind, KeyModifiers as Mods};

use super::*;

fn pressed(code: Code, modifiers: Mods) -> Option<Key> {
    Key::from_event(KeyEvent::new(code, modifiers))
}

#[test]
fn a_key_alone_or_shifted_keeps_its_own_name() {
    for (code, alone, shifted) in [
        (Code::Char('a'), Key::Char('a'), Key::Char('a')),
        (Code::Char('漢'), Key::Char('漢'), Key::Char('漢')),
        (Code::Enter, Key::Enter, Key::Ctrl('j')),
        (Code::Esc, Key::Esc, Key::Esc),
        (Code::Tab, Key::Tab, Key::BackTab),
        (Code::BackTab, Key::BackTab, Key::BackTab),
        (Code::Backspace, Key::Backspace, Key::Backspace),
        (Code::Delete, Key::Delete, Key::Delete),
        (Code::Left, Key::Left, Key::ShiftLeft),
        (Code::Right, Key::Right, Key::ShiftRight),
        (Code::Up, Key::Up, Key::Up),
        (Code::Down, Key::Down, Key::Down),
        (Code::Home, Key::Home, Key::Home),
        (Code::End, Key::End, Key::End),
        (Code::PageUp, Key::PageUp, Key::PageUp),
        (Code::PageDown, Key::PageDown, Key::PageDown),
    ] {
        assert_eq!(pressed(code, Mods::NONE), Some(alone), "{code:?}");
        assert_eq!(pressed(code, Mods::SHIFT), Some(shifted), "{code:?}");
    }
}

#[test]
fn control_chords_give_what_a_legacy_terminal_would() {
    for (code, wanted) in [
        (Code::Char('k'), Some(Key::Ctrl('k'))),
        (Code::Char('K'), Some(Key::Ctrl('k'))),
        (Code::Char('h'), Some(Key::Ctrl('h'))),
        (Code::Char('j'), Some(Key::Ctrl('j'))),
        (Code::Char('i'), Some(Key::Tab)),
        (Code::Char('I'), Some(Key::Tab)),
        (Code::Char('m'), Some(Key::Enter)),
        (Code::Char('M'), Some(Key::Enter)),
        (Code::Char(']'), Some(Key::Ctrl(']'))),
        (Code::Char('5'), Some(Key::Ctrl(']'))),
        (Code::Char('['), Some(Key::Esc)),
        (Code::Char('3'), Some(Key::Esc)),
        (Code::Esc, Some(Key::Esc)),
        (Code::Char('8'), Some(Key::Backspace)),
        (Code::Backspace, Some(Key::Ctrl('h'))),
        (Code::Enter, Some(Key::Enter)),
        (Code::Tab, Some(Key::Tab)),
        (Code::BackTab, Some(Key::BackTab)),
        (Code::Char('1'), None),
        (Code::Char('é'), None),
        (Code::Left, None),
        (Code::Delete, None),
    ] {
        assert_eq!(pressed(code, Mods::CONTROL), wanted, "{code:?}");
        let shifted = pressed(code, Mods::CONTROL | Mods::SHIFT);
        assert_eq!(shifted, wanted, "shifted {code:?}");
    }
}

#[test]
fn releases_other_modifiers_and_unused_keys_give_nothing() {
    for modifiers in [
        Mods::ALT,
        Mods::SUPER,
        Mods::META,
        Mods::ALT | Mods::CONTROL,
    ] {
        assert_eq!(pressed(Code::Char('x'), modifiers), None, "{modifiers:?}");
    }
    assert_eq!(pressed(Code::Char('x'), Mods::HYPER), Some(Key::Char('x')));
    for code in [Code::F(2), Code::Insert, Code::Null, Code::Char('\u{7}')] {
        assert_eq!(pressed(code, Mods::NONE), None, "{code:?}");
    }
    let mut event = KeyEvent::new(Code::Char('a'), Mods::NONE);
    event.kind = KeyEventKind::Repeat;
    assert_eq!(Key::from_event(event), Some(Key::Char('a')));
    event.kind = KeyEventKind::Release;
    assert_eq!(Key::from_event(event), None);
}

#[test]
fn a_paste_is_held_to_its_most_characters() {
    let long = "é".repeat(PASTE_CHARS_MAX + 3);
    let Key::Paste(ref kept) = Key::paste(long) else {
        panic!("not a paste");
    };
    assert_eq!(kept.chars().count(), PASTE_CHARS_MAX);
}

#[test]
fn debug_output_names_the_key_and_never_shows_typed_text() {
    for (key, shown) in [
        (Key::Char('s'), "Char"),
        (Key::Paste("sk-é".to_owned()), "Paste(4 chars)"),
        (Key::Ctrl('k'), "Ctrl(k)"),
        (Key::Enter, "Enter"),
        (Key::Esc, "Esc"),
        (Key::Tab, "Tab"),
        (Key::BackTab, "BackTab"),
        (Key::Backspace, "Backspace"),
        (Key::Delete, "Delete"),
        (Key::Left, "Left"),
        (Key::Right, "Right"),
        (Key::Up, "Up"),
        (Key::Down, "Down"),
        (Key::Home, "Home"),
        (Key::End, "End"),
        (Key::PageUp, "PageUp"),
        (Key::PageDown, "PageDown"),
        (Key::ShiftLeft, "ShiftLeft"),
        (Key::ShiftRight, "ShiftRight"),
    ] {
        assert_eq!(format!("{key:?}"), shown);
    }
}

#[test]
fn shared_keys_act_everywhere_and_printed_ones_only_outside_a_field() {
    for (key, wanted) in [
        (Key::Ctrl('q'), Global::Quit),
        (Key::Ctrl('c'), Global::Quit),
        (Key::Ctrl('k'), Global::GoTo),
        (Key::ShiftLeft, Global::PreviousSection),
        (Key::ShiftRight, Global::NextSection),
    ] {
        assert_eq!(global(&key, true), Some(wanted), "{key:?}");
        assert_eq!(global(&key, false), Some(wanted), "{key:?}");
    }
    for (letter, wanted) in [
        ('?', Global::Help),
        ('[', Global::PreviousSection),
        (']', Global::NextSection),
    ] {
        assert_eq!(global(&Key::Char(letter), false), Some(wanted), "{letter}");
        assert_eq!(global(&Key::Char(letter), true), None, "{letter}");
    }
    for key in [Key::Char('q'), Key::Ctrl('a'), Key::Esc, Key::Enter] {
        assert_eq!(global(&key, false), None, "{key:?}");
    }
}
