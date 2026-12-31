/** The bundled screens whose terminal node gets a live terminal and whose terminal action ids
 * are obeyed. */
export const TERMINAL_PLUGINS = Object.freeze(["agents-ui", "terminals-ui"]);
const PREFIX = "term:";
const NAME = /^[^\u0000-\u001f\u007f:]{1,128}$/u;
const LATE_MS = 60_000;
const LATE = "Still opening the terminal. It appears here by itself.";
const WAITING = "Waiting for the app's service. The terminal opens by itself.";
const UNSURE_START = "The app's service did not answer, so this terminal may have started without showing here. It was not tried again, so that nothing starts twice.";
/** The shell's codes for a request the host never got and for one whose outcome is unknown. */
const UNSENT_CODE = "terminal_request_unsent";
const UNANSWERED_CODE = "terminal_reply_missing";
const LOST_CODE = "terminal_connection_lost";
/** The targets a second request for starts nothing twice, so they are asked again after no reply. */
const SAFE_TWICE = new Set(["project", "attach", "open"]);
/** The pause before the first retry, doubled each time up to the longest. A connection that
 * held for the longest pause starts over. */
const RETRY_FIRST_MS = 1_000;
const RETRY_MOST_MS = 30_000;
const SESSION_TITLE = "Project terminal";
const RETRY = Object.freeze({ label: "Try again" });
const ENDED = Object.freeze(["terminal_ended", "terminal_unknown"]);
const AGENT_ENDED = "The program ended.";
const ACCOUNTS = Object.freeze({ label: "Open Accounts", go: "#/settings/accounts" });
const HARNESSES = Object.freeze({ label: "Open Harnesses", go: "#/settings/harnesses" });
const FIXES = Object.freeze({
  agents_project_no_pool: Object.freeze({ label: "Open Pools", go: "#/settings/pools" }),
  agents_no_account: ACCOUNTS,
  agents_sign_in_missing: ACCOUNTS,
  agents_sign_in_expired: ACCOUNTS,
  exec_program_missing: HARNESSES,
  exec_program_replaceable: HARNESSES,
  exec_program_second_name: HARNESSES,
});
const REFUSED = Object.freeze({
  agents_already_running: "This agent is running. Stop it to open a terminal.",
  agents_already_closed: "This agent is closed, so it has no terminal.",
  agents_project_no_pool: "This project has no account pool. Make one under Settings, Pools, then pick it in the project's Settings.",
  agents_no_account: "No account in this project's pool is signed in for this harness. Check the pool's accounts.",
  agents_sign_in_missing: "The account is signed out. Sign it in again under Settings, Accounts.",
  agents_sign_in_expired: "The account's sign-in has expired. Sign it in again under Settings, Accounts.",
  agents_project_no_commit: "This project has no commit yet. Make the first commit, then try again.",
  agents_project_missing: "The project's folder is missing. Put it back, then try again.",
  agents_running_full: "Too many agents are running. Stop one and try again.",
  agents_not_running: "This agent isn't running.",
  agents_copy_missing: "This agent's copy of the project is gone, so its terminal cannot open. Start a new agent.",
  agents_copy_end_unknown:
    "The app can't tell whether everything that could change this agent's copy has ended, even after a restart of this computer, so the agent didn't start at Full access. Start a new agent.",
  agents_copy_nested_repository:
    "This agent's copy has another Git repository inside it, whose settings could run programs at Full access, so the agent didn't start. Remove that repository from the copy, or start a new agent.",
  agents_copy_runs_programs:
    "This agent's copy is in the middle of a rebase or cherry-pick that could run programs at Full access, so the agent didn't start. Finish it at the project's earlier access level, or start a new agent.",
  agents_copy_still_written:
    "The app can't tell whether everything this agent started before has ended, so the agent didn't start at Full access. Restart this computer, or start a new agent.",
  agents_copy_terminal_open:
    "A terminal of this project, in the app or in the project's editor, runs below Full access, so the agent didn't start at Full access. Close the project's terminals and the editor's, then try again.",
  agents_copy_terminal_unended:
    "The app can't tell whether everything a closed terminal of this project started has ended, so the agent didn't start at Full access. Restart this computer, then try again.",
  agents_copy_unsafe:
    "This agent's copy has Git files the app can't make safe for Full access, so the agent didn't start. Set the project back to its earlier access level, or start a new agent.",
  exec_program_missing: "Install Claude Code or Codex to start agents.",
  exec_program_replaceable:
    "Someone else who uses this computer could replace the program that was found, so CrazyAgent didn't start it. Install it again in its usual folder, or let only you and administrators change that folder, then try again.",
  exec_program_second_name:
    "The program that was found has a second name on this disk, and a change made under that name would change it too, so CrazyAgent didn't start it. If you installed it with pnpm, install it again with npm or its own installer. If it is Git, uninstall it, then right-click Git's installer and choose \"Run as administrator\". Then try again.",
  terminal_limit: "Too many terminals are open. Close one first.",
  terminal_unserved: "Terminals are not available on this system yet.",
  native_terminal_unsupported: "Terminals are not drawn on this system yet.",
  native_terminal_views_full: "Too many terminal views are open. Close one first.",
  terminal_connection_lost: "The connection to the app's service was lost.",
  terminal_ended: "The program ended. Close the terminal when you have read it.",
});

/** The one plugin whose run presses are obeyed. */
const RUN_PLUGIN = "project-ui";
const RUN = /^term:run:([^\u0000-\u001f\u007f:]{1,128}):(0|[1-9][0-9]{0,15}):(0|[1-9][0-9]{0,2})$/u;

const CHANGED = "This command or the project's settings changed. Nothing ran. Open Install & use and press Run again.";
const NO_SHELL = "A shell could not be opened for this project, so nothing ran.";
const NO_NETWORK = "The project's network limit could not be set up, so nothing ran.";
const RUN_REFUSED = Object.freeze({
  terminal_command_changed: CHANGED,
  terminal_command_unknown: "That command is no longer in the list. Nothing ran.",
  terminal_command_refused: "The app does not run this line. Nothing ran.",
  terminal_command_off: "Running commands is turned off for this project.",
  terminal_shell_unserved: "Project shells run only on macOS in this version, so nothing ran.",
  terminal_unserved: NO_SHELL,
  terminal_shell_refused: NO_SHELL,
  terminal_shells_full: "Too many terminals are open. Close one first.",
  terminal_limit: "Too many terminals are open. Close one first.",
  agents_project_unknown: "The project's folder could not be found, so nothing ran.",
  agents_project_missing: "The project's folder is missing. Put it back, then try again.",
  agents_places_closed: "The administrator step wasn't done on this computer, or part of it is missing, so nothing ran. Run the CrazyAgent installer again and choose Yes when it asks. The rest of CrazyAgent works without it.",
  agents_network_unavailable: NO_NETWORK,
  agents_proxy_unavailable: NO_NETWORK,
  agents_endpoint_refused: NO_NETWORK,
  agents_host_stopping: "The app's service is stopping. Try again after it restarts.",
});
/** How long a confirmed command waits for the Terminals tab's box before it is dropped. */
const RUN_WAIT_MS = 10_000;
const TOO_LATE = "The terminal did not open in time, so nothing ran.";
const NOT_READ = "The command could not be read, so nothing ran. Try again.";
const UNSURE = "The command may not have run. Check the project's Terminals tab before trying again.";

/** The project, list version and line a run press names, or null:
 * "term:run:<project>:<version>:<line>". Input: the action id. */
export function commandForAction(id) {
  const found = typeof id === "string" ? RUN.exec(id) : null;
  if (found === null) return null;
  const [, project, version, line] = found;
  return Number.isSafeInteger(Number(version)) ? { project, version: Number(version), line: Number(line) } : null;
}

/** What is said for a run that did not happen. Inputs: the code and what to say for a code
 * with no words of its own. */
export const unrun = (code, otherwise) => (Object.hasOwn(RUN_REFUSED, code) ? RUN_REFUSED[code] : otherwise);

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

/** The sentence and the button for an opening the shell or the host refused. Inputs: the
 * code and the agent asked for, when one was. Output: `message` and `fix`. */
function refusal(code, agent) {
  const message = Object.hasOwn(REFUSED, code)
    ? REFUSED[code]
    : `The terminal could not open (${code.slice(0, 64)}). Try again.`;
  if (code === "agents_not_running" && agent !== undefined) return { message, fix: { label: "Start again", start: agent } };
  return { message, fix: Object.hasOwn(FIXES, code) ? FIXES[code] : RETRY };
}

/** What is said for a message that did not go. */
const UNSENT = Object.freeze({
  native_terminal_keys_off: "The program ended, so nothing was sent.",
  native_terminal_view_covered: "The terminal is partly hidden, so nothing was sent. Scroll it into view and close what is over it.",
  terminal_message_invalid: "That message is too long. Send it in parts.",
  agents_terminal_asking: "The agent is asking you to choose, so nothing was sent. Answer it in the terminal.",
  agents_terminal_unjudged: "The agent's input box is not in sight, so nothing was sent. Answer or close what is open in the terminal, then send it again.",
  agents_terminal_not_ready: "The program isn't ready for a message yet, so nothing was sent.",
  agents_terminal_draft: "The agent's input box already holds text, so nothing was sent. Send or clear that text in the terminal first.",
  agents_terminal_unread: "Something was typed in the terminal a moment ago, so nothing was sent. Try again in a moment.",
  agents_message_held: "The message was pasted, but Enter was not pressed, because the agent may be asking something. Look at the terminal: if the message is in the input box, press Enter there.",
  agents_message_invalid: "That message has nothing to type, so nothing was sent.",
  agents_message_unconfirmed: "The text may be in the agent's terminal without having been sent. Check it before you send it again.",
  agents_not_running: "The program ended, so nothing was sent.",
  terminal_unknown: "The program ended, so nothing was sent.",
});
/** The refusals whose words send the owner to the terminal. */
const ANSWERED_THERE = new Set(["agents_terminal_asking", "agents_terminal_unjudged", "agents_terminal_draft", "agents_message_held"]);
const TYPE_THERE = " To type there, choose Both under Settings, Terminal, Typing.";
const NOT_SENT = "The message wasn't sent. Try again.";

/** The open terminals and which one is in front. It asks the shell for everything and never
 * sees a terminal's bytes. `measure` answers the box's place as {rect, viewport, covered} or
 * null when no box is on screen; `draw` is told the new state after each change. */
export function createTerminals({ invoke, channel, measure, draw, reveal, typing = () => false, go = () => {}, input = () => "terminal" }) {
  const items = new Map();
  let selected = null;
  let pending = null;
  const opening = new Map();
  let asks = 0;
  let message = "";
  let fix = null;
  let wanted = null;
  let round = 0;
  let reviewing = false;
  let waiting = null;
  let tries = 0;
  const keys = () => input() !== "box";

  const here = () => [...items.values()].filter((item) => wanted === null || item.project === wanted.project);

  /** Whether an opening asked for where the box now is still goes on. */
  const going = () => [...opening.values()].some((token) => token.round === round);

  /** What two requests for the same start have in common. */
  const keyOf = (target) => JSON.stringify(target);

  function state() {
    const listed = here().map(({ terminal, title, view }) => ({ terminal, title, live: view !== null }));
    const current = items.get(selected);
    const again = current?.ended ? { label: "Start again", start: current.terminal } : null;
    return {
      box: input() !== "terminal" && current !== undefined && current.view !== null && !current.ended,
      paste: keys(),
      items: listed,
      selected,
      message: current?.note || message,
      named: wanted !== null && !["", "shell"].includes(wanted.handle),
      fix: again ?? (current?.gone ? RETRY : fix),
      behind: current?.behind === true && current.view !== null,
      opening: pending !== null || going(),
      used: listed.length > 0 || pending !== null || going() || waiting !== null,
    };
  }

  const changed = () => draw(state());

  /** A title no listed terminal has, so two shells can be told apart. */
  function unused(title) {
    const taken = new Set(here().map((item) => item.title));
    let name = title;
    for (let count = 2; taken.has(name); count += 1) name = `${title} ${count}`;
    return name;
  }

  /** Drops the retry that waits, as when the owner asks for something else. */
  function forget() {
    waiting = null;
    tries = 0;
  }

  /** Has a request made again after the next pause, while the box stays where it is. */
  function later(request) {
    waiting = { request, at: Date.now() + Math.min(RETRY_MOST_MS, RETRY_FIRST_MS * 2 ** tries), round };
    tries += 1;
  }

  /** Makes the waiting request once its pause is over and no other request waits. */
  function retry() {
    if (waiting === null || pending !== null || Date.now() < waiting.at) return;
    if (waiting.round === round) pending = waiting.request;
    waiting = null;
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
      if (event?.type === "behind") {
        item.behind = event.behind === true;
        return changed();
      }
      if (event?.type !== "ended") return;
      const current = item.view === view();
      const lost = event.code === LOST_CODE && current;
      item.ended = !item.shell && ENDED.includes(event.code);
      item.note = item.ended ? AGENT_ENDED : lost ? WAITING : sentence(event.code);
      if (lost) {
        leave(item);
        item.gone = false;
        if (Date.now() - item.since >= RETRY_MOST_MS) tries = 0;
        if (item.terminal === selected) later({ target: { kind: "open", terminal: item.terminal }, title: item.title });
      } else if (event.closed === true && current) {
        item.view = null;
        item.gone = true;
      }
      changed();
      place();
    };
    return events;
  }

  /** Closes a terminal's view and leaves what runs in it alone, so nothing reads it. */
  function leave(item) {
    if (item.view === null) return;
    invoke("terminal_ask", { view: item.view, ask: "leave" }).catch(() => {});
    Object.assign(item, { view: null, sent: "", behind: false });
  }

  /** Asks for the host's plan of one command, puts it to the owner and, on a yes, opens it in
   * a new terminal of the Terminals tab. One command is asked about at a time, and each yes
   * opens at most once. Inputs: what the press named, the page's `ask`, `say` and `go`, and
   * whether this replaces a command already confirmed. */
  async function review(asked, page, replaced) {
    if (reviewing) return;
    reviewing = true;
    try {
      const plan = await invoke("terminal_plan", asked);
      const answer = await page.ask({ kind: "run", ...plan, changed: replaced });
      if (answer.approve !== true) return;
      const again = () => review(asked, { ...page, say: (words) => { message = words; changed(); } }, true);
      forget();
      pending = { target: { kind: "command", ...asked, digest: plan.digest }, title: "Command", again, since: Date.now() };
      page.go(asked.project);
      changed();
      reveal();
      launch();
    } catch (error) {
      page.say(unrun(String(error), NOT_READ));
    } finally {
      reviewing = false;
    }
  }

  /** Has an agent whose program is not running opened again in the box, in place of what its
   * last run left there. Input: the agent. */
  function restart(id) {
    const last = items.get(id);
    if (last !== undefined) leave(last);
    items.delete(id);
    if (selected === id) selected = null;
    const title = last?.title ?? (wanted?.handle === id ? wanted.title : null) ?? `Agent ${id}`;
    pending = { target: { kind: "agent", id }, title };
  }

  /** Opens a target in the box, once the box has a place. A start that already goes on is
   * not asked for a second time; its request waits for it. */
  async function launch() {
    if (pending?.again && Date.now() - pending.since > RUN_WAIT_MS) {
      pending = null;
      message = TOO_LATE;
      changed();
    }
    const at = measure();
    if (pending === null || opening.has(keyOf(pending.target)) || at === null || at.rect[2] < 1 || at.rect[3] < 1) return;
    const request = pending;
    const { target, title: asked, again } = request;
    pending = null;
    const mine = round;
    const key = keyOf(target);
    asks += 1;
    const token = { since: Date.now(), round: mine, turn: asks, late: false };
    opening.set(key, token);
    const latest = () => mine === round && token.turn === asks;
    const project = target.project ?? wanted?.project ?? null;
    const known = target.kind === "open" ? items.get(target.terminal) : undefined;
    const runs = target.kind === "command";
    const title = runs || target.kind === "shell" || target.kind === "session" ? unused(asked) : asked;
    const item = known ?? { terminal: null, title, view: null, note: "", sent: "", project, shell: runs || target.kind === "shell" };
    let view = null;
    const events = hear(item, () => view);
    changed();
    try {
      const sent = target.kind === "agent" && project !== null ? { ...target, project } : target;
      const opened = await invoke("terminal_open", { target: sent, title: item.title, rect: at.rect, viewport: at.viewport, events });
      view = opened.view;
      Object.assign(item, { terminal: opened.terminal, view, note: "", sent: "", gone: false, behind: false, since: Date.now() });
      if (target.kind !== "open") tries = 0;
      items.set(item.terminal, item);
      if (!latest()) leave(item);
      else {
        selected = item.terminal;
        message = "";
        fix = null;
      }
    } catch (error) {
      const code = String(error);
      if (known !== undefined && code === "terminal_unknown") items.delete(target.terminal);
      if (latest()) {
        if (code === UNSENT_CODE || (code === UNANSWERED_CODE && SAFE_TWICE.has(target.kind))) {
          [message, fix] = [WAITING, null];
          later(request);
        } else if (runs) {
          [message, fix] = [unrun(code, UNSURE), null];
          if (code === "terminal_command_changed") again();
        } else if (code === UNANSWERED_CODE) [message, fix] = [UNSURE_START, null];
        else ({ message, fix } = refusal(code, target.kind === "attach" ? target.id : undefined));
        if (message !== WAITING && known !== undefined) known.note = "";
      }
    } finally {
      opening.delete(key);
    }
    changed();
    const shown = view !== null && latest();
    if (shown && !typing()) reveal();
    const placed = place();
    if (shown && selected === item.terminal && keys() && !typing()) {
      await placed;
      await invoke("terminal_ask", { view, ask: "focus" }).catch(() => {});
    }
    await launch();
  }

  /** Says once that an opening which has taken a minute still goes on, where the box waits
   * for it. What it answers later is taken. */
  function overdue() {
    for (const [key, token] of opening) {
      const awaited = (token.round === round && token.turn === asks) || (pending !== null && keyOf(pending.target) === key);
      if (token.late || !awaited || Date.now() - token.since < LATE_MS) continue;
      token.late = true;
      message = LATE;
      fix = null;
      changed();
    }
  }

  /** Puts each view where it belongs: the one in front over the box, every other one, and all
   * of them while the box is gone or covered, out of sight. Only a change is sent. A refusal
   * of a press is forgotten once the box is gone. */
  function place() {
    const at = measure();
    const sending = [];
    if (at === null && wanted === null) {
      message = "";
      fix = null;
    }
    for (const item of items.values()) {
      if (item.view === null) continue;
      const front = at !== null && item.terminal === selected;
      const covered = !front || at.covered;
      const rect = at === null ? [0, 0, 0, 0] : at.rect;
      const viewport = at === null ? 1 : at.viewport;
      const sent = covered ? "covered" : `${rect.join(",")},${viewport}`;
      if (item.sent === sent) continue;
      item.sent = sent;
      sending.push(invoke("terminal_place", { view: item.view, rect, viewport, covered }).catch(() => { item.sent = ""; }));
    }
    return Promise.all(sending);
  }

  /** Asks for what the box's handle names: `session`, `shell`, an agent of the project, or
   * with no handle the project's terminal that was in front. */
  function request() {
    const { project, handle, title } = wanted;
    const mine = here();
    const front = mine.find((item) => item.terminal === selected);
    const again = (item) => (item ? { target: { kind: "open", terminal: item.terminal }, title: item.title } : null);
    let next = null;
    if (handle === "session") next = { target: { kind: "project", project }, title: title ?? SESSION_TITLE };
    else if (handle === "shell") {
      next = again(front?.shell ? front : mine.find((item) => item.shell))
        ?? { target: { kind: "shell", project }, title: "Shell" };
    } else if (handle === "") next = again(front ?? mine[0]);
    else if (NAME.test(handle)) next = { target: { kind: "attach", id: handle, project }, title: title ?? `Agent ${handle}` };
    selected = null;
    pending = next === null ? null : { ...next, auto: true };
    changed();
    launch();
  }

  /** Takes where the box now is, `{project, tab, handle, title}` or null for none, the title
   * being what the page calls the terminal. The same place again does nothing, so one
   * appearance opens at most once. Leaving a place closes its
   * views and stops nothing. */
  function appear(at) {
    const key = at === null ? null : JSON.stringify([at.project, at.tab, at.handle]);
    if (key === (wanted?.key ?? null)) return;
    for (const item of items.values()) leave(item);
    round += 1;
    wanted = at === null ? null : { ...at, key };
    if (pending?.auto || (pending?.again && at?.project !== pending.target.project)) pending = null;
    for (const token of opening.values()) token.late = false;
    forget();
    message = "";
    fix = null;
    if (wanted === null) return changed();
    if (pending === null) request();
  }

  function show(terminal) {
    const item = items.get(terminal);
    if (item === undefined) return;
    selected = terminal;
    message = "";
    fix = null;
    forget();
    if (item.view === null) pending = { target: { kind: "open", terminal }, title: item.title };
    changed();
    place();
    if (item.view === null) launch();
    else if (keys() && !typing()) invoke("terminal_ask", { view: item.view, ask: "focus" }).catch(() => {});
  }

  /** Obeys the press on the button a refusal offers. */
  function mend() {
    const offered = state().fix;
    if (offered === null) return;
    if (offered.go !== undefined) return void go(offered.go);
    message = "";
    fix = null;
    forget();
    round += 1;
    const current = items.get(selected);
    if (current !== undefined) current.gone = false;
    if (offered.start !== undefined) {
      restart(offered.start);
      changed();
      launch();
    } else if (current !== undefined && current.view === null) show(current.terminal);
    else if (wanted !== null) request();
    else changed();
  }

  return Object.freeze({
    state,
    place,
    show,
    appear,
    mend,
    /** Takes a press from a plugin's page. Inputs: the plugin, the action id and the page's
     * `ask`, `say` and `go`. Output: whether it was a run press of the one plugin that may
     * make one. */
    run(plugin, id, page) {
      const asked = plugin === RUN_PLUGIN ? commandForAction(id) : null;
      if (asked === null) return false;
      review(asked, page, false);
      return true;
    },
    /** Brings the run a screen's terminal node names to the front: its terminal when one is
     * open, else nothing until the owner opens it. Input: the run handle. */
    name(run) {
      if (run !== selected && items.has(run)) show(run);
    },
    /** The terminal of a project that is in front of the box and running, or null. */
    /** Whether the terminal chosen for a project is a plain shell. */
    inShell(project) {
      const item = items.get(selected);
      return item?.project === project && item.shell === true;
    },
    front(project) {
      const item = items.get(selected);
      const shown = wanted?.project === project && item?.project === project && item.view !== null && !item.ended;
      return shown ? selected : null;
    },
    /** Takes a terminal action id. Output: whether it was one. */
    open(id) {
      const asked = targetForAction(id);
      if (asked === null) return false;
      message = "";
      fix = null;
      forget();
      const known = asked.target.kind === "agent" ? items.get(asked.target.id) : undefined;
      if (known !== undefined && !known.ended) show(known.terminal);
      else if (asked.target.kind === "agent") restart(asked.target.id);
      else pending = asked;
      changed();
      reveal();
      launch();
      return true;
    },
    /** Called when the box appears or moves. */
    async moved() {
      overdue();
      retry();
      place();
      await launch();
    },
    /** Ends what runs in the terminal in front and takes it off the list. */
    async close() {
      const terminal = selected;
      if (!items.has(terminal)) return;
      items.delete(terminal);
      selected = here()[0]?.terminal ?? null;
      message = "";
      forget();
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
    /** Sends the owner's message to the program of the terminal in front. Input: the text.
     * Output: whether it went. */
    async send(text) {
      const item = items.get(selected);
      if (item === undefined || item.view === null || text.trim() === "") return false;
      try {
        await invoke("terminal_send", { view: item.view, text });
      } catch (error) {
        const code = String(error);
        message = Object.hasOwn(UNSENT, code) ? UNSENT[code] : NOT_SENT;
        if (!keys() && ANSWERED_THERE.has(code)) message += TYPE_THERE;
        changed();
        return false;
      }
      message = "";
      changed();
      return true;
    },
    /** Reads the shell's list, as after the page loaded again. */
    async list() {
      for (const { terminal, title, project = null, shell = false } of await invoke("terminal_list")) {
        if (!items.has(terminal)) items.set(terminal, { terminal, title, view: null, note: "", sent: "", project, shell });
      }
      selected ??= items.keys().next().value ?? null;
      changed();
    },
  });
}
