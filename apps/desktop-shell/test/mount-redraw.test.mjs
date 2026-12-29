import assert from "node:assert/strict";
import test from "node:test";

import { FRONTEND, recording, trusted, where } from "./frame-support.mjs";

const { createMount } = await import(new URL("mount.js", FRONTEND).href);
const { view } = await import(new URL("view.js", FRONTEND).href);
const { checkReply } = await import(new URL("sdk/ui.js", FRONTEND).href);

/** A page with a field below a list of lines. Inputs: the lines and the field's saved value. */
function listed(lines, saved) {
  const parts = [
    ...lines.map((line) => ({ kind: "text", text: line, tone: "normal" })),
    { kind: "field", id: "name", label: "Name", value: saved, multiline: false },
  ];
  return {
    root: 0,
    nodes: [
      { component: { kind: "stack", direction: "column", gap: 2 }, children: parts.map((_, at) => at + 1) },
      ...parts.map((component) => ({ component })),
    ],
  };
}

function typing(saved) {
  const doc = recording();
  const root = doc.createElement("div");
  doc.body.append(root);
  const mount = createMount(doc, root, { act() {}, retry() {} });
  mount.update(view(listed(["one"], saved), "p"));
  const input = () => where(root, (node) => node.tag === "input")[0];
  const type = (text) => {
    input().focus();
    Object.assign(input(), { value: text, selectionStart: 2, selectionEnd: 3 });
    input().setSelectionRange = (start, end) => Object.assign(input(), { selectionStart: start, selectionEnd: end });
    input().listeners.get("input")(trusted());
  };
  return { doc, mount, input, type };
}

test("a redraw that builds the field again keeps the typed text, the focus and the caret", () => {
  const { doc, mount, input, type } = typing("");
  type("draft");
  const before = input();
  const made = doc.createElement;
  doc.createElement = (tag) => Object.assign(made(tag), {
    setSelectionRange(start, end) { Object.assign(this, { selectionStart: start, selectionEnd: end }); },
  });
  mount.update({ ...view(listed(["new", "one"], ""), "p"), tag: "section" });
  assert.notEqual(input(), before, "the field was built again");
  assert.equal(input().value, "draft");
  assert.equal(doc.activeElement, input());
  assert.deepEqual([input().selectionStart, input().selectionEnd], [2, 3]);
});

test("a change saved elsewhere does not replace the field the owner is typing in", () => {
  const { mount, input, type } = typing("old");
  type("mine");
  mount.update(view(listed(["one"], "theirs"), "p"));
  assert.equal(input().value, "mine");
});

test("a change saved elsewhere reaches a field the owner is not typing in", () => {
  const { doc, mount, input, type } = typing("old");
  type("mine");
  doc.activeElement = null;
  mount.update(view(listed(["one"], "theirs"), "p"));
  assert.equal(input().value, "theirs");
});

const COLUMN = { kind: "stack", direction: "column", gap: 2 };
const said = (text) => ({ kind: "text", text, tone: "normal" });
const button = (id, label = "Stop") => ({ kind: "button", label, action: { id, inputs: [] } });
const diff = (path, count = 3) => ({
  kind: "diff", path, lines: Array.from({ length: count }, (_, at) => ({ kind: "context", text: `line ${at}`, clipped: false })),
});

/** A mounted page of parts in a column, a part being a component or one with its children. */
function mounted(first) {
  const doc = recording();
  const root = doc.createElement("div");
  doc.body.append(root);
  const acts = [];
  const mount = createMount(doc, root, { act: (id) => acts.push(id), retry() {} });
  const draw = (parts) => {
    const nodes = [{ component: COLUMN, children: [] }];
    const add = (part, parent) => {
      const [component, ...kids] = [part].flat(1);
      const at = nodes.push({ component }) - 1;
      nodes[parent].children = [...(nodes[parent].children ?? []), at];
      for (const kid of kids) add(kid, at);
    };
    for (const part of parts) add(part, 0);
    const verdict = checkReply({ page: { root: 0, nodes }, kinds: [] });
    assert.ok(verdict.ok, JSON.stringify(verdict));
    mount.update(view(verdict.reply.page, "p"));
  };
  draw(first);
  const all = (test) => where(root, (node) => (typeof test === "string" ? node.className.split(" ").includes(test) : test(node)));
  const moved = [];
  const take = Object.getPrototypeOf(root).removeChild;
  for (const node of all(() => true)) {
    node.removeChild = function (kid) {
      moved.push(kid);
      return take.call(this, kid);
    };
  }
  return { doc, root, acts, draw, all, moved };
}

/** Everything drawn under an element but which folds are open, which is the owner's. */
function shape(node) {
  const attrs = [...node.attrs].filter(([name]) => name !== "open").sort();
  return [node.tag, node.className, attrs, node.own, node.childNodes.map(shape)];
}

/** The parts without those that repeat an action id, which a page may not. */
function distinct(parts) {
  const seen = new Set();
  return parts.filter((part) => {
    const ids = [...JSON.stringify(part).matchAll(/"id":"([^"]+)"/gu)].map(([, id]) => id);
    if (ids.some((id) => seen.has(id))) return false;
    ids.forEach((id) => seen.add(id));
    return true;
  });
}

/** An agent's row: words, a diff inside a stack of its own, and a button. */
const agent = (name, state = "idle", act = "stop") => [COLUMN, said(`Agent ${name}`), said(state), [COLUMN, diff(`${name}.txt`)], button(`${act}:${name}`)];

test("a diff keeps its element, and is not moved, while rows come and go around it", () => {
  const page = mounted([said("2 agents"), agent("a"), agent("b")]);
  const [a, b] = page.all("ui-diff");
  page.draw([said("3 agents"), agent("new"), agent("a"), agent("b")]);
  assert.deepEqual(page.all("ui-diff").slice(1), [a, b]);
  page.draw([said("1 agent"), agent("b")]);
  assert.deepEqual(page.all("ui-diff"), [b]);
  assert.ok(page.moved.every((node) => !where(node, (each) => each === b).length), "it was never taken out");
});

test("a row that changes keeps the parts of it that did not, also when a row comes above it", () => {
  const page = mounted([agent("a"), agent("b")]);
  const [, mine] = page.all("ui-diff");
  page.draw([agent("a"), agent("b", "working")]);
  assert.equal(page.all("ui-diff")[1], mine);
  page.draw([agent("new"), agent("a", "working"), agent("b", "stopped", "resume")]);
  assert.equal(page.all("ui-diff")[2], mine);
  assert.deepEqual(page.moved.filter((node) => where(node, (each) => each === mine).length), []);
});

test("a row that goes to the top moves alone", () => {
  const page = mounted(["a", "b", "c", "d"].map((name) => agent(name)));
  const rows = page.root.childNodes[0].childNodes.slice();
  page.draw(["d", "a", "b", "c"].map((name) => agent(name)));
  const now = page.root.childNodes[0].childNodes;
  assert.deepEqual(now.map((node) => rows.indexOf(node)), [3, 0, 1, 2]);
  assert.deepEqual(page.moved.map((node) => rows.indexOf(node)), [3]);
});

test("a diff in the row that moves keeps its scroll and the text selected in it", () => {
  const page = mounted(["a", "b", "c"].map((name) => agent(name)));
  const mine = page.all("ui-diff")[2];
  const line = mine.childNodes[1];
  const chosen = {
    anchorNode: line, anchorOffset: 0, focusNode: line, focusOffset: 1, isCollapsed: false,
    setBaseAndExtent(...ends) { [this.anchorNode, this.anchorOffset, this.focusNode, this.focusOffset] = ends; },
  };
  line.length = 4;
  page.doc.getSelection = () => chosen;
  Object.assign(mine, { scrollTop: 300, scrollLeft: 40 });
  page.root.listeners.get("scroll")({ target: mine });
  const take = page.root.childNodes[0].removeChild;
  page.root.childNodes[0].removeChild = function (kid) {
    Object.assign(mine, { scrollTop: 0, scrollLeft: 0 });
    Object.assign(chosen, { anchorNode: this, anchorOffset: 2, focusNode: this, focusOffset: 2 });
    page.doc.activeElement = page.doc.body;
    return take.call(this, kid);
  };
  const stop = page.all((node) => node.tag === "button")[2];
  page.doc.activeElement = stop;
  stop.focus = () => {
    page.doc.activeElement = stop;
    Object.assign(chosen, { anchorNode: stop, focusNode: stop });
  };
  page.draw(["c", "a", "b"].map((name) => agent(name)));
  assert.equal(page.moved.length, 1);
  assert.ok(page.all("ui-diff")[0] === mine);
  assert.deepEqual([mine.scrollTop, mine.scrollLeft], [300, 40]);
  assert.ok(chosen.anchorNode === line && chosen.focusNode === line);
  assert.deepEqual([chosen.anchorOffset, chosen.focusOffset], [0, 1]);
});

test("names that end like a count stay apart, in any order", () => {
  const words = ["x", "x 1", "x", "x 1", "x 1 1", "x 2", "x"];
  const parts = (names) => [
    ...names.map(said),
    ...names.map((name) => [COLUMN, said(name), [{ kind: "fold", title: "Output", open: false }, said("output")]]),
    { kind: "table", columns: [{ label: "x" }], rows: names.map((name) => ({ cells: [name], action: null })) },
  ];
  const page = mounted(parts(words));
  page.draw(parts(words.toReversed()));
  assert.deepEqual(shape(page.root), shape(mounted(parts(words.toReversed())).root));
});

test("equal rows stay as many and as equal as the page says", () => {
  const same = () => agent("a").slice(0, 3);
  const page = mounted([same(), same(), same()]);
  page.draw([same(), same()]);
  assert.equal(page.root.childNodes[0].childNodes.length, 2);
  page.draw([said("top"), same(), said("between"), same(), same()]);
  assert.deepEqual(page.root.childNodes[0].childNodes.map((node) => node.tag), ["p", "div", "p", "div", "div"]);
});

test("rows that begin with the same words keep their elements when one comes above them", () => {
  const line = (text) => [COLUMN, said("Idle"), said(text)];
  const page = mounted([line("a"), line("b")]);
  const rows = () => page.root.childNodes[0].childNodes;
  const [a, b] = rows();
  page.draw([line("new"), line("a"), line("b")]);
  assert.ok(rows()[1] === a && rows()[2] === b);
});

test("a changed text follows the one that stood at its place among its neighbours", () => {
  const page = mounted([said("above"), button("go"), said("below")]);
  const [, , below] = page.root.childNodes[0].childNodes;
  page.draw([button("go"), said("changed")]);
  assert.ok(page.root.childNodes[0].childNodes[1] === below);
});

test("a table row keeps its element and its action when a row comes above it", () => {
  const table = (...ids) => ({
    kind: "table", columns: [{ label: "Name" }], rows: ids.map((id) => ({ cells: ["same words"], action: { id, inputs: [] } })),
  });
  const page = mounted([table("one", "two")]);
  const rows = () => page.all((node) => node.tag === "tr" && node.listeners.has("click"));
  const two = rows()[1];
  const after = table("zero", "one", "two");
  after.rows[2].cells = ["other words"];
  page.draw([after]);
  assert.ok(rows()[2] === two);
  two.click({ isTrusted: true, target: two, preventDefault() {} });
  assert.deepEqual(page.acts, ["two"]);
});

test("a field with another id is another field", () => {
  const field = (id) => ({ kind: "field", id, label: "Name", value: "", multiline: false });
  const page = mounted([field("one")]);
  const input = () => page.all((node) => node.tag === "input")[0];
  const one = input();
  page.draw([field("two")]);
  assert.notEqual(input(), one);
});

test("a fold the owner opened stays open, and only that one, while rows of the same title change", () => {
  const FOLD = { kind: "fold", title: "Output", open: false };
  const rows = {
    "with an id": (name, act = "stop") => [COLUMN, said("Agent"), [FOLD, said(`output of ${name}`)], button(`${act}:${name}`)],
    "with words alone": (name) => [COLUMN, said(`Agent ${name}`), [FOLD, said("output")]],
  };
  for (const [what, row] of Object.entries(rows)) {
    const page = mounted([row("a"), row("b")]);
    const folds = () => page.all((node) => node.tag === "details");
    const open = () => folds().map((node) => node.attrs.has("open"));
    const mine = folds()[1];
    mine.click({ isTrusted: true, target: mine.childNodes[0], preventDefault() {} });
    page.draw([row("new"), row("a"), row("b")]);
    assert.deepEqual(open(), [false, false, true], what);
    assert.equal(folds()[2], mine);
    page.draw([row("new"), row("a"), row("b", "resume")]);
    assert.deepEqual(open(), [false, false, true], what);
    page.draw([row("b", "resume")]);
    assert.deepEqual([open(), folds()[0] === mine], [[true], true], what);
  }
});

test("any page drawn over any other looks as it does drawn first, and unchanged rows keep their elements", () => {
  let seed = 7;
  const next = (below) => {
    seed = (seed * 48271) % 2147483647;
    return seed % below;
  };
  const part = () => {
    const name = "abcdefgh"[next(8)];
    const state = ["idle", "working", "stopped"][next(3)];
    return [
      () => said(name), () => agent(name, state), () => agent(name, state, "resume"), () => diff(name, 1 + next(4)),
      () => [{ kind: "list", selectable: false }, [{ kind: "list_row", action: { id: `row:${name}`, inputs: [] } }, said(state)], [{ kind: "list_row", action: null }, said(name)]],
      () => [{ kind: "fold", title: "Output", open: next(2) === 0 }, said(name)],
      () => ({ kind: "kv", rows: [{ key: name, value: state, tone: "normal" }] }),
      () => ({ kind: "table", columns: [{ label: "x" }], rows: [{ cells: [name], action: null }, { cells: [state], action: { id: name, inputs: [] } }] }),
    ][next(8)]();
  };
  const pick = () => distinct(Array.from({ length: next(9) }, part));
  let parts = pick();
  const page = mounted(parts);
  for (let turn = 0; turn < 400; turn += 1) {
    const alone = agent("alone", String(turn % 2));
    parts = next(3) === 0 ? pick() : distinct([...parts.slice(0, next(4)), part(), ...parts.slice(next(4))]);
    page.draw(parts);
    assert.deepEqual(shape(page.root), shape(mounted(parts).root), `turn ${turn}`);
    page.draw([alone, ...parts]);
    const [mine] = page.all("ui-diff");
    page.draw([...parts, said("tail"), alone]);
    assert.equal(page.all("ui-diff").at(-1), mine);
  }
});
