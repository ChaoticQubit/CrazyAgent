import assert from "node:assert/strict";
import test from "node:test";

const FRONTEND = new URL("../frontend/", import.meta.url);
const { collect, firstValue, h, offeredValue, resolve, settle, tabs: tabsView, typedIn } = await import(new URL("view-inputs.js", FRONTEND).href);
const { view } = await import(new URL("view.js", FRONTEND).href);
const { checkReply } = await import(new URL("sdk/ui.js", FRONTEND).href);
const { ACTION_INPUTS_MAX, openPlugin } = await import(new URL("plugin.js", FRONTEND).href);

function checked(nodes, root = 0) {
  const verdict = checkReply({ page: { root, nodes }, kinds: [] });
  assert.ok(verdict.ok, JSON.stringify(verdict));
  return verdict.reply.page;
}

function drawn(component, children = [], extra = []) {
  const nodes = [{ component, ...(children.length ? { children: children.map((_, i) => i + 1) } : {}) }];
  for (const child of children) nodes.push({ component: child });
  return view(checked([...nodes, ...extra]));
}

const choices = (...values) => values.map((value) => ({ value, label: value.toUpperCase() }));
const field = (id, value = "", multiline = false) => ({ kind: "field", id, label: `L${id}`, value, multiline });
const select = (values, selected, kind = "select") => ({ kind, id: "pick", label: "Pick", selected, choices: choices(...values) });
const toggle = (on) => ({ kind: "switch", id: "sw", label: "Sw", on });
const tabs = (selected) => ({ kind: "tabs", id: "tb", labels: ["One", "Two"], selected });
const text = { kind: "text", text: "t", tone: "normal" };
const ACT = { id: "act:go", inputs: [] };

function find(node, match) {
  if (match(node)) return node;
  for (const kid of node.kids) {
    const found = find(kid, match);
    if (found !== null) return found;
  }
  return null;
}

function all(node, found = []) {
  found.push(node);
  for (const kid of node.kids) all(kid, found);
  return found;
}

function seeded(components) {
  const nodes = [
    { component: { kind: "stack", direction: "column", gap: 1 }, children: components.map((_, i) => i + 1) },
    ...components.map((component) => ({ component })),
  ];
  const tree = view(checked(nodes));
  const held = new Map();
  settle(tree, held);
  return { tree, held };
}

test("button as the root of a page draws its label as text and carries only data", () => {
  const node = drawn({ kind: "button", label: "<b>Go</b>", action: ACT });
  assert.deepEqual([node.tag, node.cls, node.text, node.on], ["button", "btn", "<b>Go</b>", "act"]);
  assert.equal(node.attrs.type, "button");
  assert.deepEqual(node.arg, { id: "act:go", inputs: [] });
});

test("a field draws a labelled input, or a textarea when multiline, under a scoped DOM id", () => {
  const one = drawn(field("name", "Ann"));
  assert.deepEqual([one.tag, one.cls], ["div", "field"]);
  const [label, control] = one.kids;
  assert.deepEqual([label.tag, label.text, label.attrs.for], ["label", "Lname", control.attrs.id]);
  assert.deepEqual([control.tag, control.cls, control.value, control.on], ["input", "input", "Ann", "type"]);
  assert.deepEqual(control.input, { id: "name", kind: "field", first: "Ann" });
  assert.ok(control.attrs.id.endsWith("name") && control.attrs.id !== "name");
  const many = drawn(field("note", "x", true));
  assert.deepEqual([many.kids[1].tag, many.kids[1].cls], ["textarea", "textarea"]);
});

test("a view scope prefixes every DOM id, so two pages never share one", () => {
  const page = checked([{ component: field("name") }]);
  const left = view(page, "p1").kids[1].attrs.id;
  const right = view(page, "p2").kids[1].attrs.id;
  assert.notEqual(left, right);
  assert.ok(left.startsWith("p1-") && right.startsWith("p2-"));
});

test("a select draws its choices as options and holds the selected one", () => {
  const node = drawn(select(["a", "c"], 1));
  const control = node.kids[1];
  assert.deepEqual([control.tag, control.cls, control.on, control.value], ["select", "select", "menu", "c"]);
  assert.deepEqual(control.kids.map((kid) => [kid.tag, kid.attrs.value, kid.text]), [["option", "a", "A"], ["option", "c", "C"]]);
  assert.deepEqual(control.arg, { id: "pick", values: ["a", "c"] });
});

test("a segmented control draws a radio group of typed buttons with the selected one checked", () => {
  const node = drawn(select(["a", "c"], 1, "segmented")).kids[1];
  assert.deepEqual([node.tag, node.cls, node.attrs.role, node.on], ["div", "segmented", "radiogroup", "arrows"]);
  assert.deepEqual(node.kids.map((kid) => [kid.attrs.type, kid.attrs.role, kid.attrs["aria-checked"], kid.attrs.tabindex, kid.on]), [
    ["button", "radio", "false", "-1", "pick"],
    ["button", "radio", "true", "0", "pick"],
  ]);
  assert.deepEqual(node.kids[0].arg, { id: "pick", value: "a" });
});

test("a segmented control shows its name above its choices and is named by it once", () => {
  const node = drawn(select(["a", "c"], 1, "segmented"));
  const [name, group] = node.kids;
  assert.deepEqual([node.cls, name.tag, name.cls, name.text], ["segmented-field", "span", "label", "Pick"]);
  assert.equal(group.attrs["aria-labelledby"], name.attrs.id);
  assert.equal("aria-label" in group.attrs, false);
});

test("a segmented control whose name the page just printed draws no second copy", () => {
  const choice = select(["a"], 0, "segmented");
  const said = (words) => ({ kind: "heading", text: words });
  const page = (words, ...between) => view(checked([
    { component: { kind: "stack", direction: "column", gap: 1 }, children: [1, 2] },
    { component: said(words) },
    { component: { kind: "stack", direction: "column", gap: 1 }, children: [...between.map((_, i) => 4 + i), 3] },
    { component: choice },
    ...between.map((component) => ({ component })),
  ]));
  const group = (tree) => find(tree, (node) => node.cls === "segmented");
  const names = (tree) => all(tree).filter((node) => node.cls === "label").length;
  assert.deepEqual([names(page("Pick")), group(page("Pick")).attrs["aria-label"]], [0, "Pick"]);
  assert.equal("aria-labelledby" in group(page("Pick")).attrs, false);
  assert.equal(names(page("Other")), 1);
  assert.equal(names(page("Pick", text)), 1);
});

test("a switch draws a labelled switch button holding its word", () => {
  const node = drawn(toggle(true));
  const control = node.kids[0];
  assert.deepEqual([node.cls, control.cls, control.attrs.role, control.attrs["aria-checked"], control.attrs.type, control.on], [
    "switch-label", "switch", "switch", "true", "button", "flip",
  ]);
  assert.equal(control.attrs["aria-labelledby"], node.kids[1].attrs.id);
  assert.equal(node.kids[1].text, "Sw");
});

test("tabs draw a tab strip and one panel per child, all but the selected one hidden", () => {
  const node = drawn(tabs(1), [text, text]);
  assert.deepEqual([node.tag, node.cls], ["div", "ui-tabs"]);
  const [strip, one, two] = node.kids;
  assert.deepEqual([strip.cls, strip.attrs.role], ["tabs", "tablist"]);
  assert.deepEqual(strip.kids.map((kid) => [kid.text, kid.attrs.role, kid.attrs["aria-selected"], kid.attrs.type, kid.on]), [
    ["One", "tab", "false", "button", "tab"], ["Two", "tab", "true", "button", "tab"],
  ]);
  assert.deepEqual(strip.kids[1].arg, { id: "tb", index: 1 });
  assert.equal(one.attrs.hidden, "");
  assert.equal(Object.hasOwn(two.attrs, "hidden"), false);
  assert.equal(one.attrs.role, "tabpanel");
});

test("a form draws its children, then one submit button, and submits through its own handler", () => {
  const form = { kind: "form", id: "fo", label: "Save", submit: { id: "act:save", inputs: ["f"] } };
  const node = drawn(form, [field("f")]);
  assert.deepEqual([node.tag, node.cls, node.on], ["form", "ui-form", "submit"]);
  assert.deepEqual(node.arg, { id: "act:save", inputs: ["f"] });
  const actions = node.kids[node.kids.length - 1];
  assert.equal(actions.cls, "ui-form-actions");
  const submit = actions.kids[0];
  assert.deepEqual([submit.tag, submit.cls, submit.text, submit.attrs.type, submit.on], ["button", "btn primary", "Save", "submit", null]);
  assert.equal(all(node).filter((kid) => kid.attrs.type === "submit").length, 1);
});

test("every drawn button but the form's submit has type button, so none submits a form", () => {
  const form = { kind: "form", id: "fo", label: "Save", submit: { id: "act:save", inputs: ["f", "pick", "sw"] } };
  const node = drawn(form, [field("f"), select(["a"], 0, "segmented"), toggle(false), { kind: "button", label: "B", action: ACT }]);
  const buttons = all(node).filter((kid) => kid.tag === "button");
  assert.equal(buttons.length, 4);
  assert.deepEqual(buttons.map((kid) => kid.attrs.type).sort(), ["button", "button", "button", "submit"]);
});

test("a list row, a card and a table row with an action are pressable, and without one are not", () => {
  const list = drawn({ kind: "list", selectable: false }, [{ kind: "list_row", action: ACT }]);
  const row = list.kids[0].kids[0];
  assert.deepEqual([row.tag, row.cls, row.attrs.type, row.on, row.arg], ["button", "ui-list-row ui-pressable", "button", "act", { id: "act:go", inputs: [] }]);
  const card = drawn({ kind: "card", action: ACT }, [text]);
  assert.deepEqual([card.tag, card.cls, card.on], ["button", "ui-card ui-pressable", "act"]);
  const plain = drawn({ kind: "card", action: null }, [text]);
  assert.deepEqual([plain.tag, plain.cls, plain.on, plain.arg], ["div", "ui-card", null, null]);
  const table = drawn({
    kind: "table", columns: [{ label: "c" }], rows: [{ cells: ["a"] }, { cells: ["b"], action: ACT }],
  });
  const [first, second] = table.kids[1].kids;
  assert.deepEqual([first.on, first.cls, first.attrs.tabindex], [null, "", undefined]);
  assert.deepEqual([second.on, second.cls, second.attrs.tabindex, second.arg], ["row", "ui-pressable", "0", ACT]);
});

test("offeredValue keeps an offered pick and falls back to the selected choice", () => {
  assert.equal(offeredValue(select(["a", "b"], 0), "b"), "b");
  assert.equal(offeredValue(select(["a", "c"], 0), "b"), "a");
  assert.equal(offeredValue(select(["a", "c"], 1, "segmented"), "b"), "c");
  assert.throws(() => offeredValue({ ...select(["a"], 0), choices: [] }, "a"), /view invariant/);
});

test("firstValue is the field text, the switch word, the selected choice or the tab index", () => {
  assert.equal(firstValue(field("f", "hi")), "hi");
  assert.equal(firstValue(toggle(true)), "true");
  assert.equal(firstValue(toggle(false)), "false");
  assert.equal(firstValue(select(["a", "c"], 1)), "c");
  assert.equal(firstValue(tabs(1)), "1");
  assert.throws(() => firstValue(text), /view invariant/);
});

test("settle seeds each input from its first value and collect reads them by id", () => {
  const { held } = seeded([field("f", "hi"), select(["a", "c"], 1), toggle(true)]);
  assert.deepEqual(collect(held, ["f", "pick", "sw"]), { f: "hi", pick: "c", sw: "true" });
  assert.deepEqual(collect(held, []), {});
  assert.deepEqual(collect(held, ["gone"]), { gone: "" });
});

test("collect builds own keys, so an input named __proto__ is sent", () => {
  const { held } = seeded([field("__proto__", "x")]);
  const sent = collect(held, ["__proto__"]);
  assert.equal(Object.hasOwn(sent, "__proto__"), true);
  assert.equal(Object.getPrototypeOf(sent), Object.prototype);
});

test("a held value survives a settle with the same first value and resets when it changes", () => {
  const { held } = seeded([field("f", "hi")]);
  held.get("f").value = "typed";
  settle(seeded([field("f", "hi")]).tree, held);
  assert.equal(held.get("f").value, "typed");
  settle(seeded([field("f", "new")]).tree, held);
  assert.equal(held.get("f").value, "new");
});

test("a select or segmented pick the new choices no longer offer falls back to the selected one", () => {
  for (const kind of ["select", "segmented"]) {
    const first = seeded([select(["a", "b"], 0, kind)]);
    first.held.get("pick").value = "b";
    settle(seeded([select(["a", "b", "c"], 0, kind)]).tree, first.held);
    assert.equal(first.held.get("pick").value, "b", kind);
    settle(seeded([select(["a", "c"], 0, kind)]).tree, first.held);
    assert.equal(first.held.get("pick").value, "a", kind);
  }
});

test("settle drops an input the page no longer holds, and a tab choice outlasts a new selected one", () => {
  const held = new Map();
  const page = (selected) => {
    const nodes = [
      { component: tabs(selected), children: [1, 2] },
      { component: text },
      { component: field("n", "x") },
    ];
    return view(checked(nodes));
  };
  settle(page(0), held);
  assert.deepEqual([...held.keys()].sort(), ["n", "tb"]);
  held.get("tb").value = "1";
  settle(page(0), held);
  assert.equal(held.get("tb").value, "1");
  held.get("tb").value = "7";
  settle(page(0), held);
  assert.equal(held.get("tb").value, "0");
  settle(drawn(text), held);
  assert.equal(held.size, 0);
});

test("resolve puts the held values into the tree and keeps untouched nodes the same object", () => {
  const { tree, held } = seeded([field("f", "hi"), toggle(false), select(["a", "c"], 0, "segmented"), text]);
  held.get("f").value = "typed";
  held.get("sw").value = "true";
  held.get("pick").value = "c";
  const next = resolve(tree, held);
  assert.equal(find(next, (n) => n.tag === "input").value, "typed");
  assert.equal(find(next, (n) => n.cls === "switch").attrs["aria-checked"], "true");
  const radios = all(next).filter((n) => n.attrs.role === "radio");
  assert.deepEqual(radios.map((n) => n.attrs["aria-checked"]), ["false", "true"]);
  assert.equal(next.kids[3], tree.kids[3]);
  assert.equal(find(tree, (n) => n.tag === "input").value, "hi");
});

test("resolve selects the held tab and hides every other panel", () => {
  const nodes = [{ component: tabs(0), children: [1, 2] }, { component: text }, { component: text }];
  const tree = view(checked(nodes));
  const held = new Map();
  settle(tree, held);
  held.get("tb").value = "1";
  const next = resolve(tree, held);
  const [strip, one, two] = next.kids;
  assert.deepEqual(strip.kids.map((kid) => [kid.attrs["aria-selected"], kid.attrs.tabindex]), [["false", "-1"], ["true", "0"]]);
  assert.equal(one.attrs.hidden, "");
  assert.equal(Object.hasOwn(two.attrs, "hidden"), false);
});

test("a tabs view needs one child per label, and two inputs of one id are refused", () => {
  const two = { kind: "tabs", id: "t", labels: ["a", "b"], selected: 0 };
  assert.throws(() => tabsView("k", two, [h("p", "0", "")]), /view invariant/);
  const { tree } = seeded([field("f")]);
  const input = find(tree, (n) => n.input !== null);
  const twin = h("div", "twin", "", { kids: [input] });
  assert.throws(() => settle(h("div", "root", "", { kids: [input, twin] }), new Map()), /view invariant/);
});

test("resolve refuses an input with no held value", () => {
  const { tree } = seeded([field("f")]);
  assert.throws(() => resolve(tree, new Map()), /view invariant/);
});

function fakeWorker() {
  return {
    posted: [],
    onmessage: null,
    onerror: null,
    onmessageerror: null,
    postMessage(message) {
      this.posted.push(structuredClone(message));
    },
    terminate() {},
  };
}

function runner() {
  const worker = fakeWorker();
  const timers = [];
  const handle = openPlugin({
    title: "T",
    modifier: "Cmd",
    name: "demo",
    start: () => worker,
    timers: { set: (run, ms) => timers.push({ run, ms, live: true }) - 1, clear: (at) => { timers[at].live = false; } },
    show: () => {},
  }, []);
  const reply = { page: { root: 0, nodes: [{ component: { kind: "dialog", title: "T" }, children: [1] }, { component: { kind: "loading", text: "x" } }] }, kinds: [] };
  worker.onmessage({ data: { type: "rendered", call: 0, reply } });
  return { worker, timers, handle };
}

test("an action id that is not a string, or inputs that are not plain strings, never reach the worker", () => {
  const { worker, timers, handle } = runner();
  const live = timers.filter((timer) => timer.live).length;
  const posted = worker.posted.length;
  const refused = [
    [7, {}], [null, {}], [undefined, {}], [{ length: 1 }, {}], [["go"], {}],
    ["go", null], ["go", undefined], ["go", []], ["go", "a"], ["go", 3],
    ["go", { a: () => 1 }], ["go", { a: 1 }], ["go", { a: null }], ["go", { a: { b: "c" } }],
    ["go", Object.create({ a: "1" })], ["go", new Map([["a", "1"]])], ["go", { "bad key": "1" }], ["go", { "": "1" }],
    ["go", Object.fromEntries(Array.from({ length: ACTION_INPUTS_MAX + 1 }, (_, i) => [`k${i}`, "v"]))],
    ["go", { get a() { return "1"; } }],
  ];
  for (const [id, inputs] of refused) assert.equal(handle.act(id, inputs), false, `${String(id)} ${typeof inputs}`);
  assert.equal(worker.posted.length, posted);
  assert.equal(timers.filter((timer) => timer.live).length, live);
  assert.equal(handle.act("go", { a: "1", __proto__x: "2" }), true);
  assert.deepEqual(worker.posted[posted], { type: "act", call: 1, id: "go", inputs: { a: "1", __proto__x: "2" } });
});

test("a null-prototype inputs object and an input named __proto__ are sent as own keys", () => {
  const { worker, handle } = runner();
  const inputs = Object.fromEntries([["__proto__", "x"], ["b", "y"]]);
  assert.equal(handle.act("go", inputs), true);
  const sent = worker.posted[1].inputs;
  assert.equal(Object.hasOwn(sent, "__proto__"), true);
  assert.equal(sent.b, "y");
  const bare = Object.assign(Object.create(null), { a: "1" });
  const second = runner();
  assert.equal(second.handle.act("go", bare), true);
});

test("every DOM id on a page is unique and every label reference names one, for names that end in -label", () => {
  const components = [
    { kind: "switch", id: "a", label: "A", on: false },
    field("a-label"),
    { kind: "switch", id: "b", label: "B", on: false },
    { kind: "switch", id: "b-label", label: "BL", on: true },
    { kind: "select", id: "c", label: "C", selected: 0, choices: choices("x", "y") },
    field("c-label"),
  ];
  const { tree } = seeded(components);
  const nodes = all(tree);
  const ids = nodes.filter((node) => node.attrs.id !== undefined).map((node) => node.attrs.id);
  assert.equal(ids.length, 9);
  assert.equal(new Set(ids).size, ids.length);
  for (const node of nodes) {
    for (const name of ["for", "aria-labelledby"]) {
      if (node.attrs[name] !== undefined) assert.ok(ids.includes(node.attrs[name]), `${name} ${node.attrs[name]}`);
    }
  }
});

/** One form over the given inputs, all read by one action. Input: rows of id and kind. */
const restartForm = (...rows) => h("form", "f", "", {
  arg: { id: "go", inputs: rows.map(([id]) => id) },
  kids: rows.map(([id, kind]) => h("div", id, "", { input: { id, kind, first: kind === "switch" ? "false" : "" } })),
});

/** What the fields of `after` hold when the owner set `values` in `before` and the page's plugin
 * was started again. Inputs: both lists of rows and the values by id. */
function restored(before, after, values) {
  const held = new Map();
  settle(restartForm(...before), held, "");
  for (const [id, value] of Object.entries(values)) Object.assign(held.get(id), { value, typed: true });
  const kept = typedIn(held, []);
  const next = new Map();
  settle(restartForm(...after), next, "", kept);
  return collect(next, after.map(([id]) => id));
}

test("after a restart a question's switches come back as the owner set them", () => {
  const rows = [0, 1, 2].map((at) => [`pick-4.1-${at}`, "switch"]);
  const set = { "pick-4.1-2": "true" };
  assert.deepEqual(restored(rows, rows, set), { "pick-4.1-0": "false", "pick-4.1-1": "false", "pick-4.1-2": "true" });
});

test("after a restart a value stays with the thing its id numbers", () => {
  for (const [was, other] of [
    ["rank-5", "rank-7"], ["reserve-5", "reserve-7"], ["rename-5", "rename-7"], ["name-5", "name-7"],
    ["at-5-weekly", "at-7-weekly"], ["pool-1", "pool-2"], ["note-4.1", "note-4.2"],
    ["untyped.ag-1", "untyped.ag-2"], ["body-1", "body-2"],
  ]) {
    assert.deepEqual(restored([[was, "field"]], [[other, "field"]], { [was]: "typed" }), { [other]: "" }, was);
    assert.deepEqual(restored([[was, "field"]], [[was, "field"]], { [was]: "typed" }), { [was]: "typed" }, was);
  }
});

test("after a restart a counter marked as a turn may differ, and nothing else of the id", () => {
  for (const [was, now] of [
    ["task.turn5", "task.turn0"], ["message.ag-1.turn2", "message.ag-1.turn0"], ["commit.turn3", "commit.turn0"],
    ["message.turn3", "message.turn0"], ["name.turn1", "name.turn0"], ["body.turn1", "body.turn0"],
    ["text-1.turn4", "text-1.turn0"], ["folder-path.turn2", "folder-path.turn0"],
  ]) {
    assert.deepEqual(restored([[was, "field"]], [[now, "field"]], { [was]: "typed" }), { [now]: "typed" }, was);
  }
  assert.deepEqual(restored([["text-1.turn4", "field"]], [["text-2.turn0", "field"]], { "text-1.turn4": "x" }), { "text-2.turn0": "" });
});

test("an unsaved value of one account is still kept after another account's is typed", () => {
  const held = new Map();
  settle(restartForm(["rank-5", "field"]), held, "");
  Object.assign(held.get("rank-5"), { value: "2", typed: true });
  const first = typedIn(held, []);
  held.clear();
  settle(restartForm(["rank-7", "field"]), held, "", first);
  Object.assign(held.get("rank-7"), { value: "3", typed: true });
  assert.deepEqual(typedIn(held, first).map((entry) => [entry.id, entry.value]), [["rank-5", "2"], ["rank-7", "3"]]);
});

test("only a field drops its turn counter, and a kept entry of the same id comes first", () => {
  for (const kind of ["switch", "select", "segmented"]) {
    const held = new Map();
    const tree = (id) => h("form", "f", "", {
      arg: { id: "go", inputs: [id] },
      kids: [h("div", id, "", { input: { id, kind, first: "a", choices: [{ value: "a" }, { value: "b" }], selected: 0 } })],
    });
    settle(tree("on.turn1"), held, "");
    Object.assign(held.get("on.turn1"), { value: "b", typed: true });
    const next = new Map();
    settle(tree("on.turn0"), next, "", typedIn(held, []));
    assert.equal(next.get("on.turn0").value, "a", kind);
  }
  const entry = (id, value) => ({ id, value, first: "", kind: "field", takers: ["go"], typed: true });
  const next = new Map();
  settle(restartForm(["x.turn2", "field"]), next, "", [entry("x.turn1", "older"), entry("x.turn2", "its own")]);
  assert.equal(next.get("x.turn2").value, "its own");
});
