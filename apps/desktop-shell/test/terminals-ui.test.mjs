import assert from "node:assert/strict";
import { test } from "node:test";

import { actions, loadPlugin, texts } from "./fake-host.mjs";
import { FRONTEND, keyPress, recording, texts as drawn, trusted, where } from "./frame-support.mjs";

const { commandForAction, createTerminals, sentence, targetForAction } = await import("../frontend/terminals.js");
const { ARM_MS, createAsk } = await import(new URL("ask.js", FRONTEND).href);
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

const DIGEST = "ab".repeat(32);
const PLAN = Object.freeze({
  line: "make build", folder: "/Users/o/projects/shop", access: "sandboxed", network: "open",
  mode: "type_and_run", digest: DIGEST,
});
const RUN = "term:run:p1:3:0";

function runRig({ plans = [PLAN], opens = [], answers = [true] } = {}) {
  const calls = [];
  const sheets = [];
  const said = [];
  const went = [];
  const box = { at: null };
  const next = (list) => (list.length > 1 ? list.shift() : list[0]);
  const terminals = createTerminals({
    invoke: async (command, args) => {
      calls.push([command, args]);
      if (command === "terminal_plan") {
        const plan = next(plans);
        if (typeof plan === "string") throw plan;
        return plan;
      }
      if (command !== "terminal_open") return null;
      const refused = opens.shift();
      if (refused !== undefined) throw refused;
      return { view: 1, terminal: "shell-1" };
    },
    channel: () => ({ onmessage: null }),
    measure: () => box.at,
    draw: () => {},
    reveal: () => {},
  });
  const page = {
    ask: async (sheet) => {
      sheets.push(sheet);
      return { approve: next(answers) };
    },
    say: (words) => said.push(words),
    go: (project) => {
      went.push(project);
      terminals.appear({ project, tab: "terminals", handle: "shell" });
      box.at = { rect: [0, 0, 600, 400], viewport: 800, covered: false };
    },
  };
  const press = async (plugin = "project-ui", id = RUN) => {
    const taken = terminals.run(plugin, id, page);
    for (let turn = 0; turn < 4; turn += 1) await settle();
    await terminals.moved();
    for (let turn = 0; turn < 4; turn += 1) await settle();
    return taken;
  };
  const sent = (command) => calls.filter(([name]) => name === command).map(([, args]) => args);
  return { terminals, calls, sheets, said, went, box, press, sent };
}

test("a run press is a project, a list version and a line, and never an opening target", () => {
  assert.deepEqual(commandForAction(RUN), { project: "p1", version: 3, line: 0 });
  for (const id of ["term:run:p1:3", "term:run:p1:3:0:x", "term:run:p1:-1:0", "term:run:p1:03:0",
    "term:run:p1:3:1000", "term:run:p1:99999999999999999999:0", "term:run::3:0", "term:shell:p1", 7]) {
    assert.equal(commandForAction(id), null, String(id));
  }
  assert.equal(targetForAction(RUN), null);
});

test("the same action id from another plugin asks nothing and opens nothing", async () => {
  const { press, calls } = runRig();
  for (const plugin of ["agents-ui", "terminals-ui", "context-ui"]) assert.equal(await press(plugin), false, plugin);
  assert.deepEqual(calls, []);
});

test("a confirmed command opens by its ids and digest, with no command text", async () => {
  const { press, sent, sheets, went, terminals } = runRig();
  assert.equal(await press(), true);
  assert.deepEqual(sent("terminal_plan"), [{ project: "p1", version: 3, line: 0 }]);
  assert.deepEqual(sheets, [{ kind: "run", ...PLAN, changed: false }]);
  assert.deepEqual(went, ["p1"]);
  const [{ target }] = sent("terminal_open");
  assert.deepEqual(target, { kind: "command", project: "p1", version: 3, line: 0, digest: DIGEST });
  assert.ok(!JSON.stringify(sent("terminal_open")).includes("make build"));
  assert.deepEqual(terminals.state().items.map((item) => item.title), ["Command"]);
  await terminals.moved();
  terminals.mend();
  terminals.appear(null);
  terminals.appear({ project: "p1", tab: "terminals", handle: "shell" });
  await terminals.moved();
  await settle();
  const kinds = sent("terminal_open").map((args) => args.target.kind);
  assert.deepEqual(kinds, ["command", "open"], "sent once, and the Terminals tab opens no second shell");
});

test("Cancel opens nothing and goes nowhere", async () => {
  const { press, sent, went } = runRig({ answers: [false] });
  await press();
  assert.deepEqual(sent("terminal_open"), []);
  assert.deepEqual(went, []);
});

test("a second press while the first is being asked is ignored", async () => {
  const { terminals, sent, box } = runRig();
  const page = { ask: () => new Promise(() => {}), say: () => {}, go: () => {} };
  box.at = null;
  terminals.run("project-ui", RUN, page);
  terminals.run("project-ui", RUN, page);
  await settle();
  assert.equal(sent("terminal_plan").length, 1);
});

test("a command that changed since the sheet is not run and is shown again", async () => {
  const later = { ...PLAN, access: "full", digest: "cd".repeat(32) };
  const { press, sent, sheets, terminals } = runRig({
    plans: [PLAN, later], opens: ["terminal_command_changed"], answers: [true, false],
  });
  await press();
  assert.equal(sent("terminal_open").length, 1);
  assert.deepEqual(sheets[1], { kind: "run", ...later, changed: true });
  assert.match(terminals.state().message, /changed.*Nothing ran/u);
  assert.equal(terminals.state().fix, null);
});

test("a changed line that cannot be shown again says where to look, with no retry", async () => {
  const { press, sent, sheets, terminals } = runRig({
    plans: [PLAN, "terminal_command_changed"], opens: ["terminal_command_changed"],
  });
  await press();
  assert.equal(sheets.length, 1);
  assert.equal(sent("terminal_plan").length, 2);
  assert.match(terminals.state().message, /Install & use/u);
  assert.equal(terminals.state().fix, null);
  terminals.mend();
  await settle();
  assert.equal(sent("terminal_open").length, 1);
});

test("every refusal of a run is said in plain words and shows no code", async () => {
  const codes = ["terminal_command_changed", "terminal_command_unknown", "terminal_command_refused",
    "terminal_command_off", "terminal_shell_unserved", "terminal_shell_refused", "terminal_shells_full",
    "terminal_limit", "terminal_unserved", "terminal_refused", "terminal_target_invalid",
    "terminal_action_invalid", "host_reply_malformed", "agents_project_unknown", "agents_project_missing",
    "agents_network_unavailable", "agents_proxy_unavailable", "agents_endpoint_refused",
    "agents_host_stopping", "never_heard_of"];
  for (const code of codes) {
    const planned = runRig({ plans: [code] });
    await planned.press();
    const opened = runRig({ opens: [code], answers: [true, false] });
    await opened.press();
    for (const words of [planned.said[0], opened.terminals.state().message]) {
      assert.ok(words.length > 20 && !words.includes("_") && !words.includes(code), `${code}: ${words}`);
    }
    assert.deepEqual(planned.sheets, []);
    assert.equal(opened.terminals.state().fix, null, code);
  }
  const lost = runRig({ opens: ["never_heard_of"] });
  await lost.press();
  assert.match(lost.terminals.state().message, /may not have run/u);
});

test("leaving for another project before the box appears drops the command", async () => {
  const { terminals, sent, box } = runRig();
  const page = { ask: async () => ({ approve: true }), say: () => {}, go: () => {} };
  terminals.run("project-ui", RUN, page);
  await settle();
  await settle();
  terminals.appear({ project: "p2", tab: "terminals", handle: "shell" });
  box.at = { rect: [0, 0, 600, 400], viewport: 800, covered: false };
  await terminals.moved();
  await settle();
  assert.ok(sent("terminal_open").every((args) => args.target.kind !== "command"));
});

function runSheet(plan) {
  const doc = recording();
  const root = doc.createElement("div");
  doc.body.append(root);
  const armed = [];
  const ask = createAsk({
    document: doc, root, timers: { set: (run, ms) => armed.push({ run, ms }), clear() {} }, changed: () => {},
  });
  const answer = ask.open({ kind: "run", changed: false, ...plan }, "one");
  const button = (label) => where(root, (node) => node.tag === "button" && node.textContent === label)[0];
  const all = () => drawn(root);
  const arm = () => armed.find((timer) => timer.ms === ARM_MS).run();
  return { doc, root, answer, button, all, arm };
}

test("the run sheet shows the whole line, the place and the choices, Cancel focused", async () => {
  const line = `echo ${"a".repeat(507)}`;
  const { doc, root, button, all, arm, answer } = runSheet({ ...PLAN, line });
  for (const part of ["Run this command?", line, "Folder", PLAN.folder, "Access", "Sandboxed", "Network", "Open",
    "It runs in a new terminal of this project, at this project's access level.",
    "An agent or this project wrote this line. CrazyAgent can't tell what it does. Run it only if you trust it."]) {
    assert.ok(all().includes(part), part);
  }
  assert.ok(!all().join("\n").includes("Asked by"));
  assert.ok(!all().join("\n").includes("no sandbox"));
  assert.equal(where(root, (node) => node.tag === "details").length, 0, "nothing is folded away");
  assert.equal(doc.activeElement, button("Cancel"));
  assert.equal(button("Run").attrs.has("disabled"), true);
  button("Run").listeners.get("click")(trusted());
  arm();
  button("Run").listeners.get("click")({ isTrusted: false });
  button("Run").listeners.get("click")(trusted());
  assert.deepEqual(await answer, { approve: true });
});

test("type only and Full access say what they are, and the line stays text", () => {
  const { all, button } = runSheet({ ...PLAN, line: "echo '<b>x</b>'", access: "full", network: "none", mode: "type_only" });
  assert.ok(all().includes("echo '<b>x</b>'"));
  assert.ok(all().includes("It is typed into a new terminal of this project. You press Enter."));
  assert.ok(all().includes("This project has Full access: the command runs with your user's permissions and no sandbox."));
  assert.ok(all().includes("Not limited"), "Full access runs with no network limit, whatever is saved");
  assert.ok(!all().includes("None"));
  assert.ok(button("Type it") && !button("Run"));
});

test("a folder name cannot reorder the sheet, and a changed command says so", () => {
  const { all } = runSheet({ ...PLAN, folder: "/tmp/a\u202eb\nc", changed: true });
  assert.ok(all().includes("/tmp/a\\u{202e}b\\u{a}c"));
  assert.ok(all().some((words) => words.startsWith("This changed since you confirmed it")));
});

test("Run stays off until the end of a sheet too tall for the window has been in view", async () => {
  const { root, button, arm, answer } = runSheet({ ...PLAN });
  const [body] = where(root, (node) => node.className === "ask-body");
  Object.assign(body, { scrollHeight: 400, clientHeight: 200, scrollTop: 0 });
  arm();
  assert.equal(button("Run").attrs.has("disabled"), true);
  button("Run").listeners.get("click")(trusted());
  assert.ok(drawn(root).includes("Scroll to the end first."));
  body.scrollTop = 200;
  body.listeners.get("scroll")();
  assert.equal(button("Run").attrs.has("disabled"), false);
  button("Run").listeners.get("click")(trusted());
  assert.deepEqual(await answer, { approve: true });
});

test("a confirmed command whose box never appears is dropped, not run later", async (t) => {
  let now = 1_000;
  t.mock.method(Date, "now", () => now);
  const { terminals, sent, box } = runRig();
  const page = { ask: async () => ({ approve: true }), say: () => {}, go: () => {} };
  terminals.run("project-ui", RUN, page);
  await settle();
  await settle();
  terminals.appear(null);
  now += 10_001;
  await terminals.moved();
  terminals.appear({ project: "p1", tab: "terminals", handle: "shell" });
  box.at = { rect: [0, 0, 600, 400], viewport: 800, covered: false };
  await terminals.moved();
  await settle();
  assert.ok(sent("terminal_open").every((args) => args.target.kind !== "command"));
});

test("Tab reaches the sheet's body while Run is off, so the keyboard can scroll to it", () => {
  const { doc, root, button, arm } = runSheet({ ...PLAN, mode: "type_only" });
  const [body] = where(root, (node) => node.className === "ask-body");
  Object.assign(body, { scrollHeight: 400, clientHeight: 200, scrollTop: 0 });
  arm();
  assert.ok(drawn(root).includes("Scroll to the end first."));
  const [backdrop] = where(root, (node) => node.listeners.has("keydown"));
  const tab = () => backdrop.listeners.get("keydown")(keyPress("Tab"));
  assert.equal(doc.activeElement, button("Cancel"));
  tab();
  assert.equal(doc.activeElement, body);
  tab();
  assert.equal(doc.activeElement, button("Cancel"));
});
