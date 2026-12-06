import "./load-source.mjs";
import assert from "node:assert/strict";
import { createServer } from "node:http";
import test, { after } from "node:test";
import { bundleServed, keyInPage, withPage } from "./browser.mjs";

const { PLUGIN_WORKER_CSP, workerCspMiddleware } = await import("../src/plugins/worker-csp.ts");
const { code: fixture, assets } = await bundleServed(new URL("./fixtures/shortcuts.mjs", import.meta.url).pathname);
const workers = [...assets.keys()].filter((path) => /^\/assets\/keys-help\.plugin-worker-[^/]+\.js$/u.test(path));
assert.equal(workers.length, 1, `one built keys help worker: ${JSON.stringify([...assets.keys()])}`);
const CTRL = 2;
const META = 4;
const ROW_MS = 120_000;

/** The page script that waits until the keys help is past its loading page, which has the
 * title and no keys yet: at once when it is, else on the first page change that makes it so.
 * Output: true once settled; DevTools bounds the wait with its call time. */
const SETTLED = 'new Promise((settled) => { const done = () => Fixture.openDialog() !== "Keyboard shortcuts" || Fixture.shortcutKeys().length > 0; if (done()) { settled(true); return; } const watch = new MutationObserver(() => { if (done()) { watch.disconnect(); settled(true); } }); watch.observe(document.body, { childList: true, subtree: true, characterData: true }); })';
const served = [];

const server = createServer((request, response) => {
  const path = new URL(request.url ?? "/", "http://127.0.0.1/").pathname;
  const asset = request.method === "GET" ? assets.get(path) : undefined;
  if (request.method === "GET" && path === "/") {
    response.writeHead(200, { "Content-Type": "text/html" });
    response.end("<!doctype html>");
    return;
  }
  if (asset === undefined) {
    response.writeHead(404);
    response.end();
    return;
  }
  workerCspMiddleware({ url: request.url }, response, () => {
    served.push({ path, csp: response.getHeader("Content-Security-Policy") ?? null });
    response.writeHead(200, { "Content-Type": "text/javascript" });
    response.end(asset);
  });
});
await new Promise((listening) => server.listen(0, "127.0.0.1", listening));
const origin = `http://127.0.0.1:${server.address().port}/`;
after(() => new Promise((closed) => {
  server.closeAllConnections();
  server.close(closed);
}));

async function press(send, evaluate, key, modifiers) {
  if ((modifiers & 4) !== 0) {
    await evaluate(keyInPage(key, key === "/" ? "Slash" : `Key${key.toUpperCase()}`, modifiers));
    return;
  }
  for (const type of ["rawKeyDown", "keyUp"]) {
    await send("Input.dispatchKeyEvent", { type, key, code: key === "/" ? "Slash" : `Key${key.toUpperCase()}`, modifiers, windowsVirtualKeyCode: key === "/" ? 191 : key.toUpperCase().charCodeAt(0) });
  }
}

async function onPlatform(platform, check) {
  served.splice(0);
  return withPage(async ({ evaluate, send }) => {
    const userAgent = await evaluate("navigator.userAgent");
    await send("Emulation.setUserAgentOverride", { userAgent, platform });
    await evaluate(fixture);
    assert.equal(await evaluate("navigator.platform"), platform);
    await evaluate("Fixture.mountGoTo()");
    const step = async (focus, key, modifiers) => {
      await evaluate(`document.querySelector(${JSON.stringify(focus)}).focus()`);
      await press(send, evaluate, key, modifiers);
      await evaluate("new Promise((done) => setTimeout(done, 0))");
      await evaluate(SETTLED).catch((error) => { throw new Error(`the keys help did not draw: ${error.message}`); });
      const open = await evaluate("Fixture.openDialog()");
      const keys = await evaluate("Fixture.shortcutKeys()");
      await evaluate("Fixture.mountGoTo()");
      return { open, keys: keys.slice(0, 2) };
    };
    return check(step);
  }, { url: origin });
}

/** Takes the worker requests the server answered since the row's page opened and asserts each was the
 * one built keys help worker, served under the app's plugin worker policy. Input: how many
 * Ctrl/Cmd+/ steps opened the list. */
function workerServedUnderPolicy(opened) {
  const seen = served.splice(0);
  assert.ok(seen.length >= opened, `the built worker was fetched for each list: ${JSON.stringify(seen)}`);
  for (const { path, csp } of seen) {
    assert.equal(path, workers[0]);
    assert.equal(csp, PLUGIN_WORKER_CSP, path);
  }
}

test("on Windows and Linux, Ctrl opens Go to and the shortcuts list, and the list says Ctrl", { timeout: ROW_MS }, async () => {
  for (const platform of ["Win32", "Linux x86_64"]) {
    const seen = await onPlatform(platform, async (step) => ({
      ctrlK: await step("#field", "k", CTRL),
      ctrlSlash: await step("#field", "/", CTRL),
      metaK: await step("#field", "k", META),
      terminal: await step(".xterm-helper-textarea", "k", CTRL),
    }));
    assert.deepEqual(seen, {
      ctrlK: { open: "Go to", keys: [] },
      ctrlSlash: { open: "Keyboard shortcuts", keys: ["Ctrl+K", "Ctrl+/"] },
      metaK: { open: null, keys: [] },
      terminal: { open: null, keys: [] },
    }, platform);
    workerServedUnderPolicy(1);
  }
});

test("on macOS, Cmd opens Go to and the shortcuts list, Ctrl doesn't, and the list says Cmd", { timeout: ROW_MS }, async () => {
  const seen = await onPlatform("MacIntel", async (step) => ({
    metaK: await step("#field", "k", META),
    metaSlash: await step("#field", "/", META),
    ctrlK: await step("#field", "k", CTRL),
  }));
  assert.deepEqual(seen, {
    metaK: { open: "Go to", keys: [] },
    metaSlash: { open: "Keyboard shortcuts", keys: ["Cmd+K", "Cmd+/"] },
    ctrlK: { open: null, keys: [] },
  });
  workerServedUnderPolicy(1);
});

test("a row's policy check reads only the worker requests of its own pages", { timeout: ROW_MS }, async () => {
  const leftover = { path: "/left-by-an-earlier-row", csp: null };
  served.push(leftover);
  await onPlatform("Linux x86_64", async () => null);
  const dropped = !served.includes(leftover);
  served.splice(0);
  assert.ok(dropped, "a row's page drops the requests an earlier failed row left");
});
