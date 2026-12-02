use std::time::Instant;

use ::ui::{CheckedPage, Component, Direction, KeyHint, Node, Page, Tone};

use super::ctx::Load;
use super::glyphs::Glyphs;
use super::js_host::{JsPlugin, Limits, Pump, Stop};
use super::keys::Key;
use super::render_tests::{
    accounts, check, draw_rows, old_date, pools, project_swaps, projects, ready, shell_at, swapped,
};
use super::screens::Place;

/// A page that passed `ui::check`. Input: the page. Output: the checked page.
fn checked(page: Page) -> CheckedPage {
    let nodes = page.nodes.len();
    let passed = ::ui::check(page).expect("the page passes ui::check");
    assert_eq!(passed.page().nodes.len(), nodes);
    passed
}

/// The most pumps a row waits for a call to settle.
const PUMPS_MAX: usize = 1_000;

/// The TUI's Unicode arrow glyphs, as a render input carries them. Output: the arrows.
fn arrows() -> ::ui::Arrows {
    ::ui::Arrows {
        left: "←".into(),
        right: "→".into(),
        up: "↑".into(),
        down: "↓".into(),
    }
}

/// A plugin module whose render returns a dialog holding one heading with the given text
/// expression. Input: a JS expression for the text, evaluated in an async render with
/// `host`. Output: the module source.
fn heading_plugin(text: &str) -> String {
    format!(
        "export async function render(host, input) {{\n\
         const text = {text};\n\
         return {{ page: {{ root: 0, nodes: [\n\
         {{ component: {{ kind: \"dialog\", title: \"Probe\" }}, children: [1] }},\n\
         {{ component: {{ kind: \"heading\", text }} }}] }}, kinds: [] }};\n\
         }}\n"
    )
}

/// Pumps until the running call settles. Input: the plugin. Output: the settled pump.
fn settle(plugin: &mut JsPlugin) -> Pump {
    for _ in 0..PUMPS_MAX {
        match plugin.pump(Instant::now()) {
            Pump::Pending => std::thread::yield_now(),
            settled => return settled,
        }
    }
    panic!("the call did not settle in {PUMPS_MAX} pumps");
}

/// Opens a plugin from source and runs one render. Inputs: the source and the caps.
/// Output: the plugin and the settled pump.
fn rendered(source: &str, limits: Limits) -> (JsPlugin, Pump) {
    let mut plugin = JsPlugin::open("probe", source, limits).expect("the plugin opens");
    plugin
        .start_render(Vec::new(), arrows(), Instant::now())
        .expect("the render starts");
    let pump = settle(&mut plugin);
    (plugin, pump)
}

/// The keys help as a page for the TUI, built the way a plugin would from the client's own
/// keys: a 74-cell dialog, a 36-cell and a 32-cell column of key lists, and the closing note.
/// Inputs: the top screen's keys and the glyph set. Output: the page.
fn keys_page(screen: &[super::frame::Hint], glyphs: &Glyphs) -> CheckedPage {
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
    shell.arrive(super::seam::Arrival::Pools(Ok(pools())));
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
        ctx.link = super::ctx::Link::Down("engine_unavailable".into());
        let mut shell = super::shell::Shell::new(ctx);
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

/// A Home shell with a plugin opened and pumped until its page is drawn. Input: the
/// plugin's source. Output: the shell.
fn shell_with_plugin(source: &str) -> super::shell::Shell {
    use super::render_tests::{ready, shell_at};
    let mut shell = shell_at(ready(80, 24), super::screens::Place::Home);
    shell.open_plugin("Probe", source, Instant::now());
    for _ in 0..PUMPS_MAX {
        if shell.pump_plugin(Instant::now()) {
            break;
        }
        std::thread::yield_now();
    }
    assert!(!shell.plugin_running());
    shell
}

#[test]
fn plugin_text_with_a_direction_override_never_reaches_the_drawn_buffer() {
    let source = heading_plugin("\"\\u202Egnp.exe\"");
    let (_, pump) = rendered(&source, Limits::standard());
    assert!(
        matches!(pump, Pump::Stopped(Stop::Refused("ui_text_bidi"))),
        "{pump:?}"
    );
    let mut shell = shell_with_plugin(&source);
    let rows = super::render_tests::render(&mut shell, 80, 24);
    assert!(
        rows.iter().any(|row| row.contains("could not be drawn")),
        "{rows:#?}"
    );
    let drawn = rows.iter().flat_map(|row| row.chars());
    assert!(drawn.clone().all(|char| !super::frame::bidi_control(char)));
}

#[test]
fn a_stopped_plugin_shows_its_load_error_and_esc_closes_it() {
    let mut shell = shell_with_plugin(&heading_plugin("(() => { throw new Error(\"no\"); })()"));
    let rows = super::render_tests::render(&mut shell, 80, 24);
    assert!(
        rows.iter().any(|row| row.contains("This plugin failed")),
        "{rows:#?}"
    );
    shell.key(super::keys::Key::Esc);
    let rows = super::render_tests::render(&mut shell, 80, 24);
    assert!(rows.iter().all(|row| !row.contains("This plugin failed")));
}

#[test]
fn a_plugin_page_draws_inside_the_shell() {
    let mut shell = shell_with_plugin(&heading_plugin("\"Seven keys\""));
    let rows = super::render_tests::render(&mut shell, 80, 24);
    assert!(rows.iter().any(|row| row.contains("Probe")), "{rows:#?}");
    assert!(
        rows.iter().any(|row| row.contains("Seven keys")),
        "{rows:#?}"
    );
}

#[test]
fn a_plugin_page_whose_root_is_not_a_dialog_shows_the_load_error() {
    let source = "export function render() {\n\
                  return { page: { root: 0, nodes: [\n\
                  { component: { kind: \"heading\", text: \"Loose\" } }] }, kinds: [] };\n\
                  }\n";
    let mut shell = shell_with_plugin(source);
    let rows = super::render_tests::render(&mut shell, 80, 24);
    assert!(
        rows.iter().any(|row| row.contains("could not be drawn")),
        "{rows:#?}"
    );
    assert!(rows.iter().all(|row| !row.contains("Loose")));
}

#[test]
fn a_plugin_title_that_cannot_be_drawn_opens_under_the_host_title() {
    use super::render_tests::{ready, render, shell_at};
    let long = "t".repeat(::ui::TEXT_BYTES_MAX + 1);
    for title in [
        "\u{202e}gnp.exe",
        "a\u{1b}]52;c;aGk=\u{7}",
        "",
        long.as_str(),
    ] {
        let mut shell = shell_at(ready(80, 24), super::screens::Place::Home);
        let pending = heading_plugin("await new Promise(() => {})");
        shell.open_plugin(title, &pending, Instant::now());
        assert!(shell.plugin_running(), "the render is still pending");
        let rows = render(&mut shell, 80, 24);
        assert!(
            rows.iter()
                .any(|row| row.contains(super::js_host::PLUGIN_TITLE_FALLBACK)),
            "{rows:#?}"
        );
        assert!(
            title.is_empty() || rows.iter().all(|row| !row.contains(title)),
            "{rows:#?}"
        );
    }
    assert_eq!(super::js_host::plugin_title("Keys"), "Keys");
}

/// Draws the shell on an 80 by 24 test terminal and reads the plugin modal's top-left corner,
/// three cells before its title. Input: the shell. Output: the corner's symbol and colour.
fn modal_corner(shell: &mut super::shell::Shell) -> (String, ratatui::style::Color) {
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
    terminal.draw(|frame| shell.draw(frame)).unwrap();
    let buffer = terminal.backend().buffer().clone();
    let (x, y) = (0..24_u16)
        .flat_map(|y| (3..75_u16).map(move |x| (x, y)))
        .find(|(x, y)| {
            (0..5_u16)
                .map(|at| buffer[(x + at, *y)].symbol())
                .collect::<String>()
                == "Probe"
        })
        .expect("the plugin modal shows its title");
    let corner = &buffer[(x - 3, y)];
    (corner.symbol().to_owned(), corner.fg)
}

#[test]
fn a_plugin_modal_redraws_in_a_new_theme_and_glyph_set() {
    use super::theme::{Appearance, Colors, Depth, Theme};
    let mut shell = shell_with_plugin(&heading_plugin("\"Seven keys\""));
    let dark = Theme::new(Depth::TrueColor, Colors::Dark, Appearance::Dark);
    let light = Theme::new(Depth::TrueColor, Colors::Light, Appearance::Light);
    let dark_accent = dark.accent.fg.expect("a true-colour accent");
    let light_accent = light.accent.fg.expect("a true-colour accent");
    assert_ne!(dark_accent, light_accent);
    shell.ctx.theme = dark;
    shell.ctx.glyphs = &super::glyphs::UNICODE;
    assert_eq!(
        modal_corner(&mut shell),
        (super::glyphs::UNICODE.top_left.to_owned(), dark_accent)
    );
    shell.ctx.theme = light;
    shell.ctx.glyphs = &super::glyphs::ASCII;
    assert_eq!(
        modal_corner(&mut shell),
        (super::glyphs::ASCII.top_left.to_owned(), light_accent)
    );
}
