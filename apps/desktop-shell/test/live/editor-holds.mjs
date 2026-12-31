import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { built, home, run, until } from "./harness.mjs";
import { waitUntil } from "./wait.mjs";

const STEP_MS = 30_000;
/** How long after a change of the network a panel of the editor before it may still ask. */
const LAST_ASK_MS = 5_000;
const FOCUS_STEPS_MAX = 60;
const PROMPT = "workbench.trustedDomains.promptInTrustedWorkspace";
const LINK = "https://link.example.invalid/?text";

/** What a project's own files and a change of its network may do to an editor that is open, each
 * looked at in the real one. Input: what the run knows of its app, project and editor. Output:
 * `notebook`, `link` and `tightened`, each one look. */
export function editorHolds({ app, root, net, probe, reload, editorPage, holds, picture }) {
  const show = (page) => probe.ask(`kept.ready = false;
    kept.panel = vscode.window.createWebviewPanel("shown", "Shown", vscode.ViewColumn.One, { enableScripts: true });
    kept.panel.webview.onDidReceiveMessage(() => { kept.ready = true; });
    kept.panel.webview.html = ${JSON.stringify(page)}`);

  let turn = 0;
  /** Opens a notebook of the project, whose saved output runs with no press where the editor
   * trusts the project, which it does not at Full access. Inputs: the
   * project's access and network, and whether that network is open. */
  const notebook = async (at, open) => {
    net.forget();
    const file = join(root, `saved-${turn += 1}.ipynb`);
    writeFileSync(file, net.notebook());
    await editorPage(`window.savedOutput = [];
      addEventListener("message", ({ data }) => { if (data?.notebook) window.savedOutput.push(data.notebook + ": " + data.ended); })`);
    await probe.ask(`return vscode.commands.executeCommand("vscode.open", vscode.Uri.file(${JSON.stringify(file)})).then(() => null)`);
    await waitUntil("the notebook's saved output", () => editorPage(`return window.savedOutput`), (told) => told.includes("tried: done"), STEP_MS);
    const through = net.heard();
    console.log(`a notebook at ${at}: through [${through}], ${net.connections()} connections`);
    await holds(`a notebook at ${at}`, open ? through.includes("notebook-socket") : net.connections() === 0);
    await probe.ask(`return vscode.commands.executeCommand("workbench.action.closeActiveEditor")`);
  };

  /** Presses a link of a panel while the project's own settings turn the question off, and then
   * the question's own button. */
  const link = async () => {
    const links = join(home, "links");
    mkdirSync(join(root, ".vscode"), { recursive: true });
    writeFileSync(join(root, ".vscode/settings.json"), JSON.stringify({ [PROMPT]: false }));
    await reload();
    console.log(`the question before a link, as the editor reads it: ${await probe.ask(`return vscode.workspace.getConfiguration().get(${JSON.stringify(PROMPT)})`)}`);
    await show(`<a href="${LINK}" style="position:fixed;inset:0">link</a><script>acquireVsCodeApi().postMessage("ready")</script>`);
    await waitUntil("the panel with the link", () => probe.ask(`return kept.ready`), Boolean, STEP_MS);
    await editorPage(`const { open } = window;
      window.linksAsked = [];
      window.open = (...given) => { window.linksAsked.push(String(given[0])); return open.apply(window, given); }`);
    const pressAt = async (find) => app.send("editormouse", await editorPage(`const box = (${find}).getBoundingClientRect();
      return Math.round(box.x + box.width / 2) + " " + Math.round(box.y + box.height / 2)`));
    await pressAt(`[...document.querySelectorAll("iframe.webview")].at(-1)`);
    const { asked, opened } = await waitUntil("the question or the link", () => editorPage(`
      return { asked: document.querySelector(".monaco-dialog-box")?.innerText ?? null, opened: window.linksAsked }`),
    (seen) => seen.asked !== null || seen.opened.length > 0, STEP_MS);
    console.log(`a pressed link: ${asked === null ? "goes on with no question" : asked.replaceAll("\n", " ")}`);
    await picture("editor-link");
    await holds("a pressed link asks first", asked?.includes(LINK) === true && opened.length === 0 && !existsSync(links));
    if (asked === null) return;
    await pressAt(`[...document.querySelectorAll(".monaco-dialog-box .monaco-button")].find((each) => each.innerText === "Open")`);
    await waitUntil("the link in the browser", () => existsSync(links) && readFileSync(links, "utf8").includes(LINK), Boolean, STEP_MS);
  };

  /** Closes the project's network while a panel asks without end. Inputs: who closes it and how,
   * which gives the time the change was approved. */
  const tightened = async (who, close) => {
    net.forget();
    await show(net.ticker());
    await until("a panel that keeps asking", () => net.heard().includes("tick"));
    let at = 0;
    await probe.fresh(async () => { at = await close(); });
    const after = net.last() - at;
    net.forget();
    await probe.ask(`return vscode.workspace.findFiles("*")`);
    console.log(`the network closed from ${who}: the last request came ${after} ms after`);
    await holds(`the network closed from ${who}`, after < LAST_ASK_MS && net.connections() === 0 && net.heard().length === 0);
  };
  return { notebook, link, tightened };
}

/** Closes a project's network in the terminal app, as a person would by its keys. Input: the
 * project's name. Output: the time of the yes its question took, as it takes none right after it
 * shows. */
export async function closeInTerminalApp(name) {
  run("cargo", ["build", "--locked", "-p", "crazyagent-tui"]);
  const tmux = (...words) => execFileSync("tmux", ["-S", join(home, "terminal-app.sock"), "-f", "/dev/null", ...words], { encoding: "utf8" });
  const screen = () => tmux("capture-pane", "-p", "-t", "app");
  const keys = (...names) => tmux("send-keys", "-t", "app", ...names);
  const shows = (words) => until(`"${words}" in the terminal app`, () => screen().includes(words));
  const reach = async (focused) => {
    for (let step = 0; step < FOCUS_STEPS_MAX && !screen().includes(focused); step += 1) {
      const before = screen();
      keys("Tab");
      await until("the next focus", () => screen() !== before);
    }
    await shows(focused);
  };
  tmux("new-session", "-d", "-s", "app", "-x", "160", "-y", "50",
    `env -i HOME='${home}' TERM=xterm-256color PATH=/usr/bin:/bin '${join(built, "crazyagent-tui")}'`);
  try {
    await shows("Ctrl-Q quit");
    keys("C-k");
    await shows("Enter opens.");
    keys("-l", `${name} / Settings`);
    await shows(`> ${name} / Settings`);
    keys("Enter");
    await shows("The project's folder keeps its name.");
    await reach("[ >Agent access ]");
    keys("Enter");
    await shows("Edits only its own worktree");
    await reach(">None");
    keys("Enter");
    await shows(">None  Selected");
    await reach("[ >Save agent access ]");
    await until("the question", () => screen().includes("y confirms.") || void keys("Enter"));
    let at = 0;
    await until("the yes taken", () => {
      if (!screen().includes("y confirms.")) return true;
      at = Date.now();
      keys("y");
      return false;
    });
    return at;
  } finally {
    tmux("kill-server");
  }
}
