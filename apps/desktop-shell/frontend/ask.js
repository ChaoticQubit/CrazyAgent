export const ARM_MS = 500;
export const ASK_MS_MAX = 300_000;
const UNSAFE = /(?!\n)[\p{Cc}\p{Cf}\p{Zl}\p{Zp}]/gu;

/** Text safe to show the owner: every control, format and direction character is written out
 * as its code, so nothing in a value reorders or hides what the sheet says. Input: any text.
 * Output: the shown text. */
export function shown(text) {
  return String(text).replace(UNSAFE, (mark) => `\\u{${mark.codePointAt(0).toString(16)}}`);
}

const DECLINED = Object.freeze({ approve: false });

/** The frame's sheet for what only the owner may do. One sheet shows at a time and the rest
 * wait in order. An ask not answered within ASK_MS_MAX of being raised is declined, which is
 * sooner than the host drops an idle session. It is drawn from the shell's ask by textContent, and only a trusted click or
 * key press inside it answers yes. Inputs: the document, the element to draw in, the timers
 * and changed, called when the sheet appears or goes.
 * Output: open, which resolves to the owner's choice for one ask, drop, which declines every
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
    const { backdrop, opener, entry, timer } = sheet;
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
    const { stops } = sheet;
    const at = stops.indexOf(doc.activeElement);
    const step = event.shiftKey ? -1 : 1;
    stops[at < 0 ? 0 : (at + step + stops.length) % stops.length].focus();
  }

  function next() {
    if (sheet !== null || queue.length === 0) return;
    const entry = queue.shift();
    const { ask } = entry;
    const backdrop = el("div", "overlay-backdrop ask-backdrop");
    const panel = el("div", "overlay-panel ask-panel");
    panel.setAttribute("role", "dialog");
    panel.setAttribute("aria-modal", "true");
    panel.setAttribute("aria-labelledby", "ask-title");
    panel.setAttribute("aria-describedby", "ask-words");
    const title = el("h2", "ask-title", `${shown(ask.plugin)} asks you to confirm`);
    title.setAttribute("id", "ask-title");
    const words = el("p", "ask-words", shown(ask.words));
    words.setAttribute("id", "ask-words");
    const name = el("p", "ask-capability", shown(ask.capability));
    const detail = el("pre", "ask-detail", shown(ask.detail));
    detail.setAttribute("tabindex", "0");
    detail.setAttribute("aria-label", "What will be sent");
    const cancel = button("Cancel", "btn");
    const approve = button("Confirm", "btn primary");
    approve.setAttribute("disabled", "");
    const bar = el("div", "ask-bar");
    bar.append(cancel, approve);
    panel.append(title, words, name, detail, bar);
    backdrop.append(panel);
    let armed = false;
    cancel.addEventListener("click", (event) => {
      if (event.isTrusted === true) close(DECLINED);
    });
    approve.addEventListener("click", (event) => {
      if (event.isTrusted === true && armed) close({ approve: true });
    });
    backdrop.addEventListener("keydown", keys);
    const timer = timers.set(() => {
      armed = true;
      approve.removeAttribute("disabled");
    }, ARM_MS);
    sheet = { entry, backdrop, timer, stops: [detail, cancel, approve], opener: doc.activeElement ?? null };
    root.append(backdrop);
    changed();
    cancel.focus();
  }

  return Object.freeze({
    open: (ask, asker) => new Promise((resolve) => {
      const entry = { ask, asker, resolve, bound: null };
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
