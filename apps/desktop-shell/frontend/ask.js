import { createFit } from "./ask-fit.js";
import { createSeen } from "./ask-seen.js";

export const ARM_MS = 500;
export const ASK_MS_MAX = 300_000;
export const KEY_BYTES_MAX = 1024;
const UNSAFE = /(?![\n ])[\p{Cc}\p{Cf}\p{Z}\u{2065}\u{e0000}-\u{e001f}]/gu;
/** What else is drawn as nothing; the selector of an emoji stays. */
const UNDRAWN = /(?![\u{fe0e}\u{fe0f}])[\p{DI}\u{2800}\u{e000}\u{fff9}-\u{fffc}\u{13430}-\u{13442}\u{16fe4}\u{1d159}]|(?<!\p{Extended_Pictographic})[\u{fe0e}\u{fe0f}](?!\u{20e3})/gu;
/** More marks on one letter than the sdk takes as plain. */
const MARKS = /\p{M}{9,}/gu;

const BLANKS = /[\s\u{2800}\u{3164}\u{115f}\u{1160}\u{ffa0}]+/gu;
const BLANKS_MAX = 16;
const BLANK_LINES_MAX = 3;

/** Text with each long run of blanks shown short, so it can push no words out of sight. Input:
 * any text. Output: it with such a run as a mark, on its own line when the run broke lines. */
export function squeeze(text) {
  return String(text).replace(BLANKS, (run) => {
    const feeds = run.split("\n").length - 1;
    if (feeds <= BLANK_LINES_MAX && run.length - feeds <= BLANKS_MAX) return run;
    const gap = feeds === 0 ? " " : "\n";
    return `${gap}[blank space]${gap}`;
  });
}

function code(marks) {
  return [...marks].map((mark) => `\\u{${mark.codePointAt(0).toString(16)}}`).join("");
}

/** Text safe to show the owner: every control, format and direction character, every blank that
 * is no plain space and every long run of marks on one letter is written out as codes, so
 * nothing in a value reorders, hides or covers what the sheet says. A long run of plain spaces
 * or line ends is shown short. Input: any text. Output: the shown text. */
export function shown(text) {
  return squeeze(String(text).replace(UNSAFE, code).replace(UNDRAWN, code).replace(MARKS, code));
}

/** Text safe to show on one line: as `shown`, line ends written out too. Input: any text.
 * Output: the shown text. */
function line(text) {
  return shown(text).replace(/\n/gu, "\\u{a}");
}

export const NO_DIALOG = "The folder window did not open. Try again.";

const UNREADABLE_NAME = "The name of that folder, or of a folder it is in, is not readable text. Rename it in your file manager, then pick it again.";

/** The sentence for a folder dialog that gave no folder. Input: its failure's code. */
export const folderFailure = (code) => (code === "folder_name_unreadable" ? UNREADABLE_NAME : NO_DIALOG);

const DECLINED = Object.freeze({ approve: false });

const ACCESS = Object.freeze({ sandboxed: "Sandboxed", own_branch: "Own branch", full: "Full access" });
const NETWORK = Object.freeze({ open: "Open", https: "Port 443 only", none: "None" });
const MODES = Object.freeze({
  type_and_run: Object.freeze({ verb: "Run", says: "It runs in a new terminal of this project, with the access shown above." }),
  type_only: Object.freeze({ verb: "Type it", says: "It is typed into a new terminal of this project. You press Enter." }),
});
const IN_EDITOR = Object.freeze({
  type_and_run: "It runs in a new terminal of the project's editor, with the access shown above.",
  type_only: "It is typed into a new terminal of the project's editor. You press Enter.",
});
const CHANGED = "This changed since you confirmed it, so nothing ran. Check it again.";
const UNTRUSTED = "An agent or this project wrote this line. CrazyAgent can't tell what it does. Run it only if you trust it.";
const UNBOUNDED = "This project has Full access: the command runs with your user's permissions and no sandbox.";
const CUT = "Make the window taller.";
const NARROW = "Make the window wider.";
const UNCONFIRMED = "Nothing is confirmed yet.";

/** Why a sheet cannot be confirmed yet. Inputs: the label of the value that is not read to its
 * end, none for the sheet's own text, and where the unseen part is. Output: the sentence. */
function unseenLine(label, { above, low, narrow = false }) {
  if (narrow) return NARROW;
  if (low) return CUT;
  if (label === null) {
    return above ? "You have not seen all of this. Scroll up to the part you skipped, then you can confirm."
      : "There is more below. Scroll to the end, then you can confirm.";
  }
  return above ? `You have not seen all of ${label}. Scroll up in it, then you can confirm.`
    : `There is more in ${label}. Scroll to its end, then you can confirm.`;
}

/** The frame's sheet for what only the owner may do. One sheet shows at a time and the rest
 * wait in order. An ask not answered within ASK_MS_MAX of being raised is declined, which is
 * sooner than the host drops an idle session. It is drawn from the shell's ask by textContent,
 * and only a trusted click or key press inside it answers yes, one that began while its button
 * was on, after every part that scrolls was on screen to its end. A project's command and one
 * that reaches a remote are confirmed only while all they ask for is in view. Inputs: the
 * document, the element to draw in, the timers and changed, called when the sheet appears or
 * goes.
 * Output: open, which takes the ask, its asker, the folder dialog and what the frame adds:
 * the asking screen's name, a folder already picked or a dialog's failure. It resolves to the
 * owner's choice for that ask, drop, which declines every ask of one asker, and active. */
export function createAsk({ document: doc, root, timers, changed }) {
  const queue = [];
  let sheet = null;

  function el(tag, cls, text = null) {
    const node = doc.createElement(tag);
    node.className = cls;
    if (text !== null) node.textContent = text;
    return node;
  }

  function button(label, cls) {
    const node = el("button", cls, label);
    node.setAttribute("type", "button");
    return node;
  }

  function close(choice) {
    const { backdrop, field, opener, entry, timer, watch } = sheet;
    watch?.disconnect();
    if (field !== null) field.value = "";
    timers.clear(timer);
    root.removeChild(backdrop);
    sheet = null;
    finish(entry, choice);
    next();
    if (sheet === null) {
      changed();
      if (opener?.isConnected) opener.focus();
    }
  }

  function finish(entry, choice) {
    timers.clear(entry.bound);
    entry.resolve(choice);
  }

  function expire(entry) {
    const at = queue.indexOf(entry);
    if (at >= 0) finish(queue.splice(at, 1)[0], DECLINED);
    else if (sheet !== null && sheet.entry === entry) close(DECLINED);
  }

  /** What a sheet for a project's command says. Input: the plan the shell got from the host,
   * with `changed` when it replaces one already confirmed. Output: the title, the confirm
   * label, what stays in view beside the buttons and the parts that scroll, every value drawn
   * as text. */
  function commandParts(plan) {
    const mode = MODES[plan.mode];
    const full = plan.access === "full";
    const command = el("pre", "ask-value", shown(plan.line));
    command.setAttribute("aria-label", "Command");
    const rows = el("dl", "ask-rows");
    for (const [label, value] of [["Folder", line(plan.folder)], ["Access", ACCESS[plan.access]],
      ["Network", full ? "Not limited" : NETWORK[plan.network]]]) {
      rows.append(el("dt", "ask-row", label), el("dd", "ask-value", value));
    }
    const words = el("p", "ask-words", plan.place === "editor" ? IN_EDITOR[plan.mode] : mode.says);
    words.setAttribute("id", "ask-words");
    const pinned = el("div", "ask-pinned");
    pinned.setAttribute("id", "ask-pinned");
    if (plan.changed) pinned.append(el("p", "ask-words", CHANGED));
    pinned.append(command, rows);
    if (full) pinned.append(el("p", "ask-words", UNBOUNDED));
    return { title: "Run this command?", verb: mode.verb, pinned, parts: [words, el("p", "ask-words", UNTRUSTED)] };
  }

  /** The rows of an ask. Input: each row's label, its text and "long" for one that may take
   * many lines, which scrolls in a few. Output: the list and the parts that scroll. */
  function rowsOf(asked) {
    const rows = el("dl", "ask-rows");
    const long = [];
    let said = null;
    for (const [label, value, size] of asked) {
      if (label !== said) rows.append(el("dt", "ask-row", shown(label)));
      const text = el("dd", size === "long" ? "ask-value ask-long" : "ask-value", shown(value));
      if (size === "long") {
        text.setAttribute("tabindex", "0");
        text.setAttribute("aria-label", shown(label));
        long.push(text);
      }
      rows.append(text);
      said = label;
    }
    return { rows, long };
  }

  /** What a sheet for a command that reaches a remote says. Inputs: the ask and what the frame
   * adds. Output: the title, the confirm label, the asker, the rows, which stay in view beside
   * the buttons, those of them that scroll, and the words. */
  function remoteParts(ask, from) {
    const { rows, long } = rowsOf(ask.rows);
    const pinned = el("div", "ask-pinned");
    pinned.setAttribute("id", "ask-pinned");
    pinned.append(rows);
    const words = el("p", "ask-words", shown(ask.words));
    words.setAttribute("id", "ask-words");
    const asker = el("p", "ask-asker", `Asked by the ${from.screen} screen.`);
    return { title: shown(ask.action), verb: ask.verb, asker, pinned, long, parts: [words] };
  }

  /** What a sheet for a plugin's or a screen's ask says. Inputs: the ask and what the frame
   * adds. Output: the title, the asker, the body's parts, the fold's summary and the box the
   * sent words are in. */
  function askedParts(ask, from) {
    const wantsFolder = ask.kind === "folder";
    const asker = el("p", "ask-asker", from.screen === undefined
      ? `Asked by an outside plugin, "${line(ask.plugin)}".` : `Asked by the ${from.screen} screen.`);
    const words = el("p", "ask-words", shown(ask.words));
    words.setAttribute("id", "ask-words");
    const { rows } = rowsOf(ask.rows.map(([label, value]) => [label, value]));
    const sent = from.picked ?? ask.detail;
    const detail = el("pre", "ask-detail", sent === "" ? (from.failed ?? "") : shown(sent));
    const caption = wantsFolder ? "Folder you picked" : "Everything that will be sent";
    detail.setAttribute("aria-label", caption);
    const parts = [words, rows];
    let summary = null;
    if ((sent !== "" || from.failed !== undefined) && !wantsFolder) {
      const fold = el("details", "ask-fold");
      if (ask.open === true) fold.setAttribute("open", "");
      summary = el("summary", "ask-row", caption);
      fold.append(summary, detail);
      parts.push(fold);
    } else if (wantsFolder) parts.push(el("p", "ask-row", caption), detail);
    const verb = ask.kind === "secret" ? "Save key" : "Confirm";
    return { title: shown(ask.action), asker, parts, summary, detail, verb: wantsFolder ? "Choose folder" : verb };
  }

  function keys(event) {
    event.stopPropagation?.();
    if (event.isTrusted !== true) return;
    if (event.key === "Escape") {
      event.preventDefault();
      close(DECLINED);
      return;
    }
    if (event.key !== "Tab") return turn(event);
    event.preventDefault();
    const stops = sheet.stops.filter((node) => !sheet.skips || node.getAttribute("disabled") === null);
    const at = stops.indexOf(doc.activeElement);
    const step = event.shiftKey ? -1 : 1;
    stops[at < 0 ? 0 : (at + step + stops.length) % stops.length].focus();
  }

  /** Scrolls the part that has focus, else the first not read to its end. Space scrolls only
   * from a part that scrolls, and the keys that move in the key field stay its own. */
  function turn(event) {
    const { scrolled, field } = sheet;
    const at = doc.activeElement;
    const focused = scrolled.find(({ node }) => node === at);
    if (event.metaKey || event.ctrlKey || event.altKey || (event.key === " " && focused === undefined)) return;
    if (field !== null && at === field && !event.key.startsWith("Page")) return;
    const { node, seen } = focused ?? scrolled.find((part) => part.unread !== null) ?? scrolled.at(-1);
    const top = seen.to(event.key, event.shiftKey);
    if (top === null) return;
    event.preventDefault();
    node.scrollTop = top;
  }

  function next() {
    if (sheet !== null || queue.length === 0) return;
    const entry = queue.shift();
    const { ask, from } = entry;
    const wantsKey = ask.kind === "secret";
    const wantsFolder = ask.kind === "folder";
    const backdrop = el("div", "overlay-backdrop ask-backdrop");
    const panel = el("div", "overlay-panel ask-panel");
    panel.setAttribute("role", "dialog");
    panel.setAttribute("aria-modal", "true");
    panel.setAttribute("aria-labelledby", "ask-title");
    const drawn = { run: commandParts, push: remoteParts }[ask.kind] ?? askedParts;
    const made = drawn(ask, from);
    const { summary = null, detail = null, pinned = null, long = [] } = made;
    panel.setAttribute("aria-describedby", `${pinned === null ? "" : "ask-pinned "}ask-words ask-more`);
    const title = el("h2", "ask-title", made.title);
    title.setAttribute("id", "ask-title");
    const body = el("div", "ask-body");
    body.setAttribute("tabindex", "0");
    body.append(...made.parts);
    const cancel = button("Cancel", "btn");
    const approve = button(made.verb, "btn primary");
    approve.setAttribute("disabled", "");
    const bar = el("div", "ask-bar");
    bar.append(cancel, approve);
    let field = null;
    const extra = [];
    if (wantsKey) {
      const to = ask.hosts.length === 0 ? "No address is allowed to receive this key."
        : `This key can only be sent to ${ask.hosts.map(shown).join(", ")}.`;
      const label = el("label", "ask-label", "Key");
      label.setAttribute("for", "ask-key");
      field = el("input", "input ask-key");
      for (const [attr, value] of [["id", "ask-key"], ["type", "password"], ["autocomplete", "off"],
        ["spellcheck", "false"], ["maxlength", String(KEY_BYTES_MAX)]]) field.setAttribute(attr, value);
      body.append(el("p", "ask-hosts", to));
      extra.push(label, field);
    }
    const cut = pinned !== null ? el("p", "ask-hosts", CUT) : null;
    if (cut !== null) {
      cut.setAttribute("role", "status");
      cut.hidden = true;
      extra.push(cut);
    }
    const more = el("p", "ask-more", "");
    more.setAttribute("id", "ask-more");
    more.setAttribute("role", "status");
    more.hidden = true;
    extra.push(more);
    panel.append(title, ...[made.asker, pinned].filter(Boolean), body, ...extra, bar);
    backdrop.append(panel);
    const scrolled = [...long, body].map((node) => (
      { node, label: node === body ? null : node.getAttribute("aria-label"), seen: createSeen(node), unread: null }));
    let armed = false;
    let ready = false;
    let early = false;
    let pressed = false;
    const fit = createFit(panel, [title, made.asker, pinned, body].filter(Boolean));
    let inside = true;
    /** The window's size at which a part was too low to read in. It is so until the window has
     * another one: the shorter line that says it would else make room for the longer one. */
    let lowAt = null;
    const unseen = () => {
      for (const part of scrolled) part.unread = part.seen.look();
      if (!inside) return { label: null, unread: { narrow: true } };
      const size = `${backdrop.clientWidth} ${backdrop.clientHeight}`;
      if (scrolled.some(({ unread }) => unread?.low)) lowAt = size;
      if (lowAt === size) return { label: null, unread: { low: true } };
      return scrolled.find((part) => part.unread !== null);
    };
    const say = (part) => {
      const line = part === undefined ? "" : unseenLine(part.label, part.unread);
      const said = pressed && line !== "" ? `${UNCONFIRMED} ${line}` : line;
      if (more.textContent !== said) more.textContent = said;
      const moved = more.hidden !== (line === "");
      more.hidden = line === "";
      return moved;
    };
    /** Sets the button and its reason to what is in view. Input: whether what is in view is on
     * screen, and so counts as seen. The reason takes room, so a look that shows or hides it is
     * done again. */
    const measure = (drawn) => {
      const fitted = fit();
      inside = fitted.inside;
      if (fitted.changed) for (const { seen } of scrolled) seen.forget();
      const whole = pinned === null || pinned.scrollHeight - pinned.clientHeight <= 1;
      if (cut !== null) cut.hidden = whole;
      let part = unseen();
      if (part === undefined) pressed = false;
      if (say(whole ? part : undefined)) {
        part = unseen();
        say(whole ? part : undefined);
      }
      if (drawn) for (const { seen } of scrolled) seen.keep();
      const open = armed && whole;
      if (ready && !(open && part === undefined)) early = true;
      ready = open && part === undefined;
      if (!open) {
        if (doc.activeElement === approve) cancel.focus();
        approve.setAttribute("disabled", "");
      } else approve.removeAttribute("disabled");
      if (part === undefined) {
        approve.removeAttribute("aria-disabled");
        approve.removeAttribute("aria-describedby");
      } else {
        approve.setAttribute("aria-disabled", "true");
        approve.setAttribute("aria-describedby", "ask-more");
      }
    };
    const begun = (event) => {
      if (event.repeat !== true) early = !ready;
    };
    for (const type of ["pointerdown", "mousedown", "keydown"]) panel.addEventListener(type, begun, true);
    let picked = from.picked !== undefined;
    let choosing = false;
    if (picked) approve.textContent = "Confirm";
    const choose = () => {
      if (choosing) return;
      choosing = true;
      entry.choose().then((answer) => {
        if (sheet === null || sheet.entry !== entry) return;
        choosing = false;
        if (answer.failed !== undefined) detail.textContent = folderFailure(answer.failed);
        if (answer.path === undefined) return;
        picked = true;
        detail.textContent = shown(answer.path);
        approve.textContent = "Confirm";
        for (const { seen } of scrolled) seen.forget();
        measure(true);
      });
    };
    cancel.addEventListener("click", (event) => {
      if (event.isTrusted === true) close(DECLINED);
    });
    const agree = () => {
      measure(false);
      if (!ready || early) {
        pressed = !ready;
        measure(false);
        return;
      }
      if (wantsFolder && !picked) return choose();
      if (field === null) return close({ approve: true });
      const key = field.value;
      if (key === "") return;
      field.value = "";
      close({ approve: true, key });
    };
    approve.addEventListener("click", (event) => {
      if (event.isTrusted !== true) return;
      agree();
      if (pressed && sheet?.entry === entry) approve.focus();
    });
    field?.addEventListener("keydown", (event) => {
      if (event.isTrusted !== true || event.key !== "Enter") return;
      event.preventDefault();
      agree();
    });
    backdrop.addEventListener("keydown", keys);
    const timer = timers.set(() => {
      armed = true;
      measure(true);
    }, ARM_MS);
    for (const { node, seen } of scrolled) {
      node.addEventListener("scroll", () => measure(true));
      node.addEventListener("wheel", (event) => {
        const top = event.ctrlKey ? null : seen.turned(event.deltaY);
        if (top === null) return;
        event.preventDefault();
        node.scrollTop = top;
      }, { passive: false });
    }
    const Watch = doc.defaultView?.ResizeObserver;
    const watch = Watch === undefined ? null : new Watch(() => measure(true));
    const sized = [backdrop, ...(pinned === null ? [] : [pinned, ...pinned.childNodes]), ...long, body, ...body.childNodes];
    for (const node of watch === null ? [] : sized) watch.observe(node);
    const stops = [...long, body, summary, field, cancel, approve].filter((node) => node !== null);
    sheet = { entry, backdrop, field, timer, watch, stops, scrolled, skips: pinned !== null, opener: doc.activeElement ?? null };
    root.append(backdrop);
    changed();
    (field ?? cancel).focus();
    measure(true);
  }

  return Object.freeze({
    open: (ask, asker, choose, from = {}) => new Promise((resolve) => {
      const entry = { ask, asker, choose, from, resolve, bound: null };
      entry.bound = timers.set(() => expire(entry), ASK_MS_MAX);
      queue.push(entry);
      next();
    }),
    drop: (asker) => {
      for (let at = queue.length - 1; at >= 0; at -= 1) {
        if (queue[at].asker === asker) finish(queue.splice(at, 1)[0], DECLINED);
      }
      if (sheet !== null && sheet.entry.asker === asker) close(DECLINED);
    },
    active: () => sheet !== null,
  });
}
