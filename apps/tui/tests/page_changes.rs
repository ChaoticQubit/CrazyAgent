//! A page of the row's own placed on the client: picks that save, folds, menus, a field that
//! asks for the focus, and what a page keeps and goes to.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use crazyagent_tui::app::places::{Place, Places};
use crazyagent_tui::app::route::Route;
use crazyagent_tui::app::{ACT_DWELL_MS, App, Effect, screen};
use crazyagent_tui::glyphs::UNICODE;
use crazyagent_tui::keys::Key;
use crazyagent_tui::theme::{Appearance, Colors, Depth, Theme};
use host_client::session::Phase;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use serde_json::{Value, json};

const PUMPS_MAX: usize = 1_000;

const PROBE: &str = "export async function render(host, input) {\n\
    const said = await host.call(\"probe.page\", { keep: input.keep ?? null });\n\
    return said.ok;\n\
    }\n\
    export async function act(host, action) { await host.call(\"probe.act\", action); }\n";

fn probe(_: &str) -> Option<&'static str> {
    Some(PROBE)
}

/// The app with the probe page at home, and what its host has been asked.
struct Probe {
    app: App,
    reply: RefCell<Value>,
    acts: Vec<Value>,
    keeps: Vec<Value>,
    closes: usize,
}

/// A reply of the root and its children, in order.
fn page(children: &[Value]) -> Value {
    let below: Vec<usize> = (1..=children.len()).collect();
    let mut nodes = vec![json!({
        "component": { "kind": "stack", "direction": "column", "gap": 0 }, "children": below })];
    nodes.extend(children.iter().map(|child| json!({ "component": child })));
    json!({ "page": { "root": 0, "nodes": nodes }, "kinds": ["probe.changed"] })
}

fn action(id: &str, inputs: &[&str]) -> Value {
    json!({ "id": id, "inputs": inputs })
}

fn mode(selected: u16, change: bool) -> Value {
    let choices: Vec<Value> = ["one", "two", "three", "four", "five"]
        .iter()
        .map(|value| json!({ "value": value, "label": value }))
        .collect();
    let mut node = json!({ "kind": "segmented", "id": "mode", "label": "Mode",
        "choices": choices, "selected": selected });
    if change {
        node["change"] = action("mode.set", &["mode"]);
    }
    node
}

fn switch(on: bool) -> Value {
    json!({ "kind": "switch", "id": "on", "label": "Loud", "on": on,
        "change": action("on.set", &["on"]) })
}

fn button(label: &str) -> Value {
    json!({ "kind": "button", "label": label, "action": action(label, &[]), "key": null })
}

fn field(id: &str, focus: bool) -> Value {
    json!({ "kind": "field", "id": id, "label": id, "value": "", "multiline": false,
        "focus": focus })
}

const WHY: &str = "Pick one, or write a comment.";

fn radios(values: &[&str]) -> Value {
    let choices: Vec<Value> = values
        .iter()
        .map(|value| json!({ "value": value, "label": format!("Take {value}") }))
        .collect();
    json!({ "kind": "radio_group", "id": "pick", "label": "Pick one", "choices": choices,
        "selected": null })
}

fn answer(any: &[&str]) -> Value {
    json!({ "kind": "button", "label": "Answer", "action": action("answer", any),
        "needs": { "any": any, "why": WHY } })
}

impl Probe {
    fn new(reply: Value) -> Self {
        let places = Places {
            rows: vec![Place {
                route: "home".into(),
                slot: "main".into(),
                plugin: "probe-ui".into(),
                page: "main".into(),
                label: "Probe".into(),
                target: None,
            }],
            ..Places::default()
        };
        let arrows = ui::Arrows {
            left: "<".into(),
            right: ">".into(),
            up: "^".into(),
            down: "v".into(),
        };
        let mut probe = Self {
            app: App::with_bundles(places, probe, arrows, Instant::now()),
            reply: RefCell::new(reply),
            acts: Vec::new(),
            keeps: Vec::new(),
            closes: 0,
        };
        probe.settle();
        probe
    }

    fn settle(&mut self) {
        for _ in 0..PUMPS_MAX {
            self.app.pump(Instant::now());
            for effect in self.app.effects() {
                self.closes += usize::from(matches!(effect, Effect::Close { .. }));
                let Effect::Call {
                    page, phase, call, ..
                } = effect
                else {
                    continue;
                };
                let said = if phase == Phase::Render {
                    self.keeps.push(call.input["keep"].clone());
                    json!({ "ok": *self.reply.borrow() })
                } else {
                    self.acts.push(call.input);
                    json!({ "ok": null })
                };
                self.app.reply(page, call.id, &said, false);
            }
            if !self.app.busy() {
                return;
            }
            std::thread::yield_now();
        }
        panic!("the page did not settle");
    }

    fn press_at(&mut self, keys: &[Key], now: Instant) {
        for key in keys {
            self.app.key(key, now);
        }
        self.settle();
    }

    fn press(&mut self, keys: &[Key]) {
        let after = Instant::now() + Duration::from_millis(ACT_DWELL_MS + 1);
        self.press_at(keys, after);
    }

    fn redraw(&mut self) {
        self.app
            .feed(&json!({ "link": { "state": "connected" }, "kinds": ["probe.changed"] }));
        self.settle();
    }

    fn text(&mut self) -> String {
        let area = Rect::new(0, 0, 90, 40);
        let mut buffer = Buffer::empty(area);
        let theme = Theme::new(Depth::TrueColor, Colors::FollowSystem, Appearance::Dark);
        screen::draw(&mut self.app, &mut buffer, area, &theme, &UNICODE);
        let rows = (0..area.height).map(|y| {
            let row = (0..area.width).map(|x| buffer[(x, y)].symbol().to_owned());
            row.collect::<String>().trim_end().to_owned()
        });
        rows.collect::<Vec<_>>().join("\n")
    }

    fn sent(&self) -> Vec<String> {
        self.acts
            .iter()
            .map(|act| {
                let values = act["inputs"].as_object().into_iter().flatten();
                let values: Vec<&str> = values.filter_map(|(_, v)| v.as_str()).collect();
                format!("{} {}", act["id"].as_str().unwrap_or(""), values.join(" "))
            })
            .collect()
    }
}

const RIGHT: Key = Key::Right;
const ENTER: Key = Key::Enter;

#[test]
fn three_arrows_and_enter_send_one_act_with_the_last_value() {
    let mut probe = Probe::new(page(&[mode(0, true)]));
    probe.press(&[RIGHT, RIGHT, RIGHT]);
    assert!(probe.sent().is_empty(), "{:?}", probe.sent());
    *probe.reply.borrow_mut() = page(&[mode(3, true)]);
    probe.press(&[ENTER]);
    assert_eq!(probe.sent(), ["mode.set four"]);
    probe.press(&[Key::Tab]);
    probe.redraw();
    assert_eq!(probe.sent().len(), 1);
}

#[test]
fn moving_on_sends_the_pick_once() {
    let mut probe = Probe::new(page(&[mode(0, true), button("Other")]));
    probe.press(&[RIGHT, Key::Tab, Key::BackTab, Key::Tab]);
    assert_eq!(probe.sent(), ["mode.set two"]);
}

#[test]
fn leaving_the_route_right_after_a_pick_still_sends_it_and_then_releases() {
    let mut probe = Probe::new(page(&[mode(0, true)]));
    let now = Instant::now() + Duration::from_millis(ACT_DWELL_MS + 1);
    probe.app.key(&RIGHT, now);
    probe.app.key(&Key::Tab, now);
    let later = Route::Settings {
        area: "later".into(),
    };
    probe.app.go(later, now);
    probe.settle();
    assert_eq!(probe.sent(), ["mode.set two"]);
    assert_eq!(probe.closes, 1);
}

#[test]
fn a_redraw_a_return_to_the_shown_value_and_esc_send_nothing() {
    let mut probe = Probe::new(page(&[mode(0, true), button("Other")]));
    probe.press(&[RIGHT]);
    probe.redraw();
    assert!(probe.sent().is_empty());
    assert!(probe.text().contains("two"), "{}", probe.text());
    probe.press(&[Key::Left, Key::Tab, Key::BackTab, RIGHT, Key::Esc, Key::Tab]);
    assert!(probe.sent().is_empty(), "{:?}", probe.sent());
}

#[test]
fn a_switch_saves_on_enter_and_a_refused_pick_goes_back() {
    let mut probe = Probe::new(page(&[switch(false)]));
    probe.press(&[ENTER]);
    assert_eq!(probe.sent(), ["on.set true"]);
    probe.press(&[ENTER]);
    assert_eq!(probe.sent(), ["on.set true", "on.set true"]);
}

#[test]
fn a_pick_during_the_dwell_after_an_act_goes_back_unsent() {
    let mut probe = Probe::new(page(&[mode(0, true), button("Other")]));
    probe.press(&[Key::Tab, ENTER, Key::BackTab]);
    let before = probe.text();
    probe.press_at(&[RIGHT, ENTER], Instant::now());
    assert_eq!(probe.sent(), ["Other "]);
    assert_eq!(probe.text(), before);
}

#[test]
fn a_pick_without_change_is_held_and_sends_nothing() {
    let mut probe = Probe::new(page(&[mode(0, false), button("Other")]));
    probe.press(&[ENTER, RIGHT, Key::Tab]);
    probe.redraw();
    assert!(probe.sent().is_empty());
}

fn tabs(selected: u16) -> Value {
    let mut reply = page(&[
        json!({ "kind": "tabs", "id": "tab", "labels": ["First", "Second"],
            "selected": selected, "change": action("tab.set", &["tab"]) }),
    ]);
    reply["page"]["nodes"][1]["children"] = json!([2, 3]);
    let nodes = reply["page"]["nodes"].as_array_mut().expect("nodes");
    nodes.push(json!({ "component": { "kind": "text", "text": "alpha", "tone": "normal" } }));
    nodes.push(json!({ "component": { "kind": "text", "text": "beta", "tone": "normal" } }));
    reply
}

#[test]
fn a_tab_pick_is_sent_and_goes_back_when_the_page_keeps_its_own() {
    let mut probe = Probe::new(tabs(0));
    probe.press(&[RIGHT]);
    assert!(probe.text().contains("beta"));
    probe.press(&[ENTER]);
    assert_eq!(probe.sent(), ["tab.set 1"]);
    assert!(probe.text().contains("alpha"), "{}", probe.text());
}

fn popup(kind: Value, child: Value) -> Value {
    let mut reply = page(&[kind, button("After")]);
    reply["page"]["nodes"][1]["children"] = json!([3]);
    let nodes = reply["page"]["nodes"].as_array_mut().expect("nodes");
    nodes.push(json!({ "component": child }));
    reply
}

#[test]
fn a_menu_opens_on_enter_acts_on_an_item_and_closes() {
    let menu = popup(json!({ "kind": "menu", "label": "More" }), button("Delete"));
    let mut probe = Probe::new(menu);
    assert!(probe.text().contains("More [+]"), "{}", probe.text());
    assert!(!probe.text().contains("Delete"));
    probe.press(&[ENTER]);
    probe.redraw();
    assert!(probe.text().contains("More [-]"), "{}", probe.text());
    assert!(probe.text().contains("Delete"));
    probe.press(&[Key::Tab, ENTER]);
    assert_eq!(probe.sent(), ["Delete "]);
    assert!(!probe.text().contains("Delete"));
    probe.press(&[ENTER, Key::Tab, Key::Esc]);
    assert!(!probe.text().contains("Delete"));
    probe.press(&[ENTER]);
    assert!(probe.text().contains("Delete"), "Esc rests on the title");
    probe.press(&[Key::Tab, Key::Tab]);
    assert!(!probe.text().contains("Delete"), "leaving closes it");
}

#[test]
fn a_fold_follows_the_page_until_the_owner_turns_it() {
    let fold = |open: bool| {
        let title = json!({ "kind": "fold", "title": "Details", "open": open });
        popup(title, button("Inside"))
    };
    let mut probe = Probe::new(fold(false));
    assert!(!probe.text().contains("Inside"));
    probe.press(&[Key::Char(' ')]);
    probe.press(&[Key::Tab, Key::Tab]);
    probe.redraw();
    assert!(probe.text().contains("Inside"), "{}", probe.text());
    probe.press(&[Key::BackTab, Key::BackTab, ENTER]);
    assert!(!probe.text().contains("Inside"));
}

#[test]
fn the_buttons_and_the_menu_inside_a_list_row_are_drawn_and_pressed() {
    let node =
        |component: Value, below: &[usize]| json!({ "component": component, "children": below });
    let stack = |direction: &str| json!({ "kind": "stack", "direction": direction, "gap": 1 });
    let row = || json!({ "kind": "list_row", "action": null });
    let words = |said: &str| json!({ "kind": "text", "text": said, "tone": "normal" });
    let nodes = [
        node(json!({ "kind": "list", "selectable": false }), &[1, 8]),
        node(row(), &[2, 5]),
        node(stack("row"), &[3, 4]),
        node(words("Research"), &[]),
        node(
            json!({ "kind": "status_chip", "text": "Failed", "tone": "warning" }),
            &[],
        ),
        node(stack("row"), &[6, 7]),
        node(button("Retry"), &[]),
        node(button("Dismiss"), &[]),
        node(row(), &[9, 10, 12]),
        node(words("Work Claude"), &[]),
        node(
            json!({ "kind": "menu", "label": "More for Work Claude" }),
            &[11],
        ),
        node(button("Schedule"), &[]),
        node(stack("column"), &[13]),
        node(field("rank", false), &[]),
    ];
    let mut probe =
        Probe::new(json!({ "page": { "root": 0, "nodes": nodes }, "kinds": ["probe.changed"] }));
    let drawn = probe.text();
    for shown in [
        "Research",
        "Failed",
        "Retry",
        "Dismiss",
        "More for Work Claude [+]",
        "rank",
    ] {
        assert!(drawn.contains(shown), "{shown} in {drawn}");
    }
    probe.press(&[Key::Tab, ENTER]);
    probe.press(&[Key::Tab, ENTER]);
    probe.press(&[Key::Tab, ENTER]);
    assert_eq!(probe.sent(), ["Dismiss ", "Schedule "]);
}

#[test]
fn a_radio_group_starts_empty_and_arrows_move_without_picking() {
    let mut probe = Probe::new(page(&[
        radios(&["a", "b", "c"]),
        answer(&["pick"]),
        button("Other"),
    ]));
    let drawn = probe.text();
    assert!(drawn.contains("Pick one"), "{drawn}");
    assert!(drawn.contains("( ) \u{25b8}Take a"), "{drawn}");
    assert!(!drawn.contains("(*)"), "{drawn}");
    probe.press(&[Key::Down, RIGHT]);
    let drawn = probe.text();
    assert!(drawn.contains("( ) \u{25b8}Take c"), "{drawn}");
    assert!(!drawn.contains("(*)"), "{drawn}");
    probe.press(&[RIGHT, Key::Left]);
    assert!(
        probe.text().contains("\u{25b8}Take c"),
        "sideways goes round"
    );
    probe.press(&[Key::Tab, Key::Tab, ENTER]);
    assert_eq!(
        probe.sent(),
        ["Other "],
        "one stop, then Answer, then Other"
    );
}

#[test]
fn space_picks_the_choice_at_the_cursor_and_the_last_pick_is_sent() {
    let mut probe = Probe::new(page(&[radios(&["a", "b", "c"]), answer(&["pick"])]));
    probe.press(&[Key::Char(' '), Key::Down, Key::Char(' ')]);
    let drawn = probe.text();
    assert!(drawn.contains("(*) \u{25b8}Take b"), "{drawn}");
    assert_eq!(drawn.matches("(*)").count(), 1, "{drawn}");
    probe.redraw();
    assert!(probe.text().contains("(*) \u{25b8}Take b"));
    probe.press(&[Key::Tab, ENTER]);
    assert_eq!(probe.sent(), ["answer b"]);
}

#[test]
fn up_and_down_leave_a_radio_group_at_its_ends() {
    let mut probe = Probe::new(page(&[
        button("First"),
        radios(&["a", "b"]),
        button("Last"),
    ]));
    probe.press(&[Key::Down, Key::Down, Key::Down, ENTER]);
    probe.press(&[Key::Up, Key::Up, Key::Up, ENTER]);
    assert_eq!(probe.sent(), ["Last ", "First "]);
}

#[test]
fn a_button_that_needs_a_pick_says_why_and_sends_nothing_until_there_is_one() {
    let reply = |values: &[&str]| {
        page(&[
            radios(values),
            field("note", false),
            answer(&["pick", "note"]),
        ])
    };
    let mut probe = Probe::new(reply(&["a", "b"]));
    assert!(
        probe.text().contains(&format!("[ Answer ] {WHY}")),
        "{}",
        probe.text()
    );
    probe.press(&[Key::Tab, Key::Tab, ENTER]);
    assert!(probe.sent().is_empty());
    probe.press(&[Key::BackTab, Key::Char(' '), Key::Tab, ENTER]);
    assert!(probe.sent().is_empty(), "a blank is no comment");
    probe.press(&[Key::BackTab, Key::BackTab, ENTER]);
    assert!(!probe.text().contains(WHY), "{}", probe.text());
    *probe.reply.borrow_mut() = reply(&["x", "y"]);
    probe.redraw();
    assert!(probe.text().contains(WHY), "the pick is no longer offered");
    assert!(!probe.text().contains("(*)"));
    probe.press(&[Key::Tab, Key::Char('n'), Key::Tab, ENTER]);
    assert_eq!(probe.sent().len(), 1, "a comment is enough");
}

#[test]
fn a_look_and_an_icon_never_hide_the_label() {
    let mut drawn = button("Remove");
    drawn["look"] = json!("danger");
    drawn["icon"] = json!("trash");
    let mut probe = Probe::new(page(&[drawn]));
    assert!(probe.text().contains("Remove"), "{}", probe.text());
}

#[test]
fn a_new_field_takes_the_focus_and_never_from_a_field_in_use() {
    let mut probe = Probe::new(page(&[button("Add"), field("first", false)]));
    *probe.reply.borrow_mut() =
        page(&[button("Add"), field("first", false), field("second", true)]);
    probe.redraw();
    probe.press(&[Key::Char('x')]);
    assert!(probe.text().contains("x\u{2588}"), "{}", probe.text());
    *probe.reply.borrow_mut() = page(&[
        button("Add"),
        field("first", false),
        field("second", true),
        field("third", true),
    ]);
    probe.redraw();
    probe.press(&[Key::Char('y')]);
    assert!(probe.text().contains("xy\u{2588}"), "{}", probe.text());
}

#[test]
fn what_a_page_keeps_comes_back_to_its_next_draw() {
    let mut reply = page(&[button("A")]);
    reply["keep"] = json!("row 2");
    let mut probe = Probe::new(reply);
    probe.redraw();
    assert_eq!(probe.keeps, [Value::Null, json!("row 2")]);
}

#[test]
fn a_go_is_followed_only_after_the_owners_press() {
    let mut reply = page(&[button("A")]);
    reply["go"] = json!("go:settings:later");
    let mut probe = Probe::new(reply);
    probe.redraw();
    assert_eq!(*probe.app.route(), Route::Home);
    probe.press(&[ENTER]);
    assert!(matches!(probe.app.route(), Route::Settings { .. }));
}
