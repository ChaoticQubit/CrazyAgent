use super::*;

fn texts(lines: &[MdLine]) -> Vec<String> {
    lines.iter().map(line_text).collect()
}

#[test]
fn headings_lists_links_and_code_render_as_the_design_shows() {
    let report = "# Market research: Tidepool\n\nOcean labs and port authorities watch buoy data through vendor portals that refresh slowly and alert poorly. Most want one live view across vendors.\n\n## Who pays\n- University ocean labs, mostly grant funded\n* Port and harbor authorities\n\n## Sources\n1. [NOAA National Data Buoy Center](https://www.ndbc.noaa.gov)\n2. See https://coastwatch.pfeg.noaa.gov/erddap for **live** data and `erddap` exports.\n\n---\n";
    let lines = render(report, 76);
    assert_eq!(
        texts(&lines),
        [
            "Market research: Tidepool",
            "",
            "Ocean labs and port authorities watch buoy data through vendor portals that",
            "refresh slowly and alert poorly. Most want one live view across vendors.",
            "",
            "Who pays",
            "- University ocean labs, mostly grant funded",
            "- Port and harbor authorities",
            "",
            "Sources",
            "1. NOAA National Data Buoy Center  https://www.ndbc.noaa.gov",
            "2. See https://coastwatch.pfeg.noaa.gov/erddap for live data and erddap",
            "   exports.",
            "",
            &"\u{2500}".repeat(76),
        ]
    );
    assert_eq!(
        lines[0],
        [("Market research: Tidepool".into(), Role::Heading)]
    );
    assert_eq!(
        lines[10],
        [
            ("1. NOAA National Data Buoy Center  ".into(), Role::Plain),
            ("https://www.ndbc.noaa.gov".into(), Role::Link)
        ]
    );
    assert!(lines[11].contains(&("live".into(), Role::Bold)));
    assert!(lines[11].contains(&("erddap".into(), Role::Code)));
    assert!(lines[11].contains(&("https://coastwatch.pfeg.noaa.gov/erddap".into(), Role::Link)));
}

#[test]
fn terminal_escapes_and_control_characters_never_reach_the_screen() {
    let hostile = "\u{1b}[2J\u{1b}[31mRed\u{1b}[0m text\u{7}\u{0}\u{8}\r\n\u{1b}]52;c;cGF5bG9hZA==\u{7}clip\u{1b}]8;;https://x\u{1b}\\link\u{9b}31m\u{202e}evil\ttab";
    let lines = render(hostile, 40);
    assert_eq!(texts(&lines), ["Red text", "cliplink31m\\u202eevil    tab"]);
    for line in &lines {
        for (text, _) in line {
            assert!(text.chars().all(|c| !c.is_control()), "{text:?}");
        }
    }
    assert_eq!(sanitize("a\u{1b}"), "a");
    assert_eq!(sanitize("\u{1b}Xb"), "b");
}

#[test]
fn hidden_and_reordering_characters_show_as_escapes() {
    assert_eq!(
        sanitize("Plain\u{200b} text\u{e0041}\u{e0042} and \u{202e}evil\u{2028}end"),
        "Plain\\u200b text\\u{e0041}\\u{e0042} and \\u202eevil\\u2028end"
    );
    assert_eq!(
        sanitize("Thumbs \u{1f44d}\u{fe0f} up"),
        "Thumbs \u{1f44d}\u{fe0f} up"
    );
    assert_eq!(
        sanitize("\u{1f469}\u{200d}\u{1f4bb} codes"),
        "\u{1f469}\u{200d}\u{1f4bb} codes"
    );
    assert_eq!(
        texts(&render("Saved \u{2060}text", 40)),
        ["Saved \\u2060text"]
    );
}

#[test]
fn very_long_lines_and_words_wrap_inside_the_width() {
    let word = "x".repeat(200);
    let lines = render(&format!("- {word} tail"), 40);
    assert!(lines.iter().all(|line| line_width(line) <= 40));
    assert_eq!(
        texts(&lines).concat().replace([' ', '-'], ""),
        format!("{word}tail")
    );
    assert!(texts(&lines)[1].starts_with("  x"));
    let long = "word ".repeat(5000);
    let lines = render(&long, 76);
    assert!(lines.len() > 300);
    assert!(lines.iter().all(|line| line_width(line) <= 76));
    let wide = "\u{6f22}".repeat(50);
    let lines = render(&wide, 9);
    assert!(lines.iter().all(|line| line_width(line) <= 9));
    assert_eq!(lines.iter().map(line_width).sum::<usize>(), 100);
    assert_eq!(render("", 40), Vec::<MdLine>::new());
    assert_eq!(texts(&render("a", 1)), ["a"]);
}

#[test]
fn fenced_code_quotes_and_nested_lists_keep_their_shape() {
    let lines = render(
        "Intro\n```\nfn main() {}\n```\n> quoted words\n- top\n  - nested\n3) third\n#not heading\n####### seven",
        40,
    );
    assert_eq!(
        texts(&lines),
        [
            "Intro",
            "fn main() {}",
            "\u{2502} quoted words",
            "- top",
            "  - nested",
            "3. third",
            "#not heading",
            "####### seven"
        ]
    );
    assert_eq!(lines[1], [("fn main() {}".into(), Role::Code)]);
    assert_eq!(lines[2], [("\u{2502} quoted words".into(), Role::Muted)]);
    assert_eq!(
        texts(&render("snake_case_name and *em* here", 40)),
        ["snake_case_name and em here"]
    );
    assert!(render("*em*", 40)[0].contains(&("em".into(), Role::Italic)));
}

#[test]
fn a_fence_closes_only_on_its_own_marker_at_least_as_long() {
    let lines = render("````\nouter\n```\n~~~\ninner\n`````  \nplain", 40);
    assert_eq!(texts(&lines), ["outer", "```", "~~~", "inner", "plain"]);
    for line in &lines[..4] {
        assert!(
            line.iter().all(|(_, role)| *role == Role::Code),
            "{lines:?}"
        );
    }
    assert_eq!(lines[4], [("plain".into(), Role::Plain)]);
}

#[test]
fn a_fence_opens_and_closes_only_at_three_spaces_of_indent_or_less() {
    let lines = render("   ~~~\ncode\n    ~~~\nstill\n   ~~~\n    ~~~\nplain", 40);
    assert_eq!(texts(&lines), ["code", "    ~~~", "still", "~~~", "plain"]);
    for line in &lines[..3] {
        assert!(
            line.iter().all(|(_, role)| *role == Role::Code),
            "{lines:?}"
        );
    }
    assert_eq!(lines[3], [("~~~".into(), Role::Plain)]);
    assert_eq!(lines[4], [("plain".into(), Role::Plain)]);
    assert_eq!(texts(&render("\u{a0}~~~\nx", 40)), ["~~~", "x"]);
}

#[test]
fn a_code_span_closes_only_on_a_backtick_run_of_its_own_length() {
    assert_eq!(texts(&render("`a``b`", 40)), ["a``b"]);
    assert_eq!(render("`a``b`", 40)[0], [("a``b".into(), Role::Code)]);
    let lines = render("    ```\nx", 40);
    assert_eq!(texts(&lines), ["```", "x"]);
    assert_eq!(lines[0], [("```".into(), Role::Plain)]);
    assert_eq!(
        render("x ``` y `z`", 40)[0],
        [("x ``` y ".into(), Role::Plain), ("z".into(), Role::Code)]
    );
    assert_eq!(render("` `` `", 40)[0], [("``".into(), Role::Code)]);
    assert_eq!(render("`  `", 40)[0], [("  ".into(), Role::Code)]);
    let mut ticks = String::new();
    for run in (1..=1500).rev() {
        if ticks.len() + run + 1 > ui::MARKDOWN_BYTES_MAX {
            break;
        }
        ticks.push_str(&"`".repeat(run));
        ticks.push(' ');
    }
    let drawn = inline(&ticks, Role::Plain);
    assert_eq!(drawn.len(), ticks.chars().count());
    assert!(
        drawn
            .iter()
            .all(|(c, role)| *role == Role::Plain && (*c == '`' || *c == ' '))
    );
}

#[test]
fn a_code_span_binds_before_emphasis_and_link_brackets() {
    let line = |text: &str| render(text, 80).remove(0);
    let piece = |text: &str, role: Role| (text.to_owned(), role);
    assert_eq!(
        line("*a`*`b*"),
        [
            piece("a", Role::Italic),
            piece("*", Role::Code),
            piece("b", Role::Italic)
        ]
    );
    assert_eq!(
        line("**a`**`b**"),
        [
            piece("a", Role::Bold),
            piece("**", Role::Code),
            piece("b", Role::Bold)
        ]
    );
    assert_eq!(
        line("[a](https://x.dev/`) *b* `c`"),
        [
            piece("a  ", Role::Plain),
            piece("https://x.dev/`", Role::Link),
            piece(" ", Role::Plain),
            piece("b", Role::Italic),
            piece(" ", Role::Plain),
            piece("c", Role::Code)
        ]
    );
    assert_eq!(
        line("[not a `link](/foo`)"),
        [
            piece("[not a ", Role::Plain),
            piece("link](/foo", Role::Code),
            piece(")", Role::Plain)
        ]
    );
    assert_eq!(
        line("[a`]`b](https://x.dev/)"),
        [
            piece("a", Role::Plain),
            piece("]", Role::Code),
            piece("b  ", Role::Plain),
            piece("https://x.dev/", Role::Link)
        ]
    );
}

#[test]
fn a_bare_link_is_read_whole_and_the_links_after_it_still_draw() {
    let line = |text: &str| render(text, 80).remove(0);
    let piece = |text: &str, role: Role| (text.to_owned(), role);
    assert_eq!(
        line("https://x.dev/` [a](https://y.dev/) `c`"),
        [
            piece("https://x.dev/`", Role::Link),
            piece(" a  ", Role::Plain),
            piece("https://y.dev/", Role::Link),
            piece(" ", Role::Plain),
            piece("c", Role::Code)
        ]
    );
    assert_eq!(
        line("see https://x.dev/`a`b end"),
        [
            piece("see ", Role::Plain),
            piece("https://x.dev/`a`b", Role::Link),
            piece(" end", Role::Plain)
        ]
    );
    assert_eq!(
        line("[see https://a.dev/](https://b.dev/)"),
        [
            piece("see https://a.dev/  ", Role::Plain),
            piece("https://b.dev/", Role::Link)
        ]
    );
    assert_eq!(
        line("[x https://x.dev/` [a](https://y.dev/) `c`"),
        [
            piece("[x https://x.dev/", Role::Plain),
            piece("[a](https://y.dev/)", Role::Code),
            piece("c`", Role::Plain)
        ]
    );
}

#[test]
fn a_backslash_escape_draws_its_punctuation_and_opens_nothing() {
    let line = |text: &str| render(text, 80).remove(0);
    let piece = |text: &str, role: Role| (text.to_owned(), role);
    assert_eq!(
        line("\\[a](https://x.dev/)"),
        [
            piece("[a](", Role::Plain),
            piece("https://x.dev/", Role::Link),
            piece(")", Role::Plain)
        ]
    );
    assert_eq!(line("\\`a` b"), [piece("`a` b", Role::Plain)]);
    assert_eq!(line("\\*a\\* and \\\\"), [piece("*a* and \\", Role::Plain)]);
    assert_eq!(line("\\<ab:c>"), [piece("<ab:c>", Role::Plain)]);
    assert_eq!(
        line("\\\\`a`"),
        [piece("\\", Role::Plain), piece("a", Role::Code)]
    );
    assert_eq!(
        texts(&render("\\# x\n\\- x\n1\\. x\n\\> x", 40)),
        ["# x", "- x", "1. x", "> x"]
    );
}

#[test]
fn a_backslash_before_other_text_or_inside_a_code_span_stays_as_written() {
    let line = |text: &str| render(text, 80).remove(0);
    let piece = |text: &str, role: Role| (text.to_owned(), role);
    assert_eq!(
        line("C:\\Users\\x \\1 \\\u{e9} a\\"),
        [piece("C:\\Users\\x \\1 \\\u{e9} a\\", Role::Plain)]
    );
    assert_eq!(
        line("`a\\`b`"),
        [piece("a\\", Role::Code), piece("b`", Role::Plain)]
    );
}

#[test]
fn an_angle_autolink_draws_its_uri_as_a_link_and_binds_before_brackets() {
    let line = |text: &str| render(text, 80).remove(0);
    let piece = |text: &str, role: Role| (text.to_owned(), role);
    assert_eq!(
        line("<https://a.dev/`> [b](https://c.dev/)"),
        [
            piece("https://a.dev/`", Role::Link),
            piece(" b  ", Role::Plain),
            piece("https://c.dev/", Role::Link)
        ]
    );
    assert_eq!(
        line("[a<https://x.dev/?q=](uri)>"),
        [
            piece("[a", Role::Plain),
            piece("https://x.dev/?q=](uri)", Role::Link)
        ]
    );
    assert_eq!(
        line("[a <https://x.dev/]> b](https://y.dev/)"),
        [
            piece("a https://x.dev/] b  ", Role::Plain),
            piece("https://y.dev/", Role::Link)
        ]
    );
    assert_eq!(
        line("see <ab:c> end"),
        [
            piece("see ", Role::Plain),
            piece("ab:c", Role::Link),
            piece(" end", Role::Plain)
        ]
    );
    assert_eq!(
        line("<https://a.dev/<b>"),
        [
            piece("<", Role::Plain),
            piece("https://a.dev/", Role::Link),
            piece("<b>", Role::Plain)
        ]
    );
}

#[test]
fn an_angle_bracket_that_opens_no_autolink_stays_as_written() {
    let line = |text: &str| render(text, 80).remove(0);
    let piece = |text: &str, role: Role| (text.to_owned(), role);
    assert_eq!(
        line("<a b> <x:y> <ab:c d>"),
        [piece("<a b> <x:y> <ab:c d>", Role::Plain)]
    );
    assert_eq!(
        line("`<https://a.dev/>`"),
        [piece("<https://a.dev/>", Role::Code)]
    );
    assert_eq!(
        line("[a <https://x.dev/> b](https://y.dev/)"),
        [
            piece("a https://x.dev/ b  ", Role::Plain),
            piece("https://y.dev/", Role::Link)
        ]
    );
}

#[test]
fn a_bare_link_reads_its_scheme_in_any_case_and_starts_after_no_letter() {
    let line = |text: &str| render(text, 80).remove(0);
    let piece = |text: &str, role: Role| (text.to_owned(), role);
    assert_eq!(
        line("see HTTPS://a.dev/x end"),
        [
            piece("see ", Role::Plain),
            piece("HTTPS://a.dev/x", Role::Link),
            piece(" end", Role::Plain)
        ]
    );
    assert_eq!(line("Http://a.dev"), [piece("Http://a.dev", Role::Link)]);
    assert_eq!(line("ftp://a.dev/f"), [piece("ftp://a.dev/f", Role::Link)]);
    assert_eq!(
        line("xhttps://a.dev/"),
        [piece("xhttps://a.dev/", Role::Plain)]
    );
    assert_eq!(
        line("1https://a.dev"),
        [piece("1", Role::Plain), piece("https://a.dev", Role::Link)]
    );
    assert_eq!(
        line("https:// x and https://.x"),
        [piece("https:// x and https://.x", Role::Plain)]
    );
}

#[test]
fn a_bare_link_drops_trailing_punctuation_and_an_unmatched_paren() {
    let line = |text: &str| render(text, 80).remove(0);
    let piece = |text: &str, role: Role| (text.to_owned(), role);
    assert_eq!(
        line("see https://a.dev/x. next"),
        [
            piece("see ", Role::Plain),
            piece("https://a.dev/x", Role::Link),
            piece(". next", Role::Plain)
        ]
    );
    assert_eq!(
        line("https://a.dev/a_(b))."),
        [
            piece("https://a.dev/a_(b)", Role::Link),
            piece(").", Role::Plain)
        ]
    );
    assert_eq!(
        line("*https://a.dev*"),
        [piece("https://a.dev", Role::Link)]
    );
    assert_eq!(
        line("https://a.dev/?q=a&amp; x"),
        [
            piece("https://a.dev/?q=a", Role::Link),
            piece("&amp; x", Role::Plain)
        ]
    );
    assert_eq!(
        line("https://a.dev/x>y<z"),
        [
            piece("https://a.dev/x>y", Role::Link),
            piece("<z", Role::Plain)
        ]
    );
}

#[test]
fn a_bare_link_in_parentheses_or_quotes_keeps_its_ends_outside() {
    let line = |text: &str| render(text, 80).remove(0);
    let piece = |text: &str, role: Role| (text.to_owned(), role);
    assert_eq!(
        line("(https://a.dev/x)"),
        [
            piece("(", Role::Plain),
            piece("https://a.dev/x", Role::Link),
            piece(")", Role::Plain)
        ]
    );
    assert_eq!(
        line("\"https://a.dev/\""),
        [
            piece("\"", Role::Plain),
            piece("https://a.dev/", Role::Link),
            piece("\"", Role::Plain)
        ]
    );
}

#[test]
fn a_full_size_line_of_brackets_and_backticks_draws_in_linear_time() {
    let size = ui::MARKDOWN_BYTES_MAX;
    for text in [
        "[".repeat(size),
        "[](".repeat(size / 3),
        "<".repeat(size),
        "<ab:".repeat(size / 4),
    ] {
        let drawn = inline(&text, Role::Plain);
        assert_eq!(drawn.iter().map(|(c, _)| *c).collect::<String>(), text);
        assert!(drawn.iter().all(|(_, role)| *role == Role::Plain));
    }
    let text = "[".repeat(size / 2) + &"`]` ".repeat(size / 8);
    let drawn = inline(&text, Role::Plain);
    assert_eq!(drawn.len(), size / 2 + size / 4);
    assert!(drawn.iter().all(|(_, role)| *role != Role::Link));
    let text = "https://a".to_owned() + &").".repeat((size - 9) / 2);
    let drawn = inline(&text, Role::Plain);
    assert_eq!(drawn.iter().map(|(c, _)| *c).collect::<String>(), text);
    assert!(drawn[..9].iter().all(|(_, role)| *role == Role::Link));
    assert!(drawn[9..].iter().all(|(_, role)| *role == Role::Plain));
}

#[test]
fn an_emphasis_marker_with_no_closer_draws_as_written() {
    let line = |text: &str| render(text, 80).remove(0);
    let piece = |text: &str, role: Role| (text.to_owned(), role);
    assert_eq!(line("*a"), [piece("*a", Role::Plain)]);
    assert_eq!(line("a*"), [piece("a*", Role::Plain)]);
    assert_eq!(line("**a"), [piece("**a", Role::Plain)]);
    assert_eq!(line("_a b"), [piece("_a b", Role::Plain)]);
    assert_eq!(
        line("*a`b*c`"),
        [piece("*a", Role::Plain), piece("b*c", Role::Code)]
    );
    assert_eq!(line("*foo bar *"), [piece("*foo bar *", Role::Plain)]);
    assert_eq!(line("**foo bar **"), [piece("**foo bar **", Role::Plain)]);
    assert_eq!(line("# *a"), [piece("*a", Role::Heading)]);
}

#[test]
fn emphasis_pairs_its_runs_as_commonmark_does() {
    let line = |text: &str| render(text, 80).remove(0);
    let piece = |text: &str, role: Role| (text.to_owned(), role);
    assert_eq!(
        line("foo*bar*"),
        [piece("foo", Role::Plain), piece("bar", Role::Italic)]
    );
    assert_eq!(line("*foo**bar*"), [piece("foo**bar", Role::Italic)]);
    assert_eq!(
        line("**foo **bar baz**"),
        [piece("**foo ", Role::Plain), piece("bar baz", Role::Bold)]
    );
    assert_eq!(
        line("*foo _bar* baz_"),
        [piece("foo _bar", Role::Italic), piece(" baz_", Role::Plain)]
    );
    assert_eq!(
        line("foo-_(bar)_"),
        [piece("foo-", Role::Plain), piece("(bar)", Role::Italic)]
    );
    assert_eq!(
        line("*a `*`*"),
        [piece("a ", Role::Italic), piece("*", Role::Code)]
    );
    assert_eq!(line("***foo***"), [piece("foo", Role::Bold)]);
    assert_eq!(
        line("*foo**bar**baz*"),
        [
            piece("foo", Role::Italic),
            piece("bar", Role::Bold),
            piece("baz", Role::Italic)
        ]
    );
    assert_eq!(line("_foo_bar_baz_"), [piece("foo_bar_baz", Role::Italic)]);
}

#[test]
fn a_run_that_closes_and_then_opens_spends_each_marker_once() {
    let line = |text: &str| render(text, 80).remove(0);
    let piece = |text: &str, role: Role| (text.to_owned(), role);
    assert_eq!(
        line("*a***b**"),
        [piece("a", Role::Italic), piece("b", Role::Bold)]
    );
    assert_eq!(
        line("**a***b*"),
        [piece("a", Role::Bold), piece("b", Role::Italic)]
    );
    assert_eq!(
        line("_(a)___(b)__"),
        [piece("(a)", Role::Italic), piece("(b)", Role::Bold)]
    );
    assert_eq!(
        line("*a****b***"),
        [piece("a", Role::Italic), piece("b", Role::Bold)]
    );
    assert_eq!(
        line("*a***b*"),
        [
            piece("a", Role::Italic),
            piece("*", Role::Plain),
            piece("b", Role::Italic)
        ]
    );
}

#[test]
fn no_line_of_emphasis_markers_and_letters_panics() {
    for (alphabet, longest) in [(&['*', 'a', 'b'][..], 8), (&['*', '_', 'a', ' '][..], 7)] {
        for length in 1..=longest {
            for number in 0..alphabet.len().pow(length) {
                let text: String = (0..length)
                    .rev()
                    .map(|digit| alphabet[number / alphabet.len().pow(digit) % alphabet.len()])
                    .collect();
                println!("{text:?}");
                println!("{:?}", render(&text, 80));
            }
        }
    }
}

#[test]
fn a_closer_that_can_also_open_raises_no_floor_for_one_that_cannot() {
    let line = |text: &str| render(text, 80).remove(0);
    let piece = |text: &str, role: Role| (text.to_owned(), role);
    assert_eq!(
        line("**a _b*c_ d*"),
        [piece("*", Role::Plain), piece("a b*c d", Role::Italic)]
    );
    assert_eq!(
        line("*****Hello*world****"),
        [piece("**", Role::Plain), piece("Helloworld", Role::Bold)]
    );
    assert_eq!(
        line("*a**b** c**"),
        [
            piece("a", Role::Italic),
            piece("b", Role::Bold),
            piece(" c", Role::Italic),
            piece("*", Role::Plain)
        ]
    );
}

#[test]
fn emphasis_flanking_reads_unicode_punctuation_but_not_symbols() {
    let line = |text: &str| render(text, 80).remove(0);
    let piece = |text: &str, role: Role| (text.to_owned(), role);
    assert_eq!(
        line("«_mot_»"),
        [
            piece("«", Role::Plain),
            piece("mot", Role::Italic),
            piece("»", Role::Plain)
        ]
    );
    assert_eq!(line("a*«b»*"), [piece("a*«b»*", Role::Plain)]);
    assert_eq!(line("*«a»*"), [piece("«a»", Role::Italic)]);
    assert_eq!(
        line("a*©b©*"),
        [piece("a", Role::Plain), piece("©b©", Role::Italic)]
    );
}

#[test]
fn a_link_label_draws_its_emphasis_and_code_spans_but_no_link() {
    let line = |text: &str| render(text, 80).remove(0);
    let piece = |text: &str, role: Role| (text.to_owned(), role);
    assert_eq!(
        line("[link *foo **bar** `#`*](/uri)"),
        [
            piece("link ", Role::Plain),
            piece("foo ", Role::Italic),
            piece("bar", Role::Bold),
            piece(" ", Role::Italic),
            piece("#", Role::Code),
            piece("  ", Role::Plain),
            piece("/uri", Role::Link)
        ]
    );
    assert_eq!(
        line("*[foo*](/uri)"),
        [piece("*foo*  ", Role::Plain), piece("/uri", Role::Link)]
    );
    assert_eq!(
        line("[foo *bar](baz*)"),
        [piece("foo *bar  ", Role::Plain), piece("baz*", Role::Link)]
    );
    assert_eq!(
        line("**[*a*](https://x.dev/)**"),
        [
            piece("a  ", Role::Bold),
            piece("https://x.dev/", Role::Link)
        ]
    );
    assert_eq!(
        line("*[a](https://x.dev/)*"),
        [
            piece("a  ", Role::Italic),
            piece("https://x.dev/", Role::Link)
        ]
    );
    assert_eq!(
        line("[*a](https://x.dev/)*"),
        [
            piece("*a  ", Role::Plain),
            piece("https://x.dev/", Role::Link),
            piece("*", Role::Plain)
        ]
    );
    assert_eq!(
        line("[`*`](https://x.dev/)"),
        [
            piece("*", Role::Code),
            piece("  ", Role::Plain),
            piece("https://x.dev/", Role::Link)
        ]
    );
    assert_eq!(
        line("[https://a.dev/*x*](https://b.dev/)"),
        [
            piece("https://a.dev/", Role::Plain),
            piece("x", Role::Italic),
            piece("  ", Role::Plain),
            piece("https://b.dev/", Role::Link)
        ]
    );
}

#[test]
fn a_link_label_draws_an_escaped_bracket_as_its_punctuation() {
    let line = |text: &str| render(text, 80).remove(0);
    let piece = |text: &str, role: Role| (text.to_owned(), role);
    assert_eq!(
        line("[a\\]b](https://x.dev/)"),
        [
            piece("a]b  ", Role::Plain),
            piece("https://x.dev/", Role::Link)
        ]
    );
    assert_eq!(
        line("[a\\b\\*c\\*](https://x.dev/)"),
        [
            piece("a\\b*c*  ", Role::Plain),
            piece("https://x.dev/", Role::Link)
        ]
    );
}

#[test]
fn a_link_hides_its_destination_only_when_its_drawn_label_reads_the_same() {
    let line = |text: &str| render(text, 80).remove(0);
    let piece = |text: &str, role: Role| (text.to_owned(), role);
    assert_eq!(
        line("[https://x.dev/*foo*](https://x.dev/*foo*)"),
        [
            piece("https://x.dev/", Role::Plain),
            piece("foo", Role::Italic),
            piece("  ", Role::Plain),
            piece("https://x.dev/*foo*", Role::Link)
        ]
    );
    assert_eq!(line("[a\\*b](a\\*b)"), [piece("a*b", Role::Plain)]);
    assert_eq!(
        line("[`a`](`a`)"),
        [
            piece("a", Role::Code),
            piece("  ", Role::Plain),
            piece("`a`", Role::Link)
        ]
    );
    assert_eq!(line("[*u*](u)"), [piece("u", Role::Italic)]);
    assert_eq!(line("[`u`](u)"), [piece("u", Role::Code)]);
    assert_eq!(
        line("[https://a.dev](https://a.dev)"),
        [piece("https://a.dev", Role::Plain)]
    );
    assert_eq!(line("[guide](guide)"), [piece("guide", Role::Plain)]);
}

#[test]
fn a_full_size_line_of_emphasis_markers_draws_in_linear_time() {
    let size = ui::MARKDOWN_BYTES_MAX;
    for text in [
        "*".repeat(size),
        "_".repeat(size),
        "_a ".repeat(size / 6) + &"a* ".repeat(size / 6),
    ] {
        let drawn = inline(&text, Role::Plain);
        assert_eq!(drawn.len(), text.len());
        assert_eq!(drawn.iter().map(|(c, _)| *c).collect::<String>(), text);
        assert!(drawn.iter().all(|(_, role)| *role == Role::Plain));
    }
    let text = "_a ".repeat(size / 8) + &"a*b ".repeat(size / 8);
    assert_eq!(inline(&text, Role::Plain).len(), text.len() - size / 8);
    let drawn = inline(&"[*a*](u)".repeat(size / 8), Role::Plain);
    let unit = [
        ('a', Role::Italic),
        (' ', Role::Plain),
        (' ', Role::Plain),
        ('u', Role::Link),
    ];
    assert_eq!(drawn.len(), size / 8 * 4);
    assert!(drawn.chunks(4).all(|piece| piece == unit));
}

#[test]
fn link_labels_pair_their_brackets_innermost_first_and_a_link_voids_the_labels_around_it() {
    let line = |text: &str| render(text, 80).remove(0);
    let piece = |text: &str, role: Role| (text.to_owned(), role);
    assert_eq!(
        line("[API [v2]](https://x.dev/)"),
        [
            piece("API [v2]  ", Role::Plain),
            piece("https://x.dev/", Role::Link)
        ]
    );
    assert_eq!(
        line("[a [b](https://x.dev/)"),
        [
            piece("[a b  ", Role::Plain),
            piece("https://x.dev/", Role::Link)
        ]
    );
    assert_eq!(
        line("[[a](https://x.dev/)](https://y.dev/)"),
        [
            piece("[a  ", Role::Plain),
            piece("https://x.dev/", Role::Link),
            piece("](", Role::Plain),
            piece("https://y.dev/", Role::Link),
            piece(")", Role::Plain)
        ]
    );
}

#[test]
fn a_link_destination_skips_escaped_and_balanced_parens_reads_a_title_and_decodes_escapes() {
    let line = |text: &str| render(text, 80).remove(0);
    let piece = |text: &str, role: Role| (text.to_owned(), role);
    let linked = |url: &str| vec![piece("docs  ", Role::Plain), piece(url, Role::Link)];
    assert_eq!(
        line("[docs](https://example.com/a\\)b)"),
        linked("https://example.com/a)b")
    );
    assert_eq!(
        line("[docs](https://example.com/(x))"),
        linked("https://example.com/(x)")
    );
    assert_eq!(
        line("[docs](<https://example.com/a)b>)"),
        linked("https://example.com/a)b")
    );
    assert_eq!(
        line("[docs](https://example.com/ 'a)b')"),
        linked("https://example.com/")
    );
    for rest in [" \"open)", " x)"] {
        assert_eq!(
            line(&format!("[docs](https://example.com/{rest}")),
            [
                piece("[docs](", Role::Plain),
                piece("https://example.com/", Role::Link),
                piece(rest, Role::Plain)
            ]
        );
    }
    let deep = |depth: usize| format!("b{}c{}", "(".repeat(depth), ")".repeat(depth));
    assert_eq!(
        line(&format!("[a]({})", deep(32))),
        [piece("a  ", Role::Plain), piece(&deep(32), Role::Link)]
    );
    let over = format!("[a]({})", deep(33));
    assert_eq!(line(&over), [piece(&over, Role::Plain)]);
    for (length, linked) in [(2303, true), (2304, false)] {
        let text = format!("[a]({})", "b".repeat(length));
        let drawn = inline(&text, Role::Plain);
        let links = drawn.iter().filter(|(_, role)| *role == Role::Link).count();
        assert_eq!(links, if linked { length } else { 0 });
    }
}

#[test]
fn a_full_size_line_of_link_destinations_with_open_titles_or_deep_parens_draws_in_linear_time() {
    let size = ui::MARKDOWN_BYTES_MAX;
    for unit in ["[a](b \"", "[a](<b> \"", "[a](b (", "[]((((", "[a [b]"] {
        let text = unit.repeat(size / unit.len());
        let drawn = inline(&text, Role::Plain);
        assert_eq!(drawn.iter().map(|(c, _)| *c).collect::<String>(), text);
        assert!(drawn.iter().all(|(_, role)| *role == Role::Plain));
    }
}

fn drawn_at(text: &str, width: usize) -> Vec<String> {
    render(text, width).iter().map(line_text).collect()
}

#[test]
fn a_width_below_eight_is_taken_as_eight() {
    assert_eq!(drawn_at("abcdefghij", 1), ["abcdefgh", "ij"]);
}

#[test]
fn list_markers_nest_by_two_spaces_up_to_four_levels() {
    for (indent, wanted) in [(0, 0), (1, 0), (2, 2), (3, 2), (5, 4), (8, 8), (11, 8)] {
        let drawn = drawn_at(&format!("{}- x", " ".repeat(indent)), 40);
        assert_eq!(drawn, [format!("{}- x", " ".repeat(wanted))], "{indent}");
    }
}

#[test]
fn a_continuation_hangs_under_the_text_but_never_past_half_the_width() {
    assert_eq!(drawn_at("- abcdefghij", 8), ["- abcdef", "  ghij"]);
    assert_eq!(
        drawn_at("        - aaaa bbbb", 8),
        ["       ", "    -", "    aaaa", "    bbbb"]
    );
}

#[test]
fn text_breaks_at_spaces_and_headings_and_code_break_anywhere() {
    assert_eq!(drawn_at("aaaaaaa   bb", 8), ["aaaaaaa", "bb"]);
    assert_eq!(drawn_at("# abcde fghij", 8), ["abcde fg", "hij"]);
    assert_eq!(drawn_at("```\nab cdefghij\n```", 8), ["ab cdefg", "hij"]);
    assert_eq!(drawn_at("` abcdefghij`", 8), [" abcdefg", "hij"]);
}

#[test]
fn blank_lines_at_the_end_are_left_out() {
    assert_eq!(drawn_at("a\n\nb\n\n\n", 20), ["a", "", "b"]);
}

#[test]
fn three_or_more_of_one_rule_mark_draw_a_muted_rule() {
    let rule = vec![("\u{2500}".repeat(9), Role::Muted)];
    for text in ["---", "***", "___", "- - -", "  _ _ _ _"] {
        assert_eq!(render(text, 9), std::slice::from_ref(&rule), "{text}");
    }
    for text in ["--", "**", "-*-", "___x"] {
        assert_ne!(render(text, 9), std::slice::from_ref(&rule), "{text}");
    }
}

#[test]
fn a_heading_needs_one_to_six_marks_and_a_space() {
    for (text, shown) in [("# T", "T"), ("###### T", "T"), ("## T ##", "T"), ("#", "")] {
        assert_eq!(drawn_at(text, 20).join(""), shown, "{text}");
    }
    for text in ["####### T", "#T", "##T ##"] {
        assert_eq!(drawn_at(text, 20), [text], "{text}");
    }
}

#[test]
fn a_numbered_item_has_at_most_four_digits_and_a_stop_or_bracket() {
    for (text, shown) in [
        ("    1234. x", "    1234. x"),
        ("    7) x", "    7. x"),
        ("    12345. x", "12345. x"),
        ("    .  x", ".  x"),
        ("    7: x", "7: x"),
    ] {
        assert_eq!(drawn_at(text, 20), [shown], "{text}");
    }
}

#[test]
fn every_kind_of_escape_string_is_removed_whole() {
    for opener in [']', 'P', '_', '^'] {
        for closer in ["\u{7}", "\u{1b}\\"] {
            let text = format!("a\u{1b}{opener}0;x y{closer}b");
            assert_eq!(sanitize(&text), "ab", "{opener}");
        }
    }
    assert_eq!(sanitize("a\u{1b}[38;5;1mb\u{1b}Mc\u{1b}"), "abc");
}

#[test]
fn no_mix_of_escapes_controls_and_marks_reaches_the_screen() {
    let parts = [
        "\u{1b}",
        "[",
        "]",
        "P",
        "_",
        "^",
        "\\",
        "\u{7}",
        "m",
        " ",
        "\n",
        "\t",
        "\r",
        "\u{0}",
        "\u{7f}",
        "\u{9b}",
        "\u{9d}",
        "\u{202e}",
        "\u{2066}",
        "\u{200b}",
        "\u{e0041}",
        "#",
        "-",
        "`",
        "(",
        ")",
        "<",
        "https://a.b",
    ];
    let mut seed = 0x2545_f491_4f6c_dd1d_u64;
    let mut next = |bound: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        usize::try_from(seed % bound as u64).expect("below the bound")
    };
    let hidden = |c: char| ::ui::is_refused_control(c) || ::ui::is_bidi_control(c) || c == '\u{1b}';
    for _ in 0..5_000 {
        let text: String = (0..next(16)).map(|_| parts[next(parts.len())]).collect();
        let clean = sanitize(&text);
        assert!(!clean.chars().any(|c| c != '\n' && hidden(c)), "{text:?}");
        for line in render(&text, 12) {
            assert!(!line_text(&line).chars().any(hidden), "{text:?}");
        }
    }
}
