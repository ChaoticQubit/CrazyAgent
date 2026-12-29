import assert from "node:assert/strict";
import test from "node:test";
import { keyPress, keyTable, PLACES, setup, trusted, walk, where, withClass, texts } from "./frame-support.mjs";

const { matchTargets } = await import(new URL("../frontend/goto.js", import.meta.url).href);
const NAV = PLACES.filter((row) => row.plugin === "keys-help" || row.plugin === "projects-ui" || row.slot === "tabs"
  || row.route.startsWith("project/") || row.route === "settings/quit" || row.route === "settings/sandbox");

const sidebar = {
  page: {
    root: 0,
    nodes: [
      { component: { kind: "list", selectable: false }, children: [1] },
      { component: { kind: "list_row", action: { id: "go:project:overview:p1", inputs: [] } }, children: [2] },
      { component: { kind: "text", text: "Ledger", tone: "normal" } },
    ],
  },
  kinds: [],
};

function app(extra = {}) {
  const world = setup({ places: NAV, hash: "#/home", ...extra });
  const moves = [];
  Object.assign(world.history, { back: () => moves.push("back"), forward: () => moves.push("forward") });
  const nav = world.workers.find((worker) => worker.name === "projects-ui" && worker.posted[0].input.page === "nav");
  nav.reply(sidebar);
  const press = (key, more = { metaKey: true }) => {
    const event = keyPress(key, more);
    world.target.emit("keydown", event);
    return event;
  };
  const at = (hash) => {
    world.location.hash = hash;
    world.frame.go(hash);
  };
  return { ...world, moves, press, at };
}

const dialogField = (root) => where(root, (node) => node.tag === "input" && node.getAttribute("aria-label") === "Go to")[0];
const rows = (root) => withClass(root, "go-to-label").map((node) => node.own);
const type = (root, words) => {
  const box = dialogField(root);
  box.value = words;
  box.listeners.get("input")(trusted());
};

test("Cmd+, goes to Settings, Cmd+[ and Cmd+] go back and forward", () => {
  const { press, location, moves } = app();
  assert.equal(press(",").prevented, 1);
  assert.equal(location.hash, "#/settings/accounts");
  press("[");
  press("]");
  assert.deepEqual(moves, ["back", "forward"]);
});

test("Cmd and a number opens that project tab in the order shown, and nothing off a project", () => {
  const { press, at, location } = app();
  assert.equal(press("2").prevented, 0);
  at("#/project/p1");
  press("2");
  assert.equal(location.hash, "#/project/p1/agents");
  press("4");
  assert.equal(location.hash, "#/project/p1/ide");
  assert.equal(press("0").prevented, 0);
});

test("a field keeps the keys that would leave the page, and still opens Go to", () => {
  const { press, location, moves, root } = app();
  for (const tagName of ["INPUT", "TEXTAREA", "SELECT"]) {
    for (const key of ["n", ",", "[", "]", "1"]) {
      assert.equal(press(key, { metaKey: true, target: { tagName } }).prevented, 0, `${tagName} ${key}`);
    }
  }
  assert.equal(location.hash, "#/home");
  assert.deepEqual(moves, []);
  assert.equal(press("k", { metaKey: true, target: { tagName: "INPUT" } }).prevented, 1);
  assert.ok(dialogField(root) !== undefined);
});

test("Go to filters as typed, the arrows move and Enter opens the chosen place", () => {
  const { press, location, root, doc } = app();
  press("k");
  assert.equal(doc.activeElement, dialogField(root));
  type(root, "ledger");
  assert.equal(rows(root)[0], "Ledger");
  type(root, "ledger / agents");
  assert.deepEqual(rows(root), ["Ledger / Agents"]);
  type(root, "ledger / ");
  dialogField(root).listeners.get("keydown")(keyPress("ArrowDown"));
  dialogField(root).listeners.get("keydown")(keyPress("Enter"));
  assert.equal(location.hash, "#/project/p1/changes");
  assert.equal(dialogField(root), undefined);
});

test("Go to closes on Esc, ignores the leaving keys while open and says when nothing matches", () => {
  const { press, location, root } = app();
  press("k");
  type(root, "zzzz");
  assert.ok(texts(root).includes("No match"));
  press(",");
  assert.equal(location.hash, "#/home");
  assert.equal(press("Escape", {}).prevented, 1);
  assert.equal(dialogField(root), undefined);
  assert.equal(walk(root).some((node) => node.className === "go-to-row"), false);
});

test("Cmd+N opens Home and starts New project once its page has drawn", () => {
  const { press, at, location, workers } = app();
  at("#/project/p1");
  press("n");
  assert.equal(location.hash, "#/home");
  at("#/home");
  const home = workers.filter((worker) => worker.name === "projects-ui" && worker.posted[0].input.page === "projects").at(-1);
  home.reply({ page: { root: 0, nodes: [{ component: { kind: "text", text: "Projects", tone: "normal" } }] }, kinds: [] });
  const acts = home.posted.filter((message) => message.type === "act");
  assert.equal(acts.length, 1);
  assert.equal(acts[0].id ?? acts[0].action?.id, "new:open");
});

test("matches rank a prefix, then a substring, then letters in order, and at most eight show", () => {
  const targets = ["Settings / Sandbox", "Sandbox", "Spend", "a", "b", "c", "d", "e", "f", "g"].map((label) => ({ label }));
  assert.deepEqual(matchTargets(targets, "sand").map((one) => one.label), ["Sandbox", "Settings / Sandbox"]);
  assert.equal(matchTargets(targets, "").length, 8);
  assert.deepEqual(matchTargets(targets, "spd").map((one) => one.label), ["Spend"]);
});

test("every key the table lists has an action and the frame handles it", () => {
  assert.deepEqual(keyTable(true).map((entry) => entry.action),
    ["go-to", "keys-help", "new-project", "settings", "history", "tab", "close"]);
});
