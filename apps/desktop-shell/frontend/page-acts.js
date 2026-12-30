import { copyPressed } from "./copy.js";
import { hashForAction } from "./go.js";
import { tagPressed } from "./tag.js";
import { TERMINAL_PLUGINS } from "./terminals.js";

/** Decides what a press on a placed page does: the app carries out a route, a copy, a file tag,
 * a terminal and a press for the editor itself, and hands every other press to the page's plugin. Inputs: the
 * document, the terminals, the ask sheet, the open route, how a hash is opened, the pool and
 * what serves the editor's presses.
 * Output: the act of a page entry's press. */
export function createPageActs({ document, terminals, ask, route, go, pool, editor = null }) {
  function terminal(entry, id) {
    const { plugin } = entry.place;
    if (TERMINAL_PLUGINS.includes(plugin) && terminals?.open(id) === true) return true;
    return Boolean(terminals?.run(plugin, id, {
      ask: (plan) => ask.open(plan, entry.plugin),
      say: (words) => { entry.note.textContent = words; entry.note.scrollIntoView?.({ block: "nearest" }); },
      go: (project) => go(hashForAction(`go:project:terminals:${project}`)),
    }));
  }

  return (entry, id, inputs, pick = false, offered = null, pressed = null) => {
    if (pool.deaf(entry.plugin, pick)) return false;
    const hash = hashForAction(id);
    if (hash !== null) {
      go(hash);
      return true;
    }
    const { plugin } = entry.place;
    if (copyPressed(plugin, id, pressed, document, entry.note)) return true;
    if (tagPressed(plugin, id, pressed, terminals, route(), entry.note)) return true;
    if (terminal(entry, id)) return true;
    const page = { ask: (plan) => ask.open(plan, entry.plugin), go, route: route(), terminals };
    if (editor?.press(plugin, id, pressed, page) === true) return true;
    return pool.press(entry.plugin, { id, inputs, pick, offered });
  };
}
