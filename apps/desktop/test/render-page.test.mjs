import "./load-source.mjs";
import assert from "node:assert/strict";
import test from "node:test";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { checkReply } from "../../../crates/sdk/ts/src/ui.ts";

const render = await import("../src/render/page.tsx");
const goTo = await import("../src/ui/go-to.tsx");
const keys = await import("../src/ui/keys.ts");

const HOST = { act() {}, close() {}, retry() {} };

/** A page checked the way a client checks a plugin's reply. Input: the page. Output: the
 * checked page. */
function checked(page) {
  const verdict = checkReply({ page, kinds: [] });
  assert.ok(verdict.ok, JSON.stringify(verdict));
  return verdict.reply.page;
}

/** The keys page a plugin builds from the client keys it was given: a dialog holding one
 * untitled key list. Output: the checked page. */
function keysPage() {
  const rows = goTo.SHORTCUTS.map(([shortcut, meaning]) => ({
    keys: keys.keyLabel(shortcut), meaning,
  }));
  return checked({
    root: 0,
    nodes: [
      { component: { kind: "dialog", title: "Keyboard shortcuts" }, children: [1] },
      { component: { kind: "key_list", title: "", rows } },
    ],
  });
}

const sameIds = (markup) => markup.replace(/(id|aria-labelledby)="[^"]*"/gu, "$1=\"x\"");

test("the keys page renders the shortcuts dialog markup", () => {
  const dialog = createElement(goTo.ShortcutsDialog, { open: true, onClose() {} });
  const today = renderToStaticMarkup(dialog);
  const page = createElement(render.PageView, { page: keysPage(), host: HOST });
  const drawn = renderToStaticMarkup(page);
  assert.ok(today.includes("<dl class=\"shortcuts\">"), today.slice(0, 200));
  assert.equal(sameIds(drawn), sameIds(today));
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
