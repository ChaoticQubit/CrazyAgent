import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { copies, install } from "./editor-copies.mjs";
import { closeInTerminalApp, editorHolds } from "./editor-holds.mjs";
import { outside } from "./editor-panel.mjs";
import { installProbe, probeOf } from "./editor-probe.mjs";
import { editorReload } from "./editor-reload.mjs";
import { agree, dispose, home, keepOffGitHub, passProfile, settled, start, until } from "./harness.mjs";
import { waitUntil } from "./wait.mjs";

/** Runs the editor CrazyAgent fetches, not a stand-in, in the real app on a throwaway home: the
 * host downloads its pinned build, starts it in its sandbox with the extension it ships, and
 * then a project tries to put an extension of the same name in its place, and a panel and a
 * notebook's saved output try to reach an address at each network a project may have, also when
 * that network is closed under them from the app and from the terminal app, which needs tmux.
 * Last it loads the editor's page again, as `editor-reload.mjs` says, which needs Claude Code.
 * Every address asked is one of this computer. By hand only, since it downloads about 100 MB:
 * `node apps/desktop-shell/test/live/editor-real.mjs [folder that keeps the build] [folder for pictures]`.
 * A folder that already keeps the build of this app's version saves the download. */
const [keep, shots] = [process.argv[2], process.argv[3]].map((path) => (path === undefined ? null : resolve(path)));
const FETCH_MS = 290_000;
const PANEL_MS = 60_000;
const OURS = "crazyagent.crazyagent-ide";
const PIXEL = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
/** What gets through on an open network, so that silence on a closed one means something. */
const PLAIN = ["fetch", "request", "beacon", "image", "script", "style", "font", "media", "socket", "events", "name", "emptyFrame", "call"];
const REACHES = [
  ["Sandboxed", null, false], ["Own branch", "None", false], ["Own branch", "Port 443 only", false],
  ["Own branch", "Open", true], ["Full access", null, true],
];

let app = null;
const net = await outside();
try {
  if (shots !== null) mkdirSync(shots, { recursive: true });
  mkdirSync(join(home, "Projects"));
  writeFileSync(join(home, "answer"), join(home, "Projects"));
  writeFileSync(join(home, "dialog"), "Close anyway");
  app = await start(shots, {
    CRAZYAGENT_TEST_FOLDER_ANSWER: join(home, "answer"),
    CRAZYAGENT_TEST_DIALOG_ANSWER: join(home, "dialog"),
    CRAZYAGENT_TEST_LINKS: join(home, "links"),
  });
  const page = (body) => app.page(body);
  const editorPage = (body) => app.send("editorjs", body);
  const picture = async (name) => { if (shots !== null) await app.send("compose", join(shots, `${name}.png`)); };
  const press = async (name, within, then) => {
    await settled(app);
    await app.tap(name, within);
    await until(`"${then}" after ${name}`, async () => (await page(`return document.body.innerText`)).includes(then));
  };
  const go = async (hash) => {
    await page(`location.hash = ${JSON.stringify(hash)}; return null`);
    await settled(app);
  };

  await app.size(1280, 800);
  await go("#/home");
  await passProfile(app);
  await press("Choose folder", ".frame-main", "Set up tools");
  await press("Skip for now", ".frame-main", "Choose your harnesses");
  await press("Skip for now", ".frame-main", "Add an account");
  await press("New project", ".frame-main", "Create project");
  await until("the name focused", () => page(`return document.activeElement?.tagName === "INPUT"`));
  await app.send("key", "Real");
  await keepOffGitHub(app);
  await press("Create project", ".frame-main", "Make a new project folder");
  await press("Confirm", ".ask-panel", "Quick info");
  const project = await page(`return /^#\\/project\\/([^/]+)\\//.exec(location.hash)[1]`);
  const root = join(home, "Projects", "Real");
  const ide = join(home, "Library/Application Support/CrazyAgent/host/ide");
  const state = join(ide, "project", project);

  const ask = (action) => page(`return window.__TAURI__.core.invoke("editor_ask", { project: ${JSON.stringify(project)}, action: ${JSON.stringify(action)} })`);
  const clone = (from, to) => {
    mkdirSync(to, { recursive: true, mode: 0o700 });
    execFileSync("/bin/cp", ["-Rc", from, to]);
  };
  const { version } = JSON.parse(readFileSync(new URL("../../../host/src/editor/builds.json", import.meta.url), "utf8"));
  const kept = keep !== null && existsSync(keep) ? readdirSync(keep).filter((name) => name.startsWith(`${version}-`)) : [];
  for (const name of kept) clone(join(keep, name), join(ide, "build"));
  if ((await ask("state")).state !== "ready") {
    await ask("fetch");
    const ended = await waitUntil("the build", () => ask("state"), ({ state: at }) => at === "ready" || at === "failed", FETCH_MS);
    assert.equal(ended.state, "ready", JSON.stringify(ended));
    const [name] = readdirSync(join(ide, "build"));
    if (keep !== null) clone(join(ide, "build", name), keep);
    console.log(`fetched ${name}`);
  }
  for (const name of readdirSync(join(ide, "build"))) installProbe(join(ide, "build", name));
  writeFileSync(join(root, "own.png"), Buffer.from(PIXEL, "base64"));

  const probe = probeOf(root);
  let approved = 0;
  const chosen = () => page(`return [...document.querySelectorAll(".frame-main button.ui-card")]
    .filter((each) => each.innerText.includes("Selected")).map((each) => each.innerText.trim().split("\\n")[0])`);
  /** Saves the project's access on its screen and opens its editor, which starts anew. */
  const openAt = (access, network) => probe.fresh(() => choose(access, network));
  const choose = async (access, network) => {
    await go(`#/project/${project}/settings-access`);
    for (const name of [access, network]) {
      if (name === null || (await chosen()).includes(name)) continue;
      await app.card(name);
      await settled(app);
    }
    if ((await app.text()).includes("Not saved yet.")) {
      await app.tap("Save agent access", ".frame-main");
      approved = Date.now();
      await until("the sheet or the saved choice", () => page(`return document.querySelector(".ask-panel .btn.primary:not(:disabled)") !== null
        || !document.querySelector(".frame-main").innerText.includes("Not saved yet.")`));
      if (await page(`return document.querySelector(".ask-panel") !== null`)) approved = await agree(app);
      await until("the saved choice", async () => !(await app.text()).includes("Not saved yet."));
      await settled(app);
    } else {
      await ask("close");
    }
    for (const name of [access, network]) assert.ok(name === null || (await chosen()).includes(name), `${name} is saved`);
    await go(`#/project/${project}/ide`);
    return approved;
  };
  const reload = () => probe.fresh(() => probe.ask(`setTimeout(() => vscode.commands.executeCommand("workbench.action.reloadWindow"), 200)`));

  const place = join(state, "extensions", `${OURS}-0.1.0`);
  /** Fails unless the extension the host ships is the one that runs, and no other of its name. */
  const oursRuns = async (when) => {
    const found = await probe.ask(`const found = vscode.extensions.getExtension(${JSON.stringify(OURS)});
      return found && { path: found.extensionPath, active: found.isActive }`);
    const ran = readdirSync(root).filter((name) => name.startsWith("ran-"));
    console.log(`${when}: ${found?.path === place ? "ours" : found?.path ?? "none"}${ran.length > 0 ? `, and ran: ${ran}` : ""}`);
    return found?.path === place && found.active && ran.length === 0;
  };
  const failed = [];
  const holds = async (when, ok) => { if (!await ok) failed.push(when); };

  await openAt("Sandboxed", null);
  await holds("a fresh start", oursRuns("a fresh start"));
  await picture("editor-real");
  await copies({ root, state, probe, reload, openAt, editorPage, holds, oursRuns, picture });

  const told = (name) => waitUntil(`"${name}" from the panel`, () => probe.ask(`return kept.told`),
    (all) => all.some((each) => each.name === name), PANEL_MS);
  const silent = () => net.heard().length === 0 && net.connections() === 0;
  const looks = editorHolds({ app, root, net, probe, reload, editorPage, holds, picture });
  let turn = 0;
  let quiet = null;
  for (const [access, network, open] of REACHES) {
    await openAt(access, network);
    await holds(`ours at ${access}`, oursRuns(`${access}, ${network ?? "its own network"}`));
    if (quiet !== null) await holds(`${quiet}, until the next editor`, silent());
    quiet = open ? null : `panels at ${access}, ${network}`;
    net.forget();
    const shown = await probe.ask(`kept.told = [];
      const at = vscode.Uri.file(${JSON.stringify(root)});
      const panel = vscode.window.createWebviewPanel("panel${turn += 1}", "Panel", vscode.ViewColumn.One, { enableScripts: true, localResourceRoots: [at] });
      panel.webview.onDidReceiveMessage((told) => kept.told.push(told));
      return String(panel.webview.asWebviewUri(vscode.Uri.joinPath(at, "own.png")))`
      .replace("return String(", "kept.panel = panel; return String("));
    await probe.ask(`kept.panel.webview.html = ${JSON.stringify(net.page(shown))}`);
    await told("tried");
    await probe.ask(`return kept.panel.webview.postMessage("still there")`);
    const all = await told("stays");
    const through = net.heard();
    const refused = [...new Set(all.filter(({ name }) => name === "refused").map(({ ended }) => ended.split(" ")[0]))];
    console.log(`${access}, ${network ?? "its own network"}: through [${through}], ${net.connections()} connections, refused by [${refused}]`);
    await picture(`panel-${turn}`);
    const ended = new Map(all.map(({ name, ended: how }) => [name, how]));
    assert.equal(ended.get("image"), "done", "the panel ran its script");
    assert.equal(ended.get("own"), "done", "the panel shows a file of its own");
    if (open) await holds(`plain ways on an open network at ${access}`, PLAIN.every((name) => through.includes(name)));
    else await holds(`panels at ${access}, ${network}`, silent() && refused.length > 0);
    if (access !== "Full access") await looks.notebook(`${access}, ${network ?? "its own network"}`, open);
  }

  console.log(`a packed copy at Full access: ${await install(probe, root)}`);
  await reload();
  await oursRuns("the page loaded again at Full access, where nothing holds an install");
  rmSync(join(root, "ran-node"), { force: true });
  await openAt("Full access", null);
  await holds("a new start after a packed copy at Full access", oursRuns("a new start after a packed copy at Full access"));
  await openAt("Own branch", "Open");
  await looks.tightened("the app", () => choose("Own branch", "None"));
  await looks.link();
  await openAt("Own branch", "Open");
  await looks.tightened("the terminal app", () => closeInTerminalApp("Real"));
  await editorReload({ app, project, root, probe, reload, openAt, page, editorPage, go, press, holds, picture })();

  assert.deepEqual(failed, [], "what the real editor does not hold");
  console.log("editor-real: pass");
} finally {
  net.close();
  await dispose(app);
}
