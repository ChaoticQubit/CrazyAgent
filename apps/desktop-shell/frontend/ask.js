export const ARM_MS = 500;
export const ASK_MS_MAX = 300_000;
export const KEY_BYTES_MAX = 1024;
const UNSAFE = /(?!\n)[\p{Cc}\p{Cf}\p{Zl}\p{Zp}\u{2065}\u{e0000}-\u{e001f}]/gu;

/** Text safe to show the owner: every control, format and direction character is written out
 * as its code, so nothing in a value reorders or hides what the sheet says. Input: any text.
 * Output: the shown text. */
export function shown(text) {
  return String(text).replace(UNSAFE, (mark) => `\\u{${mark.codePointAt(0).toString(16)}}`);
}

/** Text safe to show on one line: as `shown`, line ends written out too. Input: any text.
 * Output: the shown text. */
function line(text) {
  return shown(text).replace(/\n/gu, "\\u{a}");
}

export const NO_DIALOG = "The folder window did not open. Try again.";

const DECLINED = Object.freeze({ approve: false });

const ACCESS = Object.freeze({ sandboxed: "Sandboxed", own_branch: "Own branch", full: "Full access" });
const NETWORK = Object.freeze({ open: "Open", https: "Port 443 only", none: "None" });
const MODES = Object.freeze({
  type_and_run: Object.freeze({ verb: "Run", says: "It runs in a new terminal of this project, at this project's access level." }),
  type_only: Object.freeze({ verb: "Type it", says: "It is typed into a new terminal of this project. You press Enter." }),
});
const CHANGED = "This changed since you confirmed it, so nothing ran. Check it again.";
const UNTRUSTED = "An agent or this project wrote this line. CrazyAgent can't tell what it does. Run it only if you trust it.";
const UNBOUNDED = "This project has Full access: the command runs with your user's permissions and no sandbox.";
const UNSEEN = "Scroll to the end first.";

/** The frame's sheet for what only the owner may do. One sheet shows at a time and the rest
 * wait in order. An ask not answered within ASK_MS_MAX of being raised is declined, which is
 * sooner than the host drops an idle session. It is drawn from the shell's ask by textContent, and only a trusted click or
 * key press inside it answers yes. Inputs: the document, the element to draw in, the timers
 * and changed, called when the sheet appears or goes.
 * Output: open, which takes the ask, its asker, the folder dialog and what the frame adds:
 * the asking screen's name, a folder already picked or a dialog's failure. It resolves to the
 * owner's choice for that ask, drop, which declines every
 * ask of one asker, and active. */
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
    const { backdrop, field, opener, entry, timer } = sheet;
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
   * label and the body's parts, every value drawn as text. */
  function commandParts(plan) {
    const mode = MODES[plan.mode];
    const full = plan.access === "full";
    const command = el("pre", "ask-value", shown(plan.line));
    command.setAttribute("id", "ask-command");
    command.setAttribute("aria-label", "Command");
    const rows = el("dl", "ask-rows");
    for (const [label, value] of [["Folder", line(plan.folder)], ["Access", ACCESS[plan.access]],
      ["Network", full ? "Not limited" : NETWORK[plan.network]]]) {
      rows.append(el("dt", "ask-row", label), el("dd", "ask-value", value));
    }
    const words = el("p", "ask-words", mode.says);
    words.setAttribute("id", "ask-words");
    const parts = [command, rows, words, el("p", "ask-words", UNTRUSTED)];
    if (full) parts.push(el("p", "ask-words", UNBOUNDED));
    if (plan.changed) parts.unshift(el("p", "ask-words", CHANGED));
    return { title: "Run this command?", verb: mode.verb, parts };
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
    const rows = el("dl", "ask-rows");
    let said = null;
    for (const [label, value] of ask.rows) {
      if (label !== said) rows.append(el("dt", "ask-row", shown(label)));
      rows.append(el("dd", "ask-value", shown(value)));
      said = label;
    }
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
    if (event.key !== "Tab") return;
    event.preventDefault();
    const stops = sheet.stops.filter((node) => !sheet.skips || node.getAttribute("disabled") === null);
    const at = stops.indexOf(doc.activeElement);
    const step = event.shiftKey ? -1 : 1;
    stops[at < 0 ? 0 : (at + step + stops.length) % stops.length].focus();
  }

  function next() {
    if (sheet !== null || queue.length === 0) return;
    const entry = queue.shift();
    const { ask, from } = entry;
    const wantsKey = ask.kind === "secret";
    const wantsFolder = ask.kind === "folder";
    const runs = ask.kind === "run";
    const backdrop = el("div", "overlay-backdrop ask-backdrop");
    const panel = el("div", "overlay-panel ask-panel");
    panel.setAttribute("role", "dialog");
    panel.setAttribute("aria-modal", "true");
    panel.setAttribute("aria-labelledby", "ask-title");
    panel.setAttribute("aria-describedby", runs ? "ask-command ask-words" : "ask-words");
    const made = runs ? commandParts(ask) : askedParts(ask, from);
    const { summary = null, detail = null } = made;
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
    const more = runs ? el("p", "ask-hosts", UNSEEN) : null;
    if (more !== null) {
      more.hidden = true;
      extra.push(more);
    }
    panel.append(title, ...(made.asker ? [made.asker] : []), body, ...extra, bar);
    backdrop.append(panel);
    let armed = false;
    let ready = false;
    const enable = () => {
      if (!armed || ready) return;
      const unseen = runs && body.scrollHeight - body.scrollTop - body.clientHeight > 1;
      if (more !== null) more.hidden = !unseen;
      if (unseen) return;
      ready = true;
      approve.removeAttribute("disabled");
    };
    let picked = from.picked !== undefined;
    let choosing = false;
    if (picked) approve.textContent = "Confirm";
    const choose = () => {
      if (choosing) return;
      choosing = true;
      entry.choose().then((answer) => {
        if (sheet === null || sheet.entry !== entry) return;
        choosing = false;
        if (answer.failed !== undefined) detail.textContent = NO_DIALOG;
        if (answer.path === undefined) return;
        picked = true;
        detail.textContent = shown(answer.path);
        approve.textContent = "Confirm";
      });
    };
    cancel.addEventListener("click", (event) => {
      if (event.isTrusted === true) close(DECLINED);
    });
    const agree = () => {
      if (!ready) return;
      if (wantsFolder && !picked) return choose();
      if (field === null) return close({ approve: true });
      const key = field.value;
      if (key === "") return;
      field.value = "";
      close({ approve: true, key });
    };
    approve.addEventListener("click", (event) => {
      if (event.isTrusted === true) agree();
    });
    field?.addEventListener("keydown", (event) => {
      if (event.isTrusted !== true || event.key !== "Enter") return;
      event.preventDefault();
      agree();
    });
    backdrop.addEventListener("keydown", keys);
    const timer = timers.set(() => {
      armed = true;
      enable();
    }, ARM_MS);
    if (runs) {
      body.addEventListener("scroll", enable);
      const Watch = doc.defaultView?.ResizeObserver;
      if (Watch !== undefined) new Watch(enable).observe(body);
    }
    const stops = [body, summary, field, cancel, approve].filter((node) => node !== null);
    sheet = { entry, backdrop, field, timer, stops, skips: runs, opener: doc.activeElement ?? null };
    root.append(backdrop);
    changed();
    (field ?? cancel).focus();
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
