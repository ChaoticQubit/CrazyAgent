//! Go to's running agents and files over the shipped pages and a played host.

use std::time::Instant;

use crazyagent_tui::app::route::Route;
use crazyagent_tui::keys::Key;

mod common;

use common::played::{Client, Host, ledger};

fn in_ledger(host: Host) -> Client {
    let mut client = Client::new(host);
    client.app.go(ledger("questions"), Instant::now());
    client.settle();
    client.press(Key::Ctrl('k'));
    client
}

#[test]
fn go_to_lists_the_running_agents_and_the_files_that_match_under_the_places() {
    let mut client = in_ledger(Host::default());
    let shown = client.text(90, 40);
    assert!(shown.contains("Fix the cart  Agent in Ledger"), "{shown}");
    assert!(!shown.contains("File"), "{shown}");
    client.type_in("ma");
    let shown = client.text(90, 40);
    assert!(shown.contains("src/main.rs  File"), "{shown}");
    assert!(!shown.contains("Fix the cart"), "{shown}");
    assert_eq!(client.host.searched.last().map(String::as_str), Some("ma"));
}

#[test]
fn keys_typed_while_the_hidden_page_works_are_searched_once_it_is_free() {
    let mut client = in_ledger(Host::default());
    let now = Instant::now();
    for letter in "main".chars() {
        client.app.key(&Key::Char(letter), now);
        client.app.pump(now);
    }
    client.settle();
    assert_eq!(
        client.host.searched.last().map(String::as_str),
        Some("main")
    );
    assert!(client.text(90, 40).contains("src/main.rs  File"));
}

#[test]
fn a_chosen_agent_opens_its_project_with_the_agent_picked() {
    let mut client = Client::new(Host::default());
    client.press(Key::Ctrl('k'));
    client.type_in("cart");
    client.choose("Agent in Ledger");
    assert_eq!(client.app.route(), &ledger("agents"));
    let shown = client.text(100, 60);
    assert!(shown.contains("Message to the agent"), "{shown}");
}

#[test]
fn a_chosen_file_is_tagged_in_the_task_box_of_its_project() {
    let mut client = in_ledger(Host {
        paths: Some(vec!["docs/a b.md".into()]),
        ..Host::default()
    });
    client.type_in("md");
    client.choose("docs/a b.md  File");
    assert_eq!(client.app.route(), &ledger("agents"));
    let shown = client.text(100, 60);
    assert!(shown.contains("@\"docs/a b.md\""), "{shown}");
}

#[test]
fn a_held_or_refused_page_leaves_the_places_listed_and_usable() {
    for (held, refused) in [(true, false), (false, true)] {
        let mut client = Client::new(Host::default());
        client.app.go(ledger("questions"), Instant::now());
        client.settle();
        (client.host.held, client.host.refused) = (held, refused);
        client.press(Key::Ctrl('k'));
        let shown = client.text(90, 40);
        assert!(shown.contains("Ledger / Agents"), "{held} {shown}");
        assert!(!shown.contains("Agent in"), "{held} {shown}");
        client.type_in("home");
        client.press(Key::Enter);
        assert_eq!(client.app.route(), &Route::Home, "{held}");
    }
}

#[test]
fn a_hostile_name_reaches_the_terminal_without_its_controls() {
    let hostile = "cart\u{1b}]52;c;eA==\u{7}\u{202e}evil";
    let named = |path: &str| Host {
        task: Some(hostile.into()),
        paths: Some(vec![path.into()]),
        ..Host::default()
    };
    for (path, rows) in [
        ("src/cart.rs", &["Agent in Ledger", "cart.rs  File"][..]),
        ("cart\u{1b}[2J\u{202e}.rs", &[][..]),
    ] {
        let mut client = in_ledger(named(path));
        client.type_in("cart");
        let shown = client.text(90, 40);
        for row in rows {
            assert!(shown.contains(row), "{row}: {shown}");
        }
        for refused in ['\u{1b}', '\u{7}', '\u{202e}'] {
            assert!(!shown.contains(refused), "{refused:?}");
        }
    }
}

#[test]
fn the_row_under_the_cursor_stays_in_sight_on_a_short_screen() {
    let paths = (0..8).map(|at| format!("src/file{at}.rs")).collect();
    let mut client = in_ledger(Host {
        paths: Some(paths),
        ..Host::default()
    });
    client.type_in("file");
    for _ in 0..20 {
        client.press(Key::Down);
    }
    let shown = client.text(60, 10);
    assert!(shown.contains("▸ src/file7.rs"), "{shown}");
    assert!(shown.contains("Esc closes"), "{shown}");
}

#[test]
fn closing_go_to_drops_the_hidden_page_and_its_rows() {
    let mut client = in_ledger(Host::default());
    client.press(Key::Esc);
    assert!(client.app.go_to_matches().is_empty());
    let shown = client.text(100, 60);
    assert!(!shown.contains("Agent in Ledger"), "{shown}");
    assert!(!shown.contains("Search"), "{shown}");
}
