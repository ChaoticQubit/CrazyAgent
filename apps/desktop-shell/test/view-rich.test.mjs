import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";

const FRONTEND = new URL("../frontend/", import.meta.url);
const { DRAWN_KINDS, view } = await import(new URL("view.js", FRONTEND).href);
const rich = await import(new URL("view-rich.js", FRONTEND).href);
const { checkReply } = await import(new URL("sdk/ui.js", FRONTEND).href);

const NAVIGATING = ["a", "img", "iframe", "link", "script", "form", "object", "embed", "base", "meta", "area"];
const BARRED = ["href", "src", "srcset", "action", "formaction", "style", "data"];

function drawn(component) {
  const verdict = checkReply({ page: { root: 0, nodes: [{ component }] }, kinds: [] });
  assert.ok(verdict.ok, JSON.stringify(verdict));
  return view(verdict.reply.page);
}

function walk(node, visit) {
  visit(node);
  for (const kid of node.kids) walk(kid, visit);
}

function shape(node) {
  if (node.kids.length === 0) return node.text === null ? node.tag : `${node.tag}:${node.text}`;
  return { [node.tag]: node.kids.map(shape) };
}

function everything(node) {
  const tags = new Set();
  const attrs = new Set();
  const texts = [];
  walk(node, (each) => {
    tags.add(each.tag);
    for (const name of Object.keys(each.attrs)) attrs.add(name);
    if (each.text !== null) texts.push(each.text);
  });
  return { tags, attrs, texts };
}

const HOSTILE = [
  "# <script>alert(1)</script>",
  "",
  "[click](javascript:alert(1)) [ok](https://ok.dev/a?b=1) <a href=\"https://evil.dev\">raw</a>",
  "",
  "![pic](https://evil.dev/x.png) <img src=x onerror=alert(1)> <iframe src=\"https://evil.dev\"></iframe>",
  "",
  "https://bare.dev/path and <https://auto.dev> and [data](data:text/html,<b>x</b>)",
  "",
  "| a | b |\n|---|---|\n| [t](https://t.dev) | `code` |",
  "",
  "> quote [q](https://q.dev)",
  "",
  "- item [i](https://i.dev)\n1. one",
  "",
  "```html\n<form action=\"https://evil.dev\"><input></form>\n```",
].join("\n");

test("the view draws the three rich kinds", () => {
  for (const kind of ["markdown", "diff", "message"]) assert.ok(DRAWN_KINDS.includes(kind), kind);
  assert.equal(drawn({ kind: "markdown", text: "x" }).tag, "div");
  assert.equal(drawn({ kind: "diff", path: "p", lines: [] }).tag, "div");
  assert.equal(drawn({ kind: "message", author: "a", tone: "normal", text: "t" }).tag, "article");
});

test("markdown blocks draw as the 2.4.4 elements with inline content", () => {
  const node = drawn({ kind: "markdown", text: "# Title *em*\n\nA **b** `c`\n\n- x\n- y\n\n1. p\n\n> q\n\n---\n\n```\ncode\n```" });
  assert.equal(node.cls, "markdown");
  assert.deepEqual(shape(node), { div: [
    { div: [{ h2: ["span:Title ", { em: ["span:em"] }] }] },
    { p: ["span:A ", { strong: ["span:b"] }, "span: ", "code:c"] },
    { ul: [{ li: ["span:x"] }, { li: ["span:y"] }] },
    { ol: [{ li: ["span:p"] }] },
    { blockquote: ["span:q"] },
    "hr",
    { pre: ["code:code"] },
  ] });
  assert.equal(node.kids[0].cls, "markdown-heading");
});

test("heading levels draw one level down from h2 and stop at h6", () => {
  const node = drawn({ kind: "markdown", text: "# a\n\n###### b" });
  assert.deepEqual(node.kids.map((block) => block.kids[0].tag), ["h2", "h6"]);
});

test("a table draws its header and rows, short rows padded", () => {
  const node = drawn({ kind: "markdown", text: "| A | B |\n|---|---|\n| 1 |" });
  const table = node.kids[0];
  assert.equal(table.cls, "markdown-table");
  const heads = table.kids[0].kids[0].kids[0].kids;
  assert.deepEqual(heads.map((cell) => [cell.tag, cell.kids[0].text]), [["th", "A"], ["th", "B"]]);
  const cells = table.kids[0].kids[1].kids[0].kids;
  assert.deepEqual(cells.map((cell) => cell.tag), ["td", "td"]);
  assert.equal(cells[0].kids[0].text, "1");
  assert.equal(cells[1].kids.length, 0);
});

test("a link draws as a span that shows its host and carries no target", () => {
  const node = drawn({ kind: "markdown", text: "see [docs](https://docs.dev/a?b=1)" });
  const link = node.kids[0].kids[1];
  assert.equal(link.tag, "span");
  assert.equal(link.cls, "markdown-link-text");
  assert.deepEqual(link.attrs, {});
  assert.equal(link.on, null);
  assert.deepEqual(link.kids.map((kid) => kid.text), ["docs", " (docs.dev)"]);
  assert.equal(link.kids[1].cls, "pj-small pj-muted");
});

test("a link whose text is its own host shows the host once", () => {
  const node = drawn({ kind: "markdown", text: "[docs.dev](https://docs.dev/)" });
  assert.deepEqual(node.kids[0].kids[0].kids.map((kid) => kid.text), ["docs.dev"]);
});

test("a link text that names another host shows the target's host", () => {
  const node = drawn({ kind: "markdown", text: "[https://good.dev](https://evil.dev/)" });
  assert.deepEqual(everything(node).texts, ["https://good.dev", " (evil.dev)"]);
});

test("a refused link target draws its text only", () => {
  const node = drawn({ kind: "markdown", text: "[go](javascript:alert(1))" });
  assert.deepEqual(everything(node).texts, ["go"]);
});

test("hostile markdown draws no navigating or loading element, no href or src, and its markup stays text", () => {
  const { tags, attrs, texts } = everything(drawn({ kind: "markdown", text: HOSTILE }));
  for (const tag of NAVIGATING) assert.ok(!tags.has(tag), tag);
  for (const name of BARRED) assert.ok(!attrs.has(name), name);
  for (const name of attrs) assert.ok(!name.startsWith("on"), name);
  assert.ok(texts.some((text) => text.includes("<script>alert(1)</script>")));
  assert.ok(texts.some((text) => text.includes("<img src=x onerror=alert(1)>")));
  assert.ok(texts.some((text) => text.includes("<form action=")));
});

test("control and bidi characters are shown as visible escapes", () => {
  const node = rich.markdown("k", { text: "name\u202etxt.exe and \u0007bell\n\n```\n\u200bcode\n```" });
  const joined = everything(node).texts.join("|");
  assert.match(joined, /\\u202e/u);
  assert.match(joined, /\\u0007/u);
  assert.match(joined, /\\u200b/u);
  assert.doesNotMatch(joined, /[\u202e\u0007\u200b]/u);
});

test("displayText keeps an emoji joiner and escapes a lone one", () => {
  assert.equal(rich.displayText("a\u{1f468}\u200d\u{1f469}"), "a\u{1f468}\u200d\u{1f469}");
  assert.equal(rich.displayText("a\u200db"), "a\\u200db");
});

const THREE_HUNKS = [
  { kind: "hunk", text: "@@ -1,3 +1,3 @@", clipped: false },
  { kind: "context", text: "keep", clipped: false },
  { kind: "remove", text: "old", clipped: false },
  { kind: "add", text: "new", clipped: false },
  { kind: "hunk", text: "@@ -10,2 +10,3 @@", clipped: false },
  { kind: "add", text: "extra", clipped: true },
  { kind: "context", text: "tail", clipped: false },
  { kind: "hunk", text: "@@ -30 +31 @@", clipped: false },
  { kind: "remove", text: "gone", clipped: false },
  { kind: "no_newline", text: " No newline at end of file", clipped: false },
];

test("a diff of three hunks draws its path and each line with its mark", () => {
  const node = drawn({ kind: "diff", path: "src/a.rs", lines: THREE_HUNKS });
  assert.equal(node.cls, "ui-diff");
  assert.deepEqual(node.attrs, { role: "group", "aria-label": "Diff of src/a.rs", tabindex: "0" });
  assert.equal(node.kids[0].cls, "ui-diff-path");
  assert.equal(node.kids[0].text, "src/a.rs");
  const rows = node.kids.slice(1);
  assert.equal(rows.length, 10);
  assert.deepEqual(rows.map((row) => row.tag), ["span", "span", "del", "ins", "span", "ins", "span", "span", "del", "span"]);
  assert.deepEqual(rows.map((row) => row.cls), [
    "ui-diff-row hunk", "ui-diff-row", "ui-diff-row removed", "ui-diff-row added", "ui-diff-row hunk",
    "ui-diff-row added", "ui-diff-row", "ui-diff-row hunk", "ui-diff-row removed", "ui-diff-row",
  ]);
  assert.equal(rows.filter((row) => row.cls.endsWith("hunk")).length, 3);
  assert.equal(rows[0].text, "@@ -1,3 +1,3 @@");
  assert.equal(rows[1].text, " keep");
  assert.deepEqual(rows[2].kids.map((kid) => kid.text), ["Removed: ", "-old"]);
  assert.deepEqual(rows[3].kids.map((kid) => kid.text), ["Added: ", "+new"]);
  assert.deepEqual(rows[5].kids.map((kid) => kid.text), ["Added: ", "+extra\u2026"]);
  assert.equal(rows[9].text, "\\ No newline at end of file");
  assert.equal(rows[2].kids[0].cls, "visually-hidden");
});

test("a diff draws no navigating element or target whatever its text holds", () => {
  const lines = [
    { kind: "add", text: "<a href=\"https://evil.dev\">x</a>", clipped: false },
    { kind: "context", text: "https://evil.dev/x.png", clipped: false },
  ];
  const { tags, attrs, texts } = everything(drawn({ kind: "diff", path: "<img src=x>", lines }));
  for (const tag of NAVIGATING) assert.ok(!tags.has(tag), tag);
  for (const name of BARRED) assert.ok(!attrs.has(name), name);
  assert.ok(texts.includes("<img src=x>"));
});

test("a message draws its author in its tone, its time muted, then its text", () => {
  const node = drawn({ kind: "message", author: "Ada", tone: "danger", text: "hello <b>x</b>", time: "10:42" });
  assert.equal(node.tag, "article");
  assert.equal(node.cls, "ui-card");
  const [head, body] = node.kids;
  assert.equal(head.tag, "header");
  assert.equal(head.cls, "ui-stack ui-row ui-gap-2");
  assert.deepEqual(head.kids.map((kid) => [kid.tag, kid.cls, kid.text]), [
    ["strong", "ui-text tone-danger", "Ada"],
    ["span", "ui-text ui-tone-muted", "10:42"],
  ]);
  assert.deepEqual([body.tag, body.cls, body.text], ["p", "ui-text", "hello <b>x</b>"]);
});

test("a message without a time draws no time", () => {
  const node = drawn({ kind: "message", author: "Ada", tone: "normal", text: "t" });
  assert.deepEqual(node.kids[0].kids.map((kid) => kid.tag), ["strong"]);
  assert.equal(node.kids[0].kids[0].cls, "ui-text");
});

test("rich kinds draw among their siblings with distinct keys", () => {
  const nodes = [
    { component: { kind: "stack", direction: "column", gap: 2 }, children: [1, 2, 3] },
    { component: { kind: "message", author: "a", tone: "normal", text: "1" } },
    { component: { kind: "diff", path: "p", lines: [] } },
    { component: { kind: "markdown", text: "m" } },
  ];
  const verdict = checkReply({ page: { root: 0, nodes }, kinds: [] });
  assert.ok(verdict.ok, JSON.stringify(verdict));
  const root = view(verdict.reply.page);
  assert.equal(new Set(root.kids.map((kid) => kid.key)).size, 3);
  assert.deepEqual(root.kids.map((kid) => kid.tag), ["article", "div", "div"]);
});

test("the rich view is pure: a frozen page draws twice to equal trees", () => {
  const verdict = checkReply({
    page: { root: 0, nodes: [{ component: { kind: "markdown", text: HOSTILE } }] }, kinds: [],
  });
  assert.ok(verdict.ok);
  const page = structuredClone(verdict.reply.page);
  Object.freeze(page.nodes);
  assert.deepEqual(view(page), view(page));
});

test("a navigating tag or attribute is a broken belief, never a node", () => {
  for (const tag of NAVIGATING) assert.throws(() => rich.el(tag, "k", ""), /view invariant/u, tag);
  for (const name of [...BARRED, "onclick", "onerror"]) {
    assert.throws(() => rich.el("span", "k", "", { attrs: { [name]: "x" } }), /view invariant/u, name);
  }
  assert.equal(rich.el("span", "k", "", { attrs: { role: "group" } }).tag, "span");
});

const { ICONS, SVG_NS, iconShapes } = await import(new URL("icons.js", FRONTEND).href);
const ICON_DIR = new URL("../lucide/", import.meta.url);
const { ICON_NAMES } = await import(new URL("sdk/ui_shape.js", FRONTEND).href);
const NAMES = [...ICON_NAMES].sort();
const SVG_SHAPES = ["path", "circle", "line", "polyline", "rect"];

function reference(name) {
  const source = readFileSync(new URL(`${name}.svg`, ICON_DIR), "utf8");
  return [...source.matchAll(/<(path|circle|line|polyline|rect) ([^>]*?)\s*\/>/g)].map((found) => ({
    tag: found[1],
    attrs: Object.fromEntries([...found[2].matchAll(/([a-zA-Z0-9]+)="([^"]*)"/g)].map((pair) => [pair[1], pair[2]])),
  }));
}

test("the icon table names exactly the icons the shell draws and is frozen", () => {
  assert.deepEqual(Object.keys(ICONS).sort(), NAMES);
  assert.ok(Object.isFrozen(ICONS));
  for (const name of NAMES) {
    assert.ok(Object.isFrozen(ICONS[name]), name);
    for (const part of ICONS[name]) assert.ok(Object.isFrozen(part) && Object.isFrozen(part.attrs), name);
  }
});

test("each named icon draws its paths in the SVG namespace with the 2.4.4 geometry", () => {
  for (const name of NAMES) {
    const node = drawn({ kind: "icon", name });
    assert.deepEqual([node.tag, node.ns, node.cls], ["svg", SVG_NS, "icon"], name);
    assert.deepEqual(node.attrs, {
      width: "16", height: "16", viewBox: "0 0 24 24", fill: "none", stroke: "currentColor",
      "stroke-width": "2", "stroke-linecap": "round", "stroke-linejoin": "round",
      focusable: "false", "aria-hidden": "true",
    }, name);
    const expected = reference(name);
    assert.ok(expected.length > 0, name);
    assert.deepEqual(node.kids.map((kid) => ({ tag: kid.tag, attrs: kid.attrs })), expected, name);
    for (const kid of node.kids) {
      assert.equal(kid.ns, SVG_NS, name);
      assert.ok(SVG_SHAPES.includes(kid.tag), name);
      assert.deepEqual([kid.text, kid.on, kid.kids.length, kid.style], [null, null, 0, {}], name);
    }
  }
});

test("an unknown icon name draws nothing, and so does a prototype key", () => {
  for (const name of ["nope", "File", "__proto__", "constructor", "toString", "hasOwnProperty", "valueOf"]) {
    const node = drawn({ kind: "icon", name });
    assert.deepEqual(
      [node.tag, node.cls, node.ns, node.text, node.kids.length, node.attrs],
      ["span", "icon-none", null, null, 0, { "aria-hidden": "true" }],
      name,
    );
    assert.equal(iconShapes(name), null, name);
  }
  assert.equal(iconShapes(7), null);
  assert.equal(iconShapes(undefined), null);
});

test("an icon holds no link, style, handler, script, use, foreign object or image", () => {
  for (const name of NAMES) {
    const { tags, attrs, texts } = everything(drawn({ kind: "icon", name }));
    assert.deepEqual([...tags].sort(), ["circle", "line", "path", "polyline", "rect", "svg"].filter((tag) => tags.has(tag)), name);
    for (const tag of ["use", "foreignObject", "image", "script", "a", "style", "animate", "set"]) assert.ok(!tags.has(tag), tag);
    for (const attr of attrs) assert.ok(!BARRED.includes(attr) && !attr.startsWith("on") && !attr.includes(":"), attr);
    assert.deepEqual(texts, []);
  }
});

test("notice, empty and load_error draw their 2.4.4 icons before their words", () => {
  const first = (node) => node.kids[0];
  const icon = (node) => node.kids.map((kid) => ({ tag: kid.tag, attrs: kid.attrs }));
  const same = (node, name) => assert.deepEqual(icon(node), icon(drawn({ kind: "icon", name })), name);
  const sized = (node, size) => assert.deepEqual([node.attrs.width, node.attrs.height], [`${size}`, `${size}`]);
  for (const [tone, name] of [["warning", "triangle-alert"], ["normal", "info"], ["success", "circle-check"], ["danger", "circle-alert"]]) {
    const notice = drawn({ kind: "notice", text: "n", tone });
    assert.deepEqual([first(notice).tag, first(notice).cls, first(notice).ns], ["svg", "icon", SVG_NS], tone);
    sized(first(notice), 14);
    same(first(notice), name);
    assert.deepEqual([notice.kids[1].tag, notice.kids[1].text], ["div", "n"]);
  }
  const empty = drawn({ kind: "empty", text: "e" });
  sized(first(empty), 28);
  same(first(empty), "inbox");
  assert.deepEqual([empty.kids[1].tag, empty.kids[1].text], ["h2", "e"]);
  const broken = drawn({ kind: "load_error", text: "x" });
  sized(first(broken), 24);
  same(first(broken), "circle-alert");
  assert.deepEqual([broken.kids[1].tag, broken.kids[1].text], ["p", "x"]);
  const retry = broken.kids[2];
  assert.deepEqual([retry.tag, retry.on, retry.text, retry.kids.length], ["button", "retry", "Try again", 0]);
});

test("the view draws icon among the kinds and the style sheet styles the rich kinds", () => {
  assert.ok(DRAWN_KINDS.includes("icon"));
  const css = readFileSync(new URL("page.css", FRONTEND), "utf8");
  for (const rule of [
    ".markdown {", ".markdown-heading", ".markdown blockquote", ".markdown pre", ".markdown-table",
    ".markdown th", ".markdown-link-text", ".pj-small", ".pj-muted", ".icon {", ".icon-none",
  ]) assert.ok(css.includes(rule), rule);
});
