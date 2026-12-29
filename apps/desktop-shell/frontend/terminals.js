/** The bundled screens whose terminal node gets a live terminal and whose terminal action ids
 * are obeyed. */
export const TERMINAL_PLUGINS = Object.freeze(["agents-ui", "terminals-ui"]);
const PREFIX = "term:";
const NAME = /^[^\u0000-\u001f\u007f:]{1,128}$/u;
const REFUSED = Object.freeze({
  agents_already_running: "This agent is running. Stop it to open a terminal.",
  agents_already_closed: "This agent is closed, so it has no terminal.",
  agents_project_no_pool: "This project has no account pool. Make one under Settings, Pools, then pick it in the project's Settings.",
  agents_no_account: "No account in this project's pool is signed in for this harness. Check the pool's accounts.",
  agents_sign_in_missing: "The account is signed out. Sign it in again under Settings, Accounts.",
  agents_sign_in_expired: "The account's sign-in has expired. Sign it in again under Settings, Accounts.",
  terminal_limit: "Too many terminals are open. Close one first.",
  terminal_unserved: "Terminals are not available on this system yet.",
  native_terminal_unsupported: "Terminals are not drawn on this system yet.",
  native_terminal_views_full: "Too many terminal views are open. Close one first.",
  terminal_connection_lost: "The connection to the app's service was lost.",
  terminal_ended: "The program ended. Close the terminal when you have read it.",
});

/** What a terminal action id asks to open, or null: "term:shell:<project>",
 * "term:session:<harness>:<project>" or "term:agent:<agent>". Input: the action id. */
export function targetForAction(id) {
  if (typeof id !== "string" || !id.startsWith(PREFIX)) return null;
  const [kind, ...parts] = id.slice(PREFIX.length).split(":");
  if (!parts.every((part) => NAME.test(part))) return null;
  if (kind === "shell" && parts.length === 1) return { target: { kind, project: parts[0] }, title: "Shell" };
  if (kind === "agent" && parts.length === 1) return { target: { kind, id: parts[0] }, title: `Agent ${parts[0]}` };
  if (kind === "session" && parts.length === 2) {
    return { target: { kind, harness: parts[0], project: parts[1] }, title: parts[0] };
  }
  return null;
}

/** The line said for a refusal or end code. Input: the code. */
export function sentence(code) {
  const known = Object.hasOwn(REFUSED, code) ? REFUSED[code] : null;
  return known ?? `The terminal stopped (${String(code).slice(0, 64)}).`;
}

/** The open terminals and which one is in front. It asks the shell for everything and never
 * sees a terminal's bytes. `measure` answers the box's place as {rect, viewport, covered} or
 * null when no box is on screen; `draw` is told the new state after each change. */
export function createTerminals({ invoke, channel, measure, draw, reveal }) {
  const items = new Map();
  let selected = null;
  let pending = null;
  let opening = false;
  let message = "";

  function state() {
    const listed = [...items.values()].map(({ terminal, title, view }) => ({ terminal, title, live: view !== null }));
    const current = items.get(selected);
    return { items: listed, selected, message: current?.note || message, used: items.size > 0 || pending !== null || opening };
  }

  const changed = () => draw(state());

  /** A title no listed terminal has, so two shells can be told apart. */
  function unused(title) {
    const taken = new Set([...items.values()].map((item) => item.title));
    let name = title;
    for (let count = 2; taken.has(name); count += 1) name = `${title} ${count}`;
    return name;
  }

  /** Asks the shell for its menu on the view in front, at the point the view was
   * right-clicked. Inputs: the item, the view that said so and its event. */
  function menu(item, view, { x, y }) {
    if (view === null || item.view !== view || item.terminal !== selected) return;
    if (!Number.isFinite(x) || !Number.isFinite(y)) return;
    invoke("terminal_menu", { view, x, y }).catch(() => {});
  }

  function hear(item, view) {
    const events = channel();
    events.onmessage = (event) => {
      if (event?.type === "menu") return menu(item, view(), event);
      if (event?.type !== "ended") return;
      item.note = sentence(event.code);
      if (event.closed === true && item.view === view()) item.view = null;
      changed();
      place();
    };
    return events;
  }

  /** Opens a target in the box, once the box has a place. */
  async function launch() {
    const at = measure();
    if (pending === null || opening || at === null || at.rect[2] < 1 || at.rect[3] < 1) return;
    const { target, title } = pending;
    pending = null;
    opening = true;
    const known = target.kind === "open" ? items.get(target.terminal) : undefined;
    const item = known ?? { terminal: null, title: unused(title), view: null, note: "", sent: "" };
    let view = null;
    const events = hear(item, () => view);
    try {
      const opened = await invoke("terminal_open", { target, title: item.title, rect: at.rect, viewport: at.viewport, events });
      view = opened.view;
      Object.assign(item, { terminal: opened.terminal, view, note: "", sent: "" });
      items.set(item.terminal, item);
      selected = item.terminal;
      message = "";
    } catch (error) {
      message = sentence(String(error));
      if (known !== undefined && String(error) === "terminal_unknown") items.delete(target.terminal);
    } finally {
      opening = false;
    }
    changed();
    if (view !== null) reveal();
    place();
    if (view !== null && selected === item.terminal) await invoke("terminal_ask", { view, ask: "focus" }).catch(() => {});
    await launch();
  }

  /** Puts each view where it belongs: the one in front over the box, every other one, and all
   * of them while the box is gone or covered, out of sight. Only a change is sent. A refusal
   * is forgotten once the box is gone. */
  function place() {
    const at = measure();
    if (at === null) message = "";
    for (const item of items.values()) {
      if (item.view === null) continue;
      const front = at !== null && item.terminal === selected;
      const covered = !front || at.covered;
      const rect = at === null ? [0, 0, 0, 0] : at.rect;
      const viewport = at === null ? 1 : at.viewport;
      const sent = covered ? "covered" : `${rect.join(",")},${viewport}`;
      if (item.sent === sent) continue;
      item.sent = sent;
      invoke("terminal_place", { view: item.view, rect, viewport, covered }).catch(() => { item.sent = ""; });
    }
  }

  function show(terminal) {
    const item = items.get(terminal);
    if (item === undefined) return;
    selected = terminal;
    message = "";
    if (item.view === null) pending = { target: { kind: "open", terminal }, title: item.title };
    changed();
    place();
    if (item.view === null) launch();
    else invoke("terminal_ask", { view: item.view, ask: "focus" }).catch(() => {});
  }

  return Object.freeze({
    state,
    place,
    show,
    /** Brings the run a screen's terminal node names to the front: its terminal when one is
     * open, else nothing until the owner opens it. Input: the run handle. */
    name(run) {
      if (run !== selected && items.has(run)) show(run);
    },
    /** Takes a terminal action id. Output: whether it was one. */
    open(id) {
      const asked = targetForAction(id);
      if (asked === null) return false;
      if (asked.target.kind === "agent" && items.has(asked.target.id)) show(asked.target.id);
      else pending = asked;
      changed();
      reveal();
      launch();
      return true;
    },
    /** Called when the box appears or moves. */
    async moved() {
      place();
      await launch();
    },
    /** Ends what runs in the terminal in front and takes it off the list. */
    async close() {
      const terminal = selected;
      if (!items.has(terminal)) return;
      items.delete(terminal);
      selected = items.keys().next().value ?? null;
      message = "";
      changed();
      place();
      await invoke("terminal_close", { terminal }).catch((error) => {
        message = sentence(String(error));
        changed();
      });
    },
    /** Copies the selection or the whole output, pastes the clipboard, or jumps to the
     * latest output, in the terminal in front. Input: `copy`, `output`, `paste` or `jump`. */
    async ask(what) {
      const item = items.get(selected);
      if (item === undefined || item.view === null) return;
      await invoke("terminal_ask", { view: item.view, ask: what }).catch(() => {});
    },
    /** Reads the shell's list, as after the page loaded again. */
    async list() {
      for (const { terminal, title } of await invoke("terminal_list")) {
        if (!items.has(terminal)) items.set(terminal, { terminal, title, view: null, note: "", sent: "" });
      }
      selected ??= items.keys().next().value ?? null;
      changed();
    },
  });
}
