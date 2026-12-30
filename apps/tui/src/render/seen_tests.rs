use ::ui::{Page, Tone};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::Line;
use serde_json::{Value, json};

use super::{lines, markdown_lines, message, text_lines};
use crate::glyphs::UNICODE;
use crate::modal::draw_lines;
use crate::text::{MARKS_MAX, char_width};
use crate::theme::{Appearance, Colors, Depth, Theme};

fn theme() -> Theme {
    Theme::new(Depth::NoColor, Colors::Dark, Appearance::Dark)
}

/// The drawn characters a screen of that width really holds, row by row. Inputs: the lines and
/// the width. Output: one symbol per cell.
fn cells_of(drawn: &[Line<'static>], width: u16) -> Vec<String> {
    let area = Rect::new(0, 0, width, u16::try_from(drawn.len()).expect("few rows"));
    let mut buffer = Buffer::empty(area);
    draw_lines(&mut buffer, area, drawn, &UNICODE);
    let cells = buffer.content().iter();
    cells.map(|cell| cell.symbol().to_owned()).collect()
}

fn bare(text: &str) -> String {
    text.chars().filter(|c| !c.is_whitespace()).collect()
}

fn code(c: char) -> String {
    let point = u32::from(c);
    match point > 0xffff {
        true => format!("\\u{{{point:x}}}"),
        false => format!("\\u{point:04x}"),
    }
}

/// The first character of a text that a screen does not show, as itself or as its code, in the
/// text's order. Inputs: the text and what the screen shows, both without blanks.
fn lost(text: &str, shown: &str) -> Option<(usize, char)> {
    let mut rest = shown;
    for (at, c) in text.chars().enumerate() {
        let written = code(c);
        rest = match (rest.strip_prefix(c), rest.strip_prefix(&written)) {
            (Some(after), _) | (None, Some(after)) => after,
            (None, None) => return Some((at, c)),
        };
    }
    None
}

/// Whether a cell holds the character on a letter that can be seen.
fn carried(cells: &[String], c: char) -> bool {
    cells.iter().any(|cell| {
        cell.contains(c)
            && cell
                .chars()
                .any(|one| char_width(one) > 0 && !one.is_whitespace())
    })
}

#[test]
fn every_character_without_a_width_is_on_a_letter_or_written_as_its_code() {
    let all = ('\0'..=char::MAX).filter(|&c| char_width(c) == 0);
    let mut count = 0;
    for c in all {
        count += 1;
        for before in [
            "",
            "a",
            "\u{ac00}",
            "\u{1f468}",
            "a ",
            "a\n",
            "aaaaaaa ",
            "aaaaaaaa",
        ] {
            let text = format!("{before}{c}b");
            let drawn = text_lines(&text, None, 8, &theme());
            let cells = cells_of(&drawn, 8);
            let shown = bare(&cells.concat());
            assert!(
                carried(&cells, c) || shown.contains(&code(c)),
                "{} after {before:?}: {cells:?}",
                code(c)
            );
            assert_eq!(lost(&bare(&text), &shown), None, "{text:?}: {cells:?}");
        }
    }
    assert!(count > 2_000, "{count}");
}

#[test]
fn accents_hangul_emoji_and_the_marks_of_arabic_and_hebrew_stay_as_they_are() {
    let kept = [
        "e\u{301}",
        "a\u{302}\u{301}",
        "\u{1112}\u{1161}\u{11ab}",
        "\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}",
        "\u{2764}\u{fe0f}\u{200d}\u{1f525}",
        "\u{1f44d}\u{1f3fd}",
        "\u{645}\u{64e}\u{631}\u{652}\u{62d}\u{64e}\u{628}\u{64b}\u{651}\u{627}",
        "\u{5e9}\u{5c1}\u{5b8}\u{5dc}\u{5d5}\u{5b9}\u{5dd}",
        "\u{915}\u{94d}\u{937}\u{93f}",
    ];
    for text in kept {
        let drawn = text_lines(text, None, 20, &theme());
        assert_eq!(bare(&cells_of(&drawn, 20).concat()), text, "{text:?}");
    }
}

#[test]
fn a_letter_carries_a_few_marks_and_the_rest_are_counted() {
    let text = format!("a{}b", "\u{301}".repeat(MARKS_MAX + 40));
    let shown = cells_of(&text_lines(&text, None, 40, &theme()), 40).concat();
    let wanted = format!("a{}[+40 marks]b", "\u{301}".repeat(MARKS_MAX));
    assert_eq!(shown.trim_end(), wanted);
    let most = format!("a{}b", "\u{301}".repeat(MARKS_MAX));
    let shown = cells_of(&text_lines(&most, None, 40, &theme()), 40).concat();
    assert_eq!(shown.trim_end(), most);
}

/// Numbers in no order, the same on every run.
struct Dice(u64);

impl Dice {
    fn below(&mut self, most: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        usize::try_from(self.0 >> 33).expect("31 bits") % most
    }
}

const LETTERS: [&str; 24] = [
    "a",
    "W",
    " ",
    " ",
    "  ",
    "\u{644}",
    "\u{627}",
    "\u{622}",
    "\u{1112}",
    "\u{1161}",
    "\u{11ab}",
    "\u{ac00}",
    "\u{6f22}",
    "\u{1f468}",
    "\u{200d}",
    "\u{fe0f}",
    "\u{2764}",
    "\u{363}",
    "\u{301}",
    "\u{1780}",
    "\u{17d2}",
    "\u{2d4d}",
    "\u{a4fb}",
    "\u{1f1fa}",
];

fn scrambled(dice: &mut Dice, length: usize) -> String {
    (0..length)
        .map(|_| LETTERS[dice.below(LETTERS.len())])
        .collect()
}

#[test]
fn no_character_of_any_mix_is_lost_at_any_width() {
    let mut dice = Dice(7);
    for round in 0..4_000 {
        let text = scrambled(&mut dice, 60);
        let width = 8 + dice.below(40);
        let cells = u16::try_from(width).expect("narrow");
        let drawn = match round % 4 {
            0 => text_lines(&text, None, width, &theme()),
            1 => message("", Tone::Normal, &text, None, width, &theme()),
            2 => markdown_lines(&text, width, &theme(), &UNICODE),
            _ => markdown_lines(&format!("```\n{text}\n```"), width, &theme(), &UNICODE),
        };
        let shown = bare(&cells_of(&drawn, cells).concat());
        assert_eq!(
            lost(&bare(&text), &shown),
            None,
            "{text:?} at {width}: {shown:?}"
        );
    }
}

#[test]
fn letters_drawn_apart_are_measured_apart() {
    for pair in [
        "\u{644}\u{627}",
        "\u{1780}\u{17d2}\u{1780}",
        "\u{a4f8}\u{a4fb}",
    ] {
        let text = pair.repeat(40);
        let drawn = text_lines(&text, None, 40, &theme());
        assert_eq!(bare(&cells_of(&drawn, 40).concat()), text, "{pair:?}");
    }
}

const HIDDEN: &str = "\u{363}\u{364}ok";

/// Every place of a page that takes a text, one page for each.
fn places() -> Vec<Value> {
    let press = json!({ "id": "go" });
    let choices = json!([{ "value": "a", "label": HIDDEN }, { "value": "b", "label": HIDDEN }]);
    vec![
        json!({ "kind": "heading", "text": HIDDEN }),
        json!({ "kind": "text", "text": HIDDEN, "tone": "normal" }),
        json!({ "kind": "status_chip", "text": HIDDEN, "tone": "normal" }),
        json!({ "kind": "notice", "text": HIDDEN, "tone": "normal" }),
        json!({ "kind": "empty", "text": HIDDEN }),
        json!({ "kind": "loading", "text": HIDDEN }),
        json!({ "kind": "load_error", "text": HIDDEN }),
        json!({ "kind": "button", "label": HIDDEN, "action": press }),
        json!({ "kind": "button", "label": "x", "action": press, "needs": { "any": ["f"], "why": HIDDEN } }),
        json!({ "kind": "key_list", "title": HIDDEN, "rows": [] }),
        json!({ "kind": "key_list", "title": "t", "rows": [{ "keys": HIDDEN, "meaning": HIDDEN }] }),
        json!({ "kind": "field", "id": "f", "label": HIDDEN, "value": HIDDEN, "multiline": false }),
        json!({ "kind": "select", "id": "f", "label": HIDDEN, "choices": choices, "selected": 0 }),
        json!({ "kind": "segmented", "id": "f", "label": HIDDEN, "choices": choices, "selected": 0 }),
        json!({ "kind": "radio_group", "id": "f", "label": HIDDEN, "choices": choices }),
        json!({ "kind": "switch", "id": "f", "label": HIDDEN, "on": true }),
        json!({ "kind": "drawer", "title": HIDDEN }),
        json!({ "kind": "menu", "label": HIDDEN }),
        json!({ "kind": "fold", "title": HIDDEN, "open": true }),
        json!({ "kind": "form", "id": "f", "label": HIDDEN, "submit": press }),
        json!({ "kind": "table", "columns": [{ "label": HIDDEN }], "rows": [{ "cells": [HIDDEN] }] }),
        json!({ "kind": "kv", "rows": [{ "key": HIDDEN, "value": HIDDEN, "tone": "normal" }] }),
        json!({ "kind": "chart", "title": HIDDEN, "series": [HIDDEN], "bars": [
            { "label": HIDDEN, "values": [1], "texts": [HIDDEN] }] }),
        json!({ "kind": "meter", "label": HIDDEN, "percent": 1, "text": HIDDEN, "tone": "normal" }),
        json!({ "kind": "markdown", "text": format!("{HIDDEN}\n\n- {HIDDEN}\n\n**a**{HIDDEN}\n\n**{HIDDEN}**\n\n```\n{HIDDEN}\n```") }),
        json!({ "kind": "diff", "path": HIDDEN, "lines": [
            { "kind": "add", "text": HIDDEN, "clipped": false },
            { "kind": "hunk", "text": HIDDEN, "clipped": false }] }),
        json!({ "kind": "message", "author": HIDDEN, "tone": "normal", "text": HIDDEN, "time": HIDDEN }),
    ]
}

#[test]
fn every_part_of_a_page_writes_out_what_no_letter_carries() {
    for component in places() {
        let texts = component.to_string().matches(HIDDEN).count();
        let page = json!({ "root": 0, "nodes": [{ "component": component }] });
        let page: Page = serde_json::from_value(page).expect("a page");
        let drawn = lines(&page, 0, 1, 60, &theme(), &UNICODE);
        let shown = cells_of(&drawn, 60).concat();
        let written = shown.matches("\\u0363\\u0364ok").count();
        let picked = usize::from(component["kind"] == "select");
        assert_eq!(written + picked, texts, "{component}: {shown:?}");
    }
}

#[test]
fn a_blank_line_wider_than_the_page_is_named_and_never_stops_the_app() {
    for (blanks, width) in [(81, 80), (12, 8), (16, 10), (4_000, 20)] {
        let blank = " ".repeat(blanks);
        for (text, words) in [
            (blank.clone(), "[blankspace]"),
            (format!("a\n{blank}\nb"), "a[blankspace]b"),
        ] {
            let page = json!({ "root": 0, "nodes": [
                { "component": { "kind": "stack", "direction": "column", "gap": 0 }, "children": [1, 2] },
                { "component": { "kind": "text", "text": text, "tone": "normal" } },
                { "component": { "kind": "field", "id": "f", "label": "L", "value": text, "multiline": true } },
            ] });
            let page: Page = serde_json::from_value(page).expect("a page");
            let page = ::ui::check(page).expect("a page the app takes");
            let drawn = lines(page.page(), 0, 1, width, &theme(), &UNICODE);
            let cells = cells_of(&drawn, u16::try_from(width).expect("narrow"));
            assert_eq!(
                bare(&cells.concat()),
                format!("{words}L{words}"),
                "{blanks} {width}"
            );
        }
    }
}
