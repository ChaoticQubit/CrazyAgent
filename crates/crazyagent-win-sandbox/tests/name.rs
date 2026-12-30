use crazyagent_win_sandbox::name;

/// V244-N6-W1-SEC-L1 (#751, QUESTION-1510): the one name rule refuses, on every system, an
/// empty name, `.`, `..`, a separator, a colon, NUL and other controls, Windows' other
/// invalid characters, a trailing dot or space, every device name with or without an
/// extension in any case, and a name over 255 UTF-16 units, while a space inside a name, a
/// non-ASCII letter and a 255-unit name pass.
#[test]
fn the_name_rule_refuses_every_unsafe_spelling_and_keeps_plain_ones() {
    let long = "a".repeat(256);
    let refused = [
        "",
        ".",
        "..",
        "a/b",
        "a\\b",
        "a:b",
        "x::$DATA",
        "a\0b",
        "a\u{1}b",
        "a\u{7f}b",
        "a\u{9f}b",
        "a<b",
        "a>b",
        "a\"b",
        "a|b",
        "a?b",
        "a*b",
        "a.",
        "a ",
        "CON",
        "con.txt",
        "Prn",
        "AUX.json",
        "nul",
        "COM1",
        "com0.log",
        "LPT9",
        "COM\u{b9}",
        "lpt\u{b2}.txt",
        "CONIN$",
        "conout$",
        "CON .txt",
        long.as_str(),
    ];
    for text in refused {
        assert!(name::refused(text), "{text:?}");
    }
    let widest = "a".repeat(255);
    let widest_units = "\u{e9}".repeat(255);
    for text in [
        "a b",
        "skill-\u{fc}.md",
        "COM10",
        "console",
        "nul-free",
        "a.b",
        widest.as_str(),
        widest_units.as_str(),
    ] {
        assert!(!name::refused(text), "{text:?}");
    }
}

#[test]
fn a_name_in_another_case_is_the_same_and_a_short_one_is_not() {
    let same = |one: &str, other: &str| {
        let units = |text: &str| text.encode_utf16().collect::<Vec<_>>();
        name::same_in_any_case(&units(one), &units(other))
    };
    for (one, other) in [
        ("README.md", "readme.MD"),
        ("\u{c4}rger", "\u{e4}RGER"),
        ("\u{1f980}", "\u{1f980}"),
        ("stra\u{df}e", "STRA\u{df}E"),
    ] {
        assert!(same(one, other), "{one} {other}");
    }
    for (one, other) in [
        ("PROGRA~1", "Program Files"),
        ("LONGNA~1.TXT", "longname1.txt"),
        ("stra\u{df}e", "STRASSE"),
        ("a", "\u{e4}"),
        ("a", ""),
    ] {
        assert!(!same(one, other), "{one} {other}");
    }
}

/// The bytes a reparse point holds. Inputs: its tag, the bytes between the four offsets and the
/// names, the target and how long the bytes say it is.
fn reparse(tag: u32, between: usize, target: &str, length: u16) -> Vec<u8> {
    let mut data = tag.to_le_bytes().to_vec();
    data.extend([0; 4]);
    data.extend([0, 0]);
    data.extend(length.to_le_bytes());
    data.extend(vec![0; 4 + between]);
    data.extend(target.encode_utf16().flat_map(u16::to_le_bytes));
    data
}

#[test]
fn a_links_target_is_read_from_its_bytes_and_broken_bytes_give_none() {
    let text = |data: &[u8]| name::link_target(data).map(|units| String::from_utf16_lossy(&units));
    let junction = reparse(0xa000_0003, 0, r"\??\C:\a", 16);
    assert_eq!(text(&junction).as_deref(), Some(r"\??\C:\a"));
    let link = reparse(0xa000_000c, 4, r"..\b", 8);
    assert_eq!(text(&link).as_deref(), Some(r"..\b"));
    let cloud = reparse(0x9000_001a, 0, "x", 2);
    let past = reparse(0xa000_0003, 0, "x", 200);
    let odd = reparse(0xa000_0003, 0, "xy", 3);
    let none = reparse(0xa000_0003, 0, "x", 0);
    for data in [
        &cloud,
        &past,
        &odd,
        &none,
        &junction[..12].to_vec(),
        &vec![],
    ] {
        assert_eq!(name::link_target(data), None, "{data:?}");
    }
}
