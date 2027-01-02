import assert from "node:assert/strict";
import { test } from "node:test";

const { loadPlugin } = await import("./fake-host.mjs");
const { all, rig, settle } = await import("./terminal-rig.mjs");

test("a box naming session opens its project's session once over ten passes", async () => {
  const page = rig();
  page.show("session");
  await page.pass(10);
  assert.deepEqual(page.targets(), [{ kind: "project", project: "p1" }]);
  assert.equal(page.asked("focus").length, 1);
});

test("nothing opens for another plugin, another address or a handle that is no name", async () => {
  const other = rig();
  other.show("session", "chat-ui");
  await other.pass(10);
  assert.deepEqual(other.targets(), []);
  const elsewhere = rig({ hash: "#/settings/accounts" });
  elsewhere.show("session");
  await elsewhere.pass(10);
  assert.deepEqual(elsewhere.targets(), []);
  const odd = rig();
  odd.show("term:shell:p2");
  await odd.pass(10);
  assert.deepEqual(odd.targets(), []);
  const second = rig({ hash: "#/project/p2/agents" });
  second.show("session");
  await second.pass(3);
  assert.deepEqual(second.targets(), [{ kind: "project", project: "p2" }]);
});

test("a handle that names an agent attaches to it in this project, and a redraw is no new appearance", async () => {
  const page = rig();
  page.show("session");
  await page.pass(2);
  page.show("session");
  await page.pass(2);
  assert.equal(page.targets().length, 1, "a new node with the same handle opens nothing");
  page.node().setAttribute("data-run", "ag-7");
  await page.pass(5);
  assert.deepEqual(page.targets()[1], { kind: "attach", id: "ag-7", project: "p1" });
  assert.equal(page.targets().length, 2);
});

const REFUSALS = [
  ["agents_no_account", /signed in/u, "Open Accounts", "#/settings/accounts"],
  ["agents_sign_in_missing", /signed out/u, "Open Accounts", "#/settings/accounts"],
  ["agents_project_no_pool", /no account pool/u, "Open Pools", "#/settings/pools"],
  ["exec_program_missing", /Install Claude Code or Codex/u, "Open Harnesses", "#/settings/harnesses"],
  ["exec_program_replaceable", /could replace the program[^]*only you and administrators/u, "Open Harnesses", "#/settings/harnesses"],
  ["exec_program_second_name", /second name on this disk[^]*install it again with npm[^]*Git's installer and choose "Run as administrator"/u, "Open Harnesses", "#/settings/harnesses"],
  ["agents_project_no_commit", /first commit/u, "Try again", null],
  ["agents_running_full", /Too many agents are running\. Stop one/u, "Try again", null],
  ["exec_runs_full", /Accept or discard an agent that ended/u, "Try again", null],
  ["agents_project_trashing", /on its way to the Trash[^]*nothing started/u, "Try again", null],
  ["terminal_limit", /Too many terminals/u, "Try again", null],
  ["agents_copy_missing", /copy of the project is gone/u, "Try again", null],
  ["agents_project_missing", /folder is missing/u, "Try again", null],
  ["agents_start_unconfirmed", /didn't start[^]*may still be running[^]*Restart this computer/u, "Try again", null],
  ["hidden_path_profile_refused", /couldn't load the rules[^]*nothing started/u, "Try again", null],
  ["agents_graph_copy_stays", /code graph[^]*Delete the graphify-out folder/u, "Try again", null],
  ["agents_copy_end_unknown", /even after a restart of this computer[^]*Start a new agent/u, "Try again", null],
  ["agents_copy_nested_repository", /another Git repository inside it/u, "Try again", null],
  ["agents_copy_runs_programs", /middle of a rebase or cherry-pick/u, "Try again", null],
  ["agents_copy_still_written", /Restart this computer/u, "Try again", null],
  ["agents_copy_terminal_open", /Close the project's terminals and the editor's/u, "Try again", null],
  ["agents_copy_terminal_unended", /a closed terminal of this project[^]*Restart this computer/u, "Try again", null],
  ["agents_copy_unsafe", /can't make safe for Full access/u, "Try again", null],
  ["odd_code", /could not open\. Try again\. [^()_]+$/u, "Try again", null],
];

test("a refusal says what to do, offers one button and is never tried again by itself", async () => {
  for (const [code, words, label, route] of REFUSALS) {
    const page = rig({ answer: () => { throw code; } });
    page.show("session");
    await page.pass(10);
    assert.equal(page.targets().length, 1, code);
    assert.match(page.status(), words, code);
    assert.deepEqual(page.fix().map((node) => node.textContent), [label], code);
    page.show("session");
    await page.pass(3);
    assert.equal(page.targets().length, 1, `${code} after a redraw`);
    assert.match(page.status(), words, `${code} after a redraw`);
    page.fix()[0].press();
    await page.pass(3);
    assert.equal(page.targets().length, route === null ? 2 : 1, code);
    assert.equal(page.window.location.hash, route ?? "#/project/p1/agents", code);
  }
});

test("a stopped agent is said, and only a press starts it again", async () => {
  const page = rig({ answer: (made, target) => { if (target.kind === "attach") throw "agents_not_running"; return made; } });
  page.show("ag-7");
  await page.pass(10);
  assert.equal(page.status(), "This agent isn't running.");
  assert.equal(page.targets().length, 1);
  page.button("Start again").press();
  await page.pass(2);
  assert.deepEqual(page.targets()[1], { kind: "agent", id: "ag-7", project: "p1" });
});

test("a terminal has the name its page gives it, and one the page picks shows no tabs and no Close", async () => {
  const page = rig();
  page.show("ag-7", "agents-ui", "Fix the login page");
  await page.pass(2);
  assert.equal(page.sent("terminal_open")[0].title, "Fix the login page");
  assert.equal(page.tabsHidden(), true);
  assert.equal(page.button("Close terminal"), undefined);
  assert.notEqual(page.button("Copy output"), undefined);
  page.show("session", "agents-ui", "Interactive session");
  await page.pass(2);
  assert.equal(page.sent("terminal_open")[1].title, "Interactive session");
  page.show("shell", "terminals-ui", "Terminal");
  await page.pass(2);
  assert.deepEqual(page.tabs(), ["Fix the login page", "Interactive session", "Shell"]);
  assert.equal(page.tabsHidden(), false);
  assert.notEqual(page.button("Close terminal"), undefined);
});

test("two presses on Close end the agent in front and leave the one that comes forward, and the button shows its rest", async (context) => {
  context.mock.timers.enable({ apis: ["Date", "setTimeout"] });
  const page = rig();
  page.show("");
  await page.pass(2);
  for (const id of ["ag-7", "ag-8"]) {
    page.terminals.open(`term:agent:${id}`);
    await page.pass(2);
  }
  const close = page.button("Close terminal");
  const off = () => [close.getAttribute("aria-disabled"), close.getAttribute("disabled")];
  assert.deepEqual(off(), ["true", null], "one came to the front by itself");
  context.mock.timers.tick(1_000);
  assert.deepEqual(off(), [null, null]);
  close.press();
  assert.deepEqual(off(), ["true", null]);
  close.press();
  await page.pass(2);
  assert.deepEqual(page.sent("terminal_close"), [{ terminal: "ag-8" }]);
  assert.equal(page.terminals.state().selected, "ag-7");
  const [tab] = page.tabNodes();
  context.mock.timers.tick(1_000);
  assert.deepEqual(off(), [null, null]);
  assert.equal(page.button("Close terminal"), close);
  assert.equal(page.tabNodes()[0], tab, "the end of the rest takes the keyboard from no tab");
});

test("the box says it is opening the terminal while another agent's is still listed", async () => {
  let letGo = null;
  const page = rig({ answer: (made, target) => (target.id === "ag-8" ? new Promise((done) => { letGo = () => done(made); }) : made) });
  page.show("ag-7");
  await page.pass(2);
  assert.equal(page.status(), "");
  page.show("ag-8");
  await page.pass(2);
  assert.equal(page.status(), "Opening the terminal.");
  assert.deepEqual(page.asked("leave").map((args) => args.view), [1], "the other terminal is off the screen at once");
  letGo();
  await page.pass(2);
  assert.equal(page.status(), "");
});

test("an agent that ended while shown starts again in the same box, whichever button asks", async () => {
  for (const [code, again] of [
    ["terminal_ended", (page) => page.button("Start again").press()],
    ["terminal_unknown", (page) => page.terminals.open("term:agent:ag-7")],
  ]) {
    const page = rig();
    page.show("ag-7", "agents-ui", "Fix the login page");
    await page.pass(2);
    page.channels[0].onmessage({ type: "ended", code, closed: false });
    assert.equal(page.status(), "The program ended.");
    again(page);
    await page.pass(2);
    assert.deepEqual(page.targets().slice(1), [{ kind: "agent", id: "ag-7", project: "p1" }], code);
    assert.equal(page.sent("terminal_open")[1].title, "Fix the login page");
    assert.deepEqual(page.asked("leave").map((args) => args.view), [1], "the ended view is closed");
    assert.equal(page.status(), "");
    assert.deepEqual(page.fix(), []);
  }
});

test("a refusal is gone on the next appearance, so a picked pool is not asked for again", async () => {
  let pool = false;
  const page = rig({ answer: (made) => { if (!pool) throw "agents_project_no_pool"; return made; } });
  page.show("session");
  await page.pass(2);
  page.go("#/project/p1/settings");
  page.drop();
  await page.pass(2);
  pool = true;
  page.go("#/project/p1/agents");
  page.show("session");
  await page.pass(2);
  assert.equal(page.status(), "");
  assert.deepEqual(page.fix(), []);
});

test("leaving the tab, the page or the project closes the view and stops nothing", async () => {
  for (const to of ["#/project/p1/overview", "#/home", "#/project/p2/agents"]) {
    const page = rig();
    page.show("session");
    await page.pass(2);
    page.go(to);
    page.drop();
    await page.pass(3);
    assert.deepEqual(page.asked("leave"), [{ view: 1, ask: "leave" }], to);
    assert.deepEqual(page.sent("terminal_close"), [], to);
    page.go("#/project/p1/agents");
    page.show("session");
    await page.pass(2);
    assert.deepEqual(page.targets()[1], { kind: "project", project: "p1" }, to);
  }
});

test("a covered view is not left", async () => {
  const page = rig();
  page.show("session");
  await page.pass(2);
  page.cover(true);
  await page.pass(5);
  assert.equal(page.sent("terminal_place").at(-1).covered, true);
  assert.deepEqual(page.asked("leave"), []);
});

test("a view that arrives after its place was left is closed at once", async () => {
  let arrive = null;
  const page = rig({ answer: (made) => new Promise((done) => { arrive = () => done(made); }) });
  page.show("session");
  await page.pass(2);
  page.go("#/home");
  page.drop();
  await page.pass(2);
  arrive();
  await settle();
  assert.deepEqual(page.asked("leave"), [{ view: 1, ask: "leave" }]);
  assert.deepEqual(page.asked("focus"), []);
});

test("each project shows only its own terminals, and its shell again", async () => {
  const page = rig({ hash: "#/project/p1/terminals" });
  page.show("shell", "terminals-ui");
  await page.pass(3);
  assert.deepEqual(page.targets(), [{ kind: "shell", project: "p1" }]);
  page.go("#/project/p2/terminals");
  page.show("shell", "terminals-ui");
  await page.pass(3);
  assert.deepEqual(page.targets()[1], { kind: "shell", project: "p2" });
  assert.equal(page.tabs().length, 1);
  page.go("#/project/p1/terminals");
  page.show("shell", "terminals-ui");
  await page.pass(3);
  assert.deepEqual(page.targets()[2], { kind: "open", terminal: "shell-1" });
  assert.equal(page.tabs().length, 1);
});

test("a shell the app still holds after the page loaded again is shown, not doubled", async () => {
  const page = rig({
    hash: "#/project/p1/terminals",
    listed: [{ terminal: "t-9", title: "Shell", view: null, project: "p1", shell: true }],
  });
  page.show("shell", "terminals-ui");
  await page.pass(3);
  assert.deepEqual(page.targets(), [{ kind: "open", terminal: "t-9" }]);
});

test("the keyboard stays in a field the owner types in", async () => {
  for (const field of [{ tagName: "INPUT" }, { tagName: "TEXTAREA" }, { tagName: "DIV", isContentEditable: true }]) {
    const page = rig();
    page.document.activeElement = field;
    page.show("session");
    await page.pass(3);
    assert.equal(page.targets().length, 1);
    assert.deepEqual(page.asked("focus"), [], field.tagName);
    assert.equal(page.document.activeElement, field);
  }
});

test("Jump to latest shows only while the view is behind", async () => {
  const page = rig();
  page.show("session");
  await page.pass(2);
  assert.equal(page.button("Jump to latest"), undefined);
  page.channels[0].onmessage({ type: "behind", behind: true });
  assert.notEqual(page.button("Jump to latest"), undefined);
  page.channels[0].onmessage({ type: "behind", behind: false });
  assert.equal(page.button("Jump to latest"), undefined);
});

test("the Terminals tab names its shell, so it opens by itself", async () => {
  const plugin = await loadPlugin("terminals-ui", { "project_policy.shell": { ok: { unserved: null, hidden_shuts_folder: false, git_reads_only: true, editor_runs: true } } });
  const { desktop } = await plugin.renderBoth({ page: "terminals", target: { kind: "project", id: "p1" } });
  const box = desktop.page.nodes.find((node) => node.component.feature === "terminal");
  assert.equal(box.component.handle, "shell");
});

test("an address that changed before its page did opens nothing there", async () => {
  const page = rig();
  page.show("session");
  await page.pass(2);
  page.go("#/project/p2/agents");
  await page.pass(1);
  page.drop();
  await page.pass(3);
  assert.deepEqual(page.targets(), [{ kind: "project", project: "p1" }]);
  assert.deepEqual(page.asked("leave"), [{ view: 1, ask: "leave" }]);
});

test("a box that goes away at the same address is left too", async () => {
  const page = rig();
  page.show("session");
  await page.pass(2);
  page.drop();
  await page.pass(3);
  assert.deepEqual(page.asked("leave"), [{ view: 1, ask: "leave" }]);
});

const fieldOf = (page) => all(page.node()).find((node) => node.tagName === "TEXTAREA");

/** A rig whose sends wait until the test answers them. */
function slowSends() {
  const waiting = [];
  const page = rig({ typing: () => new Promise((resolve, reject) => waiting.push({ resolve, reject })) });
  return { page, waiting };
}

test("unsent words are still in the box after the owner leaves the page and comes back", async () => {
  const page = rig();
  page.show("session");
  await page.pass(2);
  fieldOf(page).value = "half a thought";
  page.go("#/home");
  page.drop();
  await page.pass(3);
  page.go("#/project/p1/agents");
  page.show("session");
  await page.pass(3);
  assert.equal(fieldOf(page).value, "half a thought");
});

test("after a send only what was sent is taken out of the box", async () => {
  const { page, waiting } = slowSends();
  page.show("session");
  await page.pass(2);
  fieldOf(page).value = "first";
  page.button("Send").press();
  fieldOf(page).value = "first and then more";
  waiting[0].resolve(null);
  await settle();
  assert.equal(fieldOf(page).value, "and then more");
  page.button("Send").press();
  fieldOf(page).value = "rewritten";
  waiting[1].resolve(null);
  await settle();
  assert.equal(fieldOf(page).value, "rewritten");
});

test("a send that ends after the owner came back clears the new box and was not sent twice", async () => {
  const { page, waiting } = slowSends();
  page.show("session");
  await page.pass(2);
  fieldOf(page).value = "go on";
  page.button("Send").press();
  page.go("#/home");
  page.drop();
  await page.pass(3);
  page.go("#/project/p1/agents");
  page.show("session");
  await page.pass(3);
  assert.equal(fieldOf(page).value, "go on");
  page.button("Send").press();
  assert.equal(page.sent("terminal_send").length, 1);
  waiting[0].resolve(null);
  await settle();
  assert.equal(fieldOf(page).value, "");
});

test("each of two terminals keeps its own words, and Send takes the one in front", async () => {
  const listed = ["One", "Two"].map((title) => ({ terminal: title.toLowerCase(), title, project: "p1", shell: false }));
  const waiting = [];
  const page = rig({ listed, typing: () => new Promise((resolve) => waiting.push(resolve)) });
  page.show("session");
  await page.pass(3);
  const front = async (title) => {
    page.button(title).press();
    await page.pass(2);
  };
  await front("One");
  fieldOf(page).value = "for one";
  await front("Two");
  assert.equal(fieldOf(page).value, "");
  fieldOf(page).value = "for two";
  await front("One");
  assert.equal(fieldOf(page).value, "for one");
  page.button("Send").press();
  await front("Two");
  waiting[0](null);
  await settle();
  assert.equal(fieldOf(page).value, "for two", "another terminal's words are untouched");
  await front("One");
  assert.equal(fieldOf(page).value, "");
  assert.deepEqual(page.sent("terminal_send").map((args) => args.text), ["for one"]);
});

test("a tagged file goes into the box after what was typed, and is not sent", async () => {
  const page = rig({ input: () => "box" });
  page.show("session");
  await page.pass(3);
  fieldOf(page).value = "Look at";
  assert.equal(page.terminals.tag("p1", "@src/a.rs"), true);
  assert.equal(fieldOf(page).value, "Look at @src/a.rs ");
  assert.equal(page.terminals.tag("p1", "@b.rs"), true);
  assert.equal(fieldOf(page).value, "Look at @src/a.rs @b.rs ");
});

test("a tag waits for the project's terminal, and another project's box never gets it", async () => {
  const page = rig({ input: () => "box" });
  assert.equal(page.terminals.tag("p1", "@a.rs"), true);
  page.show("session");
  await page.pass(3);
  assert.equal(fieldOf(page).value, "@a.rs ");
  fieldOf(page).value = "";
  page.terminals.tag("p2", "@other.rs");
  await page.pass(2);
  assert.equal(fieldOf(page).value, "");
  page.go("#/project/p2/agents");
  page.drop();
  page.show("session");
  await page.pass(3);
  assert.equal(fieldOf(page).value, "");
});

test("with no message box a tag is refused", async () => {
  const page = rig({ input: () => "terminal" });
  page.show("session");
  await page.pass(3);
  assert.equal(page.terminals.tag("p1", "@a.rs"), false);
  assert.equal(fieldOf(page).value, "");
});

test("a tag still waiting is dropped once the owner leaves the Agents tab", async () => {
  for (const elsewhere of ["#/home", "#/project/p1/terminals"]) {
    const page = rig({ input: () => "box" });
    page.terminals.tag("p1", "@a.rs");
    page.go(elsewhere);
    await page.pass(2);
    page.go("#/project/p1/agents");
    page.show("session");
    await page.pass(3);
    assert.equal(fieldOf(page).value, "", elsewhere);
  }
});

test("typing in the terminal only refuses a tag at once, also before the terminal is up", async () => {
  const page = rig({ input: () => "terminal" });
  assert.equal(page.terminals.tag("p1", "@a.rs"), false);
  page.show("session");
  await page.pass(3);
  assert.equal(fieldOf(page).value, "");
});

test("a tag is never put into the box of a plain shell, where a file name could run", async () => {
  const page = rig({ input: () => "box" });
  page.show("shell", "terminals-ui");
  await page.pass(3);
  assert.equal(page.terminals.tag("p1", "@a.rs"), false);
  assert.equal(fieldOf(page).value, "");
});
