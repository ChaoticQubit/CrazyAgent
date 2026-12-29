import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

import { editor, load } from "./vscode.mjs";
import { secrets } from "./host.mjs";

const manifest = JSON.parse(readFileSync(new URL("../package.json", import.meta.url), "utf8"));

function activate(t, stand, locked) {
  const folder = mkdtempSync(join(tmpdir(), "ca-s-"));
  const file = join(folder, "locked-settings.json");
  writeFileSync(file, locked);
  const before = { ...process.env };
  process.env.CRAZYAGENT_IDE_LOCKED_FILE = file;
  const context = { subscriptions: [], secrets: secrets() };
  t.after(() => {
    for (const held of context.subscriptions) held.dispose();
    process.env = before;
    rmSync(folder, { recursive: true, force: true });
  });
  load(stand).activate(context);
}

test("a locked setting the owner's settings contradict is written back", (t) => {
  const stand = editor({ settings: { "a.off": true, "a.kept": "off", "a.list": ["x"] } });
  activate(t, stand, JSON.stringify({ "a.off": false, "a.kept": "off", "a.list": ["x"], "a.unset": 1 }));
  assert.deepEqual(stand.written, [["a.off", false, 1], ["a.unset", 1, 1]]);
  stand.written.length = 0;
  stand.change("a.kept", "on");
  assert.deepEqual(stand.written, [["a.kept", "off", 1]]);
});

test("an unreadable or oversized locked file writes nothing", (t) => {
  for (const locked of ["[1]", "{", JSON.stringify({ a: "x".repeat(70_000) })]) {
    const stand = editor();
    activate(t, stand, locked);
    assert.deepEqual(stand.written, []);
  }
});

function contrast(one, other) {
  const light = (hex) => {
    const [r, g, b] = [1, 3, 5].map((at) => parseInt(hex.slice(at, at + 2), 16) / 255)
      .map((c) => (c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4));
    return 0.2126 * r + 0.7152 * g + 0.0722 * b;
  };
  const [high, low] = [light(one), light(other)].sort((a, b) => b - a);
  return (high + 0.05) / (low + 0.05);
}

test("both themes carry the names the host sets and read well", () => {
  const themes = manifest.contributes.themes;
  assert.deepEqual(themes.map((theme) => theme.label), ["CrazyAgent Dark", "CrazyAgent Light"]);
  for (const { path, label } of themes) {
    const { colors } = JSON.parse(readFileSync(new URL(`../${path.slice(2)}`, import.meta.url), "utf8"));
    for (const [name, color] of Object.entries(colors)) assert.match(color, /^#[0-9a-f]{6}$/, `${label} ${name}`);
    const pairs = Object.keys(colors).filter((name) => /[Ff]oreground$/.test(name));
    assert.ok(pairs.length >= 10);
    for (const name of pairs) {
      const behind = name.replace("Foreground", "Background").replace(/foreground$/, "background");
      const under = colors[behind] ?? colors["editor.background"];
      assert.ok(contrast(colors[name], under) >= 4.5, `${label} ${name} on ${behind}`);
    }
  }
});
