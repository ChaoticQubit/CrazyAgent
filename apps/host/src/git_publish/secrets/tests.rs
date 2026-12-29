use std::cell::Cell;
use std::io::{Cursor, Seek as _};

use super::{Pace, hits, in_name, shown};

fn token() -> String {
    ["gh", "p_", "A1b2C3d4E5f6G7h8I9j0"].concat()
}

fn found(bytes: &[u8], settings: bool) -> Vec<(u32, &'static str)> {
    let mut from = Cursor::new(bytes);
    let pace = Pace::new(&|| None);
    let found = hits(&mut from, bytes.len() as u64, settings, &pace).expect("looked through");
    assert_eq!(from.stream_position().expect("a place"), bytes.len() as u64);
    assert!(!found.more);
    found.lines.into_iter().collect()
}

fn units(text: &str, bytes: fn(u16) -> [u8; 2]) -> Vec<u8> {
    text.encode_utf16().flat_map(bytes).collect()
}

#[test]
fn a_key_is_found_in_every_spelling_of_a_text() {
    let text = format!("文\n密钥文{}", token());
    let at_second = [(2, "token")];
    assert_eq!(found(text.as_bytes(), false), at_second);
    for bytes in [u16::to_le_bytes, u16::to_be_bytes] {
        assert!(found(&units(&text, bytes), false).contains(&at_second[0]));
    }
    let odd = [b"\0".as_slice(), &units(&text, u16::to_le_bytes)].concat();
    assert!(found(&odd, false).contains(&at_second[0]));
    let four: Vec<u8> = text
        .chars()
        .flat_map(|c| u32::from(c).to_be_bytes())
        .collect();
    assert!(found(&four, false).contains(&at_second[0]));
    let false_mark = [b"\xff\xfe\n".as_slice(), token().as_bytes()].concat();
    assert_eq!(found(&false_mark, false), at_second);
}

#[test]
fn a_value_is_judged_as_before_on_a_line_of_many_keys() {
    let value = ["Zx9", "Qw8Er7Ty6"].concat();
    let named = [(1, "named_value")];
    for line in [
        format!("password=changeme;token={value}"),
        format!("token:token:token:{value}"),
        format!("a=\"b\" 'api_key' : '{value}'"),
        format!("export DB_PASS={value}"),
        format!("token={value}example\" token=\"{value}"),
    ] {
        assert_eq!(found(line.as_bytes(), true), named, "{line}");
        assert_eq!(found(line.as_bytes(), false), [], "{line}");
    }
    for line in [
        "token=your-token-Here9".to_owned(),
        format!("# token={value}"),
        format!("token={value}example"),
        "token=xxxxxxxxXX00".to_owned(),
        "token:plainwords".to_owned(),
        "token=${SECRET_9}".to_owned(),
    ] {
        assert_eq!(found(line.as_bytes(), true), [], "{line}");
    }
}

#[test]
fn a_long_line_costs_as_many_steps_as_it_has_bytes() {
    let steps = |bytes: &[u8]| {
        let looks = Cell::new(0_usize);
        let give_up = || {
            looks.set(looks.get() + 1);
            None
        };
        let pace = Pace::new(&give_up);
        let mut from = Cursor::new(bytes);
        hits(&mut from, bytes.len() as u64, true, &pace).expect("looked through");
        looks.get()
    };
    for unit in ["token:", "token='", "token=\"token='"] {
        let line = format!("{}example", unit.repeat((8 << 20) / unit.len()));
        let looked = steps(line.as_bytes());
        assert!(looked <= 48, "{unit} {looked}");
    }
}

#[test]
fn a_look_ends_when_the_clock_says_so_even_inside_one_line() {
    let line = "a ".repeat(4 << 20);
    let looks = Cell::new(0);
    let give_up = || {
        looks.set(looks.get() + 1);
        (looks.get() == 3).then_some("over")
    };
    let pace = Pace::new(&give_up);
    let mut from = Cursor::new(line.as_bytes());
    let ended = hits(&mut from, line.len() as u64, false, &pace);
    assert_eq!(ended.err(), Some("over"));
}

#[test]
fn a_name_that_is_a_key_is_shown_without_it() {
    let path = format!("keys/{}.txt", token());
    assert_eq!(in_name(&path), Some("token"));
    assert_eq!(shown(&path), "keys/ghp_***");
    assert_eq!(shown("src/main.rs"), "src/main.rs");
    let block = ["a/-----BEGIN ", "RSA PRIVATE ", "KEY-----"].concat();
    assert_eq!(shown(&block), "a/***");
}
