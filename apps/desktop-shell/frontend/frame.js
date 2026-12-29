import { createAsk } from "./ask.js";
import { dispatch, keyHints, keyTable } from "./keys.js";
import { builder } from "./dom.js";
import { createFreshness } from "./freshness.js";
import { copyPressed } from "./copy.js";
import { hashForAction } from "./go.js";
import { createGoTo, goToTargets, listedProjects } from "./goto.js";
import { createGoToLive } from "./goto-live.js";
import { createKeep } from "./keep.js";
import { createMount } from "./mount.js";
import { createNotices } from "./notices.js";
import { createPool } from "./pool.js";
import { startPulls } from "./pull.js";
import { KEYS_HELP, PLACES, checkPlaces, openTab, projectTabs } from "./places.js";
import { formatRoute, matches, parseRoute, withSegment } from "./route.js";
import { createSections } from "./sections.js";
import { createSwitched } from "./switched.js";
import { openArea, shownGroups } from "./settings.js";
import { TERMINAL_AREA } from "./terminal-settings.js";
import { THEME_AREA } from "./theme.js";
import { view } from "./view.js";
import { tagPressed } from "./tag.js";
import { TERMINAL_PLUGINS } from "./terminals.js";

export const LAST_PROJECT_KEY = "crazyagent.last-project";
const PROJECT_ID_MAX = 256;

export { ACT_DWELL_MS } from "./pool.js";
export { PULL_MS } from "./pull.js";

/** Throws when a frame belief is broken. Inputs: the belief and what it says. */
function invariant(condition, message) {
  if (!condition) throw new Error(`frame invariant: ${message}`);
}

/** Builds the app frame in a root element and runs it: hash routes, the placement table's
 * pages in the nav, head, tab strip, main column and overlay layer, the key table, and the redraw
 * feed. Text goes by textContent only. Only trusted events act. Input: the environment
 * (document, root, target, location, history, storage, start, timers, modifier, places,
 * session, onLink).
 * Output: the frame with go, key, open, close and feed. */
export function createFrame(env) {
  const places = checkPlaces(env.places ?? PLACES);
  const own = env.terminal === undefined ? [THEME_AREA] : [THEME_AREA, TERMINAL_AREA];
  const settings = [...places, ...own.map((area) => ({ route: `settings/${area}`, slot: "main" }))];
  const doc = env.document;
  const mac = env.modifier === "Cmd";
  const table = keyTable(mac);
  const keys = keyHints(table, env.modifier);
  const memory = createKeep(env.storage);
  const placed = new Map();
  const overlays = [];
  let route = parseRoute("");
  let wantsNewProject = false;
  const now = () => env.timers.now?.() ?? performance.now();

  const el = builder(doc);

  const shell = el("div", "frame");
  const nav = el("nav", "frame-nav");
  nav.setAttribute("aria-label", "App");
  const navPages = el("div", "frame-nav-pages");
  const body = el("div", "frame-body");
  const head = el("div", "frame-head");
  const switched = createSwitched({ places, settings, read: env.session?.switches, changed: () => go(env.location.hash) });
  const sections = createSections({ document: doc, storage: env.storage, mac, places, settings, switched, newProject: () => newProject(), terminal: env.terminal, themed: env.themed });
  const { links, tabs, areas } = sections;
  const main = el("main", "frame-main");
  main.setAttribute("tabindex", "-1");
  const layer = el("div", "overlay-layer");
  nav.append(sections.brand, navPages, links, sections.foot);
  body.append(head, tabs, areas, main);
  shell.append(nav, body);
  env.root.append(shell, layer);
  const ask = createAsk({ document: doc, root: env.root, timers: env.timers, changed: () => refreshInert() });
  const goTo = createGoTo({ document: doc, root: env.root, pick: (target) => run(target), changed: () => { refreshInert(); live.sync(); }, typed: (text) => live.typed(text) });
  const freshness = createFreshness({ keys });
  const notices = createNotices({ document: doc });
  const pool = createPool({
    document: doc, timers: env.timers, start: env.start, modifier: env.modifier, keys, session: env.session,
    ask, places, memory, freshness, notices, now, at: () => formatRoute(route),
    changed: () => refreshInert(),
    draw: (entry, state) => drawEntry(entry, state),
    settled: () => switched.refresh(),
    drawn: (plugin, reply, from) => {
      startNewProject();
      live.drawn(plugin);
      if (from !== null) follow(reply.go, from);
    },
  });

  function drawEntry(entry, state) {
    try {
      const shown = state.kind === "drawn" ? state.reply.page : state.page;
      entry.mount.update(view(shown, entry.scope));
      entry.note.textContent = notices.words(entry.plugin);
      if (entry.place.slot === "nav") markOpen(entry.wrap);
      entry.read?.(shown);
    } catch (error) {
      entry.note.textContent = `page error ${error.message}`;
    }
  }

  function goHash(hash) {
    while (closeTop());
    env.location.hash = hash;
  }

  /** Obeys a reply's `go` as a press on a `go:` button would, unless the owner has left the
   * route the press was made on. Inputs: the id, if any, and that route's hash. */
  function follow(id, from) {
    const hash = hashForAction(id);
    if (hash !== null && from === formatRoute(route)) goHash(hash);
  }

  function targetOf(place) {
    return place.target === "id" && route.name === "project"
      ? Object.freeze({ kind: "project", id: route.id })
      : Object.freeze({ kind: "none" });
  }

  function idOf(index) {
    const { id } = targetOf(places[index]);
    return id === undefined ? `p${index}` : `p${index}:${id}`;
  }

  function entryFor(index, parent) {
    const place = places[index];
    const wrap = el("section", "frame-page");
    wrap.setAttribute("data-plugin", place.plugin);
    const container = el("div", "frame-view");
    const note = el("p", "frame-error");
    wrap.append(container, note);
    const entry = { id: idOf(index), target: targetOf(place), scope: `pg${index}`, place, wrap, note, mount: null, plugin: null };
    entry.mount = createMount(doc, container, {
      retry: () => pool.reopen(entry.plugin),
      act: (id, inputs, pick = false, offered = null, pressed = null) => {
        if (pool.deaf(entry.plugin, pick)) return false;
        const hash = hashForAction(id);
        if (hash !== null) {
          goHash(hash);
          return true;
        }
        if (copyPressed(place.plugin, id, pressed, doc, entry.note)) return true;
        if (tagPressed(place.plugin, id, pressed, env.terminals, route, entry.note)) return true;
        if (TERMINAL_PLUGINS.includes(place.plugin) && env.terminals?.open(id) === true) return true;
        if (env.terminals?.run(place.plugin, id, {
          ask: (plan) => ask.open(plan, entry.plugin),
          say: (words) => { entry.note.textContent = words; entry.note.scrollIntoView?.({ block: "nearest" }); },
          go: (project) => goHash(hashForAction(`go:project:terminals:${project}`)),
        })) return true;
        return pool.press(entry.plugin, { id, inputs, pick, offered });
      },
    });
    parent.append(wrap);
    pool.acquire(entry);
    return entry;
  }

  function wanted(slot) {
    const found = [];
    places.forEach((place, index) => {
      if (place.slot === slot && matches(place.route, route) && !switched.hides(place, route)) found.push(index);
    });
    return found;
  }

  function syncRegion(slot, region) {
    const indexes = wanted(slot);
    const ids = new Set(indexes.map(idOf));
    for (const [id, entry] of placed) {
      if (entry.place.slot !== slot || ids.has(id)) continue;
      pool.release(entry);
      region.removeChild(entry.wrap);
      placed.delete(id);
    }
    for (const index of indexes) {
      if (!placed.has(idOf(index))) placed.set(idOf(index), entryFor(index, region));
    }
    let ref = null;
    for (let at = indexes.length - 1; at >= 0; at -= 1) {
      const entry = placed.get(idOf(indexes[at]));
      if (entry.wrap.parentNode !== region || entry.wrap.nextSibling !== ref) region.insertBefore(entry.wrap, ref);
      ref = entry.wrap;
    }
    invariant(region.childNodes.length === indexes.length, "a region holds exactly its placed pages");
  }

  /** Marks the sidebar control that leads to the open project, whichever tab is open, and
   * gives each project row its name as hover text. Input: the node to walk. */
  function markOpen(node) {
    const id = node.getAttribute?.("data-go") ?? null;
    if (id !== null) {
      const hash = hashForAction(id);
      const open = hash !== null && route.name === "project" && parseRoute(hash).id === route.id;
      if (open) node.setAttribute("aria-current", "true");
      else node.removeAttribute("aria-current");
      const name = [...node.childNodes].find((kid) => typeof kid.className === "string" && kid.className.startsWith("ui-text"));
      if (name !== undefined) node.setAttribute("title", name.textContent);
    }
    for (const kid of node.childNodes) markOpen(kid);
  }

  function saveLastProject() {
    if (route.name !== "project" || route.id.length > PROJECT_ID_MAX) return;
    try {
      env.storage.setItem(LAST_PROJECT_KEY, route.id);
    } catch {
      return;
    }
  }

  function within(node, root) {
    for (let at = node; at !== null && at !== undefined; at = at.parentNode) if (at === root) return true;
    return false;
  }

  function go(hash) {
    const held = doc.activeElement;
    const inside = within(held, shell);
    const redrawn = [links, tabs, areas].some((region) => within(held, region));
    const before = formatRoute(route);
    route = parseRoute(hash);
    if (route.name === "settings") route = { name: "settings", area: openArea(own.includes(route.area) ? settings : places, route.area) };
    if (route.name === "project") route = { ...route, tab: openTab(places, route.tab) };
    const canonical = formatRoute(route);
    if (hash !== canonical) env.history.replaceState(null, "", canonical);
    saveLastProject();
    sections.draw(route, body);
    syncRegion("nav", navPages);
    sections.clearMain(main);
    syncRegion("head", head);
    syncRegion("main", main);
    sections.drawMain(route, main);
    if (route.name !== "home") wantsNewProject = false;
    else startNewProject();
    markOpen(navPages); live.moved();
    if (canonical !== before) main.scrollTop = 0;
    if (redrawn || (inside && !within(held, shell))) main.focus();
  }

  function refreshInert() {
    const asking = ask.active();
    if (overlays.length > 0 || asking || pool.picking() || goTo.active()) shell.setAttribute("inert", "");
    else shell.removeAttribute("inert");
    overlays.forEach((overlay, at) => {
      if (at === overlays.length - 1 && !asking) overlay.backdrop.removeAttribute("inert");
      else overlay.backdrop.setAttribute("inert", "");
    });
  }

  function open(plugin, page) {
    const index = places.findIndex((place) => place.slot === "overlay" && place.plugin === plugin
      && place.page === page && matches(place.route, route));
    if (index < 0) return false;
    const held = overlays.find((overlay) => overlay.entry.id === idOf(index));
    if (held !== undefined) {
      held.close.focus();
      return true;
    }
    const opener = doc.activeElement ?? null;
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
    const entry = entryFor(index, panel);
    layer.append(backdrop);
    overlays.push({ backdrop, close, entry, opener });
    refreshInert();
    close.focus();
    invariant(overlays.length === layer.childNodes.length, "every open overlay is in the layer");
    return true;
  }

  function closeTop() {
    const top = overlays.pop();
    if (top === undefined) return false;
    pool.release(top.entry);
    layer.removeChild(top.backdrop);
    refreshInert();
    const next = overlays.at(-1);
    const back = top.opener?.isConnected ? top.opener : next?.close ?? main;
    back.focus();
    return true;
  }

  function listed() {
    const sidebar = pool.find("projects-ui", "nav");
    const projects = listedProjects(sidebar?.last?.kind === "drawn" ? sidebar.last.reply.page : null);
    return switched.reachable(goToTargets(projects, projectTabs(switched.places()), shownGroups(switched.settings())));
  }

  function startNewProject() {
    if (!wantsNewProject || route.name !== "home") return;
    const home = pool.find("projects-ui", "projects");
    if (home?.last?.kind === "drawn" && home.handle?.act("new:open", {}) === true) wantsNewProject = false;
  }

  function newProject() {
    wantsNewProject = true;
    env.location.hash = formatRoute({ name: "home" });
    startNewProject();
    return true;
  }

  function run(target) {
    if (target.action === "new-project") newProject();
    else if (!live.choose(target)) env.location.hash = formatRoute(target.route);
  }

  const live = createGoToLive({ document: doc, places, running: pool.all, route: () => route, matches, entryFor, release: pool.release, goTo, terminals: env.terminals, listed, go: goHash });

  const actions = {
    "go-to": () => overlays.length === 0 && goTo.open(listed()),
    "keys-help": () => !goTo.active() && open(KEYS_HELP.plugin, KEYS_HELP.page),
    close: () => goTo.close() || closeTop(),
    "new-project": () => newProject(),
    settings: () => {
      env.location.hash = formatRoute({ name: "settings", area: switched.area("accounts") });
      return true;
    },
    history: (key) => {
      if (key === "[") env.history.back();
      else env.history.forward();
      return true;
    },
    tab: (key) => {
      const tab = route.name === "project" ? projectTabs(switched.places())[Number(key) - 1] : undefined;
      if (tab === undefined) return false;
      env.location.hash = formatRoute(withSegment(route, tab.segment));
      return true;
    },
  };
  const LAYERED = new Set(["go-to", "keys-help", "close"]);

  function key(event) {
    if (ask.active() || pool.picking()) return false;
    const covered = overlays.length > 0 || goTo.active()
      || doc.querySelector?.(".page-overlay") != null;
    return dispatch(table, event, (action, pressed) => (covered && !LAYERED.has(action) ? false : actions[action](pressed)));
  }

  const feed = (kinds) => freshness.feed(pool.all(), kinds);

  /** Takes one answer of the event feed: the link, what the host will not feed, the news, and
   * once connected the pages that show old state. Input: the answer. */
  function pulled(answer) {
    sections.link(answer.link.state);
    notices.freeze(pool.all(), answer.refused);
    feed(answer.kinds);
    if (answer.link.state === "connected") notices.catchUp(pool.all(), freshness.redraw);
    env.onLink?.(answer.link);
  }

  startPulls({ session: env.session, timers: env.timers, watches: () => freshness.watches(pool.all()), apply: pulled });
  env.target.addEventListener("hashchange", () => go(env.location.hash));
  env.target.addEventListener("keydown", (event) => key(event));
  go(env.location.hash);
  return { go, key, open, close: closeTop, feed, refresh: switched.refresh };
}
