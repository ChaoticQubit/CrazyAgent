import { failure } from "./editor-words.js";
import { commandForAction, unrun } from "./terminals.js";

const RUN_PAGE = "project-ui";
const RUN = /^editor:run:(.+)$/u;
/** The pages whose presses may show a file: each draws the file's path just before the button. */
const SHOW_PAGES = Object.freeze(["changes-ui", "github-ui"]);
const SHOW = /^editor:show:([A-Za-z0-9_.-]{1,128}):(0|[1-9][0-9]{0,8})$/u;
/** A path that can be read on screen: no control, format or line character. */
const PATH = /^[^\p{Cc}\p{Cf}\p{Cs}\p{Zl}\p{Zp}]{1,1024}$/u;
/** How often an editor that is not listening yet is asked, and the pause between. */
const TRIES_MAX = 12;
const PAUSE_MS = 1000;

const WAITING = "The command runs once the editor is open.";
const NOT_RUN = "The command was not run in the editor.";
const ELSEWHERE = "Run it in the Terminals tab";
const TYPED = "Typed into a new terminal in the editor.";
const YOURS = " Press Enter there.";
const UNSHOWN = "The file was not shown.";
const UNSURE = "The command may not have run. Look at the editor's terminals before you try again.";
const NOTHING = "The command could not be run in the editor, so nothing ran.";
const EDITOR_REFUSED = Object.freeze({
  editor_not_listening: "The editor did not answer, so nothing ran.",
  editor_unanswered: "The editor did not show the terminal, so nothing ran.",
  editor_not_shown: "The editor could not show the terminal, so nothing ran.",
  editor_asks_full: "The editor is still busy, so nothing ran. Try again in a moment.",
  editor_not_open: "The editor closed, so nothing ran.",
});
/** A code of the link to the host, after which the host may have done what was asked. */
const LOST = /^(?:host_|exchange_)/u;

/** The words for a run that failed. Input: the refusal's code. */
function why(code) {
  if (Object.hasOwn(EDITOR_REFUSED, code)) return EDITOR_REFUSED[code];
  return unrun(code, LOST.test(code) ? UNSURE : NOTHING);
}

/** Serves the presses that need the project's editor: it opens the editor's tab, waits until
 * the editor shows, and only then asks. Inputs: the shell's `invoke`, the editor box and the
 * timers. Output: `press`, which takes the plugin that drew the button, the action id, the
 * button and the page's `ask`, `go` and `terminals`, and says whether the press is done with. */
export function createEditorAsks({ invoke, box, timers }) {
  let round = 0;

  const ask = (project, action) => invoke("editor_ask", { project, action });
  const pause = () => new Promise((done) => timers.setTimeout(done, PAUSE_MS));

  /** Asks until the editor's side listens. Inputs: the project, the action and whether the
   * press still stands. Output: the host's answer; it throws the refusal's code. */
  async function listened(project, action, current) {
    for (let tries = 1; ; tries += 1) {
      try {
        return await ask(project, action);
      } catch (code) {
        if (code !== "editor_not_listening" || tries === TRIES_MAX || !current()) throw code;
        await pause();
      }
    }
  }

  /** Opens the editor's tab and waits. Output: how it went, none for a press that a later
   * one replaced. */
  async function opened(project, waiting, page, mine) {
    box.tell(project, waiting);
    page.go(`#/project/${project}/ide`);
    const at = await box.until(project);
    return mine === round ? at : null;
  }

  async function run({ project, version, line }, page) {
    const mine = ++round;
    const elsewhere = {
      label: ELSEWHERE,
      run: () => page.terminals?.run(RUN_PAGE, `term:run:${project}:${version}:${line}`, {
        ask: page.ask,
        say: (words) => box.tell(project, words),
        go: (to) => page.go(`#/project/${to}/terminals`),
      }),
    };
    const at = await opened(project, WAITING, page, mine);
    if (at === null || at.left) return;
    if (at.code !== undefined) return box.tell(project, NOT_RUN, elsewhere);
    try {
      const plan = await ask(project, { plan: { version, line } });
      const answer = await page.ask({ kind: "run", ...plan, place: "editor", changed: false });
      if (answer.approve !== true) return box.tell(project, "");
      await listened(project, { run: { version, line, digest: plan.digest } }, () => mine === round);
      box.tell(project, plan.mode === "type_only" ? TYPED + YOURS : TYPED);
    } catch (error) {
      const code = String(error);
      box.tell(project, why(code), LOST.test(code) ? null : elsewhere);
    }
  }

  async function show(project, asked, page) {
    const mine = ++round;
    const at = await opened(project, "The file shows once the editor is open.", page, mine);
    if (at === null || at.left) return;
    if (at.code !== undefined) return box.tell(project, UNSHOWN);
    try {
      await listened(project, { reveal: asked }, () => mine === round);
      box.tell(project, "");
    } catch (code) {
      box.tell(project, failure(String(code)).line);
    }
  }

  return {
    press(plugin, id, button, page) {
      const file = SHOW_PAGES.includes(plugin) ? SHOW.exec(id) : null;
      if (file !== null) {
        const [, agent, line] = file;
        const path = button?.previousElementSibling?.textContent ?? "";
        const { route } = page;
        if (route.name === "project" && PATH.test(path)) {
          show(route.id, { agent: agent === "-" ? null : agent, path, line: Number(line) || null }, page);
        }
        return true;
      }
      const found = plugin === RUN_PAGE ? RUN.exec(id) : null;
      const command = found === null ? null : commandForAction(`term:run:${found[1]}`);
      if (command === null) return false;
      run(command, page);
      return true;
    },
  };
}
