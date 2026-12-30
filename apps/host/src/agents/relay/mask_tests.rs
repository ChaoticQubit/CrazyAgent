use super::mask::Mask;
use kernel_security::secret::SecretString;

const KEYS: [&str; 4] = [
    "c2VjcmV0/a2V5+bWF0ZXJpYWw=",
    "k3y&with<html>signs-01234",
    r#"pk/a"b\c+canary-4711"#,
    "sp{[|]}^_`~!@#$%()*,.:;?'-",
];

type Way = (&'static str, fn(char) -> String);

fn raw(c: char) -> String {
    c.to_string()
}

fn json_short(c: char) -> String {
    match c {
        '"' | '\\' | '/' => format!("\\{c}"),
        _ => raw(c),
    }
}

fn units(c: char) -> Vec<u16> {
    c.encode_utf16(&mut [0; 2]).to_vec()
}

fn json_all(c: char) -> String {
    units(c)
        .iter()
        .map(|unit| format!("\\u{unit:04x}"))
        .collect()
}

fn json_all_capital(c: char) -> String {
    units(c)
        .iter()
        .map(|unit| format!("\\u{unit:04X}"))
        .collect()
}

fn json_gson(c: char) -> String {
    match "<>&='".contains(c) {
        true => json_all(c),
        false => json_short(c),
    }
}

fn percent_all(c: char) -> String {
    raw(c).bytes().map(|byte| format!("%{byte:02X}")).collect()
}

fn percent_slash_kept(c: char) -> String {
    match c.is_ascii_alphanumeric() || "-._~/".contains(c) {
        true => raw(c),
        false => percent_all(c),
    }
}

fn percent_small(c: char) -> String {
    match c.is_ascii_alphanumeric() {
        true => raw(c),
        false => percent_all(c).to_ascii_lowercase(),
    }
}

fn html_named(c: char) -> String {
    let names = [
        ('!', "excl"),
        ('"', "quot"),
        ('#', "num"),
        ('$', "dollar"),
        ('%', "percnt"),
        ('&', "amp"),
        ('\'', "apos"),
        ('(', "lpar"),
        (')', "rpar"),
        ('*', "midast"),
        ('+', "plus"),
        (',', "comma"),
        ('.', "period"),
        ('/', "sol"),
        (':', "colon"),
        (';', "semi"),
        ('<', "lt"),
        ('=', "equals"),
        ('>', "GT"),
        ('?', "quest"),
        ('@', "commat"),
        ('[', "lbrack"),
        ('\\', "bsol"),
        (']', "rsqb"),
        ('^', "Hat"),
        ('_', "UnderBar"),
        ('`', "DiacriticalGrave"),
        ('{', "lcub"),
        ('|', "VerticalLine"),
        ('}', "rbrace"),
    ];
    let name = names.iter().find(|(of, _)| *of == c);
    name.map_or_else(|| raw(c), |(_, name)| format!("&{name};"))
}

fn html_decimal(c: char) -> String {
    format!("&#{};", u32::from(c))
}

fn html_hex(c: char) -> String {
    format!("&#x{:X};", u32::from(c))
}

fn html_hex_padded(c: char) -> String {
    format!("&#X{:06x};", u32::from(c))
}

const WAYS: [Way; 12] = [
    ("raw", raw),
    ("json short", json_short),
    ("json all", json_all),
    ("json all capital", json_all_capital),
    ("json gson", json_gson),
    ("percent all", percent_all),
    ("percent slash kept", percent_slash_kept),
    ("percent small", percent_small),
    ("html named", html_named),
    ("html decimal", html_decimal),
    ("html hex", html_hex),
    ("html hex padded", html_hex_padded),
];

fn mask(key: &str) -> Mask {
    let key = SecretString::new(key.as_bytes().to_vec()).expect("a key");
    Mask::of([key].iter()).expect("a mask")
}

fn poured(mask: &Mask, body: &str) -> String {
    let mut out = Vec::new();
    mask.pour(&mut body.as_bytes(), &mut out, usize::MAX);
    String::from_utf8(out).expect("text")
}

fn covered(mask: &Mask, written: &str) -> bool {
    let body = format!("{{\"got\":\"{written}\"}}\n");
    poured(mask, &body) == format!("{{\"got\":\"{}\"}}\n", "*".repeat(written.len()))
}

#[test]
fn a_key_is_covered_however_each_of_its_characters_is_written() {
    let mut missed = Vec::new();
    for key in KEYS {
        let mask = mask(key);
        for (name, way) in WAYS {
            let written: String = key.chars().map(way).collect();
            if !covered(&mask, &written) {
                missed.push(format!("{name}: {written}"));
            }
        }
        for from in 0..WAYS.len() {
            let mixed = key.chars().enumerate();
            let written: String = mixed
                .map(|(at, c)| (WAYS[(from + at) % WAYS.len()].1)(c))
                .collect();
            if !covered(&mask, &written) {
                missed.push(format!("mixed from {from}: {written}"));
            }
        }
    }
    assert!(missed.is_empty(), "{missed:#?}");
}

#[test]
fn a_reply_that_holds_no_key_is_passed_on_as_it_is() {
    let mask = mask(KEYS[1]);
    let body = "k3y&with<html>signs-0123 \\u006b3y %6B3 &#107;3y && \\\\ %%\nk3y&amp\n";
    assert_eq!(poured(&mask, body), body);
}

#[test]
fn keys_of_the_characters_escapes_begin_with_are_covered_whole() {
    for key in [
        "\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\",
        "%25%25%25%25%25%25",
        "&amp;&amp;&amp;&amp;",
    ] {
        let mask = mask(key);
        for (name, way) in WAYS {
            let written: String = key.chars().map(way).collect();
            assert!(covered(&mask, &written), "{key} {name}");
        }
    }
}

#[test]
fn no_part_of_a_key_cut_by_the_reply_limit_is_passed_on() {
    let mask = mask(KEYS[1]);
    let written: String = KEYS[1].chars().map(html_named).collect();
    for before in [4, 70_000] {
        for (key, cut) in [(KEYS[1], 1), (KEYS[1], 20), (written.as_str(), 30)] {
            let body = format!("{}{key}tail", "x".repeat(before));
            let mut out = Vec::new();
            mask.pour(&mut body.as_bytes(), &mut out, before + cut);
            assert_eq!(out.len(), before + cut);
            assert!(out.ends_with("*".repeat(cut).as_bytes()), "{before} {cut}");
        }
    }
}

/// A text written inside a JSON string, once for each level.
fn nested(mut text: String, levels: usize) -> String {
    for _ in 0..levels {
        let quoted = serde_json::to_string(&text).expect("a JSON string");
        text = quoted[1..quoted.len() - 1].to_owned();
    }
    text
}

#[test]
fn a_key_echoed_in_json_inside_json_is_covered() {
    let inner = [
        ("raw", raw as fn(char) -> String),
        ("json short", json_short),
        ("json all", json_all),
        ("json gson", json_gson),
    ];
    let mut missed = Vec::new();
    for key in KEYS {
        let mask = mask(key);
        for (name, way) in inner {
            let once: String = key.chars().map(way).collect();
            for levels in 1..=2 {
                let written = nested(once.clone(), levels);
                if !covered(&mask, &written) {
                    missed.push(format!("{levels} {name}: {written}"));
                }
                let body = format!("data: {written}\n");
                let mut out = Vec::new();
                mask.pour(&mut Single(body.as_bytes()), &mut out, usize::MAX);
                assert_eq!(out, poured(&mask, &body).into_bytes(), "{written}");
            }
        }
    }
    assert!(missed.is_empty(), "{missed:#?}");
}

#[test]
fn a_key_numbered_with_more_zeros_than_any_character_needs_is_covered() {
    let numbers: [fn(char) -> String; 2] = [
        |c| format!("&#{:09};", u32::from(c)),
        |c| format!("&#x{:040X};", u32::from(c)),
    ];
    let mask = mask(KEYS[0]);
    for number in numbers {
        let written: String = KEYS[0].chars().map(number).collect();
        let out = poured(&mask, &format!("data: {written} &#38;\n"));
        assert!(!out.contains("00"), "{out}");
        assert!(
            out.starts_with("data: ") && out.ends_with(" &#38;\n"),
            "{out}"
        );
    }
}

#[test]
fn a_run_of_backslashes_longer_than_any_escape_takes_is_passed_on() {
    let mask = mask(KEYS[0]);
    let body = format!("c2VjcmV0{}/a2V5+bWF0ZXJpYWw=\n", "\\".repeat(9));
    assert_eq!(poured(&mask, &body), body);
}

struct Single<'a>(&'a [u8]);

impl std::io::Read for Single<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let count = self.0.len().min(1);
        buffer[..count].copy_from_slice(&self.0[..count]);
        self.0 = &self.0[count..];
        Ok(count)
    }
}

#[test]
fn an_escaped_key_is_covered_when_it_arrives_a_byte_at_a_time() {
    let mask = mask(KEYS[0]);
    let written: String = KEYS[0].chars().map(json_all).collect();
    let body = format!("data: {written}\n\ndata: {written}");
    let mut out = Vec::new();
    mask.pour(&mut Single(body.as_bytes()), &mut out, usize::MAX);
    assert_eq!(
        String::from_utf8(out).expect("text"),
        body.replace(&written, &"*".repeat(written.len()))
    );
}

#[test]
fn an_escaped_key_is_covered_wherever_a_line_too_long_to_wait_for_is_cut() {
    let mask = mask(KEYS[0]);
    let written: String = KEYS[0].chars().map(html_hex_padded).collect();
    for before in (65_300..65_900).step_by(7).chain(81_700..82_100) {
        let body = format!("{}{written}{}", "x".repeat(before), "y".repeat(90_000));
        let expected = body.replace(&written, &"*".repeat(written.len()));
        assert!(poured(&mask, &body) == expected, "{before}");
    }
}

#[test]
fn matches_that_overlap_along_a_line_too_long_to_wait_for_are_all_covered() {
    let mask = mask("abababababababab");
    let body = format!("{}\n", "ab".repeat(100_000));
    let mut most = 0;
    let mut out = Vec::new();
    let mut counted = Counted(&mut out, &mut most);
    mask.pour(&mut body.as_bytes(), &mut counted, usize::MAX);
    assert_eq!(out, format!("{}\n", "*".repeat(200_000)).into_bytes());
    assert!(most <= 96 * 1024, "{most}");
}

struct Counted<'a>(&'a mut Vec<u8>, &'a mut usize);

impl std::io::Write for Counted<'_> {
    fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
        *self.1 = (*self.1).max(buffer.len());
        self.0.write(buffer)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
