#[path = "left_access/told.rs"]
mod told;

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

/// The parts a link leads to are told for every whole path Windows follows and for one from the link on; what
/// could be read in another way leads nowhere.
#[test]
fn a_link_is_told_in_the_parts_it_leads_through() {
    const JUNCTION: u32 = 0xa000_0003;
    const LINK: u32 = 0xa000_000c;
    let units = |names: &[&str]| -> Vec<Vec<u16>> {
        names
            .iter()
            .map(|name| name.encode_utf16().collect())
            .collect()
    };
    let bytes = |tag: u32, relative: bool, target: &str| {
        let length = u16::try_from(2 * target.encode_utf16().count()).unwrap();
        let mut data = reparse(tag, if tag == LINK { 4 } else { 0 }, target, length);
        if relative {
            data[16] = 1;
        }
        data
    };
    let volume = r"Volume{0b1c-22}";
    for (target, top, names) in [
        (r"\??\C:\a\b c", "C:", &["a", "b c"][..]),
        (r"\??\d:\a\", "d:", &["a"]),
        (r"\??\C:\", "C:", &[]),
        (&format!(r"\??\{volume}\"), &format!(r"\\?\{volume}"), &[]),
        (
            &format!(r"\??\{volume}\x"),
            &format!(r"\\?\{volume}"),
            &["x"],
        ),
        (r"\??\UNC\host\share\a", r"\\?\UNC\host\share", &["a"]),
        (r"\??\unc\host\share", r"\\?\unc\host\share", &[]),
    ] {
        for tag in [JUNCTION, LINK] {
            let wanted = name::Leads::Whole {
                top: top.into(),
                names: units(names),
                junction: tag == JUNCTION,
            };
            assert_eq!(
                name::leads(&bytes(tag, false, target)),
                Some(wanted),
                "{target}"
            );
        }
    }
    for (target, from_top, names) in [
        (r"..\b", false, &["..", "b"][..]),
        (r".\a\..\b\", false, &["a", "..", "b"]),
        (r"\a\b", true, &["a", "b"]),
        (".", false, &[]),
    ] {
        let wanted = name::Leads::Beside {
            from_top,
            names: units(names),
        };
        assert_eq!(
            name::leads(&bytes(LINK, true, target)),
            Some(wanted),
            "{target}"
        );
    }
    for target in [
        r"C:\a",
        r"\??\C:",
        r"\??\C:\a\..\b",
        r"\??\C:\a\\b",
        r"\??\C:\a/b",
        r"\??\C:\a:b",
        r"\??\GLOBALROOT\Device\x",
        r"\??\UNC\host",
        r"\??\UNC\..\share\a",
        r"\??\Volume{1",
        r"\Device\Mup\x",
        r"\??\",
    ] {
        assert_eq!(
            name::leads(&bytes(JUNCTION, false, target)),
            None,
            "{target}"
        );
    }
    for target in [r"\\host\share", "C:a", r"a\\b", r"\..\a"] {
        assert_eq!(name::leads(&bytes(LINK, true, target)), None, "{target}");
    }
    assert_eq!(name::leads(&bytes(0x9000_001a, false, r"\??\C:\a")), None);
}
