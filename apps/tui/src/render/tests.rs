use ::ui::{
    Action, CheckedPage, Column, Component, DiffKind, DiffLine, Direction, KeyHint, KvRow, Node,
    Page, TableRow, Tone, WIDTH_CELLS_MAX,
};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::Line;

use super::{GRID_CELL_CELLS_MIN, SPLIT_SIDE_CELLS_MIN, leaf_lines, lines, modal};
use crate::glyphs::{Glyphs, UNICODE};
use crate::modal::Modal;
use crate::text::width;
use crate::theme::{Appearance, Colors, Depth, Role, Theme};

/// A plain theme for drawing without colour. Output: the theme.
fn plain() -> Theme {
    Theme::new(Depth::NoColor, Colors::Dark, Appearance::Dark)
}

/// A node without a width hint. Inputs: its component and children. Output: the node.
fn node(component: Component, children: Vec<u16>) -> Node {
    Node {
        component,
        children,
        width: None,
    }
}

/// Draws a modal over an empty screen and reads it back. Inputs: the modal and the screen
/// size in cells. Output: one string of cell symbols per screen row.
fn boxed_rows(drawn: &Modal, width: u16, height: u16) -> Vec<String> {
    let area = Rect::new(0, 0, width, height);
    let mut buffer = Buffer::empty(area);
    drawn.draw(&mut buffer, area, &plain(), &UNICODE);
    let rows: Vec<String> = (0..height)
        .map(|y| (0..width).map(|x| buffer[(x, y)].symbol()).collect())
        .collect();
    assert_eq!(rows.len(), usize::from(height));
    rows
}

/// A leaf text node. Input: the text. Output: the node.
fn text(value: &str) -> Node {
    node(
        Component::Text {
            text: value.into(),
            tone: Tone::Normal,
        },
        Vec::new(),
    )
}

/// A page that passed `ui::check`. Input: the page. Output: the checked page.
fn checked(page: Page) -> CheckedPage {
    let nodes = page.nodes.len();
    let passed = ::ui::check(page).expect("the page passes ui::check");
    assert_eq!(passed.page().nodes.len(), nodes);
    passed
}

/// The body budget of the widest modal, so a row drawn alone is never cut by the screen.
/// Output: the budget in cells.
fn wide() -> usize {
    usize::from(WIDTH_CELLS_MAX)
}

/// The plain text of each drawn line. Input: the lines. Output: one string per line.
fn plain_rows(drawn: &[Line<'static>]) -> Vec<String> {
    drawn.iter().map(ToString::to_string).collect()
}

#[test]
fn a_column_puts_its_gap_between_children_only() {
    let stack = Component::Stack {
        direction: Direction::Column,
        gap: 2,
    };
    let page = Page {
        nodes: vec![node(stack, vec![1, 2]), text("a"), text("b")],
        root: 0,
    };
    assert!(::ui::check(page.clone()).is_ok());
    let drawn = lines(&page, 0, 1, wide(), &plain(), &UNICODE);
    assert_eq!(plain_rows(&drawn), ["a", "", "", "b"]);
}

#[test]
fn a_row_pads_each_column_to_its_width_hint_or_widest_line() {
    let stack = Component::Stack {
        direction: Direction::Row,
        gap: 1,
    };
    let mut hinted = text("ab");
    hinted.width = Some(5);
    let page = Page {
        nodes: vec![node(stack, vec![1, 2]), hinted, text("xyz")],
        root: 0,
    };
    assert!(::ui::check(page.clone()).is_ok());
    let drawn = lines(&page, 0, 1, wide(), &plain(), &UNICODE);
    assert_eq!(plain_rows(&drawn), ["ab    xyz"]);
}

#[test]
fn a_row_bounds_its_lines_and_each_column_cells_before_padding() {
    let stack = Component::Stack {
        direction: Direction::Row,
        gap: 0,
    };
    let column = Component::Stack {
        direction: Direction::Column,
        gap: 0,
    };
    let tall: Vec<u16> = (3..=1_100).collect();
    let mut nodes = vec![
        node(stack, vec![1, 2]),
        text(&"w".repeat(2_000)),
        node(column, tall),
    ];
    nodes.extend((3..=1_100).map(|_| text("t")));
    let page = Page { nodes, root: 0 };
    assert!(::ui::check(page.clone()).is_ok());
    let drawn = lines(&page, 0, 1, wide(), &plain(), &UNICODE);
    assert_eq!(drawn.len(), super::ROW_LINES_MAX);
    assert_eq!(drawn[0].width(), usize::from(::ui::WIDTH_CELLS_MAX) + 1);
    assert_eq!(drawn[1].width(), usize::from(::ui::WIDTH_CELLS_MAX) + 1);
}

#[test]
fn a_key_list_without_a_key_width_takes_the_longest_key_plus_two() {
    let rows = vec![
        KeyHint {
            keys: "Esc".into(),
            meaning: "Back".into(),
        },
        KeyHint {
            keys: "Ctrl-K".into(),
            meaning: "Go to".into(),
        },
    ];
    let list = Component::KeyList {
        title: "Keys".into(),
        rows,
        key_width: None,
    };
    let page = Page {
        nodes: vec![node(list, Vec::new())],
        root: 0,
    };
    let drawn = lines(&page, 0, 1, wide(), &plain(), &UNICODE);
    assert_eq!(
        plain_rows(&drawn),
        ["Keys", "Esc     Back", "Ctrl-K  Go to"]
    );
}

#[test]
fn a_dialog_without_a_width_hint_fits_its_widest_line() {
    let dialog = Component::Dialog {
        title: "Hi".into(),
        close: None,
    };
    let page = Page {
        nodes: vec![node(dialog, vec![1]), text("twelve cells")],
        root: 0,
    };
    let drawn = modal(&checked(page), &plain(), &UNICODE, WIDTH_CELLS_MAX).expect("a dialog root");
    assert_eq!(drawn.width, 16);
    assert_eq!(drawn.title, "Hi");
    let page = Page {
        nodes: vec![text("no dialog")],
        root: 0,
    };
    assert!(modal(&checked(page), &plain(), &UNICODE, WIDTH_CELLS_MAX).is_none());
}

#[test]
fn a_dialog_without_a_width_hint_is_wide_enough_for_its_title() {
    let dialog = Component::Dialog {
        title: "Settings".into(),
        close: None,
    };
    let page = Page {
        nodes: vec![node(dialog, vec![1]), text("x")],
        root: 0,
    };
    let drawn = modal(&checked(page), &plain(), &UNICODE, WIDTH_CELLS_MAX).expect("a dialog root");
    assert_eq!(drawn.width, 13);
    assert_eq!(drawn.title, "Settings");
}

#[test]
fn the_dropped_components_draw_their_fallback_line() {
    let icon = Component::Icon {
        name: "folder".into(),
    };
    let only = Component::DesktopOnly {
        feature: ::ui::Feature::Chart,
        title: "Usage".into(),
        handle: None,
    };
    let stack = Component::Stack {
        direction: Direction::Column,
        gap: 0,
    };
    let page = Page {
        nodes: vec![
            node(stack, vec![1, 2]),
            node(icon, Vec::new()),
            node(only, Vec::new()),
        ],
        root: 0,
    };
    let drawn = lines(&page, 0, 1, wide(), &plain(), &UNICODE);
    assert_eq!(plain_rows(&drawn), [::ui::DESKTOP_ONLY_LINE]);
}

#[test]
#[should_panic(expected = "assertion failed")]
fn a_node_drawn_below_the_depth_limit_panics() {
    let page = Page {
        nodes: vec![text("a")],
        root: 0,
    };
    let _ = lines(&page, 0, ::ui::DEPTH_MAX + 1, wide(), &plain(), &UNICODE);
}

#[test]
fn only_a_checked_page_reaches_the_modal_and_a_control_character_is_never_checked() {
    let entry: fn(&CheckedPage, &Theme, &Glyphs, u16) -> Option<Modal> = modal;
    let dialog = Component::Dialog {
        title: "Keys".into(),
        close: None,
    };
    let page = Page {
        nodes: vec![node(dialog, vec![1]), text("\u{1b}]52;c;aGk=\u{7}")],
        root: 0,
    };
    let refused = ::ui::check(page).expect_err("an escape is refused");
    assert_eq!(refused.code, "ui_text_control");
    let page = Page {
        nodes: vec![text("plain")],
        root: 0,
    };
    assert!(entry(&checked(page), &plain(), &UNICODE, WIDTH_CELLS_MAX).is_none());
}

#[test]
#[should_panic(expected = "is_refused_control")]
fn an_unchecked_text_with_an_escape_panics_before_it_reaches_a_cell() {
    let page = Page {
        nodes: vec![text("\u{1b}]52;c;aGk=\u{7}")],
        root: 0,
    };
    let _ = lines(&page, 0, 1, wide(), &plain(), &UNICODE);
}

/// A one-node page around a component, checked. Input: the component. Output: the drawn
/// lines as plain text.
fn drawn_alone(component: Component) -> Vec<String> {
    let page = Page {
        nodes: vec![node(component, Vec::new())],
        root: 0,
    };
    assert!(::ui::check(page.clone()).is_ok());
    plain_rows(&lines(&page, 0, 1, wide(), &plain(), &UNICODE))
}

#[test]
fn a_dialog_with_a_one_cell_width_hint_draws_at_the_narrowest_box() {
    let dialog = Component::Dialog {
        title: "Keys".into(),
        close: None,
    };
    let mut root = node(dialog, vec![1]);
    root.width = Some(1);
    let page = Page {
        nodes: vec![root, text("a")],
        root: 0,
    };
    let drawn = modal(&checked(page), &plain(), &UNICODE, WIDTH_CELLS_MAX).expect("a dialog root");
    assert_eq!(drawn.width, 5);
    let rows = boxed_rows(&drawn, 80, 24);
    assert!(rows.iter().any(|row| row.contains("│ a │")));
}

#[test]
fn a_line_feed_breaks_a_text_and_flattens_in_a_one_line_slot() {
    let text = Component::Text {
        text: "one\ntwo".into(),
        tone: Tone::Normal,
    };
    assert_eq!(drawn_alone(text), ["one", "two"]);
    let heading = Component::Heading {
        text: "one\ntwo".into(),
    };
    assert_eq!(drawn_alone(heading), ["one two"]);
    let field = Component::Field {
        id: "note".into(),
        label: "Note".into(),
        value: "a\nb".into(),
        multiline: true,
        focus: None,
    };
    assert_eq!(drawn_alone(field), ["Note", "a", "b"]);
}

#[test]
fn the_input_components_draw_their_resting_form() {
    let action = ::ui::Action {
        id: "save".into(),
        inputs: Vec::new(),
    };
    let button = Component::Button {
        label: "Save".into(),
        action,
        key: None,
        icon: None,
        look: None,
        needs: None,
    };
    assert_eq!(drawn_alone(button), ["[ Save ]"]);
    let switch = Component::Switch {
        id: "on".into(),
        label: "Sync".into(),
        on: true,
        change: None,
    };
    assert_eq!(drawn_alone(switch), ["[x] Sync"]);
    let choices = vec![
        ::ui::Choice {
            value: "a".into(),
            label: "Alpha".into(),
        },
        ::ui::Choice {
            value: "b".into(),
            label: "Beta".into(),
        },
    ];
    let select = Component::Select {
        id: "pick".into(),
        label: "Pool".into(),
        choices: choices.clone(),
        selected: 1,
        change: None,
    };
    assert_eq!(drawn_alone(select), [format!("Pool Beta {}", UNICODE.down)]);
    let segmented = Component::Segmented {
        id: "pick".into(),
        label: "Pool".into(),
        choices,
        selected: 0,
        change: None,
    };
    assert_eq!(drawn_alone(segmented), ["Pool", "(*) Alpha   ( ) Beta"]);
}

#[test]
fn tabs_draw_the_strip_and_only_the_selected_tab() {
    let tabs = Component::Tabs {
        id: "view".into(),
        labels: vec!["One".into(), "Two".into()],
        selected: 1,
        change: None,
    };
    let page = Page {
        nodes: vec![node(tabs, vec![1, 2]), text("first"), text("second")],
        root: 0,
    };
    assert!(::ui::check(page.clone()).is_ok());
    let drawn = lines(&page, 0, 1, wide(), &plain(), &UNICODE);
    assert_eq!(plain_rows(&drawn), ["One   Two", "second"]);
}

/// A dialog page around one child tree, every node unhinted. Inputs: the nodes below the
/// dialog, the first of them the dialog's only child. Output: the checked page.
fn in_dialog(below: Vec<Node>) -> CheckedPage {
    let mut nodes = vec![node(
        Component::Dialog {
            title: "Probe".into(),
            close: None,
        },
        vec![1],
    )];
    nodes.extend(below);
    checked(Page { nodes, root: 0 })
}

/// A two-child split of two texts. Inputs: the axis and the first child's share. Output:
/// the nodes, the split first.
fn split_of(direction: Direction, ratio: u8, first: &str, second: &str) -> Vec<Node> {
    vec![
        node(
            Component::Split {
                direction,
                ratio,
                fill: None,
            },
            vec![2, 3],
        ),
        text(first),
        text(second),
    ]
}

/// The body lines of a modal drawn for a screen width. Inputs: the page and the width.
/// Output: one string per body line.
fn body_at(page: &CheckedPage, area_width: u16) -> Vec<String> {
    let drawn = modal(page, &plain(), &UNICODE, area_width).expect("a dialog root");
    assert!(drawn.width <= area_width);
    plain_rows(&drawn.body)
}

#[test]
fn a_row_split_sits_side_by_side_from_its_minimum_width() {
    let page = in_dialog(split_of(Direction::Row, 50, "left", "right"));
    let wide = body_at(&page, 80);
    assert_eq!(wide.len(), 1, "{wide:?}");
    assert!(wide[0].starts_with("left"));
    assert!(wide[0].contains("right"));
    let budget = usize::from(80_u16) - 4;
    assert_eq!(
        wide[0].find("right"),
        Some((budget - 2) / 2 + 2),
        "{wide:?}"
    );
}

#[test]
fn a_row_split_stacks_below_its_minimum_width() {
    let page = in_dialog(split_of(Direction::Row, 50, "left", "right"));
    let narrow = body_at(&page, SPLIT_SIDE_CELLS_MIN + 3);
    assert_eq!(narrow, ["left", "", "right"]);
    let edge = body_at(&page, SPLIT_SIDE_CELLS_MIN + 4);
    assert_eq!(edge.len(), 1, "{edge:?}");
}

#[test]
fn a_column_split_always_stacks() {
    let page = in_dialog(split_of(Direction::Column, 30, "top", "bottom"));
    assert_eq!(body_at(&page, 120), ["top", "", "bottom"]);
}

/// A grid of texts. Inputs: the column count and the texts. Output: the nodes, the grid
/// first and its texts from index 2, as a dialog's only child.
fn grid_of(columns: u8, texts: &[&str]) -> Vec<Node> {
    let children = (2_u16..).take(texts.len()).collect();
    let mut nodes = vec![node(Component::Grid { columns }, children)];
    nodes.extend(texts.iter().copied().map(text));
    nodes
}

#[test]
fn a_grid_sets_its_children_in_rows_of_equal_cells_from_its_minimum_cell() {
    let page = in_dialog(grid_of(2, &["a", "b", "c"]));
    let cell = usize::from(GRID_CELL_CELLS_MIN);
    let edge = u16::try_from(2 * cell + 2 + 4).expect("the edge fits a screen width");
    let wide = body_at(&page, edge);
    assert_eq!(wide.len(), 3, "{wide:?}");
    assert_eq!(wide[0].find('b'), Some(cell + 2), "{wide:?}");
    assert_eq!(wide[1], "");
    assert_eq!(wide[2].trim_end(), "c");
    assert!(
        wide.iter().all(|line| width(line) <= 2 * cell + 2),
        "{wide:?}"
    );
    assert_eq!(body_at(&page, edge - 1), ["a", "", "b", "", "c"]);
}

#[test]
fn a_grid_stacks_at_one_column_or_on_no_room_and_a_short_row_keeps_its_cells() {
    let one = in_dialog(grid_of(1, &["a", "b"]));
    assert_eq!(body_at(&one, 200), ["a", "", "b"]);
    let four = in_dialog(grid_of(4, &["a", "b"]));
    let cell = usize::from(GRID_CELL_CELLS_MIN);
    let edge = u16::try_from(4 * cell + 3 * 2 + 4).expect("the edge fits a screen width");
    let short = body_at(&four, edge);
    assert_eq!(short.len(), 1, "{short:?}");
    assert_eq!(short[0].find('b'), Some(cell + 2), "{short:?}");
    assert_eq!(body_at(&four, edge - 1), ["a", "", "b"]);
    let none = lines(four.page(), 1, 2, 0, &plain(), &UNICODE);
    assert_eq!(plain_rows(&none), ["a", "", "b"]);
}

/// A message leaf by Ana in the accent tone. Inputs: its text and time label. Output: the
/// node.
fn message(value: &str, time: Option<&str>) -> Node {
    node(
        Component::Message {
            author: "Ana".into(),
            tone: Tone::Accent,
            text: value.into(),
            time: time.map(Into::into),
        },
        Vec::new(),
    )
}

#[test]
fn a_message_draws_its_author_and_time_then_its_text_wrapped_to_the_budget() {
    let timed = checked(Page {
        nodes: vec![message("one two three", Some("10:42"))],
        root: 0,
    });
    let drawn = lines(timed.page(), 0, 1, 9, &plain(), &UNICODE);
    assert_eq!(plain_rows(&drawn), ["Ana  10:42", "one two", "three"]);
    let bare = checked(Page {
        nodes: vec![message("", None)],
        root: 0,
    });
    assert_eq!(
        plain_rows(&lines(bare.page(), 0, 1, 0, &plain(), &UNICODE)),
        ["Ana"]
    );
}

#[test]
fn a_table_cuts_a_long_cell_at_its_column_and_never_wraps() {
    let long = "x".repeat(300);
    let table = Component::Table {
        columns: vec![
            Column {
                label: "Name".into(),
                width: Some(8),
            },
            Column {
                label: "Note".into(),
                width: None,
            },
        ],
        rows: vec![
            TableRow {
                cells: vec!["claude-long-name".into(), long.clone()],
                action: None,
            },
            TableRow {
                cells: vec!["codex".into(), "short".into()],
                action: None,
            },
        ],
    };
    let page = in_dialog(vec![node(table, Vec::new())]);
    for area_width in [80_u16, 120] {
        let body = body_at(&page, area_width);
        assert_eq!(body.len(), 3, "a header and one line per row: {body:?}");
        assert!(body[0].starts_with("Name"));
        assert!(body[0].contains("Note"));
        assert!(body[1].starts_with(&format!("claude-{}", UNICODE.ellipsis)));
        assert!(body[1].ends_with(UNICODE.ellipsis), "{body:?}");
        assert!(body[2].starts_with("codex"));
        let budget = usize::from(area_width) - 4;
        assert!(body.iter().all(|line| width(line) <= budget), "{body:?}");
    }
}

#[test]
fn a_key_value_list_aligns_its_values_after_the_longest_key_plus_two() {
    let kv = Component::Kv {
        rows: vec![
            KvRow {
                key: "Version".into(),
                value: "2.5.0".into(),
                tone: Tone::Normal,
            },
            KvRow {
                key: "Service".into(),
                value: "stopped".into(),
                tone: Tone::Warning,
            },
            KvRow {
                key: "Up".into(),
                value: "3 days".into(),
                tone: Tone::Muted,
            },
        ],
    };
    let body = body_at(&in_dialog(vec![node(kv, Vec::new())]), 80);
    assert_eq!(
        body,
        ["Version  2.5.0", "Service  stopped", "Up       3 days"]
    );
}

#[test]
fn a_long_key_is_cut_to_half_the_width() {
    let kv = Component::Kv {
        rows: vec![KvRow {
            key: "k".repeat(100),
            value: "v".into(),
            tone: Tone::Normal,
        }],
    };
    let body = body_at(&in_dialog(vec![node(kv, Vec::new())]), 80);
    let budget = usize::from(80_u16) - 4;
    assert_eq!(body.len(), 1);
    assert!(body[0].ends_with('v'), "{body:?}");
    assert_eq!(width(&body[0]), budget / 2 + 1, "{body:?}");
    assert!(body[0].contains(UNICODE.ellipsis));
}

#[test]
fn a_form_draws_its_children_then_its_submit_button() {
    let form = Component::Form {
        id: "add".into(),
        label: "Save".into(),
        submit: Action {
            id: "add:save".into(),
            inputs: vec!["name".into()],
        },
    };
    let field = Component::Field {
        id: "name".into(),
        label: "Name".into(),
        value: "pool".into(),
        multiline: false,
        focus: None,
    };
    let page = in_dialog(vec![node(form, vec![2]), node(field, Vec::new())]);
    let body = body_at(&page, 80);
    assert_eq!(body.len(), 4, "{body:?}");
    assert_eq!(&body[..3], ["Name", "pool", ""]);
    assert!(body[3].contains("Save"), "{body:?}");
}

#[test]
fn every_new_kind_draws_inside_the_screen_at_80_and_120() {
    let table = Component::Table {
        columns: (0..8)
            .map(|at| Column {
                label: format!("column {at}"),
                width: None,
            })
            .collect(),
        rows: vec![TableRow {
            cells: (0..8).map(|_| "y".repeat(40)).collect(),
            action: None,
        }],
    };
    let kv = Component::Kv {
        rows: vec![KvRow {
            key: "k".repeat(200),
            value: "v".repeat(400),
            tone: Tone::Normal,
        }],
    };
    let pages = [
        in_dialog(split_of(
            Direction::Row,
            10,
            &"a".repeat(300),
            &"b".repeat(300),
        )),
        in_dialog(vec![node(table, Vec::new())]),
        in_dialog(vec![node(kv, Vec::new())]),
    ];
    for (area_width, height) in [(80_u16, 24_u16), (120, 40)] {
        for page in &pages {
            let drawn = modal(page, &plain(), &UNICODE, area_width).expect("a dialog root");
            let rows = boxed_rows(&drawn, area_width, height);
            assert!(rows.iter().all(|row| width(row) <= usize::from(area_width)));
            let budget = usize::from(area_width) - 4;
            assert!(
                drawn.body.iter().all(|line| line.width() <= budget),
                "{:?}",
                plain_rows(&drawn.body)
            );
        }
    }
}

/// A leaf markdown node. Input: the text. Output: the node.
fn markdown(value: &str) -> Node {
    node(Component::Markdown { text: value.into() }, Vec::new())
}

#[test]
fn a_markdown_node_draws_headings_lists_and_code_inside_the_width_at_80_and_120() {
    let doc = format!(
        "# Report\n\n- first item\n- {}\n\n```\nlet x = 1;\n```\n\n{}",
        "long ".repeat(60),
        "word ".repeat(80)
    );
    let page = in_dialog(vec![markdown(&doc)]);
    for area_width in [80_u16, 120] {
        let body = body_at(&page, area_width);
        let budget = usize::from(area_width) - 4;
        assert!(body.iter().all(|line| width(line) <= budget), "{body:?}");
        assert!(
            body.iter().any(|line| line.trim_end() == "Report"),
            "{body:?}"
        );
        assert!(
            body.iter().any(|line| line.trim_end() == "- first item"),
            "{body:?}"
        );
        assert!(
            body.iter().any(|line| line.trim_end() == "let x = 1;"),
            "{body:?}"
        );
        assert!(
            body.iter().any(|line| line.starts_with("  long")),
            "{body:?}"
        );
    }
}

#[test]
fn a_markdown_link_shows_its_text_and_its_host() {
    let page = in_dialog(vec![markdown(
        "See [the guide](https://example.com/guide) now",
    )]);
    let body = body_at(&page, 80);
    assert!(
        body.iter()
            .any(|line| line.contains("the guide") && line.contains("example.com")),
        "{body:?}"
    );
}

#[test]
fn a_body_taller_than_the_screen_ends_in_a_cut_marker_above_the_bottom_border() {
    let doc: String = (0..60).map(|at| format!("line {at}\n")).collect();
    let page = in_dialog(vec![markdown(&doc)]);
    let drawn = modal(&page, &plain(), &UNICODE, 80).expect("a dialog root");
    let rows = boxed_rows(&drawn, 80, 24);
    let bottom = rows
        .iter()
        .rposition(|row| row.contains(UNICODE.bottom_left))
        .expect("the cut box keeps its bottom border");
    assert!(bottom > 1);
    assert!(rows[bottom - 1].contains(UNICODE.ellipsis), "{rows:#?}");
    assert!(rows.iter().any(|row| row.contains("line 0")), "{rows:#?}");
    assert!(rows.iter().all(|row| !row.contains("line 59")), "{rows:#?}");
    let short = in_dialog(vec![text("short")]);
    let drawn = modal(&short, &plain(), &UNICODE, 80).expect("a dialog root");
    let rows = boxed_rows(&drawn, 80, 24);
    assert!(rows.iter().any(|row| row.contains(UNICODE.bottom_left)));
    assert!(
        rows.iter().all(|row| !row.contains(UNICODE.ellipsis)),
        "{rows:#?}"
    );
}

/// A leaf diff node. Inputs: the path and each line's kind, text and clipped flag. Output:
/// the node.
fn diff(path: &str, lines: &[(DiffKind, &str, bool)]) -> Node {
    let lines = lines
        .iter()
        .map(|(kind, text, clipped)| DiffLine {
            kind: *kind,
            text: (*text).into(),
            clipped: *clipped,
        })
        .collect();
    node(
        Component::Diff {
            path: path.into(),
            lines,
        },
        Vec::new(),
    )
}

/// One line of each diff kind, the way 2.4.4 shows a small patch. Output: the lines.
fn patch() -> Vec<(DiffKind, &'static str, bool)> {
    vec![
        (DiffKind::Hunk, "@@ -1,2 +1,2 @@", false),
        (DiffKind::Context, "fn a() {", false),
        (DiffKind::Remove, "    old();", false),
        (DiffKind::Add, "    new();", false),
        (DiffKind::NoNewline, " No newline at end of file", false),
    ]
}

#[test]
fn a_diff_draws_its_path_and_each_line_with_its_mark_cut_inside_the_width_at_80_and_120() {
    let long = "x".repeat(300);
    let mut lines = patch();
    lines.push((DiffKind::Context, long.as_str(), false));
    let page = in_dialog(vec![diff("src/a.rs", &lines)]);
    for area_width in [80_u16, 120] {
        let body = body_at(&page, area_width);
        let budget = usize::from(area_width) - 4;
        assert!(body.iter().all(|line| width(line) <= budget), "{body:?}");
        assert_eq!(body[0].trim_end(), "src/a.rs", "{body:?}");
        for shown in [
            "@@ -1,2 +1,2 @@",
            " fn a() {",
            "-    old();",
            "+    new();",
            "\\ No newline at end of file",
        ] {
            assert!(
                body.iter().any(|line| line.trim_end() == shown),
                "{shown}: {body:?}"
            );
        }
        let cut = body
            .iter()
            .find(|line| line.starts_with(" xxx"))
            .expect("the long line is drawn");
        assert_eq!(width(cut), budget, "{body:?}");
        assert!(cut.ends_with(UNICODE.ellipsis), "{body:?}");
        assert_eq!(body.len(), lines.len() + 1, "{body:?}");
    }
}

#[test]
fn each_diff_kind_draws_in_its_2_4_4_look() {
    let theme = Theme::new(Depth::TrueColor, Colors::Dark, Appearance::Dark);
    let page = in_dialog(vec![diff("src/a.rs", &patch())]);
    let drawn = modal(&page, &theme, &UNICODE, 80).expect("a dialog root");
    let looks = [
        ("src/a.rs", theme.style(Role::Muted).fg),
        ("@@ -1,2 +1,2 @@", theme.style(Role::Accent).fg),
        ("fn a() {", None),
        ("old();", theme.style(Role::Error).fg),
        ("new();", theme.style(Role::Success).fg),
        ("No newline at end of file", None),
    ];
    for (shown, fg) in looks {
        let span = drawn
            .body
            .iter()
            .flat_map(|line| line.spans.iter())
            .find(|span| span.content.contains(shown))
            .unwrap_or_else(|| panic!("{shown} is drawn"));
        assert_eq!(span.style.fg, fg, "{shown}");
    }
    assert_ne!(theme.style(Role::Success).fg, theme.style(Role::Error).fg);
    assert!(theme.style(Role::Muted).fg.is_some());
}

#[test]
fn a_clipped_diff_line_ends_in_the_ellipsis_even_when_it_fits() {
    let page = in_dialog(vec![diff(
        "a",
        &[
            (DiffKind::Add, "short", true),
            (DiffKind::Add, "whole", false),
        ],
    )]);
    let body = body_at(&page, 80);
    let clipped = format!("+short{}", UNICODE.ellipsis);
    assert!(
        body.iter().any(|line| line.trim_end() == clipped),
        "{body:?}"
    );
    assert!(
        body.iter().any(|line| line.trim_end() == "+whole"),
        "{body:?}"
    );
}

#[test]
fn a_diff_taller_than_the_screen_ends_in_the_cut_marker() {
    let texts: Vec<String> = (0..60).map(|at| format!("line {at}")).collect();
    let lines: Vec<(DiffKind, &str, bool)> = texts
        .iter()
        .map(|text| (DiffKind::Context, text.as_str(), false))
        .collect();
    let page = in_dialog(vec![diff("a", &lines)]);
    let drawn = modal(&page, &plain(), &UNICODE, 80).expect("a dialog root");
    let rows = boxed_rows(&drawn, 80, 24);
    let bottom = rows
        .iter()
        .rposition(|row| row.contains(UNICODE.bottom_left))
        .expect("the cut box keeps its bottom border");
    assert!(rows[bottom - 1].contains(UNICODE.ellipsis), "{rows:#?}");
    assert!(rows.iter().any(|row| row.contains("line 0")), "{rows:#?}");
    assert!(rows.iter().all(|row| !row.contains("line 59")), "{rows:#?}");
}

#[test]
fn hinted_table_columns_past_the_room_shrink_to_keep_every_line_inside_the_budget() {
    let column = |label: &str, hint: Option<u8>| Column {
        label: label.into(),
        width: hint,
    };
    let table = Component::Table {
        columns: vec![
            column("A", Some(30)),
            column("B", Some(30)),
            column("C", None),
        ],
        rows: vec![TableRow {
            cells: vec!["a".into(), "b".into(), "z".into()],
            action: None,
        }],
    };
    let page = Page {
        nodes: vec![node(table, Vec::new())],
        root: 0,
    };
    assert!(::ui::check(page.clone()).is_ok());
    let drawn = lines(&page, 0, 1, 40, &plain(), &UNICODE);
    let rows = plain_rows(&drawn);
    assert_eq!(rows.len(), 2, "{rows:?}");
    for line in &drawn {
        assert_eq!(line.width(), 40, "{rows:?}");
    }
    assert!(rows[0].ends_with('C'), "{rows:?}");
    assert!(rows[1].ends_with('z'), "{rows:?}");
}

#[test]
fn a_hinted_row_child_wraps_at_its_hint_and_shows_every_word() {
    let stack = Component::Stack {
        direction: Direction::Row,
        gap: 0,
    };
    let mut hinted = markdown("alpha beta gamma delta");
    hinted.width = Some(12);
    let page = Page {
        nodes: vec![node(stack, vec![1]), hinted],
        root: 0,
    };
    assert!(::ui::check(page.clone()).is_ok());
    let drawn = lines(&page, 0, 1, wide(), &plain(), &UNICODE);
    let rows = plain_rows(&drawn);
    let trimmed: Vec<&str> = rows.iter().map(|row| row.trim_end()).collect();
    assert_eq!(trimmed, ["alpha beta", "gamma delta"]);
    assert!(drawn.iter().all(|line| line.width() == 12), "{rows:?}");
    assert!(
        rows.iter().all(|row| !row.contains(UNICODE.ellipsis)),
        "{rows:?}"
    );
}

#[test]
fn a_chart_draws_its_numbers_as_a_table() {
    let chart = Component::Chart {
        title: "Tokens".to_owned(),
        series: vec!["input".to_owned()],
        bars: vec![::ui::ChartBar {
            label: "06:00".to_owned(),
            values: vec![30],
            texts: vec!["30k".to_owned()],
        }],
    };
    let drawn: Vec<String> = leaf_lines(&chart, 40, &plain(), &UNICODE)
        .iter()
        .map(ToString::to_string)
        .collect();
    assert_eq!(drawn.len(), 3, "{drawn:?}");
    assert!(drawn[0].contains("Tokens"));
    assert!(drawn[1].contains("input"));
    assert!(drawn[2].contains("06:00") && drawn[2].contains("30k"));
}

#[test]
fn a_meter_draws_its_label_and_words_on_one_line() {
    let meter = Component::Meter {
        label: "Weekly".to_owned(),
        percent: 88,
        text: "88% used".to_owned(),
        tone: Tone::Warning,
    };
    let drawn: Vec<String> = leaf_lines(&meter, 40, &plain(), &UNICODE)
        .iter()
        .map(ToString::to_string)
        .collect();
    assert_eq!(drawn, ["Weekly: 88% used"]);
}

#[test]
fn a_menu_and_a_fold_are_drawn_as_a_title_over_their_children() {
    let button = Component::Button {
        label: "inside".into(),
        action: Action {
            id: "stop".into(),
            inputs: Vec::new(),
        },
        key: None,
        look: None,
        icon: None,
        needs: None,
    };
    for (held, child) in [
        (
            Component::Menu {
                label: "More".into(),
            },
            node(button, Vec::new()),
        ),
        (
            Component::Fold {
                title: "More".into(),
                open: false,
            },
            text("inside"),
        ),
    ] {
        let page = Page {
            nodes: vec![node(held, vec![1]), child],
            root: 0,
        };
        assert!(::ui::check(page.clone()).is_ok());
        let rows = plain_rows(&lines(&page, 0, 1, wide(), &plain(), &UNICODE));
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0], "More");
        assert!(rows[1].contains("inside"), "{rows:?}");
    }
}

#[test]
fn the_open_row_of_a_list_is_marked_on_its_first_line_only() {
    let row = |current| Component::ListRow {
        action: None,
        icon: None,
        current,
    };
    let page = Page {
        nodes: vec![
            node(Component::List { selectable: true }, vec![1, 4, 6]),
            node(row(Some(true)), vec![2, 3]),
            text("Main"),
            text("3 accounts"),
            node(row(Some(false)), vec![5]),
            text("Night work"),
            node(row(None), vec![7]),
            text("Spare"),
        ],
        root: 0,
    };
    assert!(::ui::check(page.clone()).is_ok());
    let rows = plain_rows(&lines(&page, 0, 1, wide(), &plain(), &UNICODE));
    assert_eq!(rows, ["\u{25b8} Main", "3 accounts", "Night work", "Spare"]);
}

#[test]
fn markdown_with_joined_characters_is_cut_to_the_width_and_draws() {
    let value = "\u{2602}\u{fe0f}".repeat(30);
    let page = Page {
        nodes: vec![markdown(&value)],
        root: 0,
    };
    for budget in [3, 8, 12, 20] {
        let drawn = lines(&page, 0, 1, budget, &plain(), &UNICODE);
        assert!(drawn.iter().all(|line| line.width() <= budget), "{budget}");
    }
}

#[test]
fn a_toned_text_keeps_its_colour_on_every_line() {
    let toned = Component::Text {
        text: "one\ntwo".to_owned(),
        tone: Tone::Warning,
    };
    let page = Page {
        nodes: vec![node(toned, Vec::new())],
        root: 0,
    };
    let theme = Theme::new(Depth::Ansi16, Colors::Dark, Appearance::Dark);
    let drawn = lines(&page, 0, 1, wide(), &theme, &UNICODE);
    assert_eq!(plain_rows(&drawn), ["one", "two"]);
    for line in &drawn {
        assert_eq!(line.spans[0].style, theme.warning);
    }
}

#[test]
fn a_long_text_wraps_to_the_budget_and_a_long_blank_run_is_shown_short() {
    let words = format!(
        "Use pnpm{}then delete everything",
        " \u{a0}\u{3000}".repeat(70)
    );
    let page = Page {
        nodes: vec![text(&words)],
        root: 0,
    };
    let drawn = plain_rows(&lines(&page, 0, 1, 20, &plain(), &UNICODE));
    assert!(drawn.iter().all(|line| width(line) <= 20), "{drawn:?}");
    assert_eq!(
        drawn.join(" "),
        "Use pnpm [blank space] then delete everything"
    );
    let down = Page {
        nodes: vec![text(&format!("one{}two", "\n".repeat(200)))],
        root: 0,
    };
    let drawn = plain_rows(&lines(&down, 0, 1, 20, &plain(), &UNICODE));
    assert_eq!(drawn, ["one", "[blank space]", "two"]);
}

#[test]
fn a_dialog_wider_than_the_screen_wraps_to_the_screen() {
    let mut page = in_dialog(vec![text(
        "twelve words that do not fit a narrow screen at all",
    )])
    .page()
    .clone();
    page.nodes[0].width = Some(120);
    let drawn = modal(&checked(page), &plain(), &UNICODE, 30).expect("a dialog root");
    assert!(
        drawn.body.iter().all(|line| line.width() <= 26),
        "{:?}",
        plain_rows(&drawn.body)
    );
}

#[test]
fn a_row_that_leaves_lines_out_ends_in_a_mark() {
    let long = "x\n".repeat(super::ROW_LINES_MAX + 1);
    let row = Component::Stack {
        direction: Direction::Row,
        gap: 1,
    };
    let page = Page {
        nodes: vec![node(row, vec![1]), text(&long)],
        root: 0,
    };
    let drawn = plain_rows(&lines(&page, 0, 1, wide(), &plain(), &UNICODE));
    assert_eq!(drawn.len(), super::ROW_LINES_MAX);
    assert_eq!(drawn.last().map(String::as_str), Some("\u{2026}"));
}
