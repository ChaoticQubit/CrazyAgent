import { builder } from "./dom.js";
import { hashForAction } from "./go.js";
import { createMount } from "./mount.js";
import { matches, parseRoute } from "./route.js";
import { view } from "./view.js";

/** Throws when a placement belief is broken. Inputs: the belief and what it says. */
function invariant(condition, message) {
  if (!condition) throw new Error(`frame invariant: ${message}`);
}

/** The placed pages of the window: builds one from its row of the placement table, draws a
 * plugin's state on it and keeps each region of the frame to the pages of the open route.
 * Inputs: the document, the placement table, the open route, the switched-off plugins, the
 * pool, the notices and the act of a press. Output: id, create, draw, sync and mark. */
export function createPages({ document, places, route, switched, pool, notices, act }) {
  const el = builder(document);
  const placed = new Map();

  function targetOf(place) {
    const at = route();
    return place.target === "id" && at.name === "project"
      ? Object.freeze({ kind: "project", id: at.id })
      : Object.freeze({ kind: "none" });
  }

  function idOf(index) {
    const { id } = targetOf(places[index]);
    return id === undefined ? `p${index}` : `p${index}:${id}`;
  }

  /** Builds the page of one row under a parent and puts it on its plugin. Inputs: the row's
   * index and the parent. Output: the page entry. */
  function create(index, parent) {
    const place = places[index];
    const wrap = el("section", "frame-page");
    wrap.setAttribute("data-plugin", place.plugin);
    const container = el("div", "frame-view");
    const note = el("p", "frame-error");
    wrap.append(container, note);
    const entry = { id: idOf(index), target: targetOf(place), scope: `pg${index}`, place, wrap, note, mount: null, plugin: null };
    entry.mount = createMount(document, container, {
      retry: () => pool.reopen(entry.plugin),
      act: (...press) => act(entry, ...press),
    });
    parent.append(wrap);
    pool.acquire(entry);
    return entry;
  }

  /** Marks the sidebar control that leads to the open project, whichever tab is open, and
   * gives each project row its name as hover text. Input: the node to walk. */
  function mark(node) {
    const id = node.getAttribute?.("data-go") ?? null;
    if (id !== null) {
      const hash = hashForAction(id);
      const at = route();
      const open = hash !== null && at.name === "project" && parseRoute(hash).id === at.id;
      if (open) node.setAttribute("aria-current", "true");
      else node.removeAttribute("aria-current");
      const name = [...node.childNodes].find((kid) => typeof kid.className === "string" && kid.className.startsWith("ui-text"));
      if (name !== undefined) node.setAttribute("title", name.textContent);
    }
    for (const kid of node.childNodes) mark(kid);
  }

  /** Draws a plugin's state on a page, as text and controls only. Inputs: the page entry and
   * the state. */
  function draw(entry, state) {
    try {
      const shown = state.kind === "drawn" ? state.reply.page : state.page;
      entry.mount.update(view(shown, entry.scope));
      entry.note.textContent = notices.words(entry.plugin);
      if (entry.place.slot === "nav") mark(entry.wrap);
      entry.read?.(shown);
    } catch (error) {
      entry.note.textContent = `page error ${error.message}`;
    }
  }

  function wanted(slot) {
    const at = route();
    const found = [];
    places.forEach((place, index) => {
      if (place.slot === slot && matches(place.route, at) && !switched.hides(place, at)) found.push(index);
    });
    return found;
  }

  /** Puts in a region exactly the pages the open route places there, in table order, keeping
   * those already drawn. Inputs: the slot and the region. */
  function sync(slot, region) {
    const indexes = wanted(slot);
    const ids = new Set(indexes.map(idOf));
    for (const [id, entry] of placed) {
      if (entry.place.slot !== slot || ids.has(id)) continue;
      pool.release(entry);
      region.removeChild(entry.wrap);
      placed.delete(id);
    }
    for (const index of indexes) {
      if (!placed.has(idOf(index))) placed.set(idOf(index), create(index, region));
    }
    let ref = null;
    for (let spot = indexes.length - 1; spot >= 0; spot -= 1) {
      const entry = placed.get(idOf(indexes[spot]));
      if (entry.wrap.parentNode !== region || entry.wrap.nextSibling !== ref) region.insertBefore(entry.wrap, ref);
      ref = entry.wrap;
    }
    invariant(region.childNodes.length === indexes.length, "a region holds exactly its placed pages");
  }

  return Object.freeze({ id: idOf, create, draw, sync, mark });
}
