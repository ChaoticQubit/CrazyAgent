import assert from "node:assert/strict";
import test from "node:test";
import { FRONTEND, keyPress, recording, texts as drawn, trusted, where } from "./frame-support.mjs";

const { ARM_MS, createAsk } = await import(new URL("ask.js", FRONTEND).href);

const PLAN = Object.freeze({
  line: "make build", folder: "/Users/o/projects/shop", access: "sandboxed", network: "open",
  mode: "type_and_run", digest: "ab".repeat(32),
});

/** The sheet of one command, over a document whose sizes and resizes the test decides. */
function runSheet(plan, from = {}) {
  const doc = recording();
  const watches = [];
  doc.defaultView = { ResizeObserver: class {
    constructor(run) { Object.assign(this, { run, seen: [], ended: false }); watches.push(this); }
    observe(node) { this.seen.push(node); }
    disconnect() { this.ended = true; }
  } };
  const root = doc.createElement("div");
  doc.body.append(root);
  const armed = [];
  const ask = createAsk({
    document: doc, root, timers: { set: (run, ms) => armed.push({ run, ms }), clear() {} }, changed: () => {},
  });
  const answer = ask.open({ kind: "run", changed: false, ...plan }, "one", null, from);
  const button = (label) => where(root, (node) => node.tag === "button" && node.textContent === label)[0];
  const all = () => drawn(root);
  const arm = () => armed.find((timer) => timer.ms === ARM_MS).run();
  const [panel] = where(root, (node) => node.attrs.get("role") === "dialog");
  const [pinned] = where(root, (node) => node.className === "ask-pinned");
  Object.assign(pinned, { scrollHeight: 300, clientHeight: 300 });
  const down = (type = "pointerdown") => panel.listeners.get(type)(trusted());
  const click = () => button(plan.verb ?? "Run").listeners.get("click")(trusted());
  return { doc, root, answer, button, all, arm, pinned, down, click, watch: () => watches.at(-1) };
}

test("the run sheet shows the whole line, the place and the choices, Cancel focused", async () => {
  const line = `echo ${"a".repeat(507)}`;
  const { doc, root, button, all, arm, answer } = runSheet({ ...PLAN, line });
  for (const part of ["Run this command?", line, "Folder", PLAN.folder, "Access", "Sandboxed", "Network", "Open",
    "It runs in a new terminal of this project, with the access shown above.",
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

test("the command, the choices and the Full access warning stay beside the buttons, the rest scrolls", () => {
  const { root, pinned } = runSheet({ ...PLAN, access: "full", changed: true });
  const [body] = where(root, (node) => node.className === "ask-body");
  for (const part of [PLAN.line, "Folder", PLAN.folder, "Access", "Full access", "Network", "Not limited"]) {
    assert.ok(drawn(pinned).includes(part), part);
    assert.ok(!drawn(body).includes(part), part);
  }
  assert.ok(drawn(pinned).some((words) => words.includes("no sandbox")));
  assert.ok(drawn(pinned).some((words) => words.startsWith("This changed since")));
  assert.ok(drawn(body).some((words) => words.startsWith("An agent or this project wrote this line")));
});

test("Run is on only while all of the pinned part fits, at every resize and at the press", async () => {
  const { doc, button, arm, all, pinned, click, down, watch, answer } = runSheet({ ...PLAN });
  const fits = (whole) => Object.assign(pinned, { scrollHeight: 300, clientHeight: whole ? 300 : 280 });
  const off = () => button("Run").attrs.has("disabled");
  const [cut] = where(pinned.parentNode, (node) => node.textContent === "Make the window taller.");
  assert.ok(watch().seen.includes(pinned));
  fits(false);
  arm();
  assert.deepEqual([off(), cut.hidden], [true, false]);
  fits(true);
  watch().run();
  assert.deepEqual([off(), cut.hidden], [false, true]);
  button("Run").focus();
  fits(false);
  watch().run();
  assert.deepEqual([off(), cut.hidden], [true, false]);
  assert.equal(doc.activeElement, button("Cancel"));
  fits(true);
  watch().run();
  down();
  fits(false);
  click();
  assert.equal(off(), true, "measured again at the press");
  fits(true);
  watch().run();
  down();
  click();
  assert.deepEqual(await answer, { approve: true });
  assert.equal(watch().ended, true);
  assert.ok(!all().includes("Run"));
});

test("a press that began before Run was on runs nothing", async () => {
  const { arm, down, click, button, pinned, watch, answer } = runSheet({ ...PLAN });
  for (const type of ["pointerdown", "mousedown", "keydown"]) {
    Object.assign(pinned, { scrollHeight: 300, clientHeight: 280 });
    watch().run();
    down(type);
    Object.assign(pinned, { clientHeight: 300 });
    arm();
    watch().run();
    assert.equal(button("Run").attrs.has("disabled"), false);
    click();
    assert.ok(button("Run"), `the sheet is still up after a ${type} from before`);
  }
  down();
  click();
  assert.deepEqual(await answer, { approve: true });
});

test("Tab reaches the part that scrolls while Run is off", () => {
  const { doc, root, button } = runSheet({ ...PLAN, mode: "type_only" });
  const [body] = where(root, (node) => node.className === "ask-body");
  const [backdrop] = where(root, (node) => node.listeners.has("keydown"));
  const tab = () => backdrop.listeners.get("keydown")(keyPress("Tab"));
  assert.equal(doc.activeElement, button("Cancel"));
  tab();
  assert.equal(doc.activeElement, body);
  tab();
  assert.equal(doc.activeElement, button("Cancel"));
});

test("a command for the editor says it goes to the editor's terminal, at its own level", () => {
  const { all } = runSheet({ ...PLAN, access: "own_branch", place: "editor" });
  assert.match(all().join("\n"), /new terminal of the project's editor/u);
  assert.ok(all().includes("Own branch"), all().join("|"));
  const typed = runSheet({ ...PLAN, mode: "type_only", place: "editor" }).all().join("\n");
  assert.match(typed, /typed into a new terminal of the project's editor\. You press Enter\./u);
});

const PUSH = Object.freeze({
  kind: "push", action: "Replace the remote branch?", verb: "Replace", words: "Nothing else is sent.", detail: "",
  rows: [["Project", "shop", "long"], ["Server", "far.invalid"], ["Address", `ssh://far.invalid/${"x".repeat(2000)}`, "long"],
    ["Sends", "2 commits"], ["Removes", "3 commits from the remote branch"]],
});

test("where a push goes and what it removes stay beside the buttons, and a long address scrolls in place", async () => {
  const sheet = runSheet(PUSH, { screen: "IDE" });
  const { doc, root, pinned, button, arm, all, watch, down, click, answer } = sheet;
  for (const part of PUSH.rows.flatMap(([label, text]) => [label, text])) assert.ok(drawn(pinned).includes(part), part);
  assert.ok(all().includes("Asked by the IDE screen."));
  const long = where(pinned, (node) => node.className === "ask-value ask-long");
  assert.deepEqual(long.map((node) => node.attrs.get("aria-label")), ["Project", "Address"]);
  const [backdrop] = where(root, (node) => node.listeners.has("keydown"));
  const tab = () => backdrop.listeners.get("keydown")(keyPress("Tab"));
  assert.equal(doc.activeElement, button("Cancel"));
  tab();
  assert.equal(doc.activeElement, long[0]);
  tab();
  assert.equal(doc.activeElement, long[1]);
  Object.assign(pinned, { scrollHeight: 300, clientHeight: 280 });
  arm();
  assert.equal(button("Replace").attrs.has("disabled"), true, "a row is out of view");
  Object.assign(pinned, { clientHeight: 300 });
  watch().run();
  down();
  click();
  assert.deepEqual(await answer, { approve: true });
});
