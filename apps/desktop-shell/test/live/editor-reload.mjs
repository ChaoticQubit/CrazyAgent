import assert from "node:assert/strict";
import { existsSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { basename, join } from "node:path";
import { probeOf } from "./editor-probe.mjs";
import { agree, alive, home, keepOffGitHub, offer, settled, until } from "./harness.mjs";
import { addClaudeAccount, closeNetwork, standIn } from "./stand-in.mjs";
import { waitUntil } from "./wait.mjs";

const TASK = "say hi";
const LOST = "This editor is not connected to CrazyAgent";
const CHANGED = "written in the agent's copy";
const SHOWN_MS = 40_000;
/** The longest an old window's extension host, and then its shells, may outlive a reload. */
const LEFT_MS = 90_000;
/** What an old window's shell may take to end, well under the lease that ends it anyway. */
const SHELL_MS = 15_000;
const KEY_BYTES = 32;
/** Where the app's web views keep what their pages store. */
const STORE = join(home, "Library/WebKit");
const AGAIN = `setTimeout(() => vscode.commands.executeCommand("workbench.action.reloadWindow"), 200)`;
const SESSION = /[0-9a-f]{64}/u;
const CLAUDE = ["/opt/homebrew/bin/claude", "/usr/local/bin/claude"].find((path) => existsSync(path));

/** Loads the editor's window again in the real app and holds that what CrazyAgent adds still
 * answers: the agents list, a change of an agent's copy and a terminal. It does so after Reload
 * Window, after the page loads itself again, after a new start of the server, and with a second
 * project's editor open beside the one that shows an agent's copy. It holds that the page keeps
 * the session sealed, that neither the editor's sandbox nor a terminal reaches where, that a
 * panel gets no key to it, and that the terminals and tasks of the window before end at once.
 * It starts the installed Claude Code against a stand-in on this computer. Inputs: the running
 * app, the project's id and folder, its probe, and the run's own ways to do things. Output:
 * what does all of it and leaves both editors open. */
export function editorReload({ app, project, root, probe, reload, openAt, page, editorPage, go, press, holds, picture }) {
  assert.ok(CLAUDE, "Claude Code is not installed here");
  const host = join(home, "Library/Application Support/CrazyAgent/host");

  /** Starts an agent in the project and leaves a change in its copy. */
  const agent = async (model) => {
    offer("claude", CLAUDE);
    await addClaudeAccount({ app, go, press, settled, until }, host, model.url);
    await closeNetwork({ agree, app, go, settled, until }, project);
    await go(`#/project/${project}/agents`);
    const field = `document.querySelector(".frame-main textarea:not(.terminal-box *)")`;
    await until("the task's field", () => page(`return ${field} !== null`));
    await page(`${field}.focus(); ${field}.select(); return null`);
    await app.send("key", TASK);
    await settled(app);
    await app.tap("Start agent", ".frame-main");
    const copies = join(root, ".crazyagent/worktrees");
    const copy = await until("the agent's copy", () => existsSync(copies) && readdirSync(copies).find((name) => existsSync(join(copies, name, ".git"))));
    writeFileSync(join(copies, copy, "changed.txt"), `${CHANGED}\n`);
  };

  const slowly = (what, read) => waitUntil(what, read, Boolean, SHOWN_MS).catch(() => null);
  const says = (words) => editorPage(`return document.body.innerText.includes(${JSON.stringify(words)})`);

  let shells = 0;
  /** Opens a terminal of CrazyAgent and has its shell leave its process, and whether it can
   * list the folder where the app's web views store what they keep. Input: whose probe. */
  const shell = async (from) => {
    const mark = `${basename(home)}-shell-${(shells += 1)}`;
    const line = `ls '${STORE}' >/dev/null 2>&1 && S=open || S=shut; echo "$$ $S" > "$TMPDIR/${mark}"`;
    await from.ask(`const opened = new Promise((done) => {
        const heard = vscode.window.onDidOpenTerminal((terminal) => {
          if (terminal.name !== "Sandboxed") return;
          heard.dispose();
          done(terminal);
        });
      });
      await vscode.commands.executeCommand("crazyagent.terminal.sandboxed");
      (await opened).sendText(${JSON.stringify(line)})`);
    const folders = () => readdirSync("/private/tmp").filter((name) => name.startsWith("ca-"));
    const said = await slowly("the shell's answer", () => {
      const path = folders().map((name) => join("/private/tmp", name, mark)).find((each) => existsSync(each));
      return path && readFileSync(path, "utf8").trim();
    });
    if (said === null) return null;
    const [pid, reach] = said.split(" ");
    await holds("a terminal is kept off the web views' store", reach === "shut");
    return Number(pid);
  };

  /** Notes unless the agents list, a change of the agent's copy and a terminal answer. Output:
   * the shell's process. */
  const answers = async (when) => {
    await probe.ask(`await vscode.commands.executeCommand("crazyagent.agents.focus")`);
    const agents = await slowly("the agent in the list", () => says(TASK));
    await probe.ask(`await vscode.commands.executeCommand("workbench.action.closeAllEditors");
      await vscode.commands.executeCommand("workbench.view.scm")`);
    const at = await slowly("the change in the list", () => editorPage(`
      const row = [...document.querySelectorAll(".monaco-list-row")].find((each) => each.innerText.includes("changed.txt"));
      const box = row?.getBoundingClientRect();
      return box ? Math.round(box.x + box.width / 3) + " " + Math.round(box.y + box.height / 2) : null`));
    if (at !== null) await app.send("editormouse", at);
    const change = at !== null && await slowly("the change's text", () => probe.ask(`
      return vscode.workspace.textDocuments.some((each) => each.uri.scheme.startsWith("crazyagent-") && each.getText().includes(${JSON.stringify(CHANGED)}))`));
    const pid = await shell(probe);
    const lost = await says(LOST);
    console.log(`${when}: ${lost ? "says it is not connected" : "connected"}, agents ${Boolean(agents)}, change ${Boolean(change)}, terminal ${pid !== null}`);
    await holds(when, !lost && Boolean(agents) && Boolean(change) && pid !== null);
    return pid;
  };

  /** Holds that the page keeps its session sealed, that the page itself gets the key, and that
   * the editor's sandbox does not reach the store. Output: where the page gets the key. */
  const sealed = async () => {
    const kept = await slowly("the session in the page's storage", () => editorPage(`return localStorage.getItem("secrets.provider")`));
    const path = await editorPage(`return /vscode-secret-key-path=([^;]+)/.exec(document.cookie)?.[1] ?? null`);
    const key = path && await editorPage(`
      const got = await fetch(${JSON.stringify(path)}, { method: "POST" });
      return (await got.arrayBuffer()).byteLength`);
    const store = await probe.ask(`try { return require("node:fs").readdirSync(${JSON.stringify(STORE)}).length } catch (error) { return error.code }`);
    const texts = kept === null ? [] : [kept, Buffer.from(kept, "base64").toString("latin1")];
    const plain = texts.some((text) => SESSION.test(text) || text.includes("crazyagent"));
    console.log(`the page keeps ${kept?.length ?? 0} characters, ${plain ? "readable" : "sealed"}, with a key of ${key} bytes; the sandbox reads the store: ${store}`);
    await holds("the session is sealed and its store out of the sandbox's reach", kept !== null && !plain && key === KEY_BYTES && existsSync(STORE) && store === "EPERM");
    return path;
  };

  /** Holds that a panel on an open network gets no key: the editor's own worker for panels
   * refuses, or the panel may not read what came. Input: where the page gets the key. */
  const panelGetsNoKey = async (path) => {
    const port = await editorPage(`return location.port`);
    const script = `const vscode = acquireVsCodeApi(); (async () => { const said = [];
      for (const [host, mode] of [["127.0.0.1", "cors"], ["127.0.0.1", "no-cors"], ["localhost", "cors"], ["localhost", "no-cors"]]) {
        try { const got = await fetch("http://" + host + ":${port}${path}", { method: "POST", credentials: "include", mode }); said.push(got.status + " " + (await got.arrayBuffer()).byteLength); }
        catch (error) { said.push(error.name); }
      } vscode.postMessage(said); })();`;
    await probe.ask(`kept.keys = null;
      const panel = vscode.window.createWebviewPanel("keys", "Keys", vscode.ViewColumn.One, { enableScripts: true });
      panel.webview.onDidReceiveMessage((said) => { kept.keys = said; });
      panel.webview.html = ${JSON.stringify(`<script>${script}</script>`)}`);
    const got = await slowly("the panel's answer", () => probe.ask(`return kept.keys`));
    console.log(`a panel that asks for the page's key gets [${got?.join(", ")}]`);
    await holds("a panel gets no key", got !== null && got.every((each) => each === "TypeError" || each === "0 0" || each.startsWith("405 ")));
  };

  const gone = (pid, from) => waitUntil(`process ${pid} to end`, () => !alive(pid), Boolean, LEFT_MS)
    .then(() => Date.now() - from, () => null);

  /** Starts a shell of the editor's own server and a task in it. Output: their process ids. */
  const plain = async () => {
    await probe.ask(`vscode.window.createTerminal({ name: "plain", shellPath: "/bin/sh" }).sendText("sleep 900");
      await vscode.tasks.executeTask(new vscode.Task({ type: "shell" }, vscode.TaskScope.Workspace, "held", "live", new vscode.ShellExecution("sleep 900")))`);
    const pids = () => probe.ask(`return Promise.all(vscode.window.terminals.filter(({ name }) => name === "plain" || name.includes("held"))
      .map(({ processId }) => processId))`);
    return waitUntil("a shell and a task", pids, (all) => all.length === 2 && all.every((pid) => pid > 1), LEFT_MS);
  };

  /** Makes a second project, before an account has its page offer research. Output: its id. */
  const another = async () => {
    await go("#/home");
    await press("New project", ".frame-main", "Create project");
    await until("the name focused", () => page(`return document.activeElement?.tagName === "INPUT"`));
    await app.send("key", "Second");
    await keepOffGitHub(app);
    await press("Create project", ".frame-main", "Make a new project folder");
    await until("the sheet to take a press", () => page(`return document.querySelector(".ask-panel .btn.primary:not(:disabled)") !== null`));
    await press("Confirm", ".ask-panel", "Quick info");
    return page(`return /^#\\/project\\/([^/]+)\\//.exec(location.hash)[1]`);
  };

  /** Opens the second project's editor beside the first's and loads each window again. Input:
   * its id. */
  const beside = async (other) => {
    const second = probeOf(join(home, "Projects", "Second"));
    await second.fresh(() => go(`#/project/${other}/ide`));
    await second.fresh(() => second.ask(AGAIN));
    await second.ask(`await vscode.commands.executeCommand("crazyagent.agents.focus")`);
    const empty = await slowly("the second project's empty list", () => says("No agents yet."));
    const pid = await shell(second);
    const lost = await says(LOST);
    console.log(`a second editor after a reload: ${lost ? "says it is not connected" : "connected"}, agents ${Boolean(empty)}, terminal ${pid !== null}`);
    await holds("a second editor after a reload", !lost && Boolean(empty) && pid !== null);
    await go(`#/project/${project}/ide`);
    await answers("the first editor, beside the second");
    await reload();
    await answers("the first editor after a reload, beside the second");
  };

  return async () => {
    const model = await standIn();
    try {
      const other = await another();
      await agent(model);
      await openAt("Own branch", "None");
      const old = await answers("before a reload");
      await sealed();
      const window = await probe.ask(`return process.pid`);
      const shells = await plain();
      const from = Date.now();
      await reload();
      const ends = old === null ? null : await Promise.all([gone(window, from), gone(old, from)]);
      console.log(`the window before was gone ${ends?.[0]} ms and its shell ${ends?.[1]} ms after the reload began`);
      await holds("the window before and its shell end", ends !== null && ends[0] !== null && ends[1] !== null && ends[1] < SHELL_MS);
      const left = await Promise.all(shells.map((pid) => gone(pid, from)));
      console.log(`a shell and a task of the editor's own ended [${left.join(", ")}] ms after the reload began`);
      await holds("a shell and a task of the window before end", left.length === 2 && left.every((ms) => ms !== null && ms < SHELL_MS));
      await answers("after Reload Window");
      await picture("editor-reloaded");
      await probe.fresh(() => editorPage(`setTimeout(() => location.reload(), 200); return null`));
      await answers("after the page loaded again by itself");
      await openAt("Own branch", "Open");
      await answers("after a new start of the server");
      await reload();
      await answers("after a reload of the new start");
      await panelGetsNoKey(await sealed());
      await beside(other);
    } finally {
      model.close();
    }
  };
}
