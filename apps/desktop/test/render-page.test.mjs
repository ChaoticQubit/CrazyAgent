import "./load-source.mjs";
import assert from "node:assert/strict";
import test from "node:test";
import { readFileSync } from "node:fs";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { checkReply } from "../../../crates/sdk/ts/src/ui.ts";

const render = await import("../src/render/page.tsx");
const keysHelp = await import("../../../plugins/t3/keys-help/dist/plugin.js");
const keys = await import("../src/ui/keys.ts");
const md = await import("../src/render/markdown.tsx");

const HOST = { act() {}, close() {}, retry() {} };

/** A page checked the way a client checks a plugin's reply. Input: the page. Output: the
 * checked page. */
function checked(page) {
  const verdict = checkReply({ page, kinds: [] });
  assert.ok(verdict.ok, JSON.stringify(verdict));
  return verdict.reply.page;
}

/** The keys page as the keys help plugin builds it for this platform's shortcut key.
 * Output: the checked page. */
async function keysPage() {
  const reply = await keysHelp.render(null, {
    client: "desktop", keys: [], arrows: { left: "<", right: ">", up: "^", down: "v" },
    modifier: keys.isMac() ? "Cmd" : "Ctrl",
  });
  return checked(reply.page);
}

const sameIds = (markup) => markup.replace(/(id|aria-labelledby)="[^"]*"/gu, "$1=\"x\"");

test("the keys page renders the shortcuts dialog markup", async () => {
  const platform = keys.isMac() ? "mac" : "other";
  const url = new URL(`./fixtures/shortcuts-dialog.${platform}.html`, import.meta.url);
  const today = readFileSync(url, "utf8").trimEnd();
  const page = createElement(render.PageView, { page: await keysPage(), host: HOST });
  const drawn = renderToStaticMarkup(page);
  assert.ok(today.includes("<dl class=\"shortcuts\">"), today.slice(0, 200));
  assert.equal(sameIds(drawn), today);
});

test("an update redraws only the changed node and its ancestors", () => {
  const nodes = [
    { component: { kind: "stack", direction: "column", gap: 1 }, children: [1, 2] },
    { component: { kind: "text", text: "kept", tone: "normal" } },
    { component: { kind: "text", text: "before", tone: "normal" } },
  ];
  const first = render.drawPage(checked({ root: 0, nodes }), []);
  const again = render.drawPage(checked({ root: 0, nodes: structuredClone(nodes) }), first);
  assert.deepEqual(again.map((drawn, at) => drawn === first[at]), [true, true, true]);
  const changed = structuredClone(nodes);
  changed[2].component.text = "after";
  const next = render.drawPage(checked({ root: 0, nodes: changed }), again);
  assert.deepEqual(next.map((drawn, at) => drawn === again[at]), [false, true, false]);
});

test("every component draws with the desktop's own components", () => {
  const action = { id: "save", inputs: ["name", "sync", "pool"] };
  const choices = [{ value: "a", label: "Alpha" }, { value: "b", label: "Beta" }];
  const leaves = [
    { kind: "heading", text: "Title" },
    { kind: "text", text: "Body", tone: "muted" },
    { kind: "status_chip", text: "Ready", tone: "success" },
    { kind: "notice", text: "Careful", tone: "warning" },
    { kind: "empty", text: "Nothing here" },
    { kind: "loading", text: "Loading" },
    { kind: "load_error", text: "Could not load" },
    { kind: "icon", name: "folder" },
    { kind: "desktop_only", feature: "chart", title: "Usage" },
    { kind: "field", id: "name", label: "Name", value: "Mira", multiline: false },
    { kind: "switch", id: "sync", label: "Sync", on: true },
    { kind: "select", id: "pool", label: "Pool", choices, selected: 1 },
    { kind: "segmented", id: "mode", label: "Mode", choices, selected: 0 },
    { kind: "button", label: "Save", action },
  ];
  const nodes = [
    {
      component: { kind: "stack", direction: "column", gap: 2 },
      children: leaves.map((_, index) => index + 1),
    },
    ...leaves.map((component) => ({ component })),
  ];
  const page = checked({ root: 0, nodes });
  const drawn = renderToStaticMarkup(createElement(render.PageView, { page, host: HOST }));
  const pieces = [
    "<h3 class=\"ui-heading\">Title</h3>", "class=\"badge tone-ok\"", "Nothing here",
    "Could not load", "Usage isn&#x27;t ready yet", "value=\"Mira\"", "Beta", ">Save</button>",
  ];
  for (const piece of pieces) {
    assert.ok(drawn.includes(piece), `${piece} in ${drawn}`);
  }
  assert.ok(drawn.startsWith("<div class=\"ui-stack ui-column ui-gap-2\">"), drawn.slice(0, 80));
});

/** Draws a checked page as static markup. Input: the page. Output: the markup. */
function markup(page) {
  return renderToStaticMarkup(createElement(render.PageView, { page: checked(page), host: HOST }));
}

test("inputs in an unselected tab stay drawn, hidden, so their values go with an action", () => {
  const drawn = markup({
    root: 0,
    nodes: [
      {
        component: { kind: "tabs", id: "view", labels: ["One", "One"], selected: 0 },
        children: [1, 2],
      },
      { component: { kind: "text", text: "first", tone: "normal" } },
      { component: { kind: "field", id: "note", label: "Note", value: "kept", multiline: false } },
    ],
  });
  assert.ok(drawn.includes("value=\"kept\""), drawn);
  assert.equal(drawn.match(/role="tabpanel"/gu)?.length, 2);
  assert.equal(drawn.match(/role="tabpanel" hidden=""/gu)?.length, 1);
});

test("a select shows and sends only a value its current choices offer", () => {
  const select = (values, selected) => ({
    kind: "select", id: "pick", label: "Pick", selected,
    choices: values.map((value) => ({ value, label: value })),
  });
  assert.equal(render.offeredValue(select(["a", "b"], 0), "b"), "b");
  assert.equal(render.offeredValue(select(["a", "c"], 0), "b"), "a");
  assert.equal(render.offeredValue({ ...select(["a", "c"], 1), kind: "segmented" }, "b"), "c");
});

test("a redraw with another selected tab keeps the tabs mounted", () => {
  const page = (selected) => checked({
    root: 0,
    nodes: [
      { component: { kind: "tabs", id: "view", labels: ["One", "Two"], selected }, children: [1, 2] },
      { component: { kind: "text", text: "first", tone: "normal" } },
      { component: { kind: "field", id: "note", label: "Note", value: "kept", multiline: false } },
    ],
  });
  const tabs = (drawn) => drawn[0].element.type(drawn[0].element.props);
  const first = tabs(render.drawPage(page(0), []));
  const next = tabs(render.drawPage(page(1), []));
  assert.equal(first.key, null);
  assert.equal(next.key, first.key);
  assert.equal(next.type, first.type);
  assert.equal(next.props.selected, 1);
});

test("lists, rows and cards draw, pressable only with an action", () => {
  const drawn = markup({
    root: 0,
    nodes: [
      { component: { kind: "stack", direction: "row", gap: 9 }, children: [1, 4] },
      { component: { kind: "list", selectable: true }, children: [2] },
      { component: { kind: "list_row", action: { id: "open:tidepool" } }, children: [3] },
      { component: { kind: "heading", text: "Tidepool" } },
      { component: { kind: "card" }, children: [5] },
      { component: { kind: "text", text: "Plain card", tone: "danger" } },
    ],
  });
  assert.ok(drawn.startsWith("<div class=\"ui-stack ui-row ui-gap-6\">"), drawn.slice(0, 80));
  const row = "<button type=\"button\" class=\"ui-list-row ui-pressable\">";
  assert.ok(drawn.includes(`<ul class="ui-list"><li>${row}`), drawn);
  const card = "<div class=\"ui-card\"><p class=\"ui-text tone-danger\">Plain card</p></div>";
  assert.ok(drawn.includes(card), drawn);
});

test("a plugin input id never becomes a bare DOM id", () => {
  const drawn = markup({
    root: 0,
    nodes: [{
      component: { kind: "field", id: "tab-overview", label: "Name", value: "", multiline: false },
    }],
  });
  assert.ok(!drawn.includes("id=\"tab-overview\""), drawn);
  assert.match(drawn, /id="[^"]+-tab-overview"/u);
});

test("drawing a page whose root is out of range breaks a render invariant", () => {
  assert.throws(() => render.drawPage({ root: 3, nodes: [] }, []), /render invariant/u);
});

test("a split draws its two children in a flex box with the first child's share", () => {
  const drawn = markup({
    root: 0,
    nodes: [
      { component: { kind: "split", direction: "row", ratio: 30 }, children: [1, 2] },
      { component: { kind: "text", text: "list", tone: "normal" } },
      { component: { kind: "text", text: "terminal", tone: "normal" } },
    ],
  });
  assert.match(drawn, /class="ui-split ui-row"/u);
  assert.match(drawn, /flex-basis:30%/u);
  assert.ok(drawn.indexOf("list") < drawn.indexOf("terminal"), drawn);
});

test("a grid draws its children in equal grid columns", () => {
  const drawn = markup({
    root: 0,
    nodes: [
      { component: { kind: "grid", columns: 3 }, children: [1, 2] },
      { component: { kind: "text", text: "first", tone: "normal" } },
      { component: { kind: "text", text: "second", tone: "normal" } },
    ],
  });
  const grid = /^<div class="ui-stack ui-gap-3" style="display:grid;grid-template-columns:repeat\(3, minmax\(0, 1fr\)\)">/u;
  assert.match(drawn, grid);
  assert.ok(drawn.indexOf("first") < drawn.indexOf("second"), drawn);
});

test("a message draws its author in its tone, its time muted and its text", () => {
  const drawn = (time) => markup({
    root: 0,
    nodes: [{ component: { kind: "message", author: "Ana", tone: "accent", text: "Build is green", time } }],
  });
  const timed = drawn("10:42");
  assert.match(timed, /^<article class="ui-card">/u);
  assert.match(timed, /<strong class="ui-text tone-info">Ana<\/strong>/u);
  assert.match(timed, /<span class="ui-text ui-tone-muted">10:42<\/span>/u);
  assert.match(timed, /<p class="ui-text">Build is green<\/p>/u);
  assert.doesNotMatch(drawn(null), /ui-tone-muted/u);
});

test("a table draws a header and one row per row, pressable only with an action", () => {
  const drawn = markup({
    root: 0,
    nodes: [{
      component: {
        kind: "table",
        columns: [{ label: "Name", width: null }, { label: "Spend", width: 6 }],
        rows: [
          { cells: ["claude", "$4"], action: { id: "open:claude", inputs: [] } },
          { cells: ["codex", "$1"], action: null },
        ],
      },
    }],
  });
  assert.match(drawn, /<table/u);
  assert.equal(drawn.match(/<th\b/gu)?.length, 2);
  assert.equal(drawn.match(/<tr/gu)?.length, 3);
  assert.equal(drawn.match(/ui-pressable/gu)?.length, 1);
  assert.ok(drawn.includes("claude") && drawn.includes("$1"), drawn);
});

test("a key value list draws a description list with each value's tone", () => {
  const drawn = markup({
    root: 0,
    nodes: [{
      component: {
        kind: "kv",
        rows: [
          { key: "Version", value: "2.5.0", tone: "normal" },
          { key: "Service", value: "stopped", tone: "warning" },
        ],
      },
    }],
  });
  assert.match(drawn, /<dl/u);
  assert.equal(drawn.match(/<dt/gu)?.length, 2);
  assert.equal(drawn.match(/<dd/gu)?.length, 2);
  assert.match(drawn, /tone-warn">stopped</u);
});

test("a form draws its inputs and a submit button whose action names every input", () => {
  const page = {
    root: 0,
    nodes: [
      {
        component: {
          kind: "form", id: "add", label: "Save",
          submit: { id: "add:save", inputs: ["name", "on"] },
        },
        children: [1, 2],
      },
      { component: { kind: "field", id: "name", label: "Name", value: "pool", multiline: false } },
      { component: { kind: "switch", id: "on", label: "On", on: true } },
    ],
  };
  const drawn = markup(page);
  assert.match(drawn, /<form/u);
  assert.match(drawn, /<button[^>]*type="submit"[^>]*>Save</u);
  assert.ok(drawn.includes("pool"), drawn);
  assert.ok(drawn.indexOf("pool") < drawn.indexOf(">Save<"), drawn);
  const missing = structuredClone(page);
  missing.nodes[0].component.submit.inputs = ["name"];
  const verdict = checkReply({ page: missing, kinds: [] });
  assert.equal(verdict.ok ? "ok" : verdict.code, "ui_form_inputs");
});

/** One markdown node drawn as a plugin page. Input: the Markdown source. Output: the markup
 * and every URL the page asked its host to open while it drew. */
function drawnMarkdown(source) {
  const opened = [];
  const page = checked({ root: 0, nodes: [{ component: { kind: "markdown", text: source } }] });
  const host = { ...HOST, open: (href) => opened.push(href) };
  const markup = renderToStaticMarkup(createElement(render.PageView, { page, host }));
  return { markup, opened };
}

test("a markdown node draws its blocks and shows html and image source as text", () => {
  const { markup } = drawnMarkdown(
    "# Report\n\n- first\n- second\n\n```\nlet x = 1;\n```\n\n<script>alert(1)</script> ![shot](https://example.com/a.png)",
  );
  assert.match(markup, /Report/u);
  assert.match(markup, /<li/u);
  assert.match(markup, /first/u);
  assert.match(markup, /let x = 1;/u);
  assert.ok(!markup.includes("<script"), markup);
  assert.ok(markup.includes("&lt;script&gt;alert(1)&lt;/script&gt;"), markup);
  assert.ok(!markup.includes("<img"), markup);
});

test("plugin markdown links to javascript, file, data and app schemes draw as text with no href", () => {
  const { markup, opened } = drawnMarkdown(
    "[alpha](javascript:alert(1))\n\n[bravo](file:///etc/passwd)\n\n[charlie](data:text/html,x)\n\n[delta](crazyagent://open)",
  );
  for (const label of ["alpha", "bravo", "charlie", "delta"]) assert.match(markup, new RegExp(label, "u"));
  assert.ok(!markup.includes("href="), markup);
  assert.ok(!markup.includes("<a "), markup);
  assert.deepEqual(opened, []);
});

test("a plugin markdown http link draws as text with no href", () => {
  const { markup, opened } = drawnMarkdown("[echo](http://example.com/guide)");
  assert.match(markup, /echo/u);
  assert.ok(!markup.includes("href="), markup);
  assert.deepEqual(opened, []);
});

test("an https plugin link opens through the host only on a click, never on render", () => {
  const atLimit = `https://example.com/${"a".repeat(2048 - "https://example.com/".length)}`;
  assert.equal(atLimit.length, 2048);
  for (const allowed of ["https://example.com/guide", atLimit]) assert.equal(md.pluginHref(allowed), allowed);
  for (const refused of [
    "http://example.com", "javascript:alert(1)", "file:///etc/passwd", "data:text/html,x",
    "crazyagent://open", "https:///no-host", "https://example.com/a b", "https://example.com/\u0007",
    `${atLimit}a`,
  ]) assert.equal(md.pluginHref(refused), null, refused);
  const opened = [];
  const link = md.pluginLink("https://example.com/guide", "the guide", (href) => opened.push(href));
  assert.match(renderToStaticMarkup(link), /title="https:\/\/example\.com\/guide"/u);
  assert.deepEqual(opened, []);
  let prevented = false;
  link.props.onClick({ preventDefault() { prevented = true; } });
  assert.deepEqual(opened, ["https://example.com/guide"]);
  assert.ok(prevented);
  const drawn = drawnMarkdown("See [the guide](https://example.com/guide).");
  assert.match(drawn.markup, /title="https:\/\/example\.com\/guide"/u);
  assert.deepEqual(drawn.opened, []);
});

test("an https plugin link has no href: a click and Enter each open it once, a middle click nothing", () => {
  const url = "https://example.com/guide";
  const opened = [];
  const link = md.pluginLink(url, "the guide", (href) => opened.push(href));
  const markup = renderToStaticMarkup(link);
  assert.ok(!markup.includes("href="), markup);
  assert.match(markup, /role="link"/u);
  assert.match(markup, /tabindex="0"/u);
  assert.equal(link.props.href, undefined);
  assert.deepEqual(Object.keys(link.props).filter((name) => /^on[A-Z]/u.test(name)).sort(), ["onClick", "onKeyDown"]);
  const event = (fields) => ({ preventDefault() {}, ...fields });
  link.props.onClick(event({}));
  assert.deepEqual(opened, [url]);
  link.props.onKeyDown(event({ key: " " }));
  link.props.onKeyDown(event({ key: "a" }));
  assert.deepEqual(opened, [url]);
  link.props.onKeyDown(event({ key: "Enter" }));
  assert.deepEqual(opened, [url, url]);
  const drawn = drawnMarkdown(`See [the guide](${url}).`);
  assert.ok(!drawn.markup.includes("href="), drawn.markup);
  assert.match(drawn.markup, /role="link"/u);
  assert.deepEqual(drawn.opened, []);
});

test("an https plugin link with a user name or password draws as plain text", () => {
  for (const href of ["https://user@example.com/", "https://user:secret@example.com/"]) {
    assert.equal(md.pluginHref(href), null, href);
    const link = md.pluginLink(href, "login", () => assert.fail("a refused link never opens"));
    assert.equal(link.props.href, undefined);
    assert.equal(link.props.onClick, undefined);
  }
  const { markup, opened } = drawnMarkdown("[login](https://user@example.com/)");
  assert.match(markup, /login/u);
  assert.ok(!markup.includes("href="), markup);
  assert.deepEqual(opened, []);
});

test("a diff draws its path and one row per line with its mark, labels and no link", () => {
  const line = (kind, text, clipped = false) => ({ kind, text, clipped });
  const page = checked({ root: 0, nodes: [{ component: { kind: "diff", path: "src/a.rs", lines: [
    line("hunk", "@@ -1,2 +1,2 @@"),
    line("context", "fn a() {"),
    line("remove", "  old(); <script>alert(1)</script>"),
    line("add", "  new(); https://example.com/guide", true),
    line("no_newline", " No newline at end of file"),
  ] } }] });
  const host = { ...HOST, open() { assert.fail("a diff opens nothing"); } };
  const markup = renderToStaticMarkup(createElement(render.PageView, { page, host }));
  assert.ok(markup.includes('<div class="ui-diff" role="group" aria-label="Diff of src/a.rs" tabindex="0">'), markup);
  assert.equal(markup.match(/<ins\b/gu)?.length, 1, markup);
  assert.equal(markup.match(/<del\b/gu)?.length, 1, markup);
  assert.match(markup, /<del\b[^>]*><span class="visually-hidden">Removed: <\/span>/u);
  assert.match(markup, /<ins\b[^>]*><span class="visually-hidden">Added: <\/span>/u);
  assert.ok(markup.includes("&lt;script&gt;alert(1)&lt;/script&gt;"), markup);
  assert.ok(!markup.includes("<script"), markup);
  assert.ok(!markup.includes("href="), markup);
  assert.ok(!markup.includes("<a "), markup);
  const shown = markup.replace(/<[^>]+>/gu, "");
  for (const row of [
    "src/a.rs", "@@ -1,2 +1,2 @@", " fn a() {", "Removed: -  old(); &lt;script&gt;",
    "Added: +  new(); https://example.com/guide\u2026", "\\ No newline at end of file",
  ]) assert.ok(shown.includes(row), `${row}: ${shown}`);
});
