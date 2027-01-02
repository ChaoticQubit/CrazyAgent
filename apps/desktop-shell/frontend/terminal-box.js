import { TERMINAL_PLUGINS, createTerminals } from "./terminals.js";

/** The most tags that wait for a terminal. */
const TAGS_MAX = 8;
const BOX = TERMINAL_PLUGINS.map((name) => `[data-plugin="${name}"] section.terminal-box`).join(", ");
const MODAL = "dialog[open], [aria-modal='true'], [role='alertdialog']";
const FLOATING = "[role='dialog'], [role='menu']";
const SAMPLES = Object.freeze([0.02, 0.25, 0.5, 0.75, 0.98]);
const POLL_MS = 250;
const SCREEN_MIN_PX = 160;
const SCREEN_SHARE = 0.6;
const SCREEN_ENOUGH = 0.33;
const SCREEN_GAP_PX = 16;
const PROJECT_PAGE = /^#\/project\/([^/?]+)\/([^/?]+)/u;
const FIELDS = Object.freeze(["INPUT", "TEXTAREA", "SELECT"]);

/** Whether anything of the page is over the box: a modal sheet open anywhere, a dialog or
 * menu that overlaps it, or any other element at one of 25 points of it, which also covers a
 * box scrolled partly out of sight. A native view draws over the whole page, so a covered one must hide.
 * Inputs: the document and the element the view is placed over. */
export function isCovered(document, screen) {
  if (document.querySelector(MODAL) !== null) return true;
  const { left, top, width, height } = screen.getBoundingClientRect();
  for (const node of document.querySelectorAll(FLOATING)) {
    const at = node.getBoundingClientRect();
    const beside = at.left >= left + width || at.left + at.width <= left
      || at.top >= top + height || at.top + at.height <= top;
    if (!beside && at.width > 0 && at.height > 0) return true;
  }
  return SAMPLES.some((down) => SAMPLES.some((across) => {
    const seen = document.elementFromPoint(left + width * across, top + height * down);
    return seen === null || (seen !== screen && !screen.contains(seen));
  }));
}

/** The height of a terminal's screen: the rest of the window under it, or most of the window
 * when too little is left, which the owner then scrolls to. Inputs: the window's height and
 * the screen's top on the unscrolled page. Output: whole pixels. */
export function screenHeight(inner, top) {
  const left = Math.floor(inner - top - SCREEN_GAP_PX);
  return Math.max(SCREEN_MIN_PX, left >= inner * SCREEN_ENOUGH ? left : Math.floor(inner * SCREEN_SHARE));
}

/** The project and tab an address names, or null. Input: the address's hash. */
function projectPage(hash) {
  const found = PROJECT_PAGE.exec(hash);
  if (found === null) return null;
  try {
    return { project: decodeURIComponent(found[1]), tab: found[2] };
  } catch {
    return null;
  }
}

/** The box a message is typed in, sent by Enter or its button, keeping what was typed for
 * each terminal until it has gone, also while the page draws no box. Inputs: the element
 * maker, the button maker, what sends a text, answering whether it went, and what outlasts
 * one box: `drafts` and `sending` by terminal, the terminal in `front` and the drawn `field`.
 * Output: `form` and `turn`, told the terminal in front. */
function message(make, press, send, held) {
  const form = make("div", "terminal-composer");
  const field = make("textarea", "textarea");
  field.setAttribute("aria-label", "Message to the terminal");
  field.setAttribute("placeholder", "Message. Enter sends, Shift-Enter adds a line.");
  field.setAttribute("rows", "2");
  if (held.field !== null) held.drafts.set(held.front, held.field.value);
  field.value = held.drafts.get(held.front) ?? "";
  held.field = field;
  const submit = async () => {
    const at = held.front;
    if (held.sending.has(at)) return;
    held.sending.add(at);
    const text = field.value;
    const went = await send(text);
    held.sending.delete(at);
    if (!went) return;
    const now = at === held.front ? held.field.value : held.drafts.get(at) ?? "";
    if (!now.startsWith(text)) return;
    const rest = now.slice(text.length).trimStart();
    held.drafts.set(at, rest);
    if (at === held.front) held.field.value = rest;
  };
  field.addEventListener("keydown", (event) => {
    if (event.isTrusted !== true || event.key !== "Enter") return;
    if (event.shiftKey || event.isComposing || event.keyCode === 229) return;
    event.preventDefault();
    submit();
  });
  form.append(field, press("Send", submit));
  const turn = (terminal) => {
    if (terminal === held.front) return;
    held.drafts.set(held.front, field.value);
    field.value = held.drafts.get(terminal) ?? "";
    held.front = terminal;
  };
  const add = (words) => {
    const typed = field.value;
    field.value = `${typed}${typed === "" || /\s$/u.test(typed) ? "" : " "}${words} `;
    held.drafts.set(held.front, field.value);
  };
  return { form, turn, add };
}

function chrome(document, box, terminals, held) {
  const make = (tag, className, text) => {
    const node = document.createElement(tag);
    node.className = className;
    if (text !== undefined) node.textContent = text;
    return node;
  };
  const press = (label, run) => {
    const button = make("button", "btn", label);
    button.setAttribute("type", "button");
    button.addEventListener("click", (event) => {
      if (event.isTrusted === true) run();
    });
    return button;
  };
  const tabs = make("div", "terminal-tabs");
  tabs.setAttribute("role", "group");
  tabs.setAttribute("aria-label", "Open terminals");
  const tools = make("div", "terminal-tools");
  const close = press("Close terminal", () => terminals.close());
  const jump = press("Jump to latest", () => terminals.ask("jump"));
  jump.hidden = true;
  const paste = press("Paste", () => terminals.ask("paste"));
  tools.append(
    press("Copy", () => terminals.ask("copy")),
    press("Copy output", () => terminals.ask("output")),
    paste,
    jump,
    close,
  );
  const status = make("p", "terminal-status muted");
  status.setAttribute("role", "status");
  const fix = make("div", "terminal-fix");
  const composer = message(make, press, (text) => terminals.send(text), held);
  const screen = make("div", "terminal-screen");
  screen.setAttribute("role", "group");
  screen.setAttribute("aria-label", "Terminal");
  box.append(tabs, tools, status, fix, screen, composer.form);
  return { box, tabs, tools, close, jump, paste, status, fix, screen, press, composer, drawn: "", offered: "" };
}

/** Draws the box as the terminals are. The buttons of the tabs and of the offer are made again only
 * when what they say changed, so the keyboard stays on them. Inputs: the box's parts and the state. */
function fill(parts, state) {
  const drawn = JSON.stringify([state.selected, state.items.map(({ terminal, title }) => [terminal, title])]);
  if (parts.drawn !== drawn) {
    parts.drawn = drawn;
    parts.tabs.textContent = "";
    for (const item of state.items) {
      const tab = parts.press(item.title, () => parts.show(item.terminal));
      tab.setAttribute("aria-pressed", String(item.terminal === state.selected));
      parts.tabs.append(tab);
    }
  }
  if (state.rests) parts.close.setAttribute("aria-disabled", "true");
  else parts.close.removeAttribute("aria-disabled");
  parts.tabs.hidden = state.named;
  parts.close.hidden = state.named;
  parts.tools.hidden = state.selected === null;
  parts.jump.hidden = !state.behind;
  parts.paste.hidden = !state.paste;
  parts.composer.turn(state.selected);
  parts.composer.form.hidden = !state.box;
  parts.screen.hidden = !state.used;
  const idle = state.opening ? "Opening the terminal." : "No terminal is open.";
  const words = state.message || (state.selected === null ? idle : "");
  if (parts.status.textContent !== words) parts.status.textContent = words;
  const offered = state.fix?.label ?? "";
  if (parts.offered === offered) return;
  parts.offered = offered;
  parts.fix.textContent = "";
  if (offered !== "") parts.fix.append(parts.press(offered, () => parts.mend()));
}

/** Keeps a live terminal in the terminal box of the screen that shows one. It follows the page
 * through every change, scroll and resize, so the native view stays over its box and hides
 * under anything else. Inputs: the window, its document and the shell's `invoke` and
 * `Channel`. Output: the terminals. */
export function createTerminalBox({ window, document, invoke, Channel, input }) {
  let parts = null;
  let queued = false;
  let listed = false;
  const pages = new WeakMap();
  const held = { drafts: new Map(), sending: new Set(), front: null, field: null, tags: null };

  function measure() {
    if (parts === null || !parts.box.isConnected) return null;
    const { left, top, width, height } = parts.screen.getBoundingClientRect();
    return {
      rect: [left, top, width, height],
      viewport: window.innerHeight,
      covered: document.hidden === true || isCovered(document, parts.screen),
    };
  }

  /** Puts the waiting tags into the message box once the terminal of their project is in
   * front of it, and drops them when another page is shown. */
  function deliver() {
    if (held.tags === null || parts === null || !parts.box.isConnected) return;
    if (pages.get(parts.box)?.project !== held.tags.project) {
      if (pages.has(parts.box)) held.tags = null;
      return;
    }
    if (terminals.inShell(held.tags.project)) {
      held.tags = null;
      return;
    }
    const at = terminals.front(held.tags.project);
    if (at === null || parts.composer.form.hidden) return;
    parts.composer.turn(at);
    for (const words of held.tags.words) parts.composer.add(words);
    held.tags = null;
  }

  /** Adds a tag to the message of a project's terminal, at once or when it is up. Inputs: the
   * project and the words. Output: false where the terminal is typed into with no box. */
  function tag(project, words) {
    const shown = parts !== null && parts.box.isConnected && terminals.front(project) !== null;
    if (input?.() === "terminal" || (shown && (parts.composer.form.hidden || terminals.inShell(project)))) return false;
    const waiting = held.tags?.project === project ? held.tags.words : [];
    held.tags = { project, words: [...waiting, words].slice(-TAGS_MAX) };
    deliver();
    return true;
  }

  function reveal() {
    if (parts === null || !parts.box.isConnected) return;
    fit();
    const { form } = parts.composer;
    (form.hidden ? parts.screen : form).scrollIntoView({ block: "end" });
  }

  const terminals = createTerminals({
    invoke,
    channel: () => new Channel(),
    input,
    measure,
    draw: (state) => {
      if (parts !== null) fill(parts, state);
      deliver();
    },
    reveal,
    typing: () => {
      const held = document.activeElement;
      return Boolean(held) && (FIELDS.includes(held.tagName) || held.isContentEditable === true);
    },
    go: (hash) => { window.location.hash = hash; },
  });

  /** Sizes the box to the rest of the window, so the whole native view stays in sight; a
   * view cannot be cut to the part of its box that shows. */
  function fit() {
    if (parts === null || !parts.box.isConnected) return;
    const scrolled = document.querySelector(".frame-main")?.scrollTop ?? 0;
    const top = parts.screen.getBoundingClientRect().top + scrolled;
    const { form } = parts.composer;
    const under = form.hidden ? 0 : form.offsetHeight + SCREEN_GAP_PX;
    const height = `${screenHeight(window.innerHeight - under, top)}px`;
    if (parts.screen.style.height !== height) parts.screen.style.height = height;
  }

  function sync() {
    queued = false;
    const box = document.querySelector(BOX);
    if (box !== null && (parts === null || parts.box !== box)) {
      parts = chrome(document, box, terminals, held);
      parts.show = terminals.show;
      parts.mend = terminals.mend;
      fill(parts, terminals.state());
    }
    if (box !== null && !pages.has(box)) pages.set(box, projectPage(window.location.hash));
    if (listed) {
      const page = box === null ? null : pages.get(box);
      terminals.appear(page === null ? null : { ...page, handle: box.getAttribute("data-run") ?? "", title: box.getAttribute("aria-label") });
    }
    fit();
    const now = projectPage(window.location.hash);
    if (held.tags !== null && (now?.project !== held.tags.project || now.tab !== "agents")) held.tags = null;
    deliver();
    terminals.moved();
  }

  function soon() {
    if (queued) return;
    queued = true;
    window.requestAnimationFrame(sync);
  }

  new window.MutationObserver(soon).observe(document.body, { subtree: true, childList: true, attributes: true });
  for (const name of ["resize", "hashchange", "transitionend", "toggle"]) window.addEventListener(name, soon, true);
  window.addEventListener("scroll", soon, true);
  window.setInterval(soon, POLL_MS);
  terminals.list().catch(() => {}).then(() => {
    listed = true;
    soon();
  });
  soon();
  return Object.freeze({ ...terminals, tag });
}
