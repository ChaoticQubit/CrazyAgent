use super::super::keymap::{self, Press};
use super::super::pane::{Input, Named};

/// The X key symbols GDK names keys by, those this file reads.
mod sym {
    pub const ISO_LEFT_TAB: u32 = 0xfe20;
    pub const BACKSPACE: u32 = 0xff08;
    pub const TAB: u32 = 0xff09;
    pub const RETURN: u32 = 0xff0d;
    pub const ESCAPE: u32 = 0xff1b;
    pub const HOME: u32 = 0xff50;
    pub const LEFT: u32 = 0xff51;
    pub const UP: u32 = 0xff52;
    pub const RIGHT: u32 = 0xff53;
    pub const DOWN: u32 = 0xff54;
    pub const PAGE_UP: u32 = 0xff55;
    pub const PAGE_DOWN: u32 = 0xff56;
    pub const END: u32 = 0xff57;
    pub const INSERT: u32 = 0xff63;
    pub const MENU: u32 = 0xff67;
    pub const KP_TAB: u32 = 0xff89;
    pub const KP_ENTER: u32 = 0xff8d;
    pub const KP_HOME: u32 = 0xff95;
    pub const KP_LEFT: u32 = 0xff96;
    pub const KP_UP: u32 = 0xff97;
    pub const KP_RIGHT: u32 = 0xff98;
    pub const KP_DOWN: u32 = 0xff99;
    pub const KP_PAGE_UP: u32 = 0xff9a;
    pub const KP_PAGE_DOWN: u32 = 0xff9b;
    pub const KP_END: u32 = 0xff9c;
    pub const KP_INSERT: u32 = 0xff9e;
    pub const KP_DELETE: u32 = 0xff9f;
    pub const F1: u32 = 0xffbe;
    pub const F10: u32 = 0xffc7;
    pub const F12: u32 = 0xffc9;
    pub const DELETE: u32 = 0xffff;
}

/// The modifiers held at a press; `desktop` is Super or Hyper.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub shift: bool,
    pub control: bool,
    pub alt: bool,
    pub desktop: bool,
}

/// One key press: its key symbol, the character GDK says that types, if any, and the modifiers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stroke {
    pub key: u32,
    pub typed: Option<char>,
    pub mods: Mods,
}

/// What a press asks of the view before it is read as typing: a copy, a paste, the menu, or
/// nothing because its chord is the desktop's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Copy,
    Paste,
    Menu,
    Desktop,
}

/// The symbol a press is read by: with Control, a key whose layout types no ASCII is read as the
/// first layout of its keymap that does, so Ctrl+C interrupts on a Cyrillic or Greek layout.
/// Inputs: the symbol, the modifiers and the symbols the same press has on each layout, read
/// only then. Output: the symbol.
pub fn latin(key: u32, mods: Mods, layouts: impl IntoIterator<Item = u32>) -> u32 {
    let ascii = |key: &u32| (0x20..0x80).contains(key);
    if !mods.control || ascii(&key) {
        return key;
    }
    layouts.into_iter().find(ascii).unwrap_or(key)
}

/// The command of a chord, as Linux terminals bind them: Ctrl+Shift+C copies, Ctrl+Shift+V and
/// Shift+Insert paste; the menu key and Shift+F10 open the menu. Input: the press. Output: the
/// command, or none for a press that types.
pub fn command(stroke: Stroke) -> Option<Command> {
    let Mods {
        shift,
        control,
        alt,
        desktop,
    } = stroke.mods;
    if desktop {
        return Some(Command::Desktop);
    }
    let letter = char::from_u32(stroke.key).map(|key| key.to_ascii_lowercase());
    match (stroke.key, control, shift) {
        _ if alt => None,
        (_, true, true) if letter == Some('c') => Some(Command::Copy),
        (_, true, true) if letter == Some('v') => Some(Command::Paste),
        (sym::INSERT | sym::KP_INSERT, false, true) => Some(Command::Paste),
        (sym::MENU, false, _) | (sym::F10, false, true) => Some(Command::Menu),
        _ => None,
    }
}

/// The named key a symbol stands for, the keypad's with Num Lock off included. Input: the
/// symbol. Output: the key, or none.
fn named(key: u32) -> Option<Named> {
    Some(match key {
        sym::UP | sym::KP_UP => Named::Up,
        sym::DOWN | sym::KP_DOWN => Named::Down,
        sym::LEFT | sym::KP_LEFT => Named::Left,
        sym::RIGHT | sym::KP_RIGHT => Named::Right,
        sym::HOME | sym::KP_HOME => Named::Home,
        sym::END | sym::KP_END => Named::End,
        sym::PAGE_UP | sym::KP_PAGE_UP => Named::PageUp,
        sym::PAGE_DOWN | sym::KP_PAGE_DOWN => Named::PageDown,
        sym::INSERT | sym::KP_INSERT => Named::Insert,
        sym::DELETE | sym::KP_DELETE => Named::Delete,
        sym::F1..=sym::F12 => Named::F(u8::try_from(key - sym::F1 + 1).ok()?),
        _ => return None,
    })
}

/// The characters the key map reads for Enter, Backspace, Tab and Escape: Backspace as DEL,
/// Shift+Tab as U+0019. Inputs: the symbol and Shift. Output: the characters, or none.
fn edit(key: u32, shift: bool) -> Option<&'static str> {
    Some(match key {
        sym::RETURN | sym::KP_ENTER => "\r",
        sym::BACKSPACE => "\u{7f}",
        sym::ISO_LEFT_TAB => "\u{19}",
        sym::TAB | sym::KP_TAB if shift => "\u{19}",
        sym::TAB | sym::KP_TAB => "\t",
        sym::ESCAPE => "\u{1b}",
        _ => return None,
    })
}

/// What Control makes of a character that is no letter, by the rule of the X and Wayland
/// keyboard libraries: `@` to `~` and space lose their high bits, 2 to 8 and `/` have control
/// characters of their own, and any other character stays. Input: the character. Output: what is
/// sent.
fn controlled(typed: char) -> char {
    match typed {
        '@'..='~' | ' ' => char::from(typed as u8 & 0x1f),
        '2' => '\0',
        '3'..='7' => char::from(typed as u8 - b'3' + 0x1b),
        '8' => '\u{7f}',
        '/' => '\u{1f}',
        other => other,
    }
}

/// The input a press types, by the key map every system shares: named and edit keys and letters
/// go through it whole. Any other character is sent as its layout types it, after `controlled`
/// with Control and after an Escape with Alt. Input: the press. Output: the input, or none for a
/// key that sends nothing.
pub fn input(stroke: Stroke) -> Option<Input> {
    let Stroke { key, typed, mods } = stroke;
    let press = |chars| Press {
        chars,
        bare: chars,
        shift: mods.shift,
        option: mods.alt,
        control: mods.control,
    };
    if let Some(key) = named(key) {
        return keymap::named_input(key, &press(""));
    }
    if let Some(chars) = edit(key, mods.shift) {
        return keymap::key_input(&press(chars));
    }
    let typed = typed.filter(|typed| !typed.is_control())?;
    let mut buffer = [0; 4];
    if typed.is_ascii_alphabetic() {
        return keymap::key_input(&press(typed.encode_utf8(&mut buffer)));
    }
    let sent = if mods.control {
        controlled(typed)
    } else {
        typed
    };
    let escape = &b"\x1b"[..usize::from(mods.alt)];
    let bytes = [escape, sent.encode_utf8(&mut buffer).as_bytes()].concat();
    assert!((1..=5).contains(&bytes.len()), "an escape and a character");
    Some(Input::Text(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pane::{ALT, CONTROL, Pane, SHIFT};

    const NONE: Mods = Mods {
        shift: false,
        control: false,
        alt: false,
        desktop: false,
    };
    const SHIFTED: Mods = Mods {
        shift: true,
        ..NONE
    };
    const CTRL: Mods = Mods {
        control: true,
        ..NONE
    };
    const ALTED: Mods = Mods { alt: true, ..NONE };
    const CTRL_SHIFT: Mods = Mods {
        shift: true,
        ..CTRL
    };
    const CTRL_ALT: Mods = Mods { alt: true, ..CTRL };

    const CYRILLIC_ES: u32 = 0x6d3;
    const CYRILLIC_ES_CAPITAL: u32 = 0x6f3;
    const KP_1: u32 = 0xffb1;
    const SHIFT_L: u32 = 0xffe1;
    const DEAD_ACUTE: u32 = 0xfe51;

    fn stroke(key: u32, mods: Mods) -> Stroke {
        let typed = match key {
            CYRILLIC_ES => Some('с'),
            CYRILLIC_ES_CAPITAL => Some('С'),
            KP_1 => Some('1'),
            sym::BACKSPACE => Some('\u{8}'),
            sym::DELETE => Some('\u{7f}'),
            0x20..0x100 => char::from_u32(key),
            _ => None,
        };
        Stroke { key, typed, mods }
    }

    fn text(key: u32, mods: Mods) -> Option<Vec<u8>> {
        match input(stroke(key, mods)) {
            Some(Input::Text(bytes)) => Some(bytes),
            None => None,
            other => panic!("text expected, got {other:?}"),
        }
    }

    fn typed(key: char, mods: Mods) -> Option<Vec<u8>> {
        text(u32::from(key), mods)
    }

    fn some(bytes: &[u8]) -> Option<Vec<u8>> {
        Some(bytes.to_vec())
    }

    #[test]
    fn letters_send_their_text_their_control_byte_or_an_escape_before_them() {
        assert_eq!(typed('a', NONE), some(b"a"));
        assert_eq!(typed('A', SHIFTED), some(b"A"));
        assert_eq!(typed('c', CTRL), some(b"\x03"));
        assert_eq!(typed('a', ALTED), some(b"\x1ba"));
        assert_eq!(typed('a', CTRL_ALT), some(b"\x1b\x01"));
        assert_eq!(typed('X', CTRL_SHIFT), None, "a chord no terminal binds");
    }

    #[test]
    fn other_characters_with_control_follow_the_keyboard_libraries() {
        for (key, sent) in [
            (' ', &b"\0"[..]),
            ('2', b"\0"),
            ('3', b"\x1b"),
            ('7', b"\x1f"),
            ('8', b"\x7f"),
            ('/', b"\x1f"),
            ('[', b"\x1b"),
            ('\\', b"\x1c"),
            (']', b"\x1d"),
            ('^', b"\x1e"),
            ('_', b"\x1f"),
            ('&', b"&"),
            ('1', b"1"),
            ('9', b"9"),
        ] {
            assert_eq!(typed(key, CTRL), some(sent), "{key}");
            assert_eq!(typed(key, CTRL_SHIFT), some(sent), "{key} typed with Shift");
        }
        assert_eq!(typed('/', CTRL_ALT), some(b"\x1b\x1f"));
        assert_eq!(typed('.', ALTED), some(b"\x1b."));
    }

    #[test]
    fn a_layout_other_than_us_types_its_own_characters() {
        assert_eq!(typed('é', NONE), some("é".as_bytes()));
        assert_eq!(typed('é', CTRL), some("é".as_bytes()));
        assert_eq!(typed('é', ALTED), some("\u{1b}é".as_bytes()));
        assert_eq!(text(CYRILLIC_ES, NONE), some("с".as_bytes()));
        assert_eq!(text(CYRILLIC_ES, ALTED), some("\u{1b}с".as_bytes()));
    }

    #[test]
    fn control_reads_a_key_by_the_first_layout_that_types_ascii() {
        let c = u32::from('c');
        assert_eq!(latin(CYRILLIC_ES, CTRL, [CYRILLIC_ES, c]), c);
        assert_eq!(text(c, CTRL), some(b"\x03"));
        let capital = latin(CYRILLIC_ES_CAPITAL, CTRL_SHIFT, [CYRILLIC_ES_CAPITAL, 0x43]);
        assert_eq!(command(stroke(capital, CTRL_SHIFT)), Some(Command::Copy));
        assert_eq!(
            latin(CYRILLIC_ES, CTRL, [0, c]),
            c,
            "a layout with no symbol"
        );
        let alone = [CYRILLIC_ES; 4];
        assert_eq!(latin(CYRILLIC_ES, CTRL, alone), CYRILLIC_ES);
        assert_eq!(latin(sym::UP, CTRL, [sym::UP; 4]), sym::UP);
        for (key, mods) in [(CYRILLIC_ES, NONE), (CYRILLIC_ES, ALTED), (c, CTRL)] {
            let unread = std::iter::from_fn(|| panic!("no other layout is read"));
            assert_eq!(latin(key, mods, unread), key);
        }
    }

    #[test]
    fn the_chords_of_linux_terminals_copy_paste_and_open_the_menu() {
        for (key, mods, asked) in [
            (0x43, CTRL_SHIFT, Some(Command::Copy)),
            (0x63, CTRL_SHIFT, Some(Command::Copy)),
            (0x56, CTRL_SHIFT, Some(Command::Paste)),
            (sym::INSERT, SHIFTED, Some(Command::Paste)),
            (sym::KP_INSERT, SHIFTED, Some(Command::Paste)),
            (sym::MENU, NONE, Some(Command::Menu)),
            (sym::F10, SHIFTED, Some(Command::Menu)),
            (sym::F10, NONE, None),
            (0x63, CTRL, None),
            (0x76, CTRL, None),
            (0x43, SHIFTED, None),
            (sym::INSERT, NONE, None),
            (sym::INSERT, CTRL_SHIFT, None),
            (0x58, CTRL_SHIFT, None),
        ] {
            assert_eq!(command(stroke(key, mods)), asked, "{key:#x} {mods:?}");
        }
        let alt = Mods {
            alt: true,
            ..CTRL_SHIFT
        };
        assert_eq!(command(stroke(0x43, alt)), None);
        for key in [0x61, 0x43, sym::UP, sym::RETURN] {
            let mods = Mods {
                desktop: true,
                ..CTRL_SHIFT
            };
            assert_eq!(command(stroke(key, mods)), Some(Command::Desktop));
        }
    }

    #[test]
    fn enter_backspace_tab_and_escape_match_the_other_systems() {
        for key in [sym::RETURN, sym::KP_ENTER] {
            assert_eq!(text(key, NONE), some(b"\r"));
            assert_eq!(text(key, SHIFTED), some(b"\n"));
            assert_eq!(text(key, ALTED), some(b"\x1b\r"));
        }
        assert_eq!(text(sym::BACKSPACE, NONE), some(b"\x7f"));
        assert_eq!(text(sym::BACKSPACE, CTRL), some(b"\x08"));
        assert_eq!(text(sym::TAB, NONE), some(b"\t"));
        assert_eq!(text(sym::TAB, SHIFTED), some(b"\x1b[Z"));
        assert_eq!(text(sym::ISO_LEFT_TAB, SHIFTED), some(b"\x1b[Z"));
        assert_eq!(text(sym::ESCAPE, NONE), some(b"\x1b"));
    }

    #[test]
    fn named_keys_and_the_keypad_carry_their_modifiers() {
        let key = |key, mods| match input(stroke(key, mods)) {
            Some(Input::Key { key, mods }) => Some((key, mods)),
            None => None,
            other => panic!("a named key expected, got {other:?}"),
        };
        assert_eq!(key(sym::UP, NONE), Some((Named::Up, 0)));
        assert_eq!(key(sym::KP_LEFT, ALTED), Some((Named::Left, ALT)));
        assert_eq!(key(sym::PAGE_DOWN, CTRL), Some((Named::PageDown, CONTROL)));
        assert_eq!(key(sym::DELETE, NONE), Some((Named::Delete, 0)));
        assert_eq!(key(sym::KP_DELETE, NONE), Some((Named::Delete, 0)));
        assert_eq!(key(sym::F1, NONE), Some((Named::F(1), 0)));
        assert_eq!(key(sym::F12, SHIFTED), Some((Named::F(12), SHIFT)));
        assert_eq!(key(sym::INSERT, CTRL), None);
        assert_eq!(text(KP_1, NONE), some(b"1"), "with Num Lock on");
    }

    #[test]
    fn a_key_with_no_character_sends_nothing() {
        for key in [SHIFT_L, DEAD_ACUTE, sym::F12 + 1, 0] {
            assert_eq!(input(stroke(key, NONE)), None, "{key:#x}");
        }
        let control = Stroke {
            typed: Some('\u{9b}'),
            ..stroke(0, NONE)
        };
        assert_eq!(input(control), None, "no control character is typed");
    }

    #[test]
    fn a_program_that_asks_for_application_cursor_keys_gets_them() {
        let mut pane = Pane::new(true);
        assert!(pane.on_attached(20, 4));
        let mut up = |mode: &[u8]| {
            assert!(pane.on_output(mode));
            let pressed = input(stroke(sym::UP, NONE)).expect("a key");
            match pane.apply(pressed) {
                crate::pane::Action::Input { bytes, .. } => bytes,
                other => panic!("bytes expected, got {other:?}"),
            }
        };
        assert_eq!(up(b""), b"\x1b[A");
        assert_eq!(up(b"\x1b[?1h"), b"\x1bOA");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_symbols_are_gdks_own() {
        use gtk::gdk::keys::constants as gdk;
        for (own, theirs) in [
            (sym::ISO_LEFT_TAB, gdk::ISO_Left_Tab),
            (sym::BACKSPACE, gdk::BackSpace),
            (sym::TAB, gdk::Tab),
            (sym::RETURN, gdk::Return),
            (sym::ESCAPE, gdk::Escape),
            (sym::HOME, gdk::Home),
            (sym::LEFT, gdk::Left),
            (sym::UP, gdk::Up),
            (sym::RIGHT, gdk::Right),
            (sym::DOWN, gdk::Down),
            (sym::PAGE_UP, gdk::Page_Up),
            (sym::PAGE_DOWN, gdk::Page_Down),
            (sym::END, gdk::End),
            (sym::INSERT, gdk::Insert),
            (sym::MENU, gdk::Menu),
            (sym::KP_TAB, gdk::KP_Tab),
            (sym::KP_ENTER, gdk::KP_Enter),
            (sym::KP_HOME, gdk::KP_Home),
            (sym::KP_LEFT, gdk::KP_Left),
            (sym::KP_UP, gdk::KP_Up),
            (sym::KP_RIGHT, gdk::KP_Right),
            (sym::KP_DOWN, gdk::KP_Down),
            (sym::KP_PAGE_UP, gdk::KP_Page_Up),
            (sym::KP_PAGE_DOWN, gdk::KP_Page_Down),
            (sym::KP_END, gdk::KP_End),
            (sym::KP_INSERT, gdk::KP_Insert),
            (sym::KP_DELETE, gdk::KP_Delete),
            (sym::F1, gdk::F1),
            (sym::F10, gdk::F10),
            (sym::F12, gdk::F12),
            (sym::DELETE, gdk::Delete),
            (CYRILLIC_ES, gdk::Cyrillic_es),
            (CYRILLIC_ES_CAPITAL, gdk::Cyrillic_ES),
            (KP_1, gdk::KP_1),
            (SHIFT_L, gdk::Shift_L),
            (DEAD_ACUTE, gdk::dead_acute),
        ] {
            assert_eq!(own, *theirs);
        }
    }
}
