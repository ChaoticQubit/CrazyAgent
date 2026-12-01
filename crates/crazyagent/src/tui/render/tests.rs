use ::ui::{Component, Direction, KeyHint, Node, Page, Tone};
use ratatui::text::Line;

use super::super::ctx::Load;
use super::super::glyphs::{Glyphs, UNICODE};
use super::super::keys::Key;
use super::super::render_tests::{check_modal, draw_rows, pools, projects, ready, shell_at};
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
    assert_eq!(::ui::check(&page), Ok(()));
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
    assert_eq!(::ui::check(&page), Ok(()));
    let drawn = lines(&page, 0, 1, &plain(), &UNICODE);
    assert_eq!(plain_rows(&drawn), ["ab    xyz"]);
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
    let drawn = modal(&page, &plain(), &UNICODE).expect("a dialog root");
    assert_eq!(drawn.width, 16);
    assert_eq!(drawn.title, "Hi");
    let page = Page {
        nodes: vec![text("no dialog")],
        root: 0,
    };
    assert!(modal(&page, &plain(), &UNICODE).is_none());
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
#[should_panic(expected = "assertion failed")]
fn a_page_with_the_root_out_of_range_panics() {
    let page = Page {
        nodes: Vec::new(),
        root: 0,
    };
    let _ = modal(&page, &plain(), &UNICODE);
}

/// The keys help as a page for the TUI, built the way a plugin would from the client's own
/// keys: a 74-cell dialog, a 36-cell and a 32-cell column of key lists, and the closing note.
/// Inputs: the top screen's keys and the glyph set. Output: the page.
fn keys_page(screen: &[super::super::frame::Hint], glyphs: &Glyphs) -> Page {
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
    let page = Page { nodes, root: 0 };
    assert_eq!(::ui::check(&page), Ok(()));
    page
}

/// Draws the keys page for one terminal size and checks it against the shell's own Keys
/// modal, field by field, and against the design frame with the page's modal painted in the
/// shell's modal slot over Home. Inputs: the size.
fn keys_page_draws_the_help_golden(width: u16, height: u16) {
    let mut ctx = ready(width, height);
    ctx.store.projects = Load::Ready(projects());
    ctx.store.pools = Load::Ready(pools());
    let looks = ready(width, height);
    let mut shell = shell_at(ctx, Place::Home);
    shell.key(Key::Char('?'));
    let (built, screen) = shell.help_parts();
    let page = keys_page(&screen, looks.glyphs);
    let drawn = modal(&page, &looks.theme, looks.glyphs).expect("a dialog root");
    assert_eq!(drawn.width, built.width);
    assert_eq!(drawn.title, built.title);
    assert_eq!(drawn.top, built.top);
    assert_eq!(drawn.body, built.body);
    let rows = draw_rows(width, height, |frame| {
        shell.draw(frame);
        let area = frame.area();
        drawn.draw(frame.buffer_mut(), area, &looks.theme, looks.glyphs);
    });
    check_modal(&format!("help-{width}"), &rows, "Keys");
}

#[test]
fn the_keys_page_draws_the_help_80_golden() {
    keys_page_draws_the_help_golden(80, 24);
}

#[test]
fn the_keys_page_draws_the_help_120_golden() {
    keys_page_draws_the_help_golden(120, 36);
}
