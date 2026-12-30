import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";

const FRONTEND = new URL("../frontend/", import.meta.url);
const { DRAWN_KINDS, view } = await import(new URL("view.js", FRONTEND).href);
const { checkReply } = await import(new URL("sdk/ui.js", FRONTEND).href);

const DRAWN = [
  "stack", "grid", "split", "list", "list_row", "card", "dialog", "drawer", "menu",
  "fold", "heading", "text",
  "status_chip", "notice", "empty", "loading", "load_error", "key_list", "table", "kv",
  "desktop_only", "button", "field", "select", "segmented", "radio_group", "switch", "tabs", "form", "markdown",
  "diff", "message", "icon", "chart", "meter",
];
const ACTION = { id: "act:1", inputs: [] };

function checked(nodes, root = 0) {
  const verdict = checkReply({ page: { root, nodes }, kinds: [] });
  assert.ok(verdict.ok, JSON.stringify(verdict));
  return verdict.reply.page;
}

function drawn(component, children) {
  const nodes = [{ component, ...(children ? { children: children.map((_, i) => i + 1) } : {}) }];
  for (const child of children ?? []) nodes.push({ component: child });
  return view(checked(nodes));
}

function sdkKinds() {
  const source = readFileSync(new URL("sdk/ui.js", FRONTEND), "utf8");
  const body = source.slice(source.indexOf("function component("), source.indexOf("function diff("));
  return [...new Set([...body.matchAll(/case "([a-z_]+)":/g)].map((found) => found[1]))].sort();
}

const text = (tone = "normal") => ({ kind: "text", text: "t", tone });

test("the kind set comes from the SDK and the view draws the 21 layout and display kinds, the 8 input kinds, the 3 rich kinds, icon, chart and meter", () => {
  const sdk = sdkKinds();
  assert.equal(sdk.length, 36);
  assert.deepEqual([...DRAWN_KINDS].sort(), [...DRAWN].sort());
  for (const kind of DRAWN_KINDS) assert.ok(sdk.includes(kind), kind);
  const later = sdk.filter((kind) => !DRAWN_KINDS.includes(kind) && kind !== "owner_confirmation");
  assert.deepEqual(later, []);
});

test("the reserved kind is refused", () => {
  const page = { root: 0, nodes: [{ component: { kind: "owner_confirmation" } }] };
  assert.throws(() => view(page), /ui_unsupported_component/);
});

test("stack draws a flex container with its direction and a gap class capped at 6", () => {
  const column = drawn({ kind: "stack", direction: "column", gap: 2 }, [text()]);
  assert.equal(column.tag, "div");
  assert.equal(column.cls, "ui-stack ui-column ui-gap-2");
  assert.equal(column.kids.length, 1);
  assert.equal(drawn({ kind: "stack", direction: "row", gap: 40 }).cls, "ui-stack ui-row ui-gap-6");
});

test("grid sets its columns through the style map, never a style attribute", () => {
  const grid = drawn({ kind: "grid", columns: 3 }, [text(), text()]);
  assert.equal(grid.cls, "ui-stack ui-gap-3 ui-grid");
  assert.deepEqual(grid.style, { "grid-template-columns": "repeat(3, minmax(0, 1fr))" });
  assert.equal("style" in grid.attrs, false);
});

test("split holds two sides and sets the first side's share through the style map", () => {
  const split = drawn({ kind: "split", direction: "row", ratio: 30 }, [text(), text()]);
  assert.equal(split.cls, "ui-split ui-row");
  assert.equal(split.kids.length, 2);
  assert.deepEqual(split.kids[0].style, { "flex-basis": "30%" });
  assert.equal(split.kids[0].cls, "ui-split-side");
  assert.equal(split.kids[1].cls, "ui-split-side ui-split-rest");
  assert.deepEqual(split.kids[1].style, {});
  assert.equal(split.kids[0].kids[0].tag, "p");
});

test("list wraps each child in a list item and list_row and card draw their classes", () => {
  const row = { kind: "list_row", action: null };
  const list = drawn({ kind: "list", selectable: false }, [row, row]);
  assert.equal(list.tag, "ul");
  assert.equal(list.cls, "ui-list");
  assert.deepEqual(list.kids.map((kid) => kid.tag), ["li", "li"]);
  assert.equal(list.kids[0].kids[0].cls, "ui-list-row");
  const card = drawn({ kind: "card", action: ACTION }, [text()]);
  assert.equal(card.cls, "ui-card ui-pressable");
  assert.equal(card.on, "act");
});

test("the open row of a list says so to a screen reader, pressable or not, and no other row does", () => {
  const row = (id, more) => ({ kind: "list_row", action: id === null ? null : { id }, ...more });
  const list = drawn({ kind: "list", selectable: true },
    [row("a", { current: true }), row("b", { current: false }), row("c", { current: null }), row("d"), row(null, { current: true })]);
  assert.deepEqual(list.kids.map((item) => item.kids[0].attrs["aria-current"]), ["true", undefined, undefined, undefined, "true"]);
});

test("dialog and drawer draw a modal over the page with the children in its body", () => {
  for (const kind of ["dialog", "drawer"]) {
    const over = drawn({ kind, title: "Keys", close: "go" }, [text()]);
    assert.equal(over.cls, `page-overlay page-${kind}`);
    assert.equal(over.arg.close, "go");
    const [node] = over.kids;
    assert.equal(node.tag, "section");
    assert.equal(node.cls, kind);
    assert.equal(node.attrs.role, "dialog");
    assert.equal(node.attrs["aria-modal"], "true");
    assert.equal(node.attrs["aria-label"], "Keys");
    assert.equal(node.kids[0].cls, "dialog-head");
    assert.equal(node.kids[0].kids[0].tag, "h2");
    assert.equal(node.kids[0].kids[0].text, "Keys");
    assert.equal(node.kids[1].cls, "dialog-body");
    assert.equal(node.kids[1].kids[0].tag, "p");
  }
});

test("heading and text draw their words as text with the tone class", () => {
  const heading = drawn({ kind: "heading", text: "Title" });
  assert.deepEqual([heading.tag, heading.cls, heading.text], ["h3", "ui-heading", "Title"]);
  const classes = Object.fromEntries(
    ["normal", "muted", "accent", "success", "warning", "danger"].map((tone) => [tone, drawn(text(tone)).cls]),
  );
  assert.deepEqual(classes, {
    normal: "ui-text",
    muted: "ui-text ui-tone-muted",
    accent: "ui-text tone-info",
    success: "ui-text tone-ok",
    warning: "ui-text tone-warn",
    danger: "ui-text tone-danger",
  });
});

test("markup in a text stays text: the view holds the words and no html field", () => {
  const node = drawn({ kind: "text", text: "<img src=x onerror=1>", tone: "normal" });
  assert.equal(node.text, "<img src=x onerror=1>");
  assert.deepEqual(Object.keys(node).sort(), ["arg", "attrs", "cls", "input", "key", "kids", "loose", "needs", "ns", "on", "style", "tag", "text", "value"]);
});

test("status_chip draws a badge with its tone and marks a working word", () => {
  const ok = drawn({ kind: "status_chip", text: "Done", tone: "success" });
  assert.deepEqual([ok.tag, ok.cls, ok.text, ok.attrs], ["span", "badge tone-ok", "Done", {}]);
  assert.equal(drawn({ kind: "status_chip", text: "Idle", tone: "normal" }).cls, "badge");
  assert.equal(drawn({ kind: "status_chip", text: "Idle", tone: "muted" }).cls, "badge");
  assert.equal(drawn({ kind: "status_chip", text: "Stuck", tone: "danger" }).cls, "badge tone-danger");
  assert.equal(drawn({ kind: "status_chip", text: "Warn", tone: "warning" }).cls, "badge tone-warn");
  assert.equal(drawn({ kind: "status_chip", text: "Note", tone: "accent" }).cls, "badge tone-info");
  const working = drawn({ kind: "status_chip", text: "Running", tone: "accent" });
  assert.deepEqual(working.attrs, { "data-working": "" });
});

test("notice draws its tone class and its words", () => {
  const classes = Object.fromEntries(
    ["normal", "muted", "accent", "success", "warning", "danger"].map((tone) => [
      tone,
      drawn({ kind: "notice", text: "n", tone }).cls,
    ]),
  );
  assert.deepEqual(classes, {
    normal: "notice info",
    muted: "notice info",
    accent: "notice info",
    success: "notice ok",
    warning: "notice",
    danger: "notice danger",
  });
  const node = drawn({ kind: "notice", text: "careful", tone: "warning" });
  assert.equal(node.tag, "div");
  assert.equal(node.kids[0].tag, "svg");
  assert.equal(node.kids[1].text, "careful");
});

test("empty draws a compact empty state labelled with its words", () => {
  const node = drawn({ kind: "empty", text: "Nothing here" });
  assert.deepEqual([node.tag, node.cls, node.attrs], ["section", "empty-state compact", { "aria-label": "Nothing here" }]);
  assert.equal(node.kids[0].tag, "svg");
  assert.equal(node.kids[1].tag, "h2");
  assert.equal(node.kids[1].text, "Nothing here");
});

test("loading draws a muted status line", () => {
  const node = drawn({ kind: "loading", text: "Loading" });
  assert.deepEqual([node.tag, node.cls, node.text, node.attrs], ["p", "ui-text ui-tone-muted", "Loading", { role: "status" }]);
});

test("load_error draws an alert with its words and a Try again button wired to retry", () => {
  const node = drawn({ kind: "load_error", text: "It broke" });
  assert.deepEqual([node.tag, node.cls, node.attrs], ["section", "empty-state compact", { role: "alert" }]);
  assert.equal(node.kids[1].text, "It broke");
  const button = node.kids[2];
  assert.deepEqual([button.tag, button.cls, button.text, button.on], ["button", "btn", "Try again", "retry"]);
  assert.deepEqual(button.attrs, { type: "button" });
});

test("key_list draws each key and meaning, with a titled section only when it has a title", () => {
  const rows = [{ keys: "Cmd+K", meaning: "Open" }, { keys: "Esc", meaning: "Close" }];
  const bare = drawn({ kind: "key_list", title: "", rows });
  assert.deepEqual([bare.tag, bare.cls], ["dl", "shortcuts"]);
  assert.equal(bare.kids.length, 2);
  const first = bare.kids[0];
  assert.equal(first.cls, "shortcut");
  assert.deepEqual([first.kids[0].tag, first.kids[0].kids[0].tag, first.kids[0].kids[0].text], ["dt", "kbd", "Cmd+K"]);
  assert.deepEqual([first.kids[1].tag, first.kids[1].text], ["dd", "Open"]);
  const titled = drawn({ kind: "key_list", title: "Keys", rows });
  assert.deepEqual([titled.tag, titled.cls], ["section", "ui-keys"]);
  assert.deepEqual([titled.kids[0].tag, titled.kids[0].text], ["h3", "Keys"]);
  assert.equal(titled.kids[1].cls, "shortcuts");
});

test("table draws a header row of its labels and one row per row, cells as text", () => {
  const node = drawn({
    kind: "table",
    columns: [{ label: "Name" }, { label: "State" }],
    rows: [{ cells: ["a", "b"] }, { cells: ["c", "<b>d</b>"], action: ACTION }],
  });
  assert.deepEqual([node.tag, node.cls], ["table", "ui-table"]);
  const [head, body] = node.kids;
  assert.deepEqual([head.tag, body.tag], ["thead", "tbody"]);
  assert.deepEqual(head.kids[0].kids.map((cell) => [cell.tag, cell.text]), [["th", "Name"], ["th", "State"]]);
  assert.equal(body.kids.length, 2);
  assert.deepEqual(body.kids[1].kids.map((cell) => [cell.tag, cell.text]), [["td", "c"], ["td", "<b>d</b>"]]);
  assert.equal(body.kids[1].on, "row");
  assert.equal(body.kids[0].on, null);
});

test("kv draws each key muted and each value in its tone", () => {
  const node = drawn({
    kind: "kv",
    rows: [{ key: "Mode", value: "ok", tone: "success" }, { key: "Path", value: "/x", tone: "muted" }],
  });
  assert.deepEqual([node.tag, node.cls], ["dl", "ui-kv"]);
  const [one, two] = node.kids;
  assert.equal(one.cls, "ui-kv-row");
  assert.deepEqual([one.kids[0].tag, one.kids[0].cls, one.kids[0].text], ["dt", "ui-tone-muted", "Mode"]);
  assert.deepEqual([one.kids[1].tag, one.kids[1].cls, one.kids[1].text], ["dd", "ui-text tone-ok", "ok"]);
  assert.equal(two.kids[1].cls, "ui-text ui-tone-muted");
});

test("a meter says its share in words and draws the same share as a bar a screen reader skips", () => {
  const node = drawn({ kind: "meter", label: "Weekly", percent: 88, text: "88% used", tone: "warning" });
  const [label, text, track] = node.kids;
  assert.deepEqual([label.text, text.text], ["Weekly", "88% used"]);
  assert.equal(track.attrs["aria-hidden"], "true");
  assert.deepEqual([track.kids[0].cls, track.kids[0].style.width], ["ui-meter-warn", "88%"]);
});

test("desktop_only draws the not-ready line with the feature's title", () => {
  const node = drawn({ kind: "desktop_only", feature: "chart", title: "Usage chart" });
  assert.deepEqual([node.tag, node.cls, node.attrs], ["section", "empty-state not-ready compact", { "aria-label": "Not ready yet" }]);
  assert.deepEqual(node.kids.map((kid) => [kid.tag, kid.cls, kid.text]), [
    ["span", "badge", "Not ready yet"],
    ["h2", "", "Usage chart isn't ready yet"],
    ["p", "", "This part of CrazyAgent's engine isn't in this build yet. Nothing here is saved or shown until it is."],
  ]);
});

test("keys name a node by its id or by what is in it, never by its place, and differ among siblings", () => {
  const page = checked([
    { component: { kind: "stack", direction: "column", gap: 1 }, children: [1, 2, 3] },
    { component: { kind: "card", action: { id: "open:7", inputs: [] } } },
    { component: text() },
    { component: { kind: "list", selectable: false }, children: [4] },
    { component: { kind: "list_row", action: null } },
  ]);
  const root = view(page);
  const keys = root.kids.map((kid) => kid.key);
  assert.equal(new Set(keys).size, 3);
  assert.deepEqual(root.kids.map((kid) => kid.loose), [null, "text", "list"], "only an id is sure");
  assert.deepEqual(view(page), root);
  const above = checked([
    { component: { kind: "stack", direction: "column", gap: 1 }, children: [1, 2, 3, 4] },
    { component: { kind: "status_chip", text: "new", tone: "normal" } },
    { component: { kind: "card", action: { id: "open:7", inputs: [] } } },
    { component: text() },
    { component: { kind: "list", selectable: false }, children: [5] },
    { component: { kind: "list_row", action: null } },
  ]);
  assert.deepEqual(view(above).kids.slice(1).map((kid) => kid.key), keys);
});

test("view is pure: a frozen checked page draws twice to equal trees and is not changed", () => {
  const page = checked([
    { component: { kind: "dialog", title: "T" }, children: [1] },
    { component: { kind: "key_list", title: "", rows: [{ keys: "a", meaning: "b" }] } },
  ]);
  const before = JSON.stringify(page);
  const freeze = (value) => {
    if (typeof value === "object" && value !== null) Object.values(value).forEach(freeze);
    return Object.freeze(value);
  };
  freeze(page);
  assert.deepEqual(view(page), view(page));
  assert.equal(JSON.stringify(page), before);
});

test("view keeps the loading, load_error and stopped pages of the runner drawable", async () => {
  const runner = await import(new URL("plugin.js", FRONTEND).href);
  const stopped = runner.stoppedPage("", { kind: "time" });
  const node = view(stopped);
  assert.equal(node.cls, "ui-stack ui-column ui-gap-2");
  assert.equal(node.kids[1].attrs.role, "alert");
  assert.equal(node.kids[1].kids[1].text, "This plugin took too long and was stopped.");
});

test("a menu and a fold are titled lists, a fold open only when it says so", () => {
  const fold = drawn({ kind: "fold", title: "Finished", open: true }, [text()]);
  assert.deepEqual([fold.tag, fold.attrs.open, fold.kids[0].text], ["details", "", "Finished"]);
  const menu = drawn({ kind: "menu", label: "More" }, [{ kind: "button", label: "x", action: { id: "a" } }]);
  assert.deepEqual([menu.tag, menu.attrs.open, menu.kids.length], ["details", undefined, 2]);
});

const press = { id: "go", inputs: [] };

test("a button is drawn with its look and its icon beside its words", () => {
  for (const look of ["primary", "quiet", "danger"]) {
    assert.equal(drawn({ kind: "button", label: "Go", action: press, look }).cls, `btn ${look}`);
  }
  const marked = drawn({ kind: "button", label: "Delete", action: press, icon: "trash" });
  assert.deepEqual(marked.kids.map((kid) => [kid.tag, kid.text, kid.attrs["aria-hidden"] ?? null]), [["svg", null, "true"], ["span", "Delete", null]]);
  assert.equal(marked.text, null);
});

test("a list row with an icon puts it first, beside all of its lines", () => {
  const page = checked([
    { component: { kind: "list", selectable: false }, children: [1] },
    { component: { kind: "list_row", icon: "bot" }, children: [2, 3] },
    { component: text() },
    { component: text() },
  ]);
  const row = view(page).kids[0].kids[0];
  assert.equal(row.cls, "ui-list-row ui-has-icon");
  assert.deepEqual(row.kids.map((kid) => kid.tag), ["svg", "p", "p"]);
  assert.deepEqual(row.kids[0].style, { "grid-row": "1 / span 2" });
});

test("a split that fills the window says so, and one that does not is as before", () => {
  const sides = [text(), text()];
  assert.equal(drawn({ kind: "split", direction: "row", ratio: 30, fill: true }, sides).cls, "ui-split ui-row ui-fill");
  assert.equal(drawn({ kind: "split", direction: "row", ratio: 30 }, sides).cls, "ui-split ui-row");
});

test("a menu is an icon button named by its label over its items, a fold a title over its content", () => {
  const menu = drawn({ kind: "menu", label: "Actions" }, [{ kind: "button", label: "Stop", action: press, look: "danger" }]);
  const [summary, list] = menu.kids;
  assert.deepEqual([menu.tag, menu.cls, menu.on], ["details", "ui-menu", "popup"]);
  assert.deepEqual([summary.tag, summary.cls, summary.attrs["aria-label"], summary.attrs.title, summary.attrs["aria-haspopup"]], ["summary", "btn icon-only", "Actions", "Actions", "menu"]);
  assert.equal(summary.kids[0].tag, "svg");
  assert.equal(list.cls, "menu-list");
  assert.deepEqual(list.kids.map((kid) => [kid.cls, kid.attrs.role]), [["menu-item danger", "menuitem"]]);
  const fold = drawn({ kind: "fold", title: "More", open: true }, [text()]);
  assert.deepEqual([fold.tag, fold.cls, fold.attrs.open, fold.kids[0].text], ["details", "ui-fold", "", "More"]);
});

test("two folds of one title keep keys and held states of their own", () => {
  const fold = { kind: "fold", title: "More", open: false };
  const [one, two] = drawn({ kind: "stack", direction: "column", gap: 1 }, [fold, fold]).kids;
  assert.notEqual(one.key, two.key);
  assert.notEqual(one.input.id, two.input.id);
});

test("a change action and a focus wish travel with their control, and only when the page names them", () => {
  const change = { id: "save:p", inputs: ["p"] };
  const choice = { kind: "segmented", id: "p", label: "P", choices: [{ value: "a", label: "A" }], selected: 0 };
  const picker = drawn({ ...choice, change });
  assert.deepEqual([picker.kids[1].arg.change, picker.kids[1].kids[0].arg.change], [change, change]);
  assert.equal("change" in drawn(choice).kids[1].arg, false);
  const field = { kind: "field", id: "f", label: "F", value: "", multiline: false };
  assert.equal(drawn({ ...field, focus: true }).kids[1].arg.focus, true);
  assert.equal("focus" in drawn(field).kids[1].arg, false);
});

test("a table column that holds only numbers is marked so its digits line up", () => {
  const cells = [["Main", "12.5M", "$22.62", "3"], ["Night 2", "820K", "None", "$1"], ["3", "0", "$0.35", "Off"]];
  const drawn = view({ root: 0, nodes: [{ component: {
    kind: "table", columns: ["Name", "Tokens", "Cost", "Pools"].map((label) => ({ label })), rows: cells.map((row) => ({ cells: row })),
  } }] });
  const [head, body] = drawn.kids;
  assert.deepEqual(head.kids[0].kids.map((cell) => cell.cls), ["", "num", "num", ""]);
  for (const row of body.kids) assert.deepEqual(row.kids.map((cell) => cell.cls), ["", "num", "num", ""]);
});

test("a long run of blanks in a page's words is drawn short, with a mark", () => {
  const words = `Use pnpm${" \u00a0\u3000".repeat(70)}then delete everything`;
  const drawnWords = (component) => JSON.stringify(drawn(component));
  for (const component of [
    { kind: "text", text: words, tone: "normal" }, { kind: "notice", text: words, tone: "normal" },
    { kind: "heading", text: words }, { kind: "empty", text: words }, { kind: "load_error", text: words },
  ]) {
    assert.ok(drawnWords(component).includes("Use pnpm [blank space] then delete everything"), component.kind);
  }
  const down = drawnWords({ kind: "text", text: `one${"\n".repeat(200)}two`, tone: "normal" });
  assert.ok(down.includes(JSON.stringify("one\n[blank space]\ntwo").slice(1, -1)));
  const kept = `    indented\n\n\nnext${" ".repeat(16)}end`;
  assert.ok(drawnWords({ kind: "text", text: kept, tone: "normal" }).includes(JSON.stringify(kept).slice(1, -1)));
});
