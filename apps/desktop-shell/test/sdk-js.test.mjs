import assert from "node:assert/strict";
import { readdirSync, readFileSync, statSync } from "node:fs";
import test from "node:test";
import { generate } from "../scripts/sdk-js.mjs";

const FRONTEND = new URL("../frontend/", import.meta.url);
const { checkInput, checkReply } = await import(new URL("sdk/ui.js", FRONTEND).href);
const keysHelp = await import(new URL("../../../plugins/t3/keys-help/dist/plugin.js", import.meta.url).href);

const ARROWS = { left: "←", right: "→", up: "↑", down: "↓" };
const keys = { component: { kind: "key_list", title: "", rows: [{ keys: "a", meaning: "b" }] } };
const dialog = (children) => ({ component: { kind: "dialog", title: "t" }, children });
const page = (nodes, root = 0) => ({ page: { nodes, root }, kinds: [] });
const code = (reply) => {
  const verdict = checkReply(reply);
  return verdict.ok ? "ok" : verdict.code;
};

test("the checked-in SDK checker equals what the generator writes now", () => {
  const written = generate();
  assert.deepEqual([...written.keys()].sort(), ["plain.js", "ui.js", "ui_shape.js", "utf8.js"]);
  for (const [name, text] of written) {
    assert.equal(readFileSync(new URL(`sdk/${name}`, FRONTEND), "utf8"), text, name);
  }
});

test("the sdk folder holds exactly the generated files and no other", () => {
  const dir = new URL("sdk/", FRONTEND);
  const listed = readdirSync(dir, { recursive: true })
    .filter((entry) => statSync(new URL(entry, dir)).isFile())
    .map((entry) => entry.split("\\").join("/"))
    .sort();
  assert.deepEqual(listed, [...generate().keys()].sort());
});

const ALLOWED = /^\.\/(ui|plain|ui_shape|utf8)\.js$/u;
const SPECIFIER = /\b(?:from|import)\s*(["'])([^"'\n]*)\1/gu;
const specifiers = (text) => [...text.matchAll(SPECIFIER)].map((match) => match[2]);
const loadsAtRunTime = (text) => /\bimport\s*\(/u.test(text);

test("the import scan reads every static and dynamic form", () => {
  assert.deepEqual(specifiers('import{a}from"./x.js";'), ["./x.js"]);
  assert.deepEqual(specifiers("export { a } from './y.js';"), ["./y.js"]);
  assert.deepEqual(specifiers("export * from \"./z.js\";"), ["./z.js"]);
  assert.deepEqual(specifiers('import "./w.js";'), ["./w.js"]);
  assert.deepEqual(specifiers('import a from "./v.js";'), ["./v.js"]);
  assert.ok(loadsAtRunTime('import("./x.js")'));
  assert.ok(loadsAtRunTime('await import ("./x.js")'));
  assert.ok(!loadsAtRunTime('import a from "./x.js";'));
});

test("the generated checker imports only its generated siblings", () => {
  for (const [name, text] of generate()) {
    assert.ok(!/\.ts["']/u.test(text), `${name} names a .ts file`);
    assert.ok(!loadsAtRunTime(text), `${name} loads a module at run time`);
    for (const specifier of specifiers(text)) {
      assert.match(specifier, ALLOWED, `${name}: ${specifier}`);
    }
  }
});

test("a hole in children or rows is refused as malformed", () => {
  const holeChildren = page([{ component: dialog([]).component, children: [1, , 2] }, keys, keys]);
  assert.equal(code(holeChildren), "ui_malformed");
  const rows = new Array(2);
  rows[0] = { keys: "a", meaning: "b" };
  const holeRows = page([{ component: { kind: "key_list", title: "", rows } }]);
  assert.equal(code(holeRows), "ui_malformed");
  const wholeChildren = page([{ component: dialog([]).component, children: [1] }, keys]);
  assert.equal(code(wholeChildren), "ok");
});

test("a sparse reply of an engine-breaking length is refused without a scan", () => {
  const kinds = page([keys]);
  kinds.kinds = new Array(0xffffffff);
  assert.equal(code(kinds), "ui_malformed");
  const nodes = page([keys]);
  nodes.page.nodes = new Array(0xffffffff);
  assert.equal(code(nodes), "ui_malformed");
  assert.equal(code(structuredClone(kinds)), "ui_malformed");
});

test("a lone surrogate in a render input or reply text is refused", () => {
  const input = { client: "desktop", keys: [{ keys: "\ud800", meaning: "m" }], arrows: ARROWS, modifier: "Cmd", page: "main", target: { kind: "none" } };
  assert.equal(checkInput(input), "ui_malformed");
  const lone = { component: { kind: "key_list", title: "", rows: [{ keys: "a", meaning: "\udc00" }] } };
  assert.equal(code(page([lone])), "ui_malformed");
});

test("an extra key is refused as malformed", () => {
  assert.equal(code(page([{ component: { ...keys.component, extra: 1 } }])), "ui_malformed");
  assert.equal(code({ ...page([keys]), extra: 1 }), "ui_malformed");
  assert.equal(code(page([{ ...keys, extra: 1 }])), "ui_malformed");
});

test("an own __proto__ key is refused as malformed", () => {
  const inComponent = JSON.parse(
    '{"page":{"nodes":[{"component":{"kind":"key_list","title":"","rows":[],"__proto__":{"x":1}}}],"root":0},"kinds":[]}',
  );
  const inReply = JSON.parse(
    '{"page":{"nodes":[{"component":{"kind":"key_list","title":"","rows":[]}}],"root":0},"kinds":[],"__proto__":{"x":1}}',
  );
  assert.ok(Object.hasOwn(inComponent.page.nodes[0].component, "__proto__"));
  assert.equal(code(structuredClone(inComponent)), "ui_malformed");
  assert.equal(code(structuredClone(inReply)), "ui_malformed");
});

test("owner_confirmation is reserved and a reply that is not an object is malformed", () => {
  assert.equal(code(page([{ component: { kind: "owner_confirmation" } }])), "ui_reserved_component");
  assert.equal(code(7), "ui_malformed");
  assert.equal(code({ kinds: [] }), "ui_malformed");
});

test("the checker refuses on the SDK codes", () => {
  const rows = (count) => ({
    component: { kind: "key_list", title: "", rows: Array.from({ length: count }, () => ({ keys: "a", meaning: "b" })) },
  });
  const title = (text) => page([{ component: { kind: "dialog", title: text } }]);
  const cases = {
    good: [page([dialog([1]), keys]), "ok"],
    cycle: [page([dialog([0])]), "ui_cycle"],
    shared: [page([dialog([1, 1]), keys]), "ui_shared_child"],
    deep_over: [
      page(Array.from({ length: 17 }, (_, i) => (i === 16 ? keys : dialog([i + 1])))),
      "ui_too_deep",
    ],
    deep_ok: [
      page(Array.from({ length: 16 }, (_, i) => (i === 15 ? keys : dialog([i + 1])))),
      "ok",
    ],
    many_nodes: [page(Array.from({ length: 2049 }, () => keys)), "ui_too_many_nodes"],
    long_text: [title("x".repeat(8193)), "ui_text_too_long"],
    multibyte_text: [title("é".repeat(4097)), "ui_text_too_long"],
    control: [title("a\u0007"), "ui_text_control"],
    bidi: [title("a‮"), "ui_text_bidi"],
    leaf_children: [page([{ component: keys.component, children: [0] }]), "ui_leaf_has_children"],
    root_out: [page([keys], 5), "ui_root_out_of_range"],
    child_out: [page([dialog([9])]), "ui_child_out_of_range"],
    too_many_rows: [page([rows(65)]), "ui_too_many_items"],
    orphan: [page([dialog([]), keys]), "ui_orphan_node"],
    empty: [page([]), "ui_page_empty"],
    kinds_over: [{ page: { nodes: [keys], root: 0 }, kinds: Array.from({ length: 65 }, () => "k") }, "ui_too_many_items"],
    bad_kind: [{ page: { nodes: [keys], root: 0 }, kinds: ["a b"] }, "ui_bad_kind"],
  };
  for (const [name, [reply, expected]] of Object.entries(cases)) {
    assert.equal(code(reply), expected, name);
  }
});

test("checkInput refuses a bad arrow, modifier and key count", () => {
  const input = { client: "desktop", keys: [], arrows: ARROWS, modifier: "Cmd", page: "main", target: { kind: "none" } };
  assert.equal(checkInput(input), null);
  assert.equal(checkInput({ ...input, modifier: "Alt" }), "ui_bad_modifier");
  assert.equal(checkInput({ ...input, arrows: { ...ARROWS, left: "" } }), "ui_bad_arrow");
  const many = Array.from({ length: 65 }, () => ({ keys: "a", meaning: "b" }));
  assert.equal(checkInput({ ...input, keys: many }), "ui_too_many_items");
});

test("keys-help passes the checker as a dialog over a list of the client's keys", async () => {
  const input = { client: "desktop", keys: [{ keys: "Cmd+K", meaning: "Go to anything" }], arrows: ARROWS, modifier: "Cmd", page: "main", target: { kind: "none" } };
  assert.equal(checkInput(input), null);
  const verdict = checkReply(await keysHelp.render(null, input));
  assert.equal(verdict.ok, true);
  const { nodes, root } = verdict.reply.page;
  assert.equal(nodes[root].component.kind, "dialog");
  assert.equal(nodes[root].component.title, "Keyboard shortcuts");
  const list = nodes[nodes[root].children[0]].component;
  assert.equal(list.kind, "key_list");
  assert.deepEqual(list.rows, input.keys);
});
