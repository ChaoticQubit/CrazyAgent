import { createEditorPush } from "./editor-push.js";
import { failure } from "./editor-words.js";
import { isCovered, screenHeight } from "./terminal-box.js";

const BOX = '[data-plugin="ide-ui"] section.editor-box';
const PROJECT_PAGE = /^#\/project\/[^/?]+\/ide(?:$|[/?])/u;
const FOLLOW_MS = 250;
const POLL_MS = 1000;
const RECHECK_MS = 1000;
const SLOW_MS = 250;
const MEGABYTE = 1024 * 1024;
const RETRY = "Try again";
const STARTING = Object.freeze({ line: "Starting the editor. This can take a minute and a half.", busy: true });
const AWAY = "The editor is in its own window.";
const LOST = "The editor had to be loaded again. Look over the files you were in: text that was not saved may be gone.";

/** The line and the bar shown while the editor is on its way. Input: the host's state reply.
 * Output: `line`, with `value` and `max` when the amount done is known. */
function progress(state) {
  if (state.state === "verifying") return { line: "Checking the download." };
  const { bytes, total } = state;
  if (!(total > 0)) return { line: "Downloading the editor." };
  const [done, of] = [bytes, total].map((amount) => Math.round(amount / MEGABYTE));
  return { line: `Downloading the editor: ${done} of ${of} MB.`, value: bytes, max: total };
}

/** The status, the bar over the editor and the screen the editor view is laid over, which holds
 * a word and two buttons for while the editor is in a window of its own. Inputs: the document,
 * the box and what the buttons do: `retry`, `close` and `move`, told whether it is to be in its
 * own window. */
function chrome(document, box, { retry, close, move }) {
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
  const button = (className, text, run) => {
    const node = make("button", className);
    node.setAttribute("type", "button");
    node.textContent = text;
    node.addEventListener("click", (event) => {
      if (event.isTrusted === true) run();
    });
    return node;
  };
  const again = button("btn", RETRY, retry);
  const seats = make("div", "editor-seats");
  seats.hidden = true;
  status.append(line, bar, seats, again);
  const top = make("div", "editor-bar");
  const notice = make("p", "editor-line");
  notice.setAttribute("role", "status");
  const out = button("btn quiet", "Open in its own window", () => move(true));
  const shut = button("btn quiet", "Close editor", close);
  top.append(notice, out, shut);
  top.hidden = true;
  const screen = make("div", "editor-screen");
  screen.setAttribute("role", "group");
  screen.setAttribute("aria-label", "Editor");
  const asked = make("div", "editor-asked");
  asked.hidden = true;
  const away = make("div", "editor-away");
  const word = make("p", "editor-line");
  word.setAttribute("role", "status");
  const back = make("div", "editor-seats");
  back.append(button("btn", "Bring it forward", () => move(true)), button("btn quiet", "Show it here", () => move(false)));
  away.append(word, back);
  away.hidden = true;
  screen.append(away);
  box.append(status, asked, top, screen);
  return { box, status, line, bar, seats, again, asked, top, notice, out, shut, screen, away, word, button };
}

/** Says whether the editor is in a window of its own, in place of the editor itself. */
function stand(parts, apart) {
  if (parts.away.hidden !== apart) return;
  parts.away.hidden = !apart;
  parts.out.hidden = apart;
  parts.word.textContent = apart ? AWAY : "";
}

/** Fills the status. Inputs: the parts and `line`, `busy` for a bar, `value` and `max` when
 * the bar has an amount, `retry` for the button and `label` for its text; null hides the
 * status and shows the bar over the editor. */
function say(parts, told) {
  parts.status.hidden = told === null;
  parts.seats.hidden = true;
  parts.seats.textContent = "";
  parts.line.textContent = told?.line ?? "";
  parts.bar.hidden = told?.busy !== true;
  for (const name of ["value", "max"]) {
    if (told?.[name] === undefined) parts.bar.removeAttribute(name);
    else parts.bar.setAttribute(name, told[name]);
  }
  parts.again.hidden = told?.retry !== true;
  parts.again.textContent = told?.label ?? RETRY;
  parts.top.hidden = told !== null;
  if (told !== null) stand(parts, false);
}

/** Draws the words about something asked of the editor, with the button that offers another
 * way; none hides the part. */
function draw(document, parts, said) {
  parts.asked.hidden = said === null;
  parts.asked.textContent = "";
  if (said === null) return;
  const line = document.createElement("p");
  line.className = "editor-line";
  line.setAttribute("role", "status");
  line.textContent = said.words;
  parts.asked.append(line);
  if (said.offer !== null) parts.asked.append(parts.button("btn quiet", said.offer.label, said.offer.run));
}

/** Shows a project's editor in the box of its IDE tab: it downloads and starts it with no
 * press, keeps the native view over the box, hides it under anything else and when the tab is
 * left, moves it to a window of its own and back or closes it when the owner asks, goes to the
 * project's Changes page when the owner asks for that in the editor, asks the owner about a push
 * the editor wants, and says why when it cannot be shown. Inputs: the window, its document, the
 * shell's `invoke` and the frame's sheets as `asks`. Output: `until(project)`, which resolves to `{open: true}` once that
 * project's editor shows, `{code}` when it cannot, or `{left: true}` when the owner left or
 * another was waited for; and `tell(project, words, offer)`, which says words on that
 * project's tab, with `offer` as `{label, run}` for a button, until the tab is left. */
export function createEditorBox({ window, document, invoke, asks }) {
  let visit = null;
  let parts = null;
  let queued = false;
  let left = Promise.resolve();
  const loaded = new Set();
  const windows = new Set();
  const asking = new Set();
  let waiting = null;
  let said = null;

  function settle(project, result) {
    if (waiting?.project !== project) return;
    const { done } = waiting;
    waiting = null;
    done(result);
  }

  function until(project) {
    if (visit?.project === project && visit.open) return Promise.resolve({ open: true });
    if (waiting !== null) settle(waiting.project, { left: true });
    return new Promise((done) => {
      waiting = { project, done };
      soon();
    });
  }

  function tell(project, words, offer = null) {
    said = { project, words, offer };
    if (visit?.project === project) draw(document, visit.parts, said);
  }

  const pushes = createEditorPush({ invoke, asks, tell });
  const current = (at) => at === visit;
  const pause = () => new Promise((done) => window.setTimeout(done, POLL_MS));
  const ask = (at, action) => invoke("editor_ask", { project: at.project, action });

  /** Hides the native view. The next open waits for it, so that it cannot undo that one. */
  const leave = () => { left = invoke("editor_leave").catch(() => {}); };

  function fail(at, code) {
    if (!current(at)) return;
    if (at.open) leave();
    loaded.delete(at.project);
    at.open = false;
    at.busy = false;
    const { line, retry } = failure(code);
    say(at.parts, { line, retry });
    settle(at.project, { code });
    if (code === "editor_servers_full") offer(at);
  }

  /** Names the open editors, each with a button that closes it and then opens this one. */
  async function offer(at) {
    const held = await ask(at, "seats").catch(() => null);
    if (held === null || !current(at) || at.open || at.busy) return;
    at.parts.seats.textContent = "";
    for (const { project, name } of held.open) {
      at.parts.seats.append(at.parts.button("btn quiet", `Close ${name}`, () => makeRoom(at, project)));
    }
    at.parts.seats.hidden = false;
  }

  /** Closes another project's editor, unless the owner keeps it, and opens this one. */
  async function makeRoom(at, project) {
    if (at.busy) return;
    at.busy = true;
    try {
      const { running } = await invoke("editor_ask", { project, action: "close" });
      at.busy = false;
      if (current(at) && running !== true) open(at);
    } catch (code) {
      at.busy = false;
      fail(at, String(code));
    }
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

  /** Opens the editor and lays it over the box. One that was open before is there at once, so
   * nothing is asked or said first unless it takes long after all. */
  async function open(at, retried = false) {
    at.busy = true;
    at.open = false;
    at.placed = "";
    const known = loaded.delete(at.project);
    let waits = true;
    say(at.parts, known ? null : { line: "Opening the editor.", busy: true });
    try {
      if (known) window.setTimeout(() => { if (waits && current(at)) say(at.parts, STARTING); }, SLOW_MS);
      else if (!(await built(at, retried)) || !current(at)) return;
      else say(at.parts, STARTING);
      await left;
      if (!current(at)) return;
      await invoke("editor_open", { project: at.project });
    } catch (code) {
      waits = false;
      fail(at, String(code));
      return;
    }
    waits = false;
    if (!current(at)) return;
    at.busy = false;
    at.open = true;
    loaded.add(at.project);
    say(at.parts, null);
    settle(at.project, { open: true });
    fit();
    place(at);
  }

  /** Closes the editor, unless the owner keeps it when the shell asks about unsaved files. */
  async function close(at) {
    at.busy = true;
    at.parts.shut.disabled = true;
    try {
      const { running } = await ask(at, "close");
      at.busy = false;
      if (!current(at) || running === true) return;
      at.open = false;
      loaded.delete(at.project);
      windows.delete(at.project);
      at.parts.notice.textContent = "";
      say(at.parts, { line: "The editor is closed.", retry: true, label: "Open the editor" });
      settle(at.project, { left: true });
    } catch (code) {
      fail(at, String(code));
    } finally {
      at.parts.shut.disabled = false;
    }
  }

  /** Moves the editor to its own window, brings that forward, or shows the editor in the box
   * again. It stays loaded, and where it is when that fails. */
  async function move(at, apart) {
    at.busy = true;
    try {
      await invoke("editor_window", { project: at.project, apart });
      at.parts.notice.textContent = "";
      seated(at, apart);
    } catch (code) {
      if (current(at)) at.parts.notice.textContent = failure(String(code)).line;
    } finally {
      at.busy = false;
    }
  }

  /** Sends the box's place when it changed or a second has gone by, one call at a time: the
   * answer also tells whether the editor is still there and whether it is in the box. The box
   * is told of while it is not, so that it can return to it at once. */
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
      const { lost, apart } = await invoke("editor_place", sent);
      if (lost) at.parts.notice.textContent = LOST;
      if (at.open && !at.busy) seated(at, apart);
    } catch (code) {
      at.sending = false;
      if (!current(at)) return;
      if (!at.open || at.busy) return;
      if (code === "editor_view_missing") open(at);
      else fail(at, String(code));
      return;
    }
    at.sending = false;
    soon();
  }

  /** Goes to a project's Changes page when the owner pressed that editor's button for it, and
   * asks about its push, whatever the app shows: an editor in its own window is used beside any
   * page. A window that is closed leaves the list of windows. */
  async function follows(project) {
    if (asking.has(project)) return;
    asking.add(project);
    const told = await ask({ project }, "page").catch(() => null);
    asking.delete(project);
    if (told !== null) pushes(project, told.push);
    if (told?.apart === false) windows.delete(project);
    if (told?.changes === true) window.location.hash = `#/project/${project}/changes`;
  }

  /** Notes whether an editor is in a window of its own, and shows that in its tab. */
  function seated(at, apart) {
    if (apart) windows.add(at.project);
    else windows.delete(at.project);
    if (current(at)) stand(at.parts, apart);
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
      if (project !== visit.project) {
        settle(visit.project, { left: true });
        if (said?.project === visit.project) said = null;
        draw(document, parts, null);
      }
      visit = null;
      parts.notice.textContent = "";
      leave();
    }
    if (project === "" || project === null) return;
    if (parts === null || parts.box !== box) {
      const idle = () => visit !== null && visit.open && !visit.busy;
      parts = chrome(document, box, {
        retry: () => { if (visit !== null && !visit.busy) open(visit, true); },
        close: () => { if (idle()) close(visit); },
        move: (apart) => { if (idle()) move(visit, apart); },
      });
    }
    if (visit === null) {
      visit = { project, parts, open: false, busy: false, sending: false, placed: "" };
      draw(document, parts, said?.project === project ? said : null);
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

  /** Acts at once when the box arrives on the IDE tab or the tab is left, without waiting for
   * a frame; any other change waits for the next one. */
  function follow() {
    const here = PROJECT_PAGE.test(window.location.hash);
    if (visit === null ? here && document.querySelector(BOX) !== null : !here) sync();
    else soon();
  }

  function recheck() {
    if (visit !== null) visit.placed = "";
    const used = new Set(windows);
    if (visit?.open === true && !visit.busy) used.add(visit.project);
    for (const project of used) follows(project);
    soon();
  }

  new window.MutationObserver(follow).observe(document.body, { subtree: true, childList: true, attributes: true });
  window.addEventListener("hashchange", follow, true);
  for (const name of ["resize", "transitionend", "toggle", "scroll", "visibilitychange"]) {
    window.addEventListener(name, soon, true);
  }
  window.setInterval(soon, FOLLOW_MS);
  window.setInterval(recheck, RECHECK_MS);
  soon();
  return { until, tell };
}
