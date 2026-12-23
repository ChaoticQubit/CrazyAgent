import assert from "node:assert/strict";
import test from "node:test";
import { loadPlugin, texts } from "./fake-host.mjs";

test("keys help draws its dialog on the desktop and the TUI with no capability", async () => {
  const plugin = await loadPlugin("keys-help");
  const { desktop, tui } = await plugin.renderBoth({ page: "keys-help", keys: [{ keys: "Cmd+/", meaning: "Keyboard shortcuts" }] });
  assert.ok(texts(desktop.page).includes("Keyboard shortcuts"), texts(desktop.page).join("|"));
  assert.equal(tui.page.nodes[tui.page.root].component.kind, "dialog");
  assert.deepEqual(plugin.calls, []);
});
