import { test } from "node:test";
import assert from "node:assert/strict";

import * as ui from "../src/ui.ts";

const { checkReply } = ui;
const REPLY_BYTES_MAX = 4_194_304;

/** The verdict code of one reply value: "ok" or the refusal code. */
function verdict(reply) {
  const checked = checkReply(reply);
  return checked.ok ? "ok" : checked.code;
}

const text = (value) => ({ component: { kind: "text", text: value, tone: "normal" } });
const reply = (nodes, kinds = []) => ({ page: { nodes, root: 0 }, kinds });
const stack = (children) => ({ component: { kind: "stack", direction: "row", gap: 0 }, children });
const filled = (count, value) => Array.from({ length: count }, () => value);
const kv = (rows) => ({ component: { kind: "kv", rows } });
const row = { key: "k", value: "v", tone: "normal" };
const withKey = (array, key) => Object.assign(array, { [key]: 0 });

/** Runs a check that must return a verdict, never throw. Input: the reply. Output: the code. */
function codeOf(value) {
  let code;
  assert.doesNotThrow(() => { code = verdict(structuredClone(value)); });
  return code;
}

test("a typed array, a map or a string object where a bag is expected is refused fast", () => {
  const big = new Uint8Array(50_000_000);
  const bags = [big, new Map([["kind", "text"]]), new String("a".repeat(20_000_000)), new Set()];
  for (const bag of bags) {
    for (const value of [
      bag,
      { page: bag, kinds: [] },
      reply([bag]),
      reply([{ component: bag }]),
      reply([kv([bag])]),
      reply([{ component: { kind: "button", label: "a", action: bag } }]),
    ]) {
      const cloned = structuredClone(value);
      const start = performance.now();
      assert.equal(verdict(cloned), "ui_malformed");
      assert.ok(performance.now() - start < 250, "a bag check does not walk the object");
    }
  }
});

test("a bag with a null prototype is still a bag", () => {
  const node = Object.assign(Object.create(null), text("a"));
  assert.equal(verdict(reply([node])), "ok");
});

test("an array with a named property is refused as malformed and never throws", () => {
  const names = ["every", "map", "some", "forEach", "flatMap", "extra", "length2"];
  for (const name of names) {
    assert.equal(codeOf(reply([text("a")], withKey(["a"], name))), "ui_malformed", `kinds ${name}`);
    assert.equal(codeOf(reply(withKey([text("a")], name))), "ui_malformed", `nodes ${name}`);
    assert.equal(codeOf(reply([kv(withKey([row], name))])), "ui_malformed", `rows ${name}`);
    assert.equal(codeOf(reply([stack(withKey([1], name)), text("a")])), "ui_malformed", `children ${name}`);
    const cells = withKey(["x"], name);
    const columns = [{ label: "c" }];
    const table = { component: { kind: "table", columns, rows: [{ cells }] } };
    assert.equal(codeOf(reply([table])), "ui_malformed", `cells ${name}`);
    const select = { component: { kind: "select", id: "s", label: "l", selected: 0,
      choices: withKey([{ value: "v", label: "l" }], name) } };
    assert.equal(codeOf(reply([select])), "ui_malformed", `choices ${name}`);
  }
});

test("a named property on an over-limit array, a hole and a non-array prototype are refused", () => {
  assert.equal(codeOf(reply([kv(withKey(filled(70, row), "map"))])), "ui_malformed");
  const holey = filled(3, row);
  delete holey[1];
  assert.equal(codeOf(reply([kv(holey)])), "ui_malformed");
  const holeAndName = withKey(filled(3, row), "x");
  delete holeAndName[1];
  assert.equal(codeOf(reply([kv(holeAndName)])), "ui_malformed");
  const foreign = filled(1, row);
  Object.setPrototypeOf(foreign, { map: 0 });
  assert.equal(verdict(reply([kv(foreign)])), "ui_malformed");
});

test("a sparse array of any length is refused at its first hole, a dense one at the budget", () => {
  for (const length of [65, 2_049, 4_294_967_295]) {
    const start = performance.now();
    assert.equal(codeOf(reply([kv(new Array(length))])), "ui_malformed");
    assert.ok(performance.now() - start < 2000);
  }
  const dense = reply([text("a")]);
  dense.kinds = new Array(REPLY_BYTES_MAX).fill("a");
  assert.equal(codeOf(dense), "ui_reply_too_large");
});

test("a reply that shares references to cost far more than its size is refused as too large", () => {
  const cells = filled(8, "a".repeat(8192));
  const columns = filled(8, { label: "c" });
  const table = { component: { kind: "table", columns, rows: filled(64, { cells }) } };
  const value = reply(filled(2048, table));
  const message = structuredClone(value);
  const start = performance.now();
  const code = verdict(message);
  const took = performance.now() - start;
  console.log(`shared 70 KB reply: ${code} in ${took.toFixed(1)} ms`);
  assert.equal(code, "ui_reply_too_large");
});

test("the work budget is the Rust reply byte cap, exported with the other limits", () => {
  assert.equal(ui.REPLY_BYTES_MAX, REPLY_BYTES_MAX);
});

test("a text longer than the budget is refused as too large without a scan", () => {
  const big = reply([text("a".repeat(REPLY_BYTES_MAX + 1))]);
  assert.equal(verdict(big), "ui_reply_too_large");
  assert.equal(verdict(reply([text("a".repeat(8193))])), "ui_text_too_long");
});

test("an ordinary keys help reply still passes", () => {
  const rows = Array.from({ length: 12 }, (_, index) => ({ keys: `Cmd+${index}`, meaning: "Opens a thing" }));
  const page = {
    root: 0,
    nodes: [
      { component: { kind: "dialog", title: "Keys" }, children: [1, 2] },
      { component: { kind: "heading", text: "Keyboard shortcuts" } },
      { component: { kind: "key_list", title: "Global", rows, key_width: 10 } },
    ],
  };
  assert.equal(codeOf({ page, kinds: ["keys.changed"] }), "ok");
});

const long9000 = "a".repeat(9000);
const rows65 = filled(65, { keys: "k", meaning: "m" });
const button = (inputs) => ({ component: { kind: "button", label: "b", action: { id: "a", inputs } } });
const keyList = { component: { kind: "key_list", title: "", rows: rows65 } };

test("an array past its item limit is refused in the Rust order, with its node", () => {
  const tooMany = (value, node) => assert.deepEqual(
    checkReply(structuredClone(value)), { ok: false, code: "ui_too_many_items", node });
  tooMany(reply([text("a")], filled(65, "a")), null);
  tooMany(reply([keyList]), 0);
  tooMany(reply([button(filled(65, "i"))]), 0);
  const lines = filled(513, { kind: "add", text: "x", clipped: false });
  tooMany(reply([{ component: { kind: "diff", path: "p", lines } }]), 0);
  tooMany(reply([{ component: { kind: "tabs", id: "t", labels: filled(65, "l"), selected: 0 } }]), 0);
  assert.deepEqual(checkReply(structuredClone(reply([text("a")], filled(64, "a")))).ok, true);
  const columns = filled(1, { label: "c" });
  const table = { component: { kind: "table", columns, rows: [{ cells: filled(9, "x") }] } };
  assert.deepEqual(checkReply(structuredClone(reply([table]))),
    { ok: false, code: "ui_table_cells", node: 0 });
});

/** Replies with a refusal in more than one place: the code and node the Rust checker gives. */
const parity = [
  [reply([text("a")], [...filled(64, "a"), 7]), "ui_malformed", null],
  [reply([stack([...filled(2048, 1), -1]), text("a")]), "ui_malformed", null],
  [reply([{ component: { kind: "tabs", id: "t", labels: [...filled(64, "l"), 3], selected: 0 } }]),
    "ui_malformed", null],
  [reply([text("\ud800")]), "ui_malformed", null],
  [reply([text("a\udc00")]), "ui_malformed", null],
  [reply([text(long9000), keyList]), "ui_text_too_long", 0],
  [reply([{ component: { kind: "button", label: long9000,
    action: { id: "a", inputs: filled(65, "i") } } }]), "ui_text_too_long", 0],
  [reply([{ ...text("a"), children: filled(2049, 0) }]), "ui_leaf_has_children", 0],
  [reply([stack(filled(2049, 1)), text("a")]), "ui_shared_child", 1],
  [reply([{ component: { kind: "table", columns: [], rows: [{ cells: filled(9, "x") }] } }]),
    "ui_no_columns", 0],
];

test("ten replies with refusals in several places give the Rust code and node", () => {
  assert.equal(parity.length, 10);
  parity.forEach(([value, code, node], index) => {
    assert.deepEqual(checkReply(structuredClone(value)), { ok: false, code, node }, `case ${index}`);
  });
});
