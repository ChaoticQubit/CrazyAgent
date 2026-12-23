import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { PLUGINS_DIR } from "../scripts/plugins.mjs";
import { checkInput, checkReply } from "../frontend/sdk/ui.js";
import { view } from "../frontend/view.js";

const CAPS = new URL("../../../crates/sdk/caps/", import.meta.url);
const CAPABILITY = /^capability\s+([a-z_]+\.[a-z_]+)\(.*\n(?:[ \t]+.*\n)*?[ \t]+needs:\s*(\S+)/gmu;
const WRITES = /^capability\s+([a-z_]+\.[a-z_]+)\(.*\n(?:[ \t]+.*\n)*?[ \t]+access:\s*write/gmu;
const SOURCES = readdirSync(CAPS).filter((file) => file.endsWith(".cap"))
  .map((file) => readFileSync(new URL(file, CAPS), "utf8"));
const NEEDS = new Map(SOURCES.flatMap((source) => [...source.matchAll(CAPABILITY)]).map((match) => [match[1], match[2]]));
const WRITING = new Set(SOURCES.flatMap((source) => [...source.matchAll(WRITES)]).map((match) => match[1]));
const BASE = Object.freeze({
  keys: [], arrows: { left: "←", right: "→", up: "↑", down: "↓" }, modifier: "Cmd",
  page: "main", target: { kind: "none" },
});
const PAGE_LIMITS = Object.freeze({
  "projects.list": [32, "owner_page_limit"], "projects.cards": [32, "owner_page_limit"],
  "model.accounts": [32, "model_accounts_limit"],
});
let loads = 0;

/** A served reply. Input: the value. Output: the wire reply. */
export const ok = (value) => ({ ok: value });

/** A refused reply. Input: the refusal code. Output: the wire reply. */
export const refused = (code = "offline") => ({ refused: { kind: "failed", code } });

/** Every text a page's components hold, in node order. Input: the page. Output: the texts. */
export function texts(page) {
  const found = [];
  const walk = (value, key) => {
    if (typeof value === "string" && key !== "kind" && key !== "tone" && key !== "id") found.push(value);
    else if (value !== null && typeof value === "object") {
      for (const [name, inner] of Object.entries(value)) if (name !== "action") walk(inner, name);
    }
  };
  for (const node of page.nodes) walk(node.component, "");
  return found;
}

/** Every action id a page offers. Input: the page. Output: the ids. */
export function actions(page) {
  const found = [];
  const walk = (value) => {
    if (value === null || typeof value !== "object") return;
    if (value.action != null) found.push(value.action.id);
    Object.values(value).forEach(walk);
  };
  walk(page.nodes);
  return found;
}

/** The plugin's manifest permissions. Input: the folder name. Output: the permission set. */
function granted(name) {
  const manifest = readFileSync(join(PLUGINS_DIR, name, "plugin.toml"), "utf8");
  const list = manifest.match(/^permissions\s*=\s*\[([^\]]*)\]/mu);
  assert.ok(list, `${name}/plugin.toml lists permissions`);
  return new Set([...list[1].matchAll(/"([^"]+)"/gu)].map((match) => match[1]));
}

/** A fresh instance of one built UI plugin over a host that answers from fixtures. A call with
 * no fixture, or to a capability whose permission the manifest lacks, fails the test. Inputs:
 * the folder name and a map from capability to a wire reply or a function of the input.
 * Output: the calls made, `render`, `renderBoth` and `act`. */
export async function loadPlugin(name, fixtures = {}) {
  loads += 1;
  const plugin = await import(`${join(PLUGINS_DIR, name, "dist/plugin.js")}?load=${loads}`);
  const permissions = granted(name);
  const calls = [];
  const faults = [];
  let rendering = false;
  const fault = (message) => {
    faults.push(message);
    throw new Error(message);
  };
  const host = {
    async call(capability, input) {
      calls.push([capability, structuredClone(input)]);
      if (rendering && WRITING.has(capability)) fault(`${capability} writes, so only act may call it`);
      const needs = NEEDS.get(capability);
      if (needs !== undefined && !permissions.has(needs)) fault(`${capability} needs ${needs}, not in ${name}/plugin.toml`);
      if (!Object.hasOwn(fixtures, capability)) fault(`no fixture for ${capability}`);
      const [most, code] = PAGE_LIMITS[capability] ?? [];
      if (most !== undefined && input.limit > most) return { refused: { kind: "rejected", code } };
      const fixture = fixtures[capability];
      return structuredClone(typeof fixture === "function" ? fixture(input) : fixture);
    },
    subscribe: () => () => {},
  };

  async function render(overrides = {}) {
    const input = { ...BASE, client: "desktop", ...overrides };
    assert.equal(checkInput(input), null);
    rendering = true;
    const reply = await plugin.render(host, input);
    rendering = false;
    assert.deepEqual(faults, []);
    const verdict = checkReply(reply);
    assert.ok(verdict.ok, `${name} ${input.client}: ${JSON.stringify(verdict)}`);
    if (input.client === "desktop") view(verdict.reply.page, "t");
    return verdict.reply;
  }

  return {
    calls,
    render,
    async renderBoth(overrides = {}) {
      return { desktop: await render({ ...overrides, client: "desktop" }), tui: await render({ ...overrides, client: "tui" }) };
    },
    async act(id, inputs = {}) {
      assert.equal(typeof plugin.act, "function", `${name} exports act`);
      await plugin.act(host, { id, inputs });
      assert.deepEqual(faults, []);
    },
  };
}
