use super::*;
use crate::theme::{Appearance, Colors, Depth};

fn field(text: &str, multiline: bool) -> TextField {
    let mut field = TextField::new("", 40);
    if multiline {
        field = field.multiline();
    }
    field.set(text);
    field
}

fn state(field: &TextField) -> (&str, usize) {
    (field.value(), field.cursor())
}

#[test]
fn typing_inserts_at_the_cursor_and_counts_characters_not_bytes() {
    let mut edit = field("é漢", false);
    assert_eq!(state(&edit), ("é漢", 2));
    assert!(edit.key(&Key::Left));
    assert!(edit.key(&Key::Char('x')));
    assert_eq!(state(&edit), ("éx漢", 2));
}

#[test]
fn the_arrows_and_the_line_ends_move_without_leaving_the_text() {
    let mut edit = field("abc", false);
    for (key, cursor) in [
        (Key::Right, 3),
        (Key::Home, 0),
        (Key::Left, 0),
        (Key::Right, 1),
        (Key::End, 3),
        (Key::Ctrl('a'), 0),
        (Key::Ctrl('e'), 3),
        (Key::Left, 2),
    ] {
        assert!(edit.key(&key), "{key:?}");
        assert_eq!(state(&edit), ("abc", cursor), "{key:?}");
    }
}

#[test]
fn backspace_and_delete_remove_one_character_and_are_taken_at_the_ends() {
    let mut edit = field("aé漢", false);
    assert!(edit.key(&Key::Delete));
    assert_eq!(state(&edit), ("aé漢", 3));
    assert!(edit.key(&Key::Backspace));
    assert_eq!(state(&edit), ("aé", 2));
    assert!(edit.key(&Key::Home));
    assert!(edit.key(&Key::Backspace));
    assert_eq!(state(&edit), ("aé", 0));
    assert!(edit.key(&Key::Delete));
    assert_eq!(state(&edit), ("é", 0));
}

#[test]
fn ctrl_w_removes_the_word_before_the_cursor_up_to_a_space_or_line_end() {
    for (text, multiline, wanted) in [
        ("one two", false, "one "),
        ("one two   ", false, "one "),
        ("one", false, ""),
        ("", false, ""),
        ("one\ntwo", true, "one\n"),
        ("one\n", true, "one\n"),
    ] {
        let mut edit = field(text, multiline);
        assert!(edit.key(&Key::Ctrl('w')));
        assert_eq!(state(&edit), (wanted, wanted.chars().count()), "{text:?}");
    }
    let mut edit = field("aa bb cc", false);
    edit.key(&Key::Left);
    edit.key(&Key::Left);
    edit.key(&Key::Left);
    assert!(edit.key(&Key::Ctrl('w')));
    assert_eq!(state(&edit), ("aa  cc", 3));
}

#[test]
fn ctrl_u_empties_the_field() {
    let mut edit = field("abc", false);
    assert!(edit.key(&Key::Ctrl('u')));
    assert_eq!(state(&edit), ("", 0));
}

#[test]
fn only_a_multi_line_field_takes_new_lines_and_no_field_takes_controls() {
    let pasted = "a\r\n\tb\u{1b}[31m\u{7}";
    let mut single = field("", false);
    assert!(single.key(&Key::Paste(pasted.to_owned())));
    assert_eq!(state(&single), ("ab[31m", 6));
    assert!(!single.key(&Key::Ctrl('j')));
    assert!(single.key(&Key::Char('\n')));
    assert_eq!(state(&single), ("ab[31m", 6));
    let mut many = field("", true);
    many.key(&Key::Paste(pasted.to_owned()));
    assert!(many.key(&Key::Ctrl('j')));
    assert_eq!(state(&many), ("a\nb[31m\n", 8));
}

#[test]
fn a_full_field_takes_no_more() {
    let mut edit = TextField::new("", 3);
    edit.set("abcdef");
    assert_eq!(state(&edit), ("abc", 3));
    assert!(edit.key(&Key::Char('x')));
    assert!(edit.key(&Key::Paste("yz".to_owned())));
    assert_eq!(state(&edit), ("abc", 3));
}

#[test]
fn keys_that_leave_a_field_are_not_taken() {
    let mut edit = field("abc", true);
    for key in [
        Key::Enter,
        Key::Tab,
        Key::BackTab,
        Key::Esc,
        Key::Up,
        Key::Down,
        Key::PageUp,
        Key::PageDown,
        Key::ShiftLeft,
        Key::ShiftRight,
        Key::Ctrl('k'),
    ] {
        assert!(!edit.key(&key), "{key:?}");
    }
    assert_eq!(state(&edit), ("abc", 3));
}

#[test]
fn debug_output_counts_the_text_and_never_shows_it() {
    let shown = format!("{:?}", field("hunter2", false));
    assert!(shown.contains("chars: 7"), "{shown}");
    assert!(!shown.contains("hunter"), "{shown}");
}

#[test]
fn wiping_leaves_a_text_empty() {
    let mut secret = "sk-secret".to_owned();
    wipe(&mut secret);
    assert_eq!(secret, "");
}

#[test]
fn buttons_mark_the_focused_one_by_shape_and_style() {
    let theme = Theme::new(Depth::NoColor, Colors::Dark, Appearance::Dark);
    let drawn = buttons(&["Save", "Drop"], Some(0), &theme);
    assert_eq!(drawn.to_string(), "[> Save ]   [ Drop ]");
    assert_eq!(drawn.spans[0].style, theme.selection);
    assert_eq!(drawn.spans[2].style, Default::default());
    assert_eq!(buttons(&["Save"], None, &theme).to_string(), "[ Save ]");
    assert_eq!(buttons(&["Save"], Some(4), &theme).to_string(), "[ Save ]");
    assert_eq!(buttons(&[], Some(0), &theme), Line::default());
}

#[test]
fn choices_show_their_state_before_the_label() {
    assert_eq!(radio(true, "Dark"), "(*) Dark");
    assert_eq!(radio(false, "Dark"), "( ) Dark");
    assert_eq!(checkbox(true, "Dark"), "[x] Dark");
    assert_eq!(checkbox(false, "Dark"), "[ ] Dark");
}
