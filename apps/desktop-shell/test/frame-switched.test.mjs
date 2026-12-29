import assert from "node:assert/strict";
import test from "node:test";
import { PLACES, keyPress, setup, texts, where, withClass } from "./frame-support.mjs";

const NAMES = {
  "agents-ui": "Agents pages", "usage-ui": "Metrics page", "models-ui": "Accounts and Pools pages",
  "settings-ui": "Settings pages", "projects-ui": "Project list",
};
const turn = () => new Promise((done) => setImmediate(done));

/** A frame over the shipped table whose switches the test turns. Input: the address. */
async function switched(hash, ...off) {
  const state = new Set(off);
  const switches = async () => Object.entries(NAMES)
    .map(([id, name]) => ({ id, name, state: state.has(id) ? "off" : "on" }));
  const session = { switches, close: () => {}, answer: async () => ({}) };
  const shown = setup({ places: PLACES, hash, session });
  await turn();
  const set = async (...next) => {
    state.clear();
    next.forEach((id) => state.add(id));
    shown.frame.refresh();
    await turn();
  };
  return { ...shown, set };
}

const links = (root) => withClass(root, "frame-link").map((node) => texts(node).join(""));
const tabs = (root) => withClass(root, "tab").map((node) => texts(node).join(""));
const areas = (root) => withClass(root, "settings-nav-item").map((node) => texts(node).join(""));
const running = (workers) => workers.filter((worker) => worker.ended === 0).map((worker) => worker.name);
const said = (root) => texts(withClass(root, "frame-main")[0]);
const toSettings = (root) => where(withClass(root, "frame-main")[0], (node) => node.tag === "a")
  .map((node) => node.attrs.get("href"));

test("a switched-off plugin's page is not in the sidebar, the tabs or Settings", async () => {
  const { root, set } = await switched("#/project/p1/overview", "usage-ui", "agents-ui");
  assert.equal(links(root).includes("Metrics"), false);
  assert.equal(tabs(root).includes("Agents"), false);
  assert.equal(tabs(root).includes("Changes"), true);
  await set();
  assert.equal(links(root).includes("Metrics"), true);
  assert.equal(tabs(root).includes("Agents"), true);
});

test("a link to a switched-off page says so, with a way to App plugins, and starts nothing", async () => {
  const { root, workers, set } = await switched("#/metrics", "usage-ui");
  assert.ok(said(root).includes('The plugin "Metrics page" is switched off.'));
  assert.deepEqual(toSettings(root), ["#/settings/app-plugins"]);
  assert.equal(running(workers).includes("usage-ui"), false);
  await set();
  assert.equal(said(root).includes('The plugin "Metrics page" is switched off.'), false);
  assert.equal(running(workers).includes("usage-ui"), true);
});

test("the page the owner stands on says it is off once it is switched off", async () => {
  const { root, workers, location, set } = await switched("#/project/p1/agents");
  assert.equal(running(workers).includes("agents-ui"), true);
  await set("agents-ui");
  assert.equal(location.hash, "#/project/p1/agents");
  assert.ok(said(root).includes('The plugin "Agents pages" is switched off.'));
  assert.equal(running(workers).includes("agents-ui"), false);
  assert.equal(running(workers).includes("guide-ui"), false);
});

test("a page another plugin only adds to stays, without that part", async () => {
  const { root, workers } = await switched("#/settings/pools", "usage-ui");
  assert.equal(said(root).some((line) => line.endsWith("is switched off.")), false);
  assert.equal(running(workers).includes("models-ui"), true);
  assert.equal(running(workers).includes("usage-ui"), false);
});

test("a switched-off area leaves the Settings list, and Settings opens one that is on", async () => {
  const { root } = await switched("#/settings/app-plugins", "models-ui");
  assert.equal(areas(root).includes("Accounts"), false);
  assert.equal(areas(root).includes("App plugins"), true);
  const settings = withClass(root, "frame-link").find((node) => texts(node).join("") === "Settings");
  assert.notEqual(settings.attrs.get("href"), "#/settings/accounts");
});

test("Go to and the tab keys leave a switched-off page out", async () => {
  const { doc, root, location, frame } = await switched("#/project/p1/overview", "usage-ui", "agents-ui");
  frame.key(keyPress("k", { metaKey: true, target: doc.body }));
  const rows = withClass(root, "go-to-label").map((node) => node.own);
  assert.ok(rows.includes("Home"));
  assert.equal(rows.includes("Metrics"), false);
  frame.key(keyPress("Escape", { target: doc.body }));
  frame.key(keyPress("2", { metaKey: true, target: doc.body }));
  assert.doesNotMatch(location.hash, /agents/u);
});
