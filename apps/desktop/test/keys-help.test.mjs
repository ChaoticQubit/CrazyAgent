import "./load-source.mjs";
import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { build } from "vite";
import { checkReply } from "../../../crates/sdk/ts/src/ui.ts";

const render = await import("../src/render/page.tsx");
const host = await import("../src/plugins/host.ts");
const { serve } = await import("../src/plugins/runtime.ts");
const { pluginBuild } = await import("../vite.plugins.config.ts");
const BUNDLE = new URL("../../../plugins/t3/keys-help/dist/plugin.js", import.meta.url);
const keysHelp = await import(BUNDLE.href);

const URL_OK = "tauri://localhost/assets/keys-help.plugin-worker-AbC12_-9.js";
const PAGE_HOST = { act() {}, close() {}, retry() {} };
const ARROWS = { left: "←", right: "→", up: "↑", down: "↓" };
const sameIds = (markup) => markup.replace(/(id|aria-labelledby)="[^"]*"/gu, "$1=\"x\"");

/** The markup the shortcuts dialog drew before the plugin replaced it. Input: "mac" or
 * "other". Output: the markup. */
function before(platform) {
  const url = new URL(`./fixtures/shortcuts-dialog.${platform}.html`, import.meta.url);
  return readFileSync(url, "utf8").trimEnd();
}

/** Draws a checked page with the desktop's components. Input: the page. Output: markup. */
function drawn(page) {
  return sameIds(renderToStaticMarkup(createElement(render.PageView, { page, host: PAGE_HOST })));
}

/** A worker that runs a plugin module in this process through the real worker runtime, the
 * one stand-in here since node has no Web Worker. Input: the module. Output: the worker. */
function inProcess(plugin) {
  const scope = {
    onmessage: null,
    postMessage(message) {
      queueMicrotask(() => worker.onmessage?.({ data: structuredClone(message) }));
    },
  };
  const worker = {
    ended: false, onmessage: null, onerror: null, onmessageerror: null,
    postMessage(message) {
      queueMicrotask(() => scope.onmessage?.({ data: structuredClone(message) }));
    },
    terminate() { this.ended = true; },
  };
  serve(plugin, scope);
  return worker;
}

test("the keys help plugin draws the shortcuts dialog markup with Cmd and with Ctrl", async () => {
  for (const [platform, modifier] of [["mac", "Cmd"], ["other", "Ctrl"]]) {
    const input = { client: "desktop", keys: [], arrows: ARROWS, modifier };
    const verdict = checkReply(await keysHelp.render(null, input));
    assert.ok(verdict.ok, JSON.stringify(verdict));
    assert.equal(drawn(verdict.reply.page), before(platform), platform);
  }
});

test("the keys page renders with the engine down", { timeout: 5000 }, async () => {
  const shown = [];
  let settle;
  const settled = new Promise((resolve) => { settle = resolve; });
  const handle = host.openPlugin({
    title: "Keyboard shortcuts", url: URL_OK, start: () => inProcess(keysHelp),
    timers: { set: () => 0, clear() {} }, dev: false, modifier: "Ctrl",
    show: (state) => {
      shown.push(state);
      if (state.kind !== "loading") settle(state);
    },
  }, []);
  const last = await settled;
  assert.equal(shown.at(-1), last);
  assert.equal(last.kind, "drawn", JSON.stringify(last));
  assert.equal(drawn(last.reply.page), before("other"));
  handle.close();
});

test("the checked-in keys help bundle is what its source builds to", async () => {
  const out = mkdtempSync(join(tmpdir(), "keys-help-build-"));
  try {
    await build({ configFile: false, ...pluginBuild("keys-help", out) });
    const rebuilt = readFileSync(join(out, "plugin.js"), "utf8");
    assert.ok(rebuilt.length > 0);
    assert.equal(rebuilt, readFileSync(BUNDLE, "utf8"), "run npm run build:plugins and commit");
  } finally {
    rmSync(out, { recursive: true, force: true });
  }
});

test("Cmd+/ opens the keys help plugin and the old dialog is gone", () => {
  const goTo = readFileSync(new URL("../src/ui/go-to.tsx", import.meta.url), "utf8");
  assert.match(goTo, /<KeysHelpLayer \/>/u);
  assert.doesNotMatch(goTo, /ShortcutsDialog|SHORTCUTS|event\.key === "\/"/u);
  const layer = readFileSync(new URL("../src/plugins/keys-help.tsx", import.meta.url), "utf8");
  assert.match(layer, /event\.key !== "\/"/u);
});

test("the engine-down screens carry the keys help", () => {
  const app = readFileSync(new URL("../src/app.tsx", import.meta.url), "utf8");
  assert.match(app, /<EngineDown [^\n]*\/><KeysHelpLayer \/>/u);
  assert.match(app, /<RestoreRecovery [^\n]*\/><KeysHelpLayer \/>/u);
});
