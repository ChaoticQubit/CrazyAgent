import { failure } from "./editor-words.js";
import { isCovered, screenHeight } from "./terminal-box.js";

const BOX = '[data-plugin="ide-ui"] section.editor-box';
const PROJECT_PAGE = /^#\/project\/[^/?]+\/ide(?:$|[/?])/u;
const FOLLOW_MS = 250;
const POLL_MS = 1000;
const TOUCH_MS = 60_000;
const MEGABYTE = 1024 * 1024;

/** The line and the bar shown while the editor is on its way. Input: the host's state reply.
 * Output: `line`, with `value` and `max` when the amount done is known. */
function progress(state) {
  if (state.state === "verifying") return { line: "Checking the download." };
  const { bytes, total } = state;
  if (!(total > 0)) return { line: "Downloading the editor." };
  const [done, of] = [bytes, total].map((amount) => Math.round(amount / MEGABYTE));
  return { line: `Downloading the editor: ${done} of ${of} MB.`, value: bytes, max: total };
}

/** The status and the empty screen the editor view is laid over. Inputs: the document, the box
 * and what the retry button does. */
function chrome(document, box, retry) {
  const make = (tag, className) => {
    const node = document.createElement(tag);
    node.className = className;
    return node;
  };
  const status = make("div", "editor-status");
  status.setAttribute("role", "status");
  const line = make("p", "editor-line");
  const bar = make("progress", "editor-progress");
  bar.setAttribute("aria-label", "Editor progress");
  const again = make("button", "btn");
  again.setAttribute("type", "button");
  again.textContent = "Try again";
  again.addEventListener("click", (event) => {
    if (event.isTrusted === true) retry();
  });
  status.append(line, bar, again);
  const screen = make("div", "editor-screen");
  screen.setAttribute("role", "group");
  screen.setAttribute("aria-label", "Editor");
  box.append(status, screen);
  return { box, status, line, bar, again, screen };
}

/** Fills the status. Inputs: the parts and `line`, `busy` for a bar, `value` and `max` when
 * the bar has an amount, `retry` for the button; null hides the status. */
function say(parts, told) {
  parts.status.hidden = told === null;
  parts.line.textContent = told?.line ?? "";
  parts.bar.hidden = told?.busy !== true;
  for (const name of ["value", "max"]) {
    if (told?.[name] === undefined) parts.bar.removeAttribute(name);
    else parts.bar.setAttribute(name, told[name]);
  }
  parts.again.hidden = told?.retry !== true;
}

/** Shows a project's editor in the box of its IDE tab: it downloads and starts it with no
 * press, keeps the native view over the box, hides it under anything else and when the tab is
 * left, and says why when it cannot be shown. Inputs: the window, its document and the
 * shell's `invoke`. */
export function createEditorBox({ window, document, invoke }) {
  let visit = null;
  let parts = null;
  let queued = false;

  const current = (at) => at === visit;
  const pause = () => new Promise((done) => window.setTimeout(done, POLL_MS));
  const ask = (at, action) => invoke("editor_ask", { project: at.project, action });

  function fail(at, code) {
    if (!current(at)) return;
    if (at.open) invoke("editor_leave").catch(() => {});
    at.open = false;
    at.busy = false;
    const { line, retry } = failure(code);
    say(at.parts, { line, retry });
  }

  /** Waits for the build, fetching it when it is absent, or when it failed and the owner
   * asked to try again. Output: whether it is ready. */
  async function built(at, retried) {
    let again = retried;
    let fetched = false;
    let state = await ask(at, "state");
    while (current(at)) {
      if (state.state === "ready") return true;
      if ((state.state === "missing" && !fetched) || (state.state === "failed" && again)) {
        fetched = true;
        again = false;
        state = await ask(at, "fetch");
        continue;
      }
      if (state.state === "failed") return fail(at, state.code) ?? false;
      if (state.state === "missing") return fail(at, "editor_build_missing") ?? false;
      say(at.parts, { ...progress(state), busy: true });
      await pause();
      if (current(at)) state = await ask(at, "state");
    }
    return false;
  }

  async function open(at, retried = false) {
    at.busy = true;
    at.open = false;
    at.placed = "";
    say(at.parts, { line: "Opening the editor.", busy: true });
    try {
      if (!(await built(at, retried)) || !current(at)) return;
      say(at.parts, { line: "Starting the editor. This can take a minute and a half.", busy: true });
      await invoke("editor_open", { project: at.project });
    } catch (code) {
      fail(at, String(code));
      return;
    }
    if (!current(at)) return;
    at.busy = false;
    at.open = true;
    say(at.parts, null);
    soon();
  }

  /** Sends the box's place when it changed, one call at a time. */
  async function place(at) {
    if (!at.open || at.sending) return;
    const { left, top, width, height } = at.parts.screen.getBoundingClientRect();
    const sent = {
      project: at.project,
      rect: [left, top, width, height],
      viewport: window.innerHeight,
      covered: document.hidden === true || isCovered(document, at.parts.screen),
    };
    const text = JSON.stringify(sent);
    if (text === at.placed) return;
    at.placed = text;
    at.sending = true;
    try {
      await invoke("editor_place", sent);
    } catch (code) {
      at.sending = false;
      if (!current(at)) return;
      if (code === "editor_view_missing") open(at);
      else fail(at, String(code));
      return;
    }
    at.sending = false;
    soon();
  }

  function fit() {
    const scrolled = document.querySelector(".frame-main")?.scrollTop ?? 0;
    const top = parts.screen.getBoundingClientRect().top + scrolled;
    const height = `${screenHeight(window.innerHeight, top)}px`;
    if (parts.screen.style.height !== height) parts.screen.style.height = height;
  }

  function sync() {
    queued = false;
    const box = document.querySelector(BOX);
    const shown = box !== null && box.isConnected && PROJECT_PAGE.test(window.location.hash);
    const project = shown ? box.getAttribute("data-run") : "";
    if (visit !== null && (project !== visit.project || box !== visit.parts.box)) {
      visit = null;
      invoke("editor_leave").catch(() => {});
    }
    if (project === "" || project === null) return;
    if (parts === null || parts.box !== box) {
      parts = chrome(document, box, () => {
        if (visit !== null && !visit.busy) open(visit, true);
      });
    }
    if (visit === null) {
      visit = { project, parts, open: false, busy: false, sending: false, placed: "" };
      open(visit);
    }
    fit();
    place(visit);
  }

  function soon() {
    if (queued) return;
    queued = true;
    window.requestAnimationFrame(sync);
  }

  async function touch() {
    const at = visit;
    if (at === null || !at.open) return;
    const reply = await ask(at, "touch").catch(() => null);
    if (current(at) && reply !== null && reply.running !== true) open(at);
  }

  new window.MutationObserver(soon).observe(document.body, { subtree: true, childList: true, attributes: true });
  for (const name of ["resize", "hashchange", "transitionend", "toggle", "scroll", "visibilitychange"]) {
    window.addEventListener(name, soon, true);
  }
  window.setInterval(soon, FOLLOW_MS);
  window.setInterval(touch, TOUCH_MS);
  soon();
}
