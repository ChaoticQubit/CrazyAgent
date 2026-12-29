import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

import {
  ARROW_CHARS_MAX, DEPTH_MAX, DESKTOP_ONLY_LINE, DIFF_BYTES_MAX, DIFF_LINES_MAX, ITEMS_MAX,
  IDENTITY_BYTES_MAX, MARKDOWN_BYTES_MAX, NODES_MAX, PAGE_ID_BYTES_MAX, TEXT_BYTES_MAX,
  KEEP_BYTES_MAX, checkInput, checkReply, diffLine, plainText, tuiForm,
} from "../src/ui.ts";
import { el, reply as layout } from "../src/page_kit.ts";

const shared = JSON.parse(
  readFileSync(new URL("../../ui/fixture/replies.json", import.meta.url), "utf8"),
);
const plainCases = JSON.parse(
  readFileSync(new URL("../../ui/fixture/plain.json", import.meta.url), "utf8"),
);
const diffLineCases = JSON.parse(
  readFileSync(new URL("../../ui/fixture/diff_lines.json", import.meta.url), "utf8"),
);

/** The verdict code of one reply value: "ok" or the refusal code. */
function verdict(reply) {
  const checked = checkReply(reply);
  return checked.ok ? "ok" : checked.code;
}

/** A reply around one page. */
function reply(nodes, root = 0) {
  return { page: { root, nodes }, kinds: [] };
}

/** A stack node with the given children. */
function stack(children) {
  return { component: { kind: "stack", direction: "column", gap: 0 }, children };
}

/** A leaf text node. */
function text(value) {
  return { component: { kind: "text", text: value, tone: "normal" } };
}

test("the_ts_mirror_matches_the_rust_schema", () => {
  assert.ok(shared.cases.length >= 30);
  for (const { name, expect, reply: value } of shared.cases) {
    assert.equal(verdict(value), expect, `case: ${name}`);
  }
});

test("a page at the node limit passes and one over is refused", () => {
  const children = Array.from({ length: NODES_MAX - 1 }, (_, index) => index + 1);
  const nodes = [stack(children), ...children.map(() => text(""))];
  assert.equal(verdict(reply(nodes)), "ok");
  nodes[0] = stack([...children, NODES_MAX]);
  nodes.push(text(""));
  assert.equal(verdict(reply(nodes)), "ui_too_many_nodes");
});

test("a page at the depth limit passes and one deeper is refused at the deepest node", () => {
  const chain = (depth) => [
    ...Array.from({ length: depth - 1 }, (_, index) => stack([index + 1])),
    text("deepest"),
  ];
  assert.equal(verdict(reply(chain(DEPTH_MAX))), "ok");
  assert.deepEqual(checkReply(reply(chain(DEPTH_MAX + 1))), {
    ok: false, code: "ui_too_deep", node: DEPTH_MAX,
  });
});

test("a text at the byte limit passes and one byte more is refused", () => {
  const atLimit = "é".repeat(TEXT_BYTES_MAX / 2);
  assert.equal(verdict(reply([text(atLimit)])), "ok");
  assert.equal(verdict(reply([text(`${atLimit}a`)])), "ui_text_too_long");
});

test("kinds over the item limit are refused", () => {
  const value = reply([text("")]);
  value.kinds = Array.from({ length: ITEMS_MAX + 1 }, () => "a.B");
  assert.equal(verdict(value), "ui_too_many_items");
});

test("a lone surrogate, which no Rust string holds, is malformed", () => {
  assert.equal(verdict(reply([text("\ud800")])), "ui_malformed");
  assert.equal(verdict(reply([text("\udc00x")])), "ui_malformed");
  assert.equal(verdict(reply([text("😀")])), "ok");
});

test("a sparse array longer than its limit is refused as malformed at its first hole, not scanned", () => {
  const sparse = () => new Array(0xffffffff);
  const kinds = reply([text("")]);
  kinds.kinds = sparse();
  assert.equal(verdict(kinds), "ui_malformed");
  const nodes = reply([text("")]);
  nodes.page.nodes = sparse();
  assert.equal(verdict(nodes), "ui_malformed");
  const children = reply([{ component: stack([]).component, children: sparse() }]);
  assert.equal(verdict(children), "ui_malformed");
  const rows = reply([{ component: { kind: "key_list", title: "", rows: sparse() } }]);
  assert.deepEqual(checkReply(rows), { ok: false, code: "ui_malformed", node: null });
  const inputs = reply([{
    component: { kind: "button", label: "b", action: { id: "go", inputs: sparse() } },
  }]);
  assert.equal(verdict(inputs), "ui_malformed");
  const lines = reply([{ component: { kind: "diff", path: "a", lines: sparse() } }]);
  assert.equal(verdict(lines), "ui_malformed");
  const cells = reply([{
    component: {
      kind: "table", columns: [{ label: "c" }], rows: [{ cells: sparse() }],
    },
  }]);
  assert.equal(verdict(cells), "ui_malformed");
});

test("arrays at exactly their limits still pass", () => {
  const value = reply([text("")]);
  value.kinds = Array.from({ length: ITEMS_MAX }, () => "a.B");
  assert.equal(verdict(value), "ok");
  const rows = Array.from({ length: ITEMS_MAX }, () => ({ keys: "k", meaning: "m" }));
  assert.equal(verdict(reply([{ component: { kind: "key_list", title: "", rows } }])), "ok");
  const columns = Array.from({ length: 8 }, () => ({ label: "c" }));
  const cells = Array.from({ length: 8 }, () => "x");
  const table = { component: { kind: "table", columns, rows: [{ cells }] } };
  assert.equal(verdict(reply([table])), "ok");
});

test("an oversize array does not hide a malformed field elsewhere", () => {
  const value = reply([text("")]);
  value.kinds = new Array(0xffffffff);
  value.page.root = -1;
  assert.equal(verdict(value), "ui_malformed");
});

test("a lone surrogate in a reply text is refused wherever the text sits", () => {
  const rows = [{ keys: "k", meaning: "\ud800" }];
  assert.equal(verdict(reply([{ component: { kind: "key_list", title: "", rows } }])), "ui_malformed");
  assert.equal(verdict(reply([text("a\udc00")])), "ui_malformed");
});

test("an array with a missing entry is malformed, not a thrown error", () => {
  const holed = reply([text("a")]);
  holed.page.nodes = new Array(1);
  assert.equal(verdict(holed), "ui_malformed");
  const kinds = reply([text("a")]);
  kinds.kinds = new Array(2);
  kinds.kinds[0] = "a.B";
  assert.equal(verdict(kinds), "ui_malformed");
  assert.equal(verdict(reply([text("a")])), "ok");
});

test("the dropped components have their fallback text", () => {
  assert.deepEqual(tuiForm({ kind: "icon", name: "folder" }), { form: "nothing" });
  for (const feature of ["chart", "terminal", "graph"]) {
    assert.deepEqual(tuiForm({ kind: "desktop_only", feature, title: "Usage" }), {
      form: "line", line: DESKTOP_ONLY_LINE,
    });
  }
  assert.equal(DESKTOP_ONLY_LINE, "Open in the desktop app");
  assert.deepEqual(tuiForm({ kind: "heading", text: "a" }), { form: "drawn" });
});

test("a c0 control other than a line feed is refused", () => {
  assert.equal(verdict(reply([text("two\nlines")])), "ok");
  for (const control of ["\t", "\r", "\u0000", "\u0007", "\u001b[2J", "\u001f"]) {
    assert.equal(verdict(reply([text(control)])), "ui_text_control", JSON.stringify(control));
  }
});

test("a del control is refused", () => {
  assert.equal(verdict(reply([text("a\u007fb")])), "ui_text_control");
  assert.equal(verdict(reply([text("~")])), "ok");
});

test("a c1 control is refused", () => {
  for (const control of ["\u0080", "\u009b2J", "\u009d52;c;aGk=\u009c", "\u009f"]) {
    assert.equal(verdict(reply([text(control)])), "ui_text_control", JSON.stringify(control));
  }
  assert.equal(verdict(reply([text("\u00a0caf\u00e9")])), "ok");
});

test("a direction control is refused", () => {
  for (const control of ["\u202egnp.exe", "a\u200fb", "\u2066x\u2069", "\u061c"]) {
    assert.equal(verdict(reply([text(control)])), "ui_text_bidi", JSON.stringify(control));
  }
  assert.equal(verdict(reply([text("\u0645\u0631 \u05e9\u05dc")])), "ok");
});

/** A desktop render input with these arrows, keys and modifier. */
function input(arrows, keys = [], modifier = "Cmd") {
  const [left, right, up, down] = arrows;
  return {
    client: "desktop", keys, arrows: { left, right, up, down }, modifier,
    page: "main", target: { kind: "none" },
  };
}

test("a render input arrow that is empty, too long or unsafe is refused", () => {
  assert.equal(checkInput(input(["←", "→", "↑", "↓"])), null);
  assert.equal(checkInput(input(["", ">", "^", "v"])), "ui_bad_arrow");
  assert.equal(checkInput(input(["<", "<<<<<", "^", "v"])), "ui_bad_arrow");
  assert.equal(checkInput(input(["<", ">", "\u001b", "v"])), "ui_text_control");
  assert.equal(checkInput(input(["<", ">", "^", "‮"])), "ui_text_bidi");
  assert.equal(ARROW_CHARS_MAX, 4);
});

test("a render input key that is unsafe or one too many is refused", () => {
  const arrows = ["<", ">", "^", "v"];
  const bad = input(arrows, [{ keys: "q", meaning: "Quit \u009b" }]);
  assert.equal(checkInput(bad), "ui_text_control");
  const many = Array.from({ length: ITEMS_MAX + 1 }, () => ({ keys: "k", meaning: "Key" }));
  assert.equal(checkInput(input(arrows, many)), "ui_too_many_items");
  assert.equal(checkInput(input(arrows, many.slice(1))), null);
});

test("a render input text that holds a lone surrogate is refused", () => {
  const arrows = ["<", ">", "^", "v"];
  assert.equal(checkInput(input(arrows, [{ keys: "\ud800", meaning: "Quit" }])), "ui_malformed");
  assert.equal(checkInput(input(arrows, [{ keys: "q", meaning: "a\udc00" }])), "ui_malformed");
  assert.equal(checkInput(input(["<", ">", "\ud800", "v"])), "ui_malformed");
  assert.equal(checkInput(input(["←", "→", "↑", "↓"], [{ keys: "q", meaning: "😀" }])), null);
});

test("a render input modifier other than Cmd or Ctrl is refused", () => {
  const arrows = ["<", ">", "^", "v"];
  assert.equal(checkInput(input(arrows, [], "Ctrl")), null);
  for (const modifier of ["Alt", "cmd", "Meta", ""]) {
    assert.equal(checkInput(input(arrows, [], modifier)), "ui_bad_modifier", modifier);
  }
});

test("a render input page that is not a route id is refused", () => {
  const arrows = ["<", ">", "^", "v"];
  const routed = (page) => ({ ...input(arrows), page });
  for (const page of ["main", "project", "run-2", "a_b", "9", "a".repeat(PAGE_ID_BYTES_MAX)]) {
    assert.equal(checkInput(routed(page)), null, page);
  }
  const bad = ["", "Main", "a b", "pro/ject", "-x", "_x", "caf\u00e9", "x\u001b",
    "a".repeat(PAGE_ID_BYTES_MAX + 1), 7, null, undefined];
  for (const page of bad) assert.equal(checkInput(routed(page)), "ui_bad_page", String(page));
});

test("a render input page or target id that holds a lone surrogate is refused", () => {
  const arrows = ["<", ">", "^", "v"];
  for (const page of ["\ud800", "a\udc00", "ma\ud800in"]) {
    assert.equal(checkInput({ ...input(arrows), page }), "ui_bad_page", JSON.stringify(page));
  }
  for (const id of ["\ud800", "p\udc00"]) {
    const target = { kind: "run", id };
    assert.equal(checkInput({ ...input(arrows), target }), "ui_bad_target", JSON.stringify(id));
  }
});

test("a render input keys array longer than its limit is refused by its length", () => {
  const arrows = ["<", ">", "^", "v"];
  assert.equal(checkInput(input(arrows, new Array(0xffffffff))), "ui_too_many_items");
});

test("a render input target that is malformed is refused", () => {
  const arrows = ["<", ">", "^", "v"];
  const routed = (target) => ({ ...input(arrows), target });
  const good = [{ kind: "none" }, { kind: "project", id: "p-1" }, { kind: "run", id: "run:7" },
    { kind: "project", id: "p".repeat(IDENTITY_BYTES_MAX) }];
  for (const target of good) assert.equal(checkInput(routed(target)), null, JSON.stringify(target));
  const bad = [{ kind: "none", id: "p" }, { kind: "project" }, { kind: "project", id: "" },
    { kind: "project", id: "a b" }, { kind: "run", id: "x\u202e" },
    { kind: "run", id: "p".repeat(IDENTITY_BYTES_MAX + 1) }, { kind: "run", id: 5 },
    { kind: "run", id: "ok", extra: 1 }, { kind: "agent", id: "ok" }, { id: "ok" },
    "none", null, undefined, []];
  for (const target of bad) {
    assert.equal(checkInput(routed(target)), "ui_bad_target", JSON.stringify(target));
  }
});

test("split, table, kv and form are drawn by the TUI", () => {
  const kinds = [
    { kind: "split", direction: "row", ratio: 50 },
    { kind: "table", columns: [{ label: "a", width: null }], rows: [] },
    { kind: "kv", rows: [] },
    { kind: "form", id: "add", label: "Save", submit: { id: "add:save", inputs: [] } },
  ];
  for (const component of kinds) assert.deepEqual(tuiForm(component), { form: "drawn" }, component.kind);
});

test("a grid holds children and a message is a leaf, both drawn by the TUI", () => {
  const grid = { kind: "grid", columns: 2 };
  const message = { kind: "message", author: "Ana", tone: "accent", text: "Done", time: null };
  for (const component of [grid, message]) {
    assert.deepEqual(tuiForm(component), { form: "drawn" }, component.kind);
  }
  assert.equal(verdict(reply([{ component: grid, children: [1] }, text("a")])), "ok");
  assert.equal(verdict(reply([{ component: message, children: [1] }, text("a")])), "ui_leaf_has_children");
});

/** A message node with the given author, text and time label. */
function message(author, value, time) {
  return { component: { kind: "message", author, tone: "normal", text: value, time } };
}

test("each message text holds the text cap and one byte more is refused at the message", () => {
  const full = "a".repeat(TEXT_BYTES_MAX);
  const over = `${full}a`;
  assert.equal(verdict(reply([message(full, full, full)])), "ok");
  for (const each of [message(over, "a", null), message("a", over, null), message("a", "a", over)]) {
    assert.deepEqual(checkReply(reply([stack([1]), each])), {
      ok: false, code: "ui_text_too_long", node: 1,
    });
  }
});

/** A leaf markdown node. */
function markdown(value) {
  return { component: { kind: "markdown", text: value } };
}

test("markdown is bounded by its own cap and text keeps the text cap", () => {
  assert.ok(TEXT_BYTES_MAX < MARKDOWN_BYTES_MAX);
  const atCap = "é".repeat(MARKDOWN_BYTES_MAX / 2);
  assert.equal(verdict(reply([markdown(atCap)])), "ok");
  assert.deepEqual(checkReply(reply([markdown(`${atCap}a`)])), {
    ok: false, code: "ui_text_too_long", node: 0,
  });
  const longText = "a".repeat(TEXT_BYTES_MAX + 1);
  assert.equal(verdict(reply([markdown(longText)])), "ok");
  assert.equal(verdict(reply([text(longText)])), "ui_text_too_long");
  assert.deepEqual(tuiForm({ kind: "markdown", text: "a" }), { form: "drawn" });
});

test("the plain text helper gives each shared output and it passes the text rule", () => {
  assert.ok(plainCases.cases.length >= 15);
  for (const { name, input, output } of plainCases.cases) {
    const plain = plainText(input);
    assert.equal(plain, output, `case: ${name}`);
    assert.equal(plainText(plain), plain, `case: ${name}`);
    assert.equal(verdict(reply([text(plain)])), "ok", `case: ${name}`);
  }
});

test("the plain text helper turns a lone surrogate into U+FFFD and keeps a pair", () => {
  const cases = [
    ["lone high", "a\ud800b", "a�b"],
    ["lone low", "\udc00", "�"],
    ["reversed pair", "\udc00\ud800", "��"],
    ["lone high before a pair", "\ud800\u{1f600}", "�\u{1f600}"],
    ["pair", "\u{1f600}", "\u{1f600}"],
    ["tab after a lone high", "\ud800\tx", "�   x"],
  ];
  for (const [name, input, output] of cases) {
    assert.equal(plainText(input), output, `case: ${name}`);
    assert.equal(plainText(output), output, `case: ${name}`);
    assert.equal(verdict(reply([text(output)])), "ok", `case: ${name}`);
  }
});

/** A leaf diff node with each line's kind and text, none clipped. */
function diff(path, lines) {
  return { component: { kind: "diff", path, lines: lines.map(([kind, value]) => ({ kind, text: value, clipped: false })) } };
}

test("a diff is bounded per text, per line count and over all its line texts", () => {
  const full = "a".repeat(TEXT_BYTES_MAX);
  const count = DIFF_BYTES_MAX / TEXT_BYTES_MAX;
  assert.ok(Number.isInteger(count) && count < DIFF_LINES_MAX);
  assert.ok(TEXT_BYTES_MAX < DIFF_BYTES_MAX && DIFF_BYTES_MAX < MARKDOWN_BYTES_MAX);
  const atCap = Array.from({ length: count }, () => ["context", full]);
  assert.equal(verdict(reply([diff("a.rs", atCap)])), "ok");
  assert.deepEqual(checkReply(reply([diff("a.rs", [...atCap, ["add", "a"]])])), {
    ok: false, code: "ui_text_too_long", node: 0,
  });
  const long = "a".repeat(TEXT_BYTES_MAX + 1);
  assert.equal(verdict(reply([diff("a.rs", [["add", long]])])), "ui_text_too_long");
  assert.equal(verdict(reply([diff(long, [["add", "a"]])])), "ui_text_too_long");
  const many = Array.from({ length: DIFF_LINES_MAX + 1 }, () => ["context", ""]);
  assert.equal(verdict(reply([diff("a.rs", many)])), "ui_too_many_items");
  assert.equal(verdict(reply([diff("a.rs", many.slice(1))])), "ok");
  assert.deepEqual(tuiForm({ kind: "diff", path: "a", lines: [] }), { form: "drawn" });
});

/** The bytes a fixture case spells as parts: UTF-8 text repeated, or raw bytes in hex. */
function fixtureBytes(parts) {
  const chunks = parts.map((part) => {
    if (part.hex !== undefined) return Uint8Array.from(part.hex.match(/../gu), (pair) => Number.parseInt(pair, 16));
    return new TextEncoder().encode(part.utf8.repeat(part.repeat ?? 1));
  });
  const bytes = new Uint8Array(chunks.reduce((sum, chunk) => sum + chunk.length, 0));
  let at = 0;
  for (const chunk of chunks) {
    bytes.set(chunk, at);
    at += chunk.length;
  }
  return bytes;
}

test("the diff line builder gives each shared output and it passes the diff rule", () => {
  assert.ok(diffLineCases.cases.length >= 17);
  for (const { name, kind, raw, clipped_in: clippedIn, text: parts, clipped } of diffLineCases.cases) {
    const expected = new TextDecoder("utf-8", { fatal: true }).decode(fixtureBytes(parts));
    const line = diffLine(kind, fixtureBytes(raw), clippedIn);
    assert.deepEqual(line, { kind, text: expected, clipped }, `case: ${name}`);
    assert.ok(new TextEncoder().encode(line.text).length <= TEXT_BYTES_MAX, `case: ${name}`);
    assert.ok(!line.text.includes("\n"), `case: ${name}`);
    assert.equal(verdict(reply([diff("a.rs", [[kind, line.text]])])), "ok", `case: ${name}`);
  }
});

test("a menu holds at most the item limit of buttons", () => {
  const buttons = (count) => layout(el({ kind: "menu", label: "More" }, ...Array.from({ length: count },
    (_, at) => el({ kind: "button", label: "x", action: { id: `a${at}` } }))));
  assert.equal(verdict(buttons(ITEMS_MAX)), "ok");
  assert.equal(verdict(buttons(ITEMS_MAX + 1)), "ui_too_many_items");
});

test("what a page keeps is bounded on the way out and on the way back", () => {
  const input = {
    client: "desktop", keys: [], arrows: { left: "<", right: ">", up: "^", down: "v" },
    modifier: "Cmd", page: "main", target: { kind: "none" },
  };
  const held = "k".repeat(KEEP_BYTES_MAX);
  assert.equal(KEEP_BYTES_MAX, 1_024);
  assert.equal(checkInput({ ...input, keep: held }), null);
  assert.equal(checkInput({ ...input, keep: null }), null);
  assert.equal(checkInput({ ...input, keep: `${held}k` }), "ui_text_too_long");
  assert.equal(checkInput({ ...input, keep: "a\u001b" }), "ui_text_control");
  assert.equal(checkInput({ ...input, keep: 7 }), "ui_malformed");
  const kept = checkReply(layout(el({ kind: "empty", text: "x" }), [], { keep: held, go: "go:home" }));
  assert.deepEqual([kept.reply.keep, kept.reply.go], [held, "go:home"]);
  const over = checkReply(layout(el({ kind: "empty", text: "x" }), [], { keep: `${held}k` }));
  assert.deepEqual(over, { ok: false, code: "ui_text_too_long", node: null });
});
