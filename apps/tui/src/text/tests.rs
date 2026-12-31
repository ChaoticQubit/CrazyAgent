use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};

use super::*;
use crate::glyphs::{ASCII, UNICODE};
use crate::theme::{Appearance, Colors, Depth};

fn red(text: &str) -> Span<'static> {
    Span::styled(text.to_owned(), Style::new().fg(Color::Red))
}

fn contents(line: &Line<'_>) -> Vec<String> {
    line.spans.iter().map(|s| s.content.to_string()).collect()
}

#[test]
fn a_wide_character_takes_two_cells_and_a_combining_mark_none() {
    for (text, cells) in [("", 0), ("a", 1), ("漢", 2), ("e\u{301}", 1), ("ｗｗ", 4)] {
        assert_eq!(width(text), cells, "{text:?}");
    }
    assert_eq!(char_width('漢'), 2);
    assert_eq!(char_width('\u{301}'), 0);
}

#[test]
fn a_cut_ends_in_the_ellipsis_only_when_something_is_left_out() {
    for (text, limit, wanted) in [
        ("harbor", 6, "harbor"),
        ("harbor", 5, "harb…"),
        ("harbor", 1, "…"),
        ("harbor", 0, ""),
        ("", 0, ""),
        ("漢字漢", 4, "漢…"),
        ("abe\u{301}fg", 4, "abe\u{301}…"),
    ] {
        assert_eq!(cut(text, limit, "…"), wanted, "{text:?} at {limit}");
    }
    assert_eq!(cut("harbor", 4, "."), "har.");
}

#[test]
fn wrapping_fills_each_line_with_whole_words() {
    for (text, limit, wanted) in [
        ("red green blue", 9, &["red green", "blue"][..]),
        ("red green blue", 14, &["red green blue"][..]),
        ("  red", 8, &["red"][..]),
        ("a  b", 8, &["a  b"][..]),
        ("abc   def", 3, &["abc", "def"][..]),
        ("x abcdefgh y", 3, &["x", "abc", "def", "gh", "y"][..]),
        ("a\n\nb", 5, &["a", "", "b"][..]),
        ("a\n\n\n", 5, &["a"][..]),
        ("\n\nb", 5, &["", "", "b"][..]),
        ("", 5, &[][..]),
        ("\n", 5, &[][..]),
        ("   ", 5, &[][..]),
    ] {
        assert_eq!(wrap(text, limit), wanted, "{text:?} at {limit}");
    }
}

#[test]
fn a_character_wider_than_the_wrap_width_is_shown_as_a_question_mark() {
    assert_eq!(wrap("a漢字b", 1), ["a", "?", "?", "b"]);
    assert_eq!(wrap("漢字", 3), ["漢", "字"]);
}

#[test]
fn no_wrapped_line_is_wider_than_asked_and_joined_characters_stay_whole() {
    let heart = "\u{2764}\u{fe0f}";
    let family = "\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}";
    let joined = [
        heart,
        family,
        "1\u{fe0f}\u{20e3}",
        "\u{1f1fa}\u{1f1f3}",
        "e\u{301}",
        "\u{1f44d}\u{1f3fd}",
        "漢",
    ];
    for one in joined {
        for text in [
            one.repeat(7),
            format!("ab{one}{one} c{one}"),
            format!("x{}", one.repeat(5)),
        ] {
            for limit in 1..=9 {
                let lines = wrap(&text, limit);
                for line in &lines {
                    assert!(width(line) <= limit, "{text:?} at {limit}: {line:?}");
                }
                if limit >= 2 {
                    let kept: String = lines.concat().replace(' ', "");
                    assert_eq!(kept, text.replace(' ', ""), "{text:?} at {limit}");
                    let whole: usize = lines.iter().map(|line| line.matches(one).count()).sum();
                    assert_eq!(whole, text.matches(one).count(), "{text:?} at {limit}");
                }
            }
        }
    }
}

#[test]
#[should_panic]
fn wrapping_to_no_width_is_a_bug() {
    wrap("a", 0);
}

#[test]
fn padding_fills_a_short_line_and_leaves_an_exact_one_alone() {
    let short = pad(Line::from(vec![red("ab")]), 4, &UNICODE);
    assert_eq!(contents(&short), ["ab", "  "]);
    assert_eq!(short.spans[0].style.fg, Some(Color::Red));
    let exact = Line::from("abcd").style(Style::new().fg(Color::Blue));
    assert_eq!(pad(exact.clone(), 4, &UNICODE), exact);
}

#[test]
fn padding_cuts_a_long_line_inside_the_span_that_overflows() {
    let line = Line::from(vec![red("abc"), Span::raw("defg"), Span::raw("h")]);
    let cut = pad(line.clone(), 5, &UNICODE);
    assert_eq!(contents(&cut), ["abc", "d…"]);
    assert_eq!(cut.spans[0].style.fg, Some(Color::Red));
    assert_eq!(contents(&pad(line.clone(), 7, &ASCII)), ["abc", "def."]);
    assert_eq!(contents(&pad(line, 3, &ASCII)), ["ab."]);
    let wide = pad(Line::from(vec![red("a漢字")]), 4, &UNICODE);
    assert_eq!(plain(&wide), "a漢…");
    assert_eq!(plain(&pad(Line::raw("a漢字"), 3, &UNICODE)), "a… ");
}

#[test]
fn a_row_keeps_the_right_side_at_the_edge_and_cuts_the_left_first() {
    for (left, right, limit, wanted) in [
        ("left", "right", 12, "left   right"),
        ("left", "right", 9, "leftright"),
        ("a long name", "42", 8, "a lo… 42"),
        ("name", "a long value", 6, "a lon…"),
        ("", "x", 3, "  x"),
    ] {
        let drawn = row(limit, Line::raw(left), Line::raw(right), &UNICODE);
        assert_eq!(plain(&drawn), wanted, "{left:?} {right:?} at {limit}");
        assert_eq!(drawn.width(), limit);
    }
}

#[test]
fn cells_hold_each_column_to_its_width_with_the_gap_between() {
    let values = vec![Line::from(vec![red("name")]), Line::raw("a long value")];
    let drawn = cells(&[6, 5], values, 2, &UNICODE);
    assert_eq!(plain(&drawn), "name    a lo…");
    assert_eq!(drawn.spans[0].style.fg, Some(Color::Red));
    assert_eq!(cells(&[], Vec::new(), 2, &UNICODE), Line::default());
}

#[test]
#[should_panic]
fn cells_need_one_width_per_value() {
    cells(&[1], Vec::new(), 1, &UNICODE);
}

#[test]
fn joined_lines_keep_every_span_in_order() {
    let joined = join([Line::from(vec![red("a")]), Line::default(), Line::raw("b")]);
    assert_eq!(contents(&joined), ["a", "b"]);
    assert_eq!(joined.spans[0].style.fg, Some(Color::Red));
}

#[test]
fn a_styled_line_takes_its_role_from_the_theme() {
    let theme = Theme::new(Depth::Ansi16, Colors::Dark, Appearance::Dark);
    let line = styled("late", Role::Warning, &theme);
    assert_eq!(contents(&line), ["late"]);
    assert_eq!(line.spans[0].style, theme.warning);
}

#[test]
fn a_cut_fits_even_where_joined_characters_draw_wider_than_each_alone() {
    let text = "\u{2602}\u{fe0f}".repeat(6);
    for limit in 0..=12 {
        let shown = cut(&text, limit, "…");
        assert!(width(&shown) <= limit, "{limit}: {shown:?}");
    }
}

#[test]
fn a_character_terminals_give_different_widths_is_written_as_its_code() {
    for (text, wanted) in [
        ("a\u{268a}\u{268a}b", "a\\u268a\\u268ab"),
        ("\u{2630}\u{fe0f}", "\\u2630\\ufe0f"),
        ("\u{270c} \u{261d}", "\\u270c \\u261d"),
        ("\u{4dc0}", "\\u4dc0"),
        ("\u{ff76}\u{ff9e}", "\u{ff76}\\uff9e"),
        ("\u{1fae9}", "\\u{1fae9}"),
        ("\u{93e}x", "\\u093ex"),
    ] {
        assert_eq!(seen(text), wanted, "{text:?}");
    }
}

#[test]
fn a_sign_counted_one_cell_that_terminals_draw_on_the_letter_before_is_written_as_its_code() {
    for (first, last) in [
        ('\u{102b}', '\u{102c}'),
        ('\u{1038}', '\u{1038}'),
        ('\u{1062}', '\u{1064}'),
        ('\u{1067}', '\u{106d}'),
        ('\u{1083}', '\u{1083}'),
        ('\u{1087}', '\u{108c}'),
        ('\u{108f}', '\u{108f}'),
        ('\u{109a}', '\u{109c}'),
        ('\u{1a61}', '\u{1a61}'),
        ('\u{1a63}', '\u{1a64}'),
        ('\u{aa7b}', '\u{aa7b}'),
        ('\u{aa7d}', '\u{aa7d}'),
        ('\u{11720}', '\u{11721}'),
    ] {
        for sign in first..=last {
            let shown = seen(&format!("\u{1000}{sign}x"));
            assert_eq!(shown, format!("\u{1000}{}x", code(sign)));
        }
    }
}

#[test]
fn a_code_point_no_character_has_is_written_as_its_code() {
    for (text, wanted) in [
        ("a\u{378}b", "a\\u0378b"),
        ("\u{2fe0}", "\\u2fe0"),
        ("\u{fdd0}", "\\ufdd0"),
        ("漢\u{1fc00}", "漢\\u{1fc00}"),
        ("\u{e0b0}", "\u{e0b0}"),
    ] {
        assert_eq!(seen(text), wanted, "{text:?}");
    }
}

#[test]
fn ordinary_languages_emoji_and_the_signs_of_our_own_pages_stay_readable() {
    let drawn_by_the_app = [
        UNICODE.active,
        UNICODE.hline,
        UNICODE.heavy,
        UNICODE.top_left,
        UNICODE.dot,
        UNICODE.thumb,
        UNICODE.ellipsis,
        UNICODE.right,
        UNICODE.up,
    ];
    for text in [
        "中文，日本語のテスト 한국어 ｶﾀｶﾅ",
        "é ñ ü Ελληνικά Привет עברית العربية हिन्दी ไทย",
        "😀 👍🏽 ❤️ ✌️ ☝🏽 ⚠️ 🇩🇪 👨‍👩‍👧‍👦",
        "→ ← • · … — “x” ✓ ✔ ✗ ☑ ★ ● ■ ░ ± × °",
    ]
    .into_iter()
    .chain(drawn_by_the_app)
    {
        assert_eq!(seen(text), text);
    }
}

#[test]
fn joined_letters_have_a_limit_and_every_one_of_them_shows() {
    let person = "\u{1f468}";
    for (one, joined) in [
        (
            person,
            format!("{person}{}", format!("\u{200d}{person}").repeat(60)),
        ),
        ("\u{1100}", "\u{1100}".repeat(61)),
        ("\u{915}", "\u{915}\u{94d}".repeat(61)),
    ] {
        let shown = seen(&joined);
        let span = Span::raw(&*shown);
        for drawn in span.styled_graphemes(Style::default()) {
            assert!(drawn.symbol.len() <= 31, "{:?}", drawn.symbol);
            assert!(width(drawn.symbol) <= 8, "{:?}", drawn.symbol);
        }
        let code = format!("\\u{:04x}", u32::from(one.chars().next().unwrap()));
        let written = shown.matches(one).count() + shown.matches(&code).count();
        assert_eq!(written, 61, "{shown}");
        let lines = wrap(&shown, 18);
        assert_eq!(lines.concat(), shown);
    }
}

#[test]
fn marks_past_what_a_terminal_keeps_on_one_letter_are_counted() {
    let mark = "\u{10a01}";
    let shown = seen(&format!("a{}b", mark.repeat(8)));
    assert_eq!(shown, format!("a{}[+1 marks]b", mark.repeat(7)));
    let shown = seen(&format!("\u{10a00}{}b", mark.repeat(7)));
    assert_eq!(shown, format!("\u{10a00}{}[+1 marks]b", mark.repeat(6)));
}

#[test]
fn a_very_long_word_is_broken_in_one_pass() {
    let word = "é".repeat(50_000);
    let begun = std::time::Instant::now();
    let lines = wrap(&word, 18);
    assert!(begun.elapsed() < std::time::Duration::from_secs(5));
    assert_eq!(lines.concat(), word);
}

#[test]
fn a_terminal_that_draws_wider_gets_codes_for_all_it_would_draw_over() {
    let wide = Draws {
        narrow: false,
        ..Draws::AS_COUNTED
    };
    let shown = seen_as("né α р ─ · ᾳ\u{e0b0} 漢字 😀 ❤\u{fe0f}", |_| true, wide);
    let wanted = "n\\u00e9 \\u03b1 \\u0440 \\u2500 \\u00b7 \\u1fb3\\ue0b0 漢字 😀 ❤\u{fe0f}";
    assert_eq!(shown, wanted);
    let apart = Draws {
        joined: false,
        ..Draws::AS_COUNTED
    };
    let shown = seen_as("👨\u{200d}👩 👍🏽 🇩🇪 😀 é", |_| true, apart);
    let wanted = "👨\\u200d👩 👍\\u{1f3fd} \\u{1f1e9}\\u{1f1ea} 😀 é";
    assert_eq!(shown, wanted);
}
