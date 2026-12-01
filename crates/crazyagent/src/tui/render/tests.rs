use ::ui::{CheckedPage, Component, Direction, KeyHint, Node, Page, Tone};
use ratatui::text::Line;

use super::super::ctx::Load;
use super::super::frame::Modal;
use super::super::glyphs::{Glyphs, UNICODE};
use super::super::keys::Key;
use super::super::render_tests::{
    accounts, check, draw_rows, old_date, pools, project_swaps, projects, ready, shell_at, swapped,
};
use super::super::screens::Place;
use super::super::theme::{Appearance, Colors, Depth, Theme};
use super::{lines, modal};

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
    let drawn = lines(&page, 0, 1, &plain(), &UNICODE);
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
    let drawn = lines(&page, 0, 1, &plain(), &UNICODE);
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
    let drawn = lines(&page, 0, 1, &plain(), &UNICODE);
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
    let drawn = lines(&page, 0, 1, &plain(), &UNICODE);
    assert_eq!(
        plain_rows(&drawn),
        ["Keys", "Esc     Back", "Ctrl-K  Go to"]
    );
}

#[test]
fn a_dialog_without_a_width_hint_fits_its_widest_line() {
    let dialog = Component::Dialog { title: "Hi".into() };
    let page = Page {
        nodes: vec![node(dialog, vec![1]), text("twelve cells")],
        root: 0,
    };
    let drawn = modal(&checked(page), &plain(), &UNICODE).expect("a dialog root");
    assert_eq!(drawn.width, 16);
    assert_eq!(drawn.title, "Hi");
    let page = Page {
        nodes: vec![text("no dialog")],
        root: 0,
    };
    assert!(modal(&checked(page), &plain(), &UNICODE).is_none());
}

#[test]
fn a_dialog_without_a_width_hint_is_wide_enough_for_its_title() {
    let dialog = Component::Dialog {
        title: "Settings".into(),
    };
    let page = Page {
        nodes: vec![node(dialog, vec![1]), text("x")],
        root: 0,
    };
    let drawn = modal(&checked(page), &plain(), &UNICODE).expect("a dialog root");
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
    let drawn = lines(&page, 0, 1, &plain(), &UNICODE);
    assert_eq!(plain_rows(&drawn), [::ui::DESKTOP_ONLY_LINE]);
}

#[test]
#[should_panic(expected = "assertion failed")]
fn a_node_drawn_below_the_depth_limit_panics() {
    let page = Page {
        nodes: vec![text("a")],
        root: 0,
    };
    let _ = lines(&page, 0, ::ui::DEPTH_MAX + 1, &plain(), &UNICODE);
}

#[test]
fn only_a_checked_page_reaches_the_modal_and_a_control_character_is_never_checked() {
    let entry: fn(&CheckedPage, &Theme, &Glyphs) -> Option<Modal> = modal;
    let dialog = Component::Dialog {
        title: "Keys".into(),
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
    assert!(entry(&checked(page), &plain(), &UNICODE).is_none());
}

/// The keys help as a page for the TUI, built the way a plugin would from the client's own
/// keys: a 74-cell dialog, a 36-cell and a 32-cell column of key lists, and the closing note.
/// Inputs: the top screen's keys and the glyph set. Output: the page.
fn keys_page(screen: &[super::super::frame::Hint], glyphs: &Glyphs) -> CheckedPage {
    let hints = |pairs: &[(&str, &str)]| -> Vec<KeyHint> {
        let hint = |(keys, meaning): &(&str, &str)| KeyHint {
            keys: (*keys).to_owned(),
            meaning: (*meaning).to_owned(),
        };
        pairs.iter().map(hint).collect()
    };
    let arrows = format!("{}{}", glyphs.left, glyphs.right);
    let vertical = format!("{}{}", glyphs.up, glyphs.down);
    let shift = format!("Shift-{arrows}");
    let list = |title: &str, rows: Vec<KeyHint>, key_width: u8| Node {
        component: Component::KeyList {
            title: title.to_owned(),
            rows,
            key_width: Some(key_width),
        },
        children: Vec::new(),
        width: None,
    };
    let stack = |direction, gap, children: Vec<u16>, width| Node {
        component: Component::Stack { direction, gap },
        children,
        width,
    };
    let everywhere = hints(&[
        ("Ctrl-K", "Go to anything"),
        ("Esc", "Back or cancel"),
        ("Tab", "Next field or panel"),
        ("Shift-Tab", "Previous"),
        (&shift, "Next tab"),
        ("?", "This help"),
        ("Ctrl-Q", "Quit"),
    ]);
    let fields = hints(&[
        (&arrows, "Move the cursor"),
        ("Ctrl-A E", "Start, end"),
        ("Ctrl-W", "Delete a word"),
        ("Ctrl-U", "Clear the field"),
        ("Ctrl-J", "New line"),
        ("Shift-Enter", "New line, if supported"),
    ]);
    let lists = hints(&[
        (&vertical, "Move"),
        ("PgUp PgDn", "Page"),
        ("Home End", "First, last"),
        ("/", "Filter"),
        ("Space", "Select"),
        ("Enter", "Open"),
    ]);
    let here: Vec<KeyHint> = screen
        .iter()
        .map(|item| KeyHint {
            keys: item.key.clone(),
            meaning: item.label.clone(),
        })
        .collect();
    let note = "Letter keys work outside fields. In tmux, use Ctrl-J for a new line.";
    let nodes = vec![
        Node {
            component: Component::Dialog {
                title: "Keys".into(),
            },
            children: vec![1],
            width: Some(74),
        },
        stack(Direction::Column, 1, vec![2, 3], None),
        stack(Direction::Row, 0, vec![4, 5], None),
        Node {
            component: Component::Text {
                text: note.into(),
                tone: Tone::Muted,
            },
            children: Vec::new(),
            width: None,
        },
        stack(Direction::Column, 1, vec![6, 7], Some(36)),
        stack(Direction::Column, 2, vec![8, 9], Some(32)),
        list("Everywhere", everywhere, 13),
        list("Text fields", fields, 13),
        list("Lists", lists, 10),
        list("This screen", here, 10),
    ];
    checked(Page { nodes, root: 0 })
}

/// Opens the keys help plugin on Home, set up as the Home golden is, for one terminal size,
/// checks its page is the tree the TUI help is built from, then checks the whole frame
/// against the design frame with the Home golden's date swaps. Inputs: the size.
fn keys_page_draws_the_help_golden(width: u16, height: u16) {
    let mut ctx = ready(width, height);
    ctx.store.projects = Load::Ready(projects());
    ctx.store.pools = Load::Ready(pools());
    ctx.store.accounts = Load::Ready(accounts());
    let looks = ready(width, height);
    let mut shell = shell_at(ctx, Place::Home);
    shell.arrive(super::super::seam::Arrival::Pools(Ok(pools())));
    shell.key(Key::Char('?'));
    assert!(!shell.plugin_running(), "the keys help settles on open");
    let page = shell.plugin_page().expect("? opens the keys help").clone();
    let screen = shell.screen_keys();
    assert!(!screen.is_empty());
    assert_eq!(page.page(), keys_page(&screen, looks.glyphs).page());
    let rows = draw_rows(width, height, |frame| shell.draw(frame));
    let swaps = project_swaps(&old_date());
    check(&format!("help-{width}"), &rows, &swapped(&swaps));
}

#[test]
fn the_keys_page_draws_the_help_80_golden() {
    keys_page_draws_the_help_golden(80, 24);
}

#[test]
fn the_keys_page_draws_the_help_120_golden() {
    keys_page_draws_the_help_golden(120, 36);
}

#[test]
fn the_keys_page_renders_with_the_engine_down() {
    for (width, height) in [(120, 36), (80, 24)] {
        let mut ctx = ready(width, height);
        ctx.link = super::super::ctx::Link::Down("engine_unavailable".into());
        let mut shell = super::super::shell::Shell::new(ctx);
        shell.key(Key::Char('?'));
        assert!(
            !shell.plugin_running(),
            "the keys help settles with the engine down"
        );
        let page = shell
            .plugin_page()
            .expect("? opens the keys help with the engine down");
        let root = &page.page().nodes[usize::from(page.page().root)].component;
        assert_eq!(
            root,
            &Component::Dialog {
                title: "Keys".into()
            }
        );
        let text = draw_rows(width, height, |frame| shell.draw(frame)).join("\n");
        for part in [
            "Everywhere",
            "Text fields",
            "Lists",
            "This screen",
            "Ctrl-K",
        ] {
            assert!(text.contains(part), "{part}: {text}");
        }
    }
}

#[test]
#[should_panic(expected = "is_refused_control")]
fn an_unchecked_text_with_an_escape_panics_before_it_reaches_a_cell() {
    let page = Page {
        nodes: vec![text("\u{1b}]52;c;aGk=\u{7}")],
        root: 0,
    };
    let _ = lines(&page, 0, 1, &plain(), &UNICODE);
}

/// A one-node page around a component, checked. Input: the component. Output: the drawn
/// lines as plain text.
fn drawn_alone(component: Component) -> Vec<String> {
    let page = Page {
        nodes: vec![node(component, Vec::new())],
        root: 0,
    };
    assert!(::ui::check(page.clone()).is_ok());
    plain_rows(&lines(&page, 0, 1, &plain(), &UNICODE))
}

#[test]
fn a_dialog_with_a_one_cell_width_hint_draws_at_the_narrowest_box() {
    let dialog = Component::Dialog {
        title: "Keys".into(),
    };
    let mut root = node(dialog, vec![1]);
    root.width = Some(1);
    let page = Page {
        nodes: vec![root, text("a")],
        root: 0,
    };
    let drawn = modal(&checked(page), &plain(), &UNICODE).expect("a dialog root");
    assert_eq!(drawn.width, 5);
    let rows = draw_rows(80, 24, |frame| {
        let area = frame.area();
        drawn.draw(frame.buffer_mut(), area, &plain(), &UNICODE);
    });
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
    };
    assert_eq!(drawn_alone(button), ["[ Save ]"]);
    let switch = Component::Switch {
        id: "on".into(),
        label: "Sync".into(),
        on: true,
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
    };
    assert_eq!(drawn_alone(select), [format!("Pool Beta {}", UNICODE.down)]);
    let segmented = Component::Segmented {
        id: "pick".into(),
        label: "Pool".into(),
        choices,
        selected: 0,
    };
    assert_eq!(drawn_alone(segmented), ["Pool", "(*) Alpha   ( ) Beta"]);
}

#[test]
fn tabs_draw_the_strip_and_only_the_selected_tab() {
    let tabs = Component::Tabs {
        id: "view".into(),
        labels: vec!["One".into(), "Two".into()],
        selected: 1,
    };
    let page = Page {
        nodes: vec![node(tabs, vec![1, 2]), text("first"), text("second")],
        root: 0,
    };
    assert!(::ui::check(page.clone()).is_ok());
    let drawn = lines(&page, 0, 1, &plain(), &UNICODE);
    assert_eq!(plain_rows(&drawn), ["One   Two", "second"]);
}
