import assert from "node:assert/strict";
import { readdir, readFile } from "node:fs/promises";
import { test } from "node:test";

import { actions, loadPlugin, ok, refused, texts } from "./fake-host.mjs";

const { commandForAction, createTerminals, sentence, targetForAction } = await import("../frontend/terminals.js");
const { isCovered, screenHeight } = await import("../frontend/terminal-box.js");

const project = { page: "terminals", target: { kind: "project", id: "p1" } };

const answers = (unserved, hidden_shuts_folder = false, git_reads_only = true, editor_runs = true) => ({ "project_policy.shell": ok({ unserved, hidden_shuts_folder, git_reads_only, editor_runs }) });
const served = answers(null);
const shellNode = (page) => page.nodes.some((node) => node.component.kind === "desktop_only" && node.component.feature === "terminal");

test("the Terminals tab offers a shell and a terminal node, and asks only whether shells run here", async () => {
  const plugin = await loadPlugin("terminals-ui", served);
  const { desktop } = await plugin.renderBoth(project);
  assert.ok(texts(desktop.page).includes("Terminals"));
  assert.deepEqual(actions(desktop.page), ["term:shell:p1"]);
  assert.ok(shellNode(desktop.page));
  assert.ok(plugin.calls.length > 0 && plugin.calls.every(([capability]) => capability === "project_policy.shell"));
});

test("a project that hides a folder is told what a terminal cannot do beside it, where that is so", async () => {
  const told = (page) => texts(page).filter((words) => /hides a folder/u.test(words));
  const plugin = await loadPlugin("terminals-ui", answers(null, true));
  const { desktop } = await plugin.renderBoth(project);
  assert.deepEqual(actions(desktop.page), ["term:shell:p1"]);
  assert.ok(shellNode(desktop.page));
  assert.deepEqual(told(desktop.page), ["This project hides a folder, so a terminal can't make, rename or delete anything right beside that folder or directly in the folders above it. It can still change the files that were there when it opened, but not with a program that saves by replacing the file. To change files that came later, open a new shell."]);
  const plain = await loadPlugin("terminals-ui", served);
  assert.deepEqual(told((await plain.renderBoth(project)).desktop.page), []);
});

test("the tab says what Git cannot do in a shell and where to do it, unless the shell may", async () => {
  const told = async (reply) => texts((await (await loadPlugin("terminals-ui", reply)).renderBoth(project)).desktop.page).filter((words) => /\bGit\b/u.test(words));
  assert.deepEqual(await told(served), ["Git can't stage, commit or switch branches in a terminal here. Do that in the IDE tab, under Source Control, or in a terminal outside CrazyAgent."]);
  assert.deepEqual(await told(answers(null, false, true, false)), ["Git can't stage, commit or switch branches in a terminal here. Do that in a terminal outside CrazyAgent."]);
  assert.deepEqual(await told(answers(null, false, false)), []);
  assert.deepEqual(await told(answers("terminal_unserved")), []);
});

test("where no project shell runs the tab says so and offers nothing that cannot work", async () => {
  const plugin = await loadPlugin("terminals-ui", answers("terminal_unserved"));
  const { desktop } = await plugin.renderBoth(project);
  assert.deepEqual(actions(desktop.page), []);
  assert.ok(!shellNode(desktop.page), "no box that opens a shell by itself");
  assert.ok(texts(desktop.page).includes("Project terminals are not available on this system yet."));
  assert.ok(!texts(desktop.page).some((words) => /agent|macOS/iu.test(words)));
});

test("a shell is still offered when the answer cannot be read", async () => {
  const plugin = await loadPlugin("terminals-ui", { "project_policy.shell": refused() });
  const { desktop } = await plugin.renderBoth(project);
  assert.deepEqual(actions(desktop.page), ["term:shell:p1"]);
  assert.ok(shellNode(desktop.page));
});

test("New shell sits on the title's row", async () => {
  const plugin = await loadPlugin("terminals-ui", served);
  const { nodes, root } = (await plugin.render(project)).page;
  const title = nodes[nodes[root].children[0]];
  assert.deepEqual(title.children.map((at) => nodes[at].component.kind), ["heading", "button"]);
  assert.equal(nodes[title.children[1]].component.label, "New shell");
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
  assert.equal(sentence("agent_access_unavailable"),
    "The saved access level can't run on this computer. Pick another under Agent access in the project's Settings.");
  assert.match(sentence("terminal_shell_refused"), /nothing started\. Try again\.$/u);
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

test("no code is ever read in the box, whatever ended or refused a terminal", async () => {
  const codes = ["terminal_unknown", "terminal_reply_missing", "terminal_refused", "exec_run_unknown", "exec_run_ended", "exec_output_moved",
    "exec_spawn_failed", "exec_runs_full", "exec_cleanup_unconfirmed", "host_reply_malformed", "agents_host_stopping", "native_terminal_gpu", "odd_code"];
  for (const id of ["term:shell:p1", "term:agent:a1"]) {
    for (const code of codes) {
      const ended = rig();
      ended.terminals.open(id);
      await settle();
      ended.channels[0].onmessage({ type: "ended", code, closed: false });
      const refused = rig({ refuse: code });
      refused.terminals.open(id);
      await settle();
      for (const { terminals } of [ended, refused]) {
        assert.match(terminals.state().message, /^[A-Z][^_()]{15,}\.$/u, `${id} ${code}`);
      }
    }
  }
});

test("a shell its project's settings ended says so and what to do, and closing it leaves an empty box", async () => {
  const { terminals, channels, sent } = rig();
  terminals.appear({ project: "p1", tab: "terminals", handle: "shell" });
  await settle();
  channels[0].onmessage({ type: "ended", code: "terminal_unknown", closed: false });
  const { message } = terminals.state();
  assert.match(message, /^This terminal has ended\. .*access settings change.* Press New shell to open another\.$/u);
  await terminals.close();
  await settle();
  assert.deepEqual([terminals.state().items, terminals.state().selected, terminals.state().message], [[], null, ""]);
  assert.equal(sent("terminal_open").length, 1, "no other shell opens by itself");
});

test("a shell seen again after its tab was left is still told of as a shell", async () => {
  const { terminals, channels, sent } = rig();
  const tab = { project: "p1", tab: "terminals", handle: "shell" };
  terminals.appear(tab);
  await settle();
  terminals.appear(null);
  await settle();
  terminals.appear(tab);
  await settle();
  assert.equal(sent("terminal_open").length, 2);
  assert.equal(sent("terminal_open")[1].target.kind, "open");
  channels[1].onmessage({ type: "ended", code: "terminal_unknown", closed: false });
  assert.match(terminals.state().message, /^This terminal has ended\. It ends when the project's access settings change/u);
  channels[1].onmessage({ type: "ended", code: "terminal_ended", closed: false });
  assert.match(terminals.state().message, /^The program ended\./u);
});

test("closing a shell brings the project's next shell to the front, opened, and never an agent's terminal", async (context) => {
  context.mock.timers.enable({ apis: ["Date"] });
  const { terminals, sent, places } = rig();
  terminals.appear({ project: "p1", tab: "agents", handle: "a1", title: "Agent a1" });
  await settle();
  terminals.appear({ project: "p1", tab: "terminals", handle: "shell" });
  await settle();
  const first = terminals.state().selected;
  terminals.open("term:shell:p1");
  await settle();
  terminals.appear(null);
  terminals.appear({ project: "p1", tab: "terminals", handle: "shell" });
  await settle();
  const second = terminals.state().selected;
  assert.notEqual(second, first);
  const before = sent("terminal_open").length;
  await terminals.close();
  await settle();
  assert.equal(terminals.state().selected, first);
  assert.deepEqual(sent("terminal_open").slice(before).map((args) => args.target), [{ kind: "open", terminal: first }], "its view was closed, so it opens again");
  assert.equal(places(sent("terminal_open").length).at(-1).covered, false);
  context.mock.timers.tick(1_000);
  await terminals.close();
  await settle();
  assert.equal(terminals.state().selected, null, "the agent's terminal stays where it is");
  assert.deepEqual(sent("terminal_close").map((args) => args.terminal), [second, first]);
});

/** Presses Close twice at once, then again and again with less than the pause between, in a box with
 * two of a project's terminals, and once more after the pause. */
async function closeQuickly(context, place, ids) {
  context.mock.timers.enable({ apis: ["Date"] });
  const made = rig();
  const { terminals, sent } = made;
  for (const id of ids) {
    terminals.open(id);
    await settle();
  }
  terminals.appear(place);
  await settle();
  const [second, first] = [terminals.state().selected, terminals.state().items.find((item) => item.terminal !== terminals.state().selected).terminal];
  const ended = () => sent("terminal_close").map((args) => args.terminal);
  await Promise.all([terminals.close(), terminals.close()]);
  await settle();
  for (let press = 0; press < 3; press += 1) {
    context.mock.timers.tick(900);
    await terminals.close();
  }
  assert.deepEqual(ended(), [second], "only the one the owner saw ends");
  assert.equal(terminals.state().selected, first, "the next is in front and runs on");
  context.mock.timers.tick(1_000);
  await terminals.close();
  assert.deepEqual(ended(), [second, first]);
}

test("quick presses on Close in an agent's box end that agent and not the next one", (context) =>
  closeQuickly(context, { project: null, tab: "agents", handle: "" }, ["term:agent:a1", "term:agent:a2"]));

test("quick presses on Close in the Terminals tab end that shell and not the next one", (context) =>
  closeQuickly(context, { project: "p1", tab: "terminals", handle: "shell" }, ["term:shell:p1", "term:shell:p1"]));

test("a terminal that was on its way when Close was pressed is not ended by the same press", async () => {
  const { terminals, sent } = rig();
  terminals.open("term:agent:a1");
  await settle();
  terminals.open("term:agent:a2");
  const pressed = terminals.close();
  await settle();
  await Promise.all([pressed, terminals.close()]);
  assert.deepEqual(sent("terminal_close"), [{ terminal: "a1" }]);
  assert.equal(terminals.state().selected, "a2");
});

test("a terminal the owner opens or picks after a close is closed at once", async () => {
  const { terminals, sent } = rig();
  for (const id of ["term:shell:p1", "term:shell:p1", "term:shell:p1"]) {
    terminals.open(id);
    await settle();
  }
  await terminals.close();
  terminals.show("shell-1");
  await terminals.close();
  terminals.open("term:shell:p1");
  await settle();
  await terminals.close();
  assert.deepEqual(sent("terminal_close").map((args) => args.terminal), ["shell-3", "shell-1", "shell-4"]);
});

test("a shell and an agent refused by the same code each say so for themselves", async () => {
  for (const code of ["agents_supervisor_off", "linux_hidden_needs_namespaces"]) {
    const said = async (id) => {
      const { terminals } = rig({ refuse: code });
      terminals.open(id);
      await settle();
      return terminals.state().message;
    };
    assert.match(await said("term:shell:p1"), /^The terminal didn't open\. /u, code);
    assert.match(await said("term:agent:a1"), /^Agents didn't start: /u, code);
  }
});

test("a computer that can draw no terminal is told so and may try again", async () => {
  const { terminals, sent } = rig({ refuse: "native_terminal_surface_unavailable" });
  terminals.open("term:shell:p1");
  await settle();
  const { message, fix, items } = terminals.state();
  assert.match(message, /graphics driver/u);
  assert.match(message, /nothing was started/u);
  assert.ok(!message.includes("native_terminal"), "no code is shown");
  assert.deepEqual([fix, items], [{ label: "Try again" }, []]);
  await terminals.moved();
  assert.equal(sent("terminal_open").length, 1, "it is not asked again by itself");
});

test("a view its graphics driver ended says so, and Try again shows its terminal", async () => {
  const { terminals, channels, sent } = rig();
  terminals.open("term:shell:p1");
  await settle();
  channels[0].onmessage({ type: "ended", code: "native_terminal_gpu", closed: true });
  const { message, fix } = terminals.state();
  assert.match(message, /graphics driver stopped/u);
  assert.match(message, /Nothing that runs in a terminal was ended/u);
  assert.deepEqual(fix, { label: "Try again" });
  terminals.mend();
  await settle();
  assert.deepEqual(sent("terminal_open")[1].target, { kind: "open", terminal: "shell-1" });
  assert.equal(sent("terminal_close").length, 0);
});

test("only the app's own page may open a terminal", async () => {
  const granted = JSON.parse(await readFile(new URL("../capabilities/main.json", import.meta.url), "utf8"));
  assert.ok(granted.permissions.includes("allow-terminal-open"));
  assert.deepEqual([granted.local, granted.webviews, granted.remote, granted.windows], [true, ["main"], undefined, undefined]);
  assert.deepEqual(await readdir(new URL("../capabilities/", import.meta.url)), ["main.json"]);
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
    "terminal_command_off", "agent_access_unavailable", "agents_supervisor_off", "linux_limited_network_off",
    "linux_hidden_needs_namespaces", "terminal_shell_refused", "terminal_shells_full",
    "terminal_limit", "terminal_unserved", "terminal_refused", "terminal_target_invalid",
    "terminal_action_invalid", "host_reply_malformed", "agents_project_unknown", "agents_project_missing",
    "agents_network_unavailable", "agents_proxy_unavailable", "agents_endpoint_refused",
    "agents_places_closed", "agents_host_stopping", "agents_start_unconfirmed", "never_heard_of"];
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
  const step = runRig({ opens: ["agents_places_closed"] });
  await step.press();
  assert.match(step.terminals.state().message, /Run the CrazyAgent installer again and choose Yes/u);
  const unsure = runRig({ opens: ["agents_start_unconfirmed"] });
  await unsure.press();
  assert.match(unsure.terminals.state().message, /didn't start[^]*Restart this computer to end it for sure/u);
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
