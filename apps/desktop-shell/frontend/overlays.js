import { builder } from "./dom.js";
import { matches } from "./route.js";

/** Throws when an overlay belief is broken. Inputs: the belief and what it says. */
function invariant(condition, message) {
  if (!condition) throw new Error(`frame invariant: ${message}`);
}

/** The stack of pages opened over the frame, and which parts of the window are inert. Inputs:
 * the document, the overlay layer, the frame, the column that takes the focus last, the
 * placement table, the open route, the placed pages, the pool, asking, whether the ask sheet
 * is up, and busy, whether something else covers the frame. Output: open, closeTop, count and
 * cover. */
export function createOverlays({ document, layer, shell, main, places, route, pages, pool, asking, busy }) {
  const el = builder(document);
  const stack = [];

  /** Makes the frame and every overlay but the top one inert, as what covers them asks. */
  function cover() {
    const sheet = asking();
    if (stack.length > 0 || sheet || busy()) shell.setAttribute("inert", "");
    else shell.removeAttribute("inert");
    stack.forEach((overlay, spot) => {
      if (spot === stack.length - 1 && !sheet) overlay.backdrop.removeAttribute("inert");
      else overlay.backdrop.setAttribute("inert", "");
    });
  }

  function open(plugin, page) {
    const at = route();
    const index = places.findIndex((place) => place.slot === "overlay" && place.plugin === plugin
      && place.page === page && matches(place.route, at));
    if (index < 0) return false;
    const held = stack.find((overlay) => overlay.entry.id === pages.id(index));
    if (held !== undefined) {
      held.close.focus();
      return true;
    }
    const opener = document.activeElement ?? null;
    const backdrop = el("div", "overlay-backdrop");
    const panel = el("div", "overlay-panel");
    const bar = el("div", "overlay-bar");
    const close = el("button", "btn", "Close");
    close.setAttribute("type", "button");
    close.addEventListener("click", (event) => {
      if (event.isTrusted === true) closeTop();
    });
    bar.append(close);
    panel.append(bar);
    backdrop.append(panel);
    const entry = pages.create(index, panel);
    layer.append(backdrop);
    stack.push({ backdrop, close, entry, opener });
    cover();
    close.focus();
    invariant(stack.length === layer.childNodes.length, "every open overlay is in the layer");
    return true;
  }

  function closeTop() {
    const top = stack.pop();
    if (top === undefined) return false;
    pool.release(top.entry);
    layer.removeChild(top.backdrop);
    cover();
    const next = stack.at(-1);
    const back = top.opener?.isConnected ? top.opener : next?.close ?? main;
    back.focus();
    return true;
  }

  return Object.freeze({ open, closeTop, cover, count: () => stack.length });
}
