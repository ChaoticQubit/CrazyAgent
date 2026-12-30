import { FROZEN, UNCERTAIN } from "./answers.js";
import { builder } from "./dom.js";

/** Keeps what the app tells the owner about a plugin beside its pages: the notice about an
 * act, that the page shows old state, and that the host will not feed it. Input: the document.
 * Output: show, say, unconfirmed, stale, freeze, words, thaw and catchUp. */
export function createNotices({ document }) {
  const el = builder(document);
  const said = new WeakMap();
  const boxes = new WeakMap();
  const behind = new WeakSet();
  const frozen = new WeakSet();

  /** Puts its plugin's notice on a page, or takes it off when there is none. Dismiss closes it
   * and sends nothing, since the host keeps no change for the window. Input: the page entry. */
  function show(entry) {
    const old = boxes.get(entry);
    if (old !== undefined) entry.wrap.removeChild(old);
    boxes.delete(entry);
    const { plugin } = entry;
    const words = said.get(plugin) ?? "";
    if (words === "") return;
    const dismiss = el("button", "btn", "Dismiss");
    dismiss.setAttribute("type", "button");
    dismiss.addEventListener("click", (event) => {
      if (event.isTrusted === true) say(plugin, "");
    });
    const box = el("div", "frame-notice");
    box.setAttribute("role", "status");
    box.append(el("p", "frame-error", words), dismiss);
    boxes.set(entry, box);
    entry.wrap.append(box);
  }

  function say(plugin, words) {
    said.set(plugin, words);
    for (const entry of plugin.users) show(entry);
  }

  const words = (plugin) => (frozen.has(plugin) ? FROZEN : "");

  return Object.freeze({
    show,
    say,
    words,

    /** Raises the notice after an act that got no reply, and marks the plugin to draw again
     * once the host answers, since only the host knows whether the change landed. */
    unconfirmed(plugin) {
      behind.add(plugin);
      say(plugin, UNCERTAIN);
    },

    stale: (plugin) => behind.has(plugin),

    thaw(plugin) {
      frozen.delete(plugin);
    },

    /** Marks the plugins the host will not feed, which their pages say. Inputs: the plugins
     * and the refused list of one pull. */
    freeze(plugins, refused) {
      const names = new Set(refused.map((one) => one.plugin));
      for (const plugin of plugins) {
        const refusedNow = names.has(plugin.name);
        if (refusedNow === frozen.has(plugin)) continue;
        if (refusedNow) frozen.add(plugin);
        else frozen.delete(plugin);
        for (const entry of plugin.users) entry.note.textContent = words(plugin);
      }
    },

    /** Draws again each plugin whose page shows old state. Inputs: the plugins and how one is
     * drawn again. */
    catchUp(plugins, redraw) {
      for (const plugin of plugins) {
        if (!behind.delete(plugin)) continue;
        redraw(plugin);
      }
    },
  });
}
