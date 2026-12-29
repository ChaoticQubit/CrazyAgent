import assert from "node:assert/strict";
import { test } from "node:test";

import { actions, loadPlugin, texts } from "./fake-host.mjs";

const { createTerminals, sentence, targetForAction } = await import("../frontend/terminals.js");
const { isCovered, screenHeight } = await import("../frontend/terminal-box.js");

const project = { page: "terminals", target: { kind: "project", id: "p1" } };

test("the Terminals tab offers a shell and a terminal node, and calls nothing", async () => {
  const plugin = await loadPlugin("terminals-ui", {});
  const { desktop } = await plugin.renderBoth(project);
  assert.ok(texts(desktop.page).includes("Terminals"));
  assert.deepEqual(actions(desktop.page), ["term:shell:p1"]);
  assert.ok(desktop.page.nodes.some((node) => node.component.kind === "desktop_only" && node.component.feature === "terminal"));
  assert.deepEqual(plugin.calls, []);
});

test("only a plain terminal action id opens anything", () => {
  assert.deepEqual(targetForAction("term:shell:p1").target, { kind: "shell", project: "p1" });
  assert.deepEqual(targetForAction("term:agent:a1").target, { kind: "agent", id: "a1" });
  assert.deepEqual(targetForAction("term:session:codex:p1").target, { kind: "session", harness: "codex", project: "p1" });
  for (const id of ["term:shell", "term:shell:", "term:shell:a:b", "term:agent:a\n", "term:read:x", "go:home", 3]) {
    assert.equal(targetForAction(id), null, String(id));
  }
  assert.equal(sentence("terminal_unserved"), "Terminals are not available on this system yet.");
  assert.match(sentence("agents_project_no_pool"), /has no account pool/u);
  assert.equal(sentence("odd_code"), "The terminal stopped (odd_code).");
});

const settle = () => new Promise((done) => setImmediate(done));

function rig({ covered = false, listed = [], refuse = null } = {}) {
  const calls = [];
  const channels = [];
  const box = { rect: [10, 20, 600, 400], viewport: 800, covered, gone: false, shown: 0 };
  let next = 0;
  const terminals = createTerminals({
    invoke: async (command, args) => {
      calls.push([command, args]);
      if (command === "terminal_list") return listed;
      if (command !== "terminal_open") return null;
      if (refuse !== null) throw refuse;
      next += 1;
      return { view: next, terminal: args.target.terminal ?? args.target.id ?? `shell-${next}` };
    },
    channel: () => {
      const made = { onmessage: null };
      channels.push(made);
      return made;
    },
    measure: () => (box.gone ? null : { rect: box.rect, viewport: box.viewport, covered: box.covered }),
    draw: () => {},
    reveal: () => { box.shown += 1; },
  });
  const sent = (command) => calls.filter(([name]) => name === command).map(([, args]) => args);
  const places = (view) => sent("terminal_place").filter((args) => args.view === view);
  return { terminals, calls, channels, box, sent, places };
}

test("a shell opens over the box, takes the keyboard, and only the one in front shows", async () => {
  const { terminals, sent, places, box } = rig();
  assert.equal(terminals.open("term:shell:p1"), true);
  await settle();
  assert.deepEqual(sent("terminal_open")[0].rect, [10, 20, 600, 400]);
  assert.deepEqual(sent("terminal_ask"), [{ view: 1, ask: "focus" }]);
  assert.equal(places(1).at(-1).covered, false);
  terminals.open("term:shell:p1");
  await settle();
  assert.deepEqual(terminals.state().items.map((item) => item.title), ["Shell", "Shell 2"]);
  assert.equal(places(1).at(-1).covered, true);
  assert.equal(places(2).at(-1).covered, false);
  terminals.show("shell-1");
  await settle();
  assert.equal(places(1).at(-1).covered, false);
  assert.equal(places(2).at(-1).covered, true);
  assert.equal(sent("terminal_open").length, 2, "switching opens nothing");
  const before = sent("terminal_place").length;
  terminals.place();
  assert.equal(sent("terminal_place").length, before, "only a change is sent");
  box.covered = true;
  terminals.place();
  assert.equal(places(1).at(-1).covered, true, "a sheet over the box hides the view");
  box.covered = false;
  box.gone = true;
  terminals.place();
  assert.equal(places(1).at(-1).covered, true, "leaving the screen hides the view");
});

test("close ends the terminal in front and nothing else", async () => {
  const { terminals, sent } = rig();
  terminals.open("term:shell:p1");
  await settle();
  await terminals.close();
  assert.deepEqual(sent("terminal_close"), [{ terminal: "shell-1" }]);
  assert.deepEqual(terminals.state().items, []);
});

test("an ended program and a closed view are said, and a closed view opens again", async () => {
  const { terminals, channels, sent } = rig();
  terminals.open("term:shell:p1");
  await settle();
  channels[0].onmessage({ type: "ended", code: "terminal_ended", closed: false });
  assert.equal(terminals.state().message, sentence("terminal_ended"));
  assert.equal(terminals.state().items[0].live, true);
  channels[0].onmessage({ type: "ended", code: "native_terminal_gpu", closed: true });
  assert.equal(terminals.state().items[0].live, false);
  terminals.show("shell-1");
  await settle();
  assert.deepEqual(sent("terminal_open")[1].target, { kind: "open", terminal: "shell-1" });
});

test("a refused opening says why and lists nothing", async () => {
  const { terminals, sent } = rig({ refuse: "agents_already_running" });
  terminals.open("term:agent:a1");
  await settle();
  assert.equal(terminals.state().message, sentence("agents_already_running"));
  assert.deepEqual(terminals.state().items, []);
  assert.equal(sent("terminal_open").length, 1);
});

test("a refusal leaves with its screen, so a fixed cause is not said again", async () => {
  const { terminals, box } = rig({ refuse: "agents_project_no_pool" });
  terminals.open("term:session:claude-code:p1");
  await settle();
  assert.match(terminals.state().message, /has no account pool/u);
  box.gone = true;
  await terminals.moved();
  box.gone = false;
  await terminals.moved();
  assert.equal(terminals.state().message, "");
});

test("terminals the shell still has are listed again and open from their start", async () => {
  const { terminals, sent } = rig({ listed: [{ terminal: "a1", title: "Agent a1", view: null }] });
  await terminals.list();
  terminals.name("a1");
  terminals.open("term:agent:a1");
  await settle();
  assert.deepEqual(sent("terminal_open").map((args) => args.target), [{ kind: "open", terminal: "a1" }]);
});

function page({ overlay = null, floating = [], over = null } = {}) {
  const screen = {
    getBoundingClientRect: () => ({ left: 0, top: 0, width: 100, height: 100 }),
    contains: () => false,
  };
  return {
    screen,
    document: {
      querySelector: () => overlay,
      querySelectorAll: () => floating.map((rect) => ({ getBoundingClientRect: () => rect })),
      elementFromPoint: (x, y) => (over !== null && over(x, y) ? {} : screen),
    },
  };
}

test("opening a terminal brings its box into sight, and a redraw does not", async () => {
  const { terminals, box } = rig();
  assert.equal(terminals.state().used, false, "nothing open takes no room");
  terminals.open("term:agent:a1");
  assert.equal(terminals.state().used, true, "one that is opening has room to open in");
  await settle();
  assert.equal(terminals.state().used, true);
  assert.equal(box.shown, 2, "again once it is open, when its own buttons have pushed it down");
  await terminals.moved();
  terminals.name("a1");
  assert.equal(box.shown, 2);
  terminals.open("term:agent:a1");
  assert.equal(box.shown, 3, "one that is already open is brought back into sight");
  assert.equal(terminals.open("refresh"), false);
  assert.equal(box.shown, 3);
});

test("a terminal takes the rest of the window, and most of it when too little is left", () => {
  assert.equal(screenHeight(640, 100), 524);
  assert.equal(screenHeight(608, 269), 323, "what is left is enough, so the whole view stays in sight");
  assert.equal(screenHeight(608, 361), 231, "a third of the window is kept in sight without a scroll");
  assert.equal(screenHeight(608, 410), 364);
  assert.equal(screenHeight(640, 906), 384);
  assert.equal(screenHeight(200, 900), 160);
});

test("anything of the page over the box covers it", () => {
  const clear = page();
  assert.equal(isCovered(clear.document, clear.screen), false);
  const sheet = page({ overlay: {} });
  assert.equal(isCovered(sheet.document, sheet.screen), true, "a confirmation sheet anywhere");
  const menu = page({ floating: [{ left: 90, top: 90, width: 40, height: 40 }] });
  assert.equal(isCovered(menu.document, menu.screen), true, "a menu that overlaps it");
  const aside = page({ floating: [{ left: 200, top: 0, width: 40, height: 40 }] });
  assert.equal(isCovered(aside.document, aside.screen), false, "a dialog beside it");
  const corner = page({ over: (x, y) => x > 90 && y > 90 });
  assert.equal(isCovered(corner.document, corner.screen), true, "a toast over one corner");
});
